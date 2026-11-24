//! One client connection: a reader that decodes and dispatches requests, and
//! a writer that drains one bounded outbound queue.

use crate::handlers::{FollowUp, Handlers};
use crate::log::Log;
use domain::instance::INSTANCE;
use proto::{ClientFrame, ErrorCode, Hello, LineBuffer, ServerFrame, WireError, messages};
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
    let mut then = None;
    let ours = Hello::current(INSTANCE);
    let reply = match proto::decode_client_frame(line) {
        Ok(ClientFrame::Hello { hello }) => match ours.check(&hello) {
            Ok(()) => {
                *greeted = true;
                ServerFrame::Hello { hello: ours }
            }
            Err(err) => return (ServerFrame::Err { id: None, err }, true, None),
        },
        Ok(ClientFrame::Request { id, .. }) if !*greeted => ServerFrame::Err {
            id: Some(id),
            err: WireError::new(ErrorCode::Protocol, messages::HELLO_REQUIRED),
        },
        Ok(ClientFrame::Request { id, req }) => {
            let handled = handlers.handle(req).await;
            then = handled.then;
            match handled.reply {
                Ok(ok) => ServerFrame::Ok { id, ok },
                Err(err) => ServerFrame::Err { id: Some(id), err },
            }
        }
        Err((id, err)) => ServerFrame::Err { id, err },
    };
    (reply, false, then)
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
