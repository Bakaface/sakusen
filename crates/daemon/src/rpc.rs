//! One client connection: a reader that decodes and dispatches requests, and
//! a writer that drains one bounded outbound queue.

use crate::handlers::{FollowUp, Handlers};
use crate::log::Log;
use domain::instance::INSTANCE;
use proto::{ClientFrame, ErrorCode, Hello, LineBuffer, Request, ServerFrame, WireError, messages};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// Outbound frames a connection may have queued.
const OUTBOUND_QUEUE: usize = 256;
const READ_CHUNK: usize = 64 * 1024;
/// The longest one outbound frame may take to write.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Serves one connection until the client closes it, a line is too long,
/// or `cancel` fires.
pub(crate) async fn serve(stream: UnixStream, handlers: Handlers, cancel: CancellationToken, log: Log) {
    let (mut read, write) = stream.into_split();
    let (outbound, outbound_rx) = mpsc::channel(OUTBOUND_QUEUE);
    let mut writer = JoinSet::new();
    writer.spawn(write_frames(write, outbound_rx, log.clone()));

    let mut buffer = LineBuffer::new();
    let mut chunk = vec![0u8; READ_CHUNK];
    let mut greeted = false;
    'conn: loop {
        let n = tokio::select! {
            () = cancel.cancelled() => break,
            n = read.read(&mut chunk) => match n {
                Ok(n) => n,
                Err(_) => break,
            },
        };
        let Some(bytes) = chunk.get(..n).filter(|b| !b.is_empty()) else {
            break;
        };
        buffer.push(bytes);
        loop {
            let line = match buffer.next_line() {
                Ok(Some(line)) => line,
                Ok(None) => break,
                // An overlong line ends the connection.
                Err(e) => {
                    log.line(&format!("daemon: closing connection: {e}"));
                    break 'conn;
                }
            };
            let (reply, close, then) = respond(&line, &mut greeted, &handlers).await;
            if outbound.send(reply).await.is_err() || close {
                break 'conn;
            }
            if let Some(work) = then
                && let Err(e) = handlers.follow_up(work).await
            {
                log.line(&format!("daemon: follow-up failed: {e}"));
            }
        }
    }
    drop(outbound);
    while writer.join_next().await.is_some() {}
}

/// The reply to one line, whether the connection must close (a hello for
/// another protocol or instance ends it), and work to run once the reply is
/// queued.
async fn respond(line: &[u8], greeted: &mut bool, handlers: &Handlers) -> (ServerFrame, bool, Option<FollowUp>) {
    match admit(line, greeted) {
        Admit::Reply { frame, close } => (frame, close, None),
        Admit::Dispatch { id, req } => {
            let handled = handlers.handle(req).await;
            let reply = match handled.reply {
                Ok(ok) => ServerFrame::Ok { id, ok },
                Err(err) => ServerFrame::Err { id: Some(id), err },
            };
            (reply, false, handled.then)
        }
    }
}

/// What to do with one line before any handler runs.
#[derive(Debug, PartialEq)]
enum Admit {
    /// Answer without a handler, closing the connection after when `close`.
    Reply { frame: ServerFrame, close: bool },
    /// Hand the request to the handlers.
    Dispatch { id: u64, req: Request },
}

/// Applies the handshake and decoding rules to one line.
fn admit(line: &[u8], greeted: &mut bool) -> Admit {
    let reply = |frame| Admit::Reply { frame, close: false };
    let ours = Hello::current(INSTANCE);
    match proto::decode_client_frame(line) {
        Ok(ClientFrame::Hello { hello }) => match ours.check(&hello) {
            Ok(()) => {
                *greeted = true;
                reply(ServerFrame::Hello { hello: ours })
            }
            Err(err) => Admit::Reply {
                frame: ServerFrame::Err { id: None, err },
                close: true,
            },
        },
        Ok(ClientFrame::Request { id, .. }) if !*greeted => reply(ServerFrame::Err {
            id: Some(id),
            err: WireError::new(ErrorCode::Protocol, messages::HELLO_REQUIRED),
        }),
        Ok(ClientFrame::Request { id, req }) => Admit::Dispatch { id, req },
        // A client of the unversioned build reads this shape as an error;
        // the connection stays open so each of its calls fails the same way.
        Err((None, _)) if proto::is_legacy_frame(line) => reply(ServerFrame::legacy_error(messages::legacy_client(
            proto::PROTOCOL,
            INSTANCE,
        ))),
        Err((id, err)) => reply(ServerFrame::Err { id, err }),
    }
}

