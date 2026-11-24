//! Helper processes: each runs in its own process group with a timeout, and
//! is stopped with TERM to the group, a grace period, then KILL to the group.
//! Every wait is async, so no helper blocks the runtime.

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

/// How long a group gets between TERM and KILL.
pub const STOP_GRACE: Duration = Duration::from_secs(5);

/// A finished helper.
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Why a helper produced no [`Output`].
#[derive(Debug, thiserror::Error)]
pub enum HelperError {
    #[error("exec: {program:?}: {source}")]
    Spawn { program: String, source: io::Error },
    #[error("{program}: {source}")]
    Wait { program: String, source: io::Error },
    #[error("{program}: timed out after {after:?}")]
    TimedOut { program: String, after: Duration },
}

/// Runs `program` with `args` in its own process group, with stdin closed,
/// capturing its output. A helper still running after `timeout` is stopped
/// with [`stop_group`].
pub async fn run(program: &str, args: &[&str], timeout: Duration) -> Result<Output, HelperError> {
    run_in(program, args, None, timeout).await
}

/// [`run`] started in `cwd` when one is given.
pub async fn run_in(program: &str, args: &[&str], cwd: Option<&std::path::Path>, timeout: Duration) -> Result<Output, HelperError> {
    run_with_env(program, args, cwd, &[], timeout).await
}

/// [`run_in`] with `env` added to the inherited environment.
pub async fn run_with_env(
    program: &str,
    args: &[&str],
    cwd: Option<&std::path::Path>,
    env: &[(&str, &str)],
    timeout: Duration,
) -> Result<Output, HelperError> {
    let mut command = Command::new(program);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    command.envs(env.iter().copied());
    let mut child = command
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| HelperError::Spawn {
            program: program.to_string(),
            source,
        })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let finished = tokio::time::timeout(timeout, async {
        tokio::join!(child.wait(), read_all(stdout), read_all(stderr))
    })
    .await;
    let wait_err = |source| HelperError::Wait {
        program: program.to_string(),
        source,
    };
    match finished {
        Ok((status, stdout, stderr)) => Ok(Output {
            status: status.map_err(wait_err)?,
            stdout: stdout.map_err(wait_err)?,
            stderr: stderr.map_err(wait_err)?,
        }),
        Err(_) => {
            stop_group(&mut child).await.map_err(wait_err)?;
            Err(HelperError::TimedOut {
                program: program.to_string(),
                after: timeout,
            })
        }
    }
}

/// Stops a child that leads its own process group: TERM to the group,
/// [`STOP_GRACE`] for the leader to exit, then KILL to the group, and waits
/// for the leader's exit.
pub async fn stop_group(child: &mut Child) -> io::Result<ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    let Some(pgid) = child.id().and_then(|id| i32::try_from(id).ok()) else {
        return child.wait().await;
    };
    let group = Pid::from_raw(pgid);
    // A group that is already gone needs no signal.
    let _ = killpg(group, Signal::SIGTERM);
    if let Ok(status) = tokio::time::timeout(STOP_GRACE, child.wait()).await {
        return status;
    }
    let _ = killpg(group, Signal::SIGKILL);
    child.wait().await
}

/// How often a reaped group is checked for members during the grace.
const REAP_POLL: Duration = Duration::from_millis(50);

/// How long the group gets to go after KILL.
const REAP_AFTER_KILL: Duration = Duration::from_millis(500);

/// The group a signal may target: a real group that is not the daemon's
/// own; `None` otherwise.
pub fn signal_group(pgid: u32) -> Option<Pid> {
    let pgid = i32::try_from(pgid).ok().filter(|p| *p > 1)?;
    let own = nix::unistd::getpgrp();
    (Pid::from_raw(pgid) != own).then(|| Pid::from_raw(pgid))
}

/// Whether any member of the group is still alive.
fn group_alive(group: Pid) -> bool {
    killpg(group, None).is_ok()
}

/// Ends the members a leader left behind in its group: TERM, a [`STOP_GRACE`]
/// checked every 50 ms, KILL, then up to 500 ms for them to go.
pub async fn reap_group(group: Pid) {
    if !group_alive(group) {
        return;
    }
    let _ = killpg(group, Signal::SIGTERM);
    let grace = tokio::time::Instant::now() + STOP_GRACE;
    while tokio::time::Instant::now() < grace {
        tokio::time::sleep(REAP_POLL).await;
        if !group_alive(group) {
            return;
        }
    }
    let _ = killpg(group, Signal::SIGKILL);
    let gone = tokio::time::Instant::now() + REAP_AFTER_KILL;
    while tokio::time::Instant::now() < gone && group_alive(group) {
        tokio::time::sleep(REAP_POLL).await;
    }
}

/// A process's start time as `ps -o lstart=` prints it; `None` when it
/// cannot be read.
pub async fn start_time(pid: u32) -> Option<String> {
    let pid = pid.to_string();
    let out = run("ps", &["-o", "lstart=", "-p", pid.as_str()], Duration::from_secs(10)).await.ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Whether the process exists.
pub fn pid_alive(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .filter(|p| *p > 0)
        .is_some_and(|p| nix::sys::signal::kill(Pid::from_raw(p), None).is_ok())
}

/// The process group of a live process.
pub fn group_of(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok().filter(|p| *p > 0)?;
    let group = nix::unistd::getpgid(Some(Pid::from_raw(pid))).ok()?;
    u32::try_from(group.as_raw()).ok()
}

/// Stops several groups in one pass: TERM to each, one [`STOP_GRACE`]
/// for them all, then KILL to any group with a live member left.
pub async fn terminate_groups(groups: &[Pid]) {
    for group in groups {
        let _ = killpg(*group, Signal::SIGTERM);
    }
    let grace = tokio::time::Instant::now() + STOP_GRACE;
    while tokio::time::Instant::now() < grace && groups.iter().any(|g| group_alive(*g)) {
        tokio::time::sleep(REAP_POLL).await;
    }
    for group in groups {
        if group_alive(*group) {
            let _ = killpg(*group, Signal::SIGKILL);
        }
    }
}

async fn read_all<R: AsyncRead + Unpin>(pipe: Option<R>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        pipe.read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn captures_output_and_status() {
        let out = run("sh", &["-c", "echo out; echo err >&2; exit 3"], Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(out.stdout, b"out\n");
        assert_eq!(out.stderr, b"err\n");
        assert_eq!(out.status.code(), Some(3));
    }

    #[tokio::test]
    async fn times_out_and_stops_the_group() {
        let err = run("sh", &["-c", "sleep 30 & wait"], Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(matches!(err, HelperError::TimedOut { .. }), "{err}");
    }

    #[tokio::test]
    async fn missing_program_is_a_spawn_error() {
        let err = run("/nonexistent/helper", &[], Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(matches!(err, HelperError::Spawn { .. }), "{err}");
    }
}
