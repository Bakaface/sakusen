//! The daemon's files in the global data directory: directories, the
//! single-instance guard over the socket, the PID file, and `daemon status`.

use crate::log::Log;
use crate::messages;
use crate::server::StartError;
use domain::text::os_error;
use nix::errno::Errno;
use nix::sys::signal::kill;
use nix::unistd::Pid;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::Duration;

/// How long the guard waits for a connection.
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);

/// Creates `dir` and its parents with mode 0755.
pub(crate) async fn ensure_dir(dir: &Path) -> Result<(), StartError> {
    tokio::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(dir)
        .await
        .map_err(|e| StartError::Dirs(format!("mkdir {}: {}", dir.display(), os_error(&e))))
}

/// The single-instance guard. A socket that accepts a connection belongs to a
/// live daemon. One that refuses connections, or a non-socket at the path, is
/// stale and removed. Any other probe error aborts without removing anything.
pub(crate) async fn claim_socket(socket: &Path, pid_file: &Path, log: &Log) -> Result<(), StartError> {
    let probe = tokio::time::timeout(PROBE_TIMEOUT, tokio::net::UnixStream::connect(socket)).await;
    let err = match probe {
        Ok(Ok(_stream)) => {
            let pid = tokio::fs::read_to_string(pid_file)
                .await
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "unknown".to_string());
            return Err(StartError::AlreadyRunning {
                pid,
                socket: socket.to_path_buf(),
            });
        }
        Ok(Err(e)) => e,
        Err(_) => {
            return Err(StartError::Probe {
                socket: socket.to_path_buf(),
                cause: format!("dial unix {}: i/o timeout", socket.display()),
            });
        }
    };
    if err.kind() == ErrorKind::NotFound {
        return Ok(());
    }
    let stale = err.kind() == ErrorKind::ConnectionRefused
        || err.raw_os_error() == Some(Errno::ENOTSOCK as i32);
    if !stale {
        return Err(StartError::Probe {
            socket: socket.to_path_buf(),
            cause: format!("dial unix {}: connect: {}", socket.display(), os_error(&err)),
        });
    }
    remove_all(socket)
        .await
        .map_err(|e| StartError::RemoveStale(format!("unlinkat {}: {}", socket.display(), os_error(&e))))?;
    log.line(&messages::removed_stale_socket(socket));
    Ok(())
}

/// Removes a file, or a directory with its contents. A missing path is fine.
async fn remove_all(path: &Path) -> io::Result<()> {
    let result = match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.is_dir() => tokio::fs::remove_dir_all(path).await,
        Ok(_) => tokio::fs::remove_file(path).await,
        Err(e) => Err(e),
    };
    match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Writes this process's ID, in decimal with no newline, mode 0644,
/// replacing any existing file.
pub(crate) async fn write_pid(pid_file: &Path) -> Result<(), StartError> {
    let fail = |e: io::Error| StartError::PidFile(format!("open {}: {}", pid_file.display(), os_error(&e)));
    tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(pid_file)
        .await
        .map_err(fail)?;
    tokio::fs::write(pid_file, std::process::id().to_string())
        .await
        .map_err(fail)
}

/// Removes the PID file and socket at the end of a shutdown, logging any
/// failure other than "already gone".
pub(crate) async fn remove_on_shutdown(paths: &[&Path], log: &Log) {
    for path in paths {
        if let Err(e) = tokio::fs::remove_file(path).await
            && e.kind() != ErrorKind::NotFound
        {
            log.line(&messages::remove_warning(
                path,
                &format!("remove {}: {}", path.display(), os_error(&e)),
            ));
        }
    }
}

/// `daemon status` failed to read the PID file.
#[derive(Debug, thiserror::Error)]
#[error("{op} {}: {cause}", path.display())]
pub struct StatusError {
    op: &'static str,
    path: std::path::PathBuf,
    cause: String,
}

/// The running daemon's PID, from the PID file and a liveness check on that
/// process; the socket is not contacted.
///
/// A missing file, or content that is not wholly an integer, means not
/// running and leaves the file alone. A process that cannot be signalled
/// means not running and deletes the file.
pub fn status(pid_file: &Path) -> Result<Option<i64>, StatusError> {
    let bytes = match std::fs::read(pid_file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            // The error names the failing call: opening a directory
            // succeeds and reading it fails.
            let op = if e.raw_os_error() == Some(Errno::EISDIR as i32) {
                "read"
            } else {
                "open"
            };
            return Err(StatusError {
                op,
                path: pid_file.to_path_buf(),
                cause: os_error(&e),
            });
        }
    };
    let Some(pid) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
    else {
        return Ok(None);
    };
    let alive = i32::try_from(pid)
        .ok()
        .filter(|&p| p > 0)
        .is_some_and(|p| kill(Pid::from_raw(p), None).is_ok());
    if !alive {
        // A stale file that cannot be removed changes nothing: the daemon
        // is still not running.
        let _ = std::fs::remove_file(pid_file);
        return Ok(None);
    }
    Ok(Some(pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reads_the_pid_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.pid");
        assert_eq!(status(&path).unwrap(), None);

        std::fs::write(&path, "12345\n").unwrap();
        assert_eq!(status(&path).unwrap(), None);
        assert!(path.exists(), "a corrupt file stays");

        let me = std::process::id().to_string();
        std::fs::write(&path, &me).unwrap();
        assert_eq!(status(&path).unwrap(), Some(i64::from(std::process::id())));

        std::fs::write(&path, "0").unwrap();
        assert_eq!(status(&path).unwrap(), None);
        assert!(!path.exists(), "an unsignalable PID removes the file");

        std::fs::create_dir(&path).unwrap();
        assert!(status(&path).is_err());
    }

    #[tokio::test]
    async fn guard_removes_stale_paths_and_refuses_live_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("daemon.sock");
        let pid = dir.path().join("daemon.pid");
        let log = Log::to(|_| {});

        claim_socket(&socket, &pid, &log).await.unwrap();

        std::fs::write(&socket, "not a socket").unwrap();
        claim_socket(&socket, &pid, &log).await.unwrap();
        assert!(!socket.exists());

        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        std::fs::write(&pid, " 42\n").unwrap();
        let err = claim_socket(&socket, &pid, &log).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("daemon already running (PID 42, socket {})", socket.display())
        );
        drop(listener);
        // Another test in this process may spawn a child; between fork and
        // exec it holds a copy of the listener, so wait until the socket
        // refuses connections before calling it stale.
        for _ in 0..200 {
            if tokio::net::UnixStream::connect(&socket).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        claim_socket(&socket, &pid, &log).await.unwrap();
        assert!(!socket.exists());
    }
}
