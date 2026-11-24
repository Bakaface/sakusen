//! The client side of the socket protocol.
//!
//! A [`Client`] owns one connection. A connection actor owns the write half
//! and the table of pending requests; a reader task owns the read half and
//! hands it decoded frames. Replies are paired with requests by ID, so
//! concurrent callers never receive each other's replies.

use domain::text;
use domain::instance::INSTANCE;
use crate::messages;
use proto::{ClientFrame, FrameTooLong, Hello, LineBuffer, MAX_LINE, Reply, Request, ServerFrame, WireError};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

/// Queue depth between callers and the connection actor.
const COMMAND_QUEUE: usize = 64;
/// Queue depth between the reader task and the connection actor.
const FRAME_QUEUE: usize = 64;
const READ_CHUNK: usize = 64 * 1024;

/// The socket could not be reached. Its text reads
/// `dial unix <path>: connect: <cause>`.
#[derive(Debug, Clone, thiserror::Error)]
#[error("dial unix {}: connect: {cause}", path.display())]
pub struct DialError {
    pub path: PathBuf,
    pub cause: String,
}

/// [`Client::connect`] failed.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ConnectError {
    #[error("failed to connect to daemon: {0}")]
    Dial(#[from] DialError),
    /// The handshake failed: the daemon closed the connection, sent
    /// something else, or speaks another protocol or instance.
    #[error("failed to connect to daemon: {0}")]
    Handshake(String),
}

/// A request that got no successful reply.
#[derive(Debug, Clone, thiserror::Error)]
pub enum RequestError {
    /// The daemon answered with an error; its message is held text.
    #[error("{0}")]
    Daemon(WireError),
    /// The connection broke and the request was not, or could not be, resent;
    /// the text says why.
    #[error("{0}")]
    Connection(String),
}

/// Opens the socket; a failure becomes a [`DialError`].
async fn dial(path: &Path) -> Result<UnixStream, DialError> {
    UnixStream::connect(path).await.map_err(|e| DialError {
        path: path.to_path_buf(),
        cause: text::os_error(&e),
    })
}

/// `sakusen daemon stop`: writes a shutdown request and returns without waiting
/// for a reply or for the shutdown to finish.
pub async fn send_shutdown(path: &Path) -> Result<(), ShutdownError> {
    let mut stream = dial(path).await.map_err(ShutdownError::Connect)?;
    let mut bytes = encode(&ClientFrame::Hello {
        hello: Hello::current(INSTANCE),
    })
    .map_err(ShutdownError::Send)?;
    bytes.extend(
        encode(&ClientFrame::Request {
            id: 1,
            req: Request::Shutdown,
        })
        .map_err(ShutdownError::Send)?,
    );
    stream
        .write_all(&bytes)
        .await
        .map_err(|e| ShutdownError::Send(text::os_error(&e)))
}

/// Why [`send_shutdown`] failed.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ShutdownError {
    #[error("daemon not running or cannot connect: {0}")]
    Connect(DialError),
    #[error("failed to send shutdown request: {0}")]
    Send(String),
}

fn encode(frame: &ClientFrame) -> Result<Vec<u8>, String> {
    proto::encode(frame).map_err(|e| e.to_string())
}

/// A connection to the daemon that reconnects when it breaks.
///
/// A read whose connection broke is resent once over a new connection; any
/// other request returns the connection error instead, so a mutation is
/// never applied twice.
pub struct Client {
    commands: mpsc::Sender<Command>,
    /// Owns the connection actor; dropping the client aborts it.
    _tasks: JoinSet<()>,
}

struct Command {
    req: Request,
    /// Set on the one resend after a broken connection, with the cause of
    /// the first failure.
    resend_after: Option<String>,
    reply: oneshot::Sender<Result<Reply, Failure>>,
}

/// How one attempt failed, as the connection actor reports it.
enum Failure {
    Daemon(WireError),
    /// The connection broke before or while sending; the caller decides
    /// whether to resend.
    Broken(String),
    /// A failure no resend can fix; the text is final.
    Final(String),
}

/// One live connection: the write half and the frames its reader decodes.
struct Live {
    write: OwnedWriteHalf,
    frames: mpsc::Receiver<Result<ServerFrame, String>>,
}

