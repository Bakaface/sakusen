//! Dying by SIGPIPE on a closed stdout or stderr.
//!
//! The CLI dies from SIGPIPE only when a write to fd 1 or 2 hits a closed pipe;
//! writes to any other descriptor return EPIPE as an ordinary error. Rust's
//! runtime ignores SIGPIPE process-wide, so every closed-pipe write returns
//! `BrokenPipe`. [`Guarded`] wraps only the process's own stdout and stderr
//! and, on a `BrokenPipe` from them, restores the default signal action and
//! raises the signal, leaving sockets and child pipes (daemon, `mcp`) with
//! SIGPIPE ignored.

use std::io::{self, Write};

/// Ends the process as if the default SIGPIPE action had run. Returns only
/// if the signal could not be delivered, and the caller reports the error.
fn die() {
    let _undelivered = signal_hook::low_level::emulate_default_handler(signal_hook::consts::SIGPIPE);
}

/// A writer over stdout or stderr that dies by SIGPIPE when the other end
/// is closed.
pub struct Guarded<W>(pub W);

fn check<T>(result: io::Result<T>) -> io::Result<T> {
    if let Err(e) = &result
        && e.kind() == io::ErrorKind::BrokenPipe
    {
        die();
    }
    result
}

impl<W: Write> Write for Guarded<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        check(self.0.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        check(self.0.flush())
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        check(self.0.write_all(buf))
    }

    fn write_fmt(&mut self, args: std::fmt::Arguments<'_>) -> io::Result<()> {
        check(self.0.write_fmt(args))
    }
}