/// Writes queued frames until the reader drops the queue. Frames queued
/// before a shutdown are still sent; a client that stops reading cannot
/// hold the connection, and so the shutdown, longer than [`WRITE_TIMEOUT`]
/// per frame.
async fn write_frames(mut write: OwnedWriteHalf, mut frames: mpsc::Receiver<ServerFrame>, log: Log) {
    while let Some(frame) = frames.recv().await {
        let bytes = match proto::encode(&frame) {
            Ok(bytes) => bytes,
            Err(e) => {
                log.line(&format!("daemon: cannot encode reply: {e}"));
                continue;
            }
        };
        if !matches!(tokio::time::timeout(WRITE_TIMEOUT, write.write_all(&bytes)).await, Ok(Ok(()))) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::PROTOCOL;

    fn admit_str(line: &str, greeted: &mut bool) -> Admit {
        admit(line.as_bytes(), greeted)
    }

    fn hello_line(protocol: u32) -> String {
        format!(r#"{{"hello":{{"protocol":{protocol},"instance":"{INSTANCE}"}}}}"#)
    }

    fn err(id: Option<u64>, code: ErrorCode, message: &str) -> Admit {
        Admit::Reply {
            frame: ServerFrame::Err {
                id,
                err: WireError::new(code, message),
            },
            close: false,
        }
    }

    #[test]
    fn matching_versions_dispatch() {
        let mut greeted = false;
        assert_eq!(
            admit_str(&hello_line(PROTOCOL), &mut greeted),
            Admit::Reply {
                frame: ServerFrame::Hello {
                    hello: Hello::current(INSTANCE)
                },
                close: false
            }
        );
        assert!(greeted);
        assert_eq!(
            admit_str(r#"{"id":1,"req":{"type":"list_agents"}}"#, &mut greeted),
            Admit::Dispatch {
                id: 1,
                req: Request::ListAgents
            }
        );
    }

    #[test]
    fn mismatched_version_is_rejected_and_closes() {
        let mut greeted = false;
        let Admit::Reply {
            frame: ServerFrame::Err { id, err },
            close,
        } = admit_str(&hello_line(PROTOCOL + 1), &mut greeted)
        else {
            panic!("expected an error reply");
        };
        assert_eq!(id, None);
        assert_eq!(err.code, ErrorCode::Protocol);
        assert_eq!(err.message, messages::hello_mismatch(PROTOCOL + 1, INSTANCE, PROTOCOL, INSTANCE));
        assert!(close);
        assert!(!greeted);
    }

    #[test]
    fn request_before_hello_is_rejected() {
        let mut greeted = false;
        assert_eq!(
            admit_str(r#"{"id":3,"req":{"type":"list_agents"}}"#, &mut greeted),
            err(Some(3), ErrorCode::Protocol, messages::HELLO_REQUIRED)
        );
    }

    #[test]
    fn unknown_request_type_is_an_error() {
        let mut greeted = false;
        admit_str(&hello_line(PROTOCOL), &mut greeted);
        assert_eq!(
            admit_str(r#"{"id":5,"req":{"type":"bogus"}}"#, &mut greeted),
            err(Some(5), ErrorCode::UnknownType, messages::UNKNOWN_MESSAGE_TYPE)
        );
    }

    #[test]
    fn unversioned_client_gets_an_error_it_reads() {
        let mut greeted = false;
        let line = r#"{"type":"list_workflows","payload":{"project_path":"/p"}}"#;
        for _ in 0..2 {
            let Admit::Reply { frame, close } = admit_str(line, &mut greeted) else {
                panic!("expected a reply");
            };
            assert!(!close);
            let value: serde_json::Value = serde_json::from_slice(&proto::encode(&frame).unwrap()).unwrap();
            assert_eq!(value["type"], "error");
            let message = value["payload"]["message"].as_str().unwrap();
            assert_eq!(message, messages::legacy_client(PROTOCOL, INSTANCE));
            for part in [
                "protocol mismatch",
                "unversioned",
                &format!("protocol {PROTOCOL}"),
                "reconnect the MCP server",
            ] {
                assert!(message.contains(part), "{message}");
            }
        }
    }

    #[test]
    fn other_malformed_lines_are_unchanged() {
        let mut greeted = false;
        for line in ["not json", "{}"] {
            assert_eq!(
                admit_str(line, &mut greeted),
                err(None, ErrorCode::InvalidMessage, messages::INVALID_MESSAGE_FORMAT)
            );
        }
    }
}