/// Dials `path` and completes the handshake.
async fn open(path: &Path) -> Result<(OwnedReadHalf, LineBuffer, OwnedWriteHalf), ConnectError> {
    let stream = dial(path).await?;
    let (mut read, mut write) = stream.into_split();
    let mut buffer = LineBuffer::new();
    let hello = Hello::current(INSTANCE);
    let bytes = encode(&ClientFrame::Hello {
        hello: hello.clone(),
    })
    .map_err(ConnectError::Handshake)?;
    write
        .write_all(&bytes)
        .await
        .map_err(|e| ConnectError::Handshake(text::os_error(&e)))?;
    match read_frame(&mut read, &mut buffer).await {
        Ok(Some(ServerFrame::Hello { hello: theirs })) => hello
            .check(&theirs)
            .map_err(|e| ConnectError::Handshake(e.message))?,
        Ok(Some(ServerFrame::Err { err, .. })) => {
            return Err(ConnectError::Handshake(err.message));
        }
        Ok(Some(_)) => {
            return Err(ConnectError::Handshake("unexpected handshake reply".into()));
        }
        Ok(None) => return Err(ConnectError::Handshake("EOF".into())),
        Err(e) => return Err(ConnectError::Handshake(e)),
    }
    Ok((read, buffer, write))
}

impl Client {
    /// Connects to the daemon at `path` and completes the handshake. No client
    /// starts the daemon.
    pub async fn connect(path: &Path) -> Result<Client, ConnectError> {
        let first = open(path).await?;
        let (commands, command_rx) = mpsc::channel(COMMAND_QUEUE);
        let mut tasks = JoinSet::new();
        tasks.spawn(connection_actor(path.to_path_buf(), first, command_rx));
        Ok(Client {
            commands,
            _tasks: tasks,
        })
    }

    /// Sends `req` and waits for its reply. A read whose connection broke is
    /// resent once after reconnecting.
    pub async fn request(&self, req: Request) -> Result<Reply, RequestError> {
        let kind = req.type_name();
        let resend = req.is_idempotent().then(|| req.clone());
        let cause = match self.attempt(req, None).await {
            Ok(reply) => return Ok(reply),
            Err(Failure::Daemon(e)) => return Err(RequestError::Daemon(e)),
            Err(Failure::Final(text)) => return Err(RequestError::Connection(text)),
            Err(Failure::Broken(cause)) => cause,
        };
        let Some(req) = resend else {
            return Err(RequestError::Connection(messages::send_failed(kind, &cause)));
        };
        match self.attempt(req, Some(cause)).await {
            Ok(reply) => Ok(reply),
            Err(Failure::Daemon(e)) => Err(RequestError::Daemon(e)),
            Err(Failure::Final(text)) => Err(RequestError::Connection(text)),
            Err(Failure::Broken(cause)) => Err(RequestError::Connection(messages::send_failed(kind, &cause))),
        }
    }

    async fn attempt(&self, req: Request, resend_after: Option<String>) -> Result<Reply, Failure> {
        let (reply, reply_rx) = oneshot::channel();
        let closed = || Failure::Final(messages::CLIENT_CLOSED.to_owned());
        self.commands
            .send(Command { req, resend_after, reply })
            .await
            .map_err(|_| closed())?;
        reply_rx.await.map_err(|_| closed())?
    }
}

/// Reads until one whole frame is buffered. `Ok(None)` is a clean EOF.
async fn read_frame(
    read: &mut OwnedReadHalf,
    buffer: &mut LineBuffer,
) -> Result<Option<ServerFrame>, String> {
    let mut chunk = vec![0u8; READ_CHUNK];
    loop {
        if let Some(line) = buffer.next_line().map_err(|e| e.to_string())? {
            return serde_json::from_slice(&line)
                .map(Some)
                .map_err(|e| format!("bad frame from daemon: {e}"));
        }
        let n = read
            .read(&mut chunk)
            .await
            .map_err(|e| text::os_error(&e))?;
        let Some(bytes) = chunk.get(..n).filter(|b| !b.is_empty()) else {
            return Ok(None);
        };
        buffer.push(bytes);
    }
}

/// Forwards decoded frames to the actor until EOF or an error, which it
/// reports as `Err` before ending.
async fn reader(
    mut read: OwnedReadHalf,
    mut buffer: LineBuffer,
    frames: mpsc::Sender<Result<ServerFrame, String>>,
) {
    loop {
        let frame = match read_frame(&mut read, &mut buffer).await {
            Ok(Some(frame)) => Ok(frame),
            Ok(None) => Err("EOF".to_string()),
            Err(e) => Err(e),
        };
        let end = frame.is_err();
        if frames.send(frame).await.is_err() || end {
            return;
        }
    }
}

