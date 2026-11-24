//! The daemon log: lines on standard error laid out as `YYYY/MM/DD HH:MM:SS
//! <message>` in local time. The daemon creates no log file of its own.

use std::io::Write;
use std::sync::Arc;

type Sink = dyn Fn(&str) + Send + Sync;

/// Where daemon log lines go. Cheap to clone.
#[derive(Clone)]
pub struct Log {
    sink: Arc<Sink>,
}

impl Log {
    /// Writes to the process's standard error.
    pub fn stderr() -> Log {
        Log::to(|line| {
            // A log line that cannot be written has nowhere else to go.
            let _ = std::io::stderr().write_all(line.as_bytes());
        })
    }

    /// Sends each complete line, newline included, to `sink`.
    pub fn to(sink: impl Fn(&str) + Send + Sync + 'static) -> Log {
        Log {
            sink: Arc::new(sink),
        }
    }

    /// Logs one message.
    pub fn line(&self, message: &str) {
        let stamp = jiff::Zoned::now().strftime("%Y/%m/%d %H:%M:%S");
        (self.sink)(&format!("{stamp} {message}\n"));
    }
}
