//! Gate commands: `<shell> -c <command>` in its own process group with a
//! given stdin, combined output captured, and the whole group killed on a
//! timeout or a cancellation.

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

/// How long the output pipes are waited on after the group was killed,
/// since a grandchild may still hold them.
pub const PIPE_WAIT: Duration = Duration::from_secs(5);

/// One gate command.
#[derive(Debug, Clone)]
pub struct Gate {
    /// `bash` for loop exit commands, `sh` for the verify command.
    pub shell: &'static str,
    pub command: String,
    pub cwd: PathBuf,
    /// Variables added on top of the daemon's environment.
    pub env: BTreeMap<String, String>,
    pub stdin: String,
    /// `None` means no limit.
    pub timeout: Option<Duration>,
    /// Drops the inherited `CLAUDECODE`, as agent-record commands such as
    /// `chat_log_command` do; a value in `env` stays.
    pub strip_claudecode: bool,
}

/// How a gate command ended. `output` is the combined standard output and
/// error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateEnd {
    /// The command exited; `code` is `-1` when a signal ended it.
    Exited { code: i32, output: String },
    TimedOut { output: String },
    Cancelled,
}

/// How a gate command run by [`run_split`] ended, with standard output
/// and standard error kept apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitEnd {
    /// The command exited; `code` is `-1` when a signal ended it.
    Exited { code: i32, stdout: String, stderr: String },
    TimedOut { stderr: String },
    Cancelled,
}

enum Why {
    Exited(std::io::Result<std::process::ExitStatus>),
    TimedOut,
    Cancelled,
}

/// Runs a gate command. The error is a start failure.
pub async fn run(gate: Gate, cancel: &CancellationToken) -> Result<GateEnd, String> {
    // Standard error joins standard output in one pipe, in write order.
    let (why, output, _) = run_inner(gate, cancel, true).await?;
    match why {
        Why::Exited(status) => {
            let status = status.map_err(|e| e.to_string())?;
            Ok(GateEnd::Exited {
                code: status.code().unwrap_or(-1),
                output,
            })
        }
        Why::TimedOut => Ok(GateEnd::TimedOut { output }),
        Why::Cancelled => Ok(GateEnd::Cancelled),
    }
}

/// Runs a gate command with standard output and standard error captured
/// separately. The error is a start failure.
pub async fn run_split(gate: Gate, cancel: &CancellationToken) -> Result<SplitEnd, String> {
    let (why, stdout, stderr) = run_inner(gate, cancel, false).await?;
    match why {
        Why::Exited(status) => {
            let status = status.map_err(|e| e.to_string())?;
            Ok(SplitEnd::Exited {
                code: status.code().unwrap_or(-1),
                stdout,
                stderr,
            })
        }
        Why::TimedOut => Ok(SplitEnd::TimedOut { stderr }),
        Why::Cancelled => Ok(SplitEnd::Cancelled),
    }
}

/// Reads `pipe` to its end, or for at most [`PIPE_WAIT`] more once
/// `killed` fires.
async fn drain<R: AsyncRead + Unpin>(pipe: Option<R>, killed: tokio::sync::watch::Receiver<bool>) -> String {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let reading = pipe.read_to_end(&mut bytes);
        tokio::pin!(reading);
        let mut killed = killed;
        tokio::select! {
            _ = &mut reading => {}
            Ok(()) = killed.changed() => {
                let _ = tokio::time::timeout(PIPE_WAIT, &mut reading).await;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Runs the command; with `combine` standard error joins standard output
/// and the third value is empty.
async fn run_inner(gate: Gate, cancel: &CancellationToken, combine: bool) -> Result<(Why, String, String), String> {
    let script = if combine {
        format!("exec 2>&1\n{}", gate.command)
    } else {
        gate.command.clone()
    };
    let mut command = Command::new(gate.shell);
    if gate.strip_claudecode {
        command.env_remove("CLAUDECODE");
    }
    let mut child = command
        .arg("-c")
        .arg(script)
        .current_dir(&gate.cwd)
        .envs(&gate.env)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if combine { Stdio::null() } else { Stdio::piped() })
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdin = child.stdin.take();
    let input = gate.stdin;
    let feed = async move {
        if let Some(mut pipe) = stdin {
            // A command that does not read its stdin closes the pipe early.
            let _ = pipe.write_all(input.as_bytes()).await;
        }
    };
    let (done_tx, done_rx) = tokio::sync::watch::channel(false);
    let read_out = drain(child.stdout.take(), done_rx.clone());
    let read_err = drain(child.stderr.take(), done_rx);
    let wait = async {
        let why = tokio::select! {
            status = child.wait() => Why::Exited(status),
            () = expire(gate.timeout) => Why::TimedOut,
            () = cancel.cancelled() => Why::Cancelled,
        };
        let why = match why {
            Why::Exited(status) => Why::Exited(status),
            other => {
                kill_group(&mut child).await;
                other
            }
        };
        let _ = done_tx.send(true);
        why
    };
    let ((), stdout, stderr, why) = tokio::join!(feed, read_out, read_err, wait);
    Ok((why, stdout, stderr))
}

/// Completes after `limit`, or never.
async fn expire(limit: Option<Duration>) {
    match limit {
        Some(d) => tokio::time::sleep(d).await,
        None => std::future::pending().await,
    }
}

/// KILL to the child's group, then reaps the leader.
async fn kill_group(child: &mut Child) {
    if let Some(pgid) = child.id().and_then(|id| i32::try_from(id).ok()) {
        // A group that is already gone needs no signal.
        let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
    }
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(command: &str, stdin: &str, timeout: Duration) -> Gate {
        Gate {
            shell: "bash",
            command: command.into(),
            cwd: std::env::temp_dir(),
            env: BTreeMap::from([("GATE_X".into(), "x".into())]),
            stdin: stdin.into(),
            timeout: Some(timeout),
            strip_claudecode: false,
        }
    }

    #[tokio::test]
    async fn combines_output_and_reads_stdin() {
        let end = run(gate("echo out; cat >&2; echo $GATE_X; exit 3", "in", Duration::from_secs(10)), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(end, GateEnd::Exited { code: 3, output: "out\ninx\n".into() });
    }

    #[tokio::test]
    async fn timeout_kills_the_group() {
        let started = std::time::Instant::now();
        let end = run(gate("sleep 30 & sleep 30", "", Duration::from_millis(200)), &CancellationToken::new())
            .await
            .unwrap();
        assert!(matches!(end, GateEnd::TimedOut { .. }));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