/// Starts the reader for a freshly opened connection.
fn start_reader(
    tasks: &mut JoinSet<()>,
    (read, buffer, write): (OwnedReadHalf, LineBuffer, OwnedWriteHalf),
) -> Live {
    let (frame_tx, frames) = mpsc::channel(FRAME_QUEUE);
    tasks.abort_all();
    tasks.spawn(reader(read, buffer, frame_tx));
    Live { write, frames }
}

/// Fails every pending request with the connection's end.
fn fail_pending(pending: &mut BTreeMap<u64, oneshot::Sender<Result<Reply, Failure>>>, cause: &str) {
    for (_, reply) in std::mem::take(pending) {
        let _ = reply.send(Err(Failure::Broken(cause.to_owned())));
    }
}

/// Owns the connection, the pending requests and reconnection.
async fn connection_actor(
    path: PathBuf,
    first: (OwnedReadHalf, LineBuffer, OwnedWriteHalf),
    mut commands: mpsc::Receiver<Command>,
) {
    let mut tasks = JoinSet::new();
    let mut live = Some(start_reader(&mut tasks, first));
    // Why the connection ended, until a caller has been told.
    let mut unreported: Option<String> = None;
    let mut pending: BTreeMap<u64, oneshot::Sender<Result<Reply, Failure>>> = BTreeMap::new();
    let mut next_id: u64 = 1;
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(Command { req, resend_after, reply }) = command else {
                    return;
                };
                let kind = req.type_name();
                let id = next_id;
                next_id += 1;
                let bytes = match encode(&ClientFrame::Request { id, req }) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        let _ = reply.send(Err(Failure::Final(e)));
                        continue;
                    }
                };
                // Both sides refuse a line over the limit; the connection stays
                // usable.
                if bytes.len() > MAX_LINE + 1 {
                    let _ = reply.send(Err(Failure::Final(messages::send_failed(kind, &FrameTooLong.to_string()))));
                    continue;
                }
                if live.is_none() {
                    match (resend_after, unreported.take()) {
                        // The first request after a break learns of it;
                        // only a read is then resent.
                        (None, Some(cause)) => {
                            let _ = reply.send(Err(Failure::Broken(cause)));
                            continue;
                        }
                        (resend_after, _) => match open(&path).await {
                            Ok(conn) => live = Some(start_reader(&mut tasks, conn)),
                            Err(e) => {
                                let text = match resend_after {
                                    Some(cause) => messages::reconnect_failed(kind, &cause, &e.to_string()),
                                    None => e.to_string(),
                                };
                                let _ = reply.send(Err(Failure::Final(text)));
                                continue;
                            }
                        },
                    }
                }
                let Some(conn) = live.as_mut() else {
                    continue;
                };
                match conn.write.write_all(&bytes).await {
                    Ok(()) => {
                        pending.insert(id, reply);
                    }
                    Err(e) => {
                        let cause = text::os_error(&e);
                        live = None;
                        fail_pending(&mut pending, &cause);
                        let _ = reply.send(Err(Failure::Broken(cause)));
                    }
                }
            }
            frame = async {
                match live.as_mut() {
                    Some(conn) => conn.frames.recv().await,
                    None => std::future::pending().await,
                }
            } => match frame {
                Some(Ok(ServerFrame::Ok { id, ok })) => {
                    if let Some(reply) = pending.remove(&id) {
                        let _ = reply.send(Ok(ok));
                    }
                }
                Some(Ok(ServerFrame::Err { id: Some(id), err })) => {
                    if let Some(reply) = pending.remove(&id) {
                        let _ = reply.send(Err(Failure::Daemon(err)));
                    }
                }
                // Subscriptions are not offered yet, so events and
                // unpaired errors have no consumer.
                Some(Ok(_)) => {}
                Some(Err(cause)) => {
                    live = None;
                    if pending.is_empty() {
                        unreported = Some(cause);
                    } else {
                        fail_pending(&mut pending, &cause);
                    }
                }
                None => {
                    live = None;
                    if pending.is_empty() {
                        unreported = Some("EOF".to_owned());
                    } else {
                        fail_pending(&mut pending, "EOF");
                    }
                }
            },
        }
    }
}
