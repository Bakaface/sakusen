//! Synchronous agent calls through the file contract: the prompt and result
//! files live in a scratch directory made for the one call, the command
//! runs in its own process group, and its output never reaches a task log.

use crate::process::stop_group;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Lines of standard output the answer falls back to.
const TAIL_LINES: usize = 50;

/// Bytes of each stream an error message keeps.
const ERROR_CLIP: usize = 500;

/// How long the output pipes are waited on after the leader exited, since a
/// grandchild may still hold them.
const DRAIN_WAIT: Duration = Duration::from_secs(5);

/// One synchronous call.
#[derive(Debug, Clone, Default)]
pub struct AgentCall {
    pub command: String,
    /// The agent record's `env`; the contract variables win on a clash.
    pub env: BTreeMap<String, String>,
    /// `SAKUSEN_PURPOSE`, exported when non-empty.
    pub purpose: String,
    /// `SAKUSEN_PROJECT_PATH`, exported when non-empty.
    pub project_path: String,
    /// Where the command starts; `None` keeps the daemon's directory.
    pub cwd: Option<PathBuf>,
}

/// Runs `call` with `prompt`. The answer is the trimmed result file, or the
/// trimmed last 50 lines of standard output when that is missing or blank.
/// The call is stopped when `cancel` fires or `timeout` passes.
pub async fn run_agent(
    call: AgentCall,
    prompt: &str,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let scratch = scratch_dir().await?;
    let answer = run_in(&scratch, call, prompt, timeout, cancel).await;
    // A leftover scratch directory is harmless.
    let _ = tokio::fs::remove_dir_all(&scratch).await;
    answer
}

async fn run_in(
    scratch: &Path,
    call: AgentCall,
    prompt: &str,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let prompt_file = scratch.join("prompt.txt");
    let result_file = scratch.join("result.txt");
    tokio::fs::write(&prompt_file, prompt)
        .await
        .map_err(|e| format!("write prompt file: {e}"))?;
    let mut env = call.env;
    env.insert(
        "SAKUSEN_PROMPT_FILE".to_owned(),
        prompt_file.to_string_lossy().into_owned(),
    );
    env.insert(
        "SAKUSEN_RESULT_FILE".to_owned(),
        result_file.to_string_lossy().into_owned(),
    );
    if !call.purpose.is_empty() {
        env.insert("SAKUSEN_PURPOSE".to_owned(), call.purpose);
    }
    if !call.project_path.is_empty() {
        env.insert("SAKUSEN_PROJECT_PATH".to_owned(), call.project_path);
    }
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(&call.command)
        // Only the inherited value goes; one in the record's env stays.
        .env_remove("CLAUDECODE")
        .envs(&env)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = &call.cwd {
        command.current_dir(dir);
    }
    let mut child = command
        .spawn()
        .map_err(|e| failed(&e.to_string(), "", ""))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (exit_tx, exit_rx) = tokio::sync::watch::channel(false);
    let read_out = drain(stdout, exit_rx.clone());
    let read_err = drain(stderr, exit_rx);
    let wait = async {
        let end = tokio::select! {
            status = child.wait() => End::Exited(status.map_err(|e| e.to_string())),
            () = tokio::time::sleep(timeout) => End::Stopped("context deadline exceeded"),
            () = cancel.cancelled() => End::Stopped("context canceled"),
        };
        if matches!(end, End::Stopped(_)) {
            let _ = stop_group(&mut child).await;
        }
        let _ = exit_tx.send(true);
        end
    };
    let (out, err, end) = tokio::join!(read_out, read_err, wait);
    let cause = match end {
        End::Exited(Ok(status)) if status.success() => None,
        End::Exited(Ok(status)) => Some(exit_text(status)),
        End::Exited(Err(e)) => Some(e),
        End::Stopped(why) => Some(why.to_owned()),
    };
    if let Some(cause) = cause {
        return Err(failed(&cause, &out, &err));
    }
    if let Ok(data) = tokio::fs::read(&result_file).await {
        let text = String::from_utf8_lossy(&data);
        let text = text.trim();
        if !text.is_empty() {
            return Ok(text.to_owned());
        }
    }
    Ok(stdout_tail(&out))
}

enum End {
    Exited(Result<ExitStatus, String>),
    Stopped(&'static str),
}

/// Reads a pipe to its end, giving up [`DRAIN_WAIT`] after the leader
/// exited.
async fn drain<R: AsyncRead + Unpin>(
    pipe: Option<R>,
    mut exited: tokio::sync::watch::Receiver<bool>,
) -> String {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let reading = pipe.read_to_end(&mut bytes);
        tokio::pin!(reading);
        tokio::select! {
            _ = &mut reading => {}
            true = async { exited.wait_for(|done| *done).await.is_ok() } => {
                let _ = tokio::time::timeout(DRAIN_WAIT, &mut reading).await;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The wording of a non-zero exit: `exit status N` or `signal: N`.
fn exit_text(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exit status {code}"),
        (None, Some(sig)) => format!("signal: {sig}"),
        (None, None) => status.to_string(),
    }
}

fn failed(cause: &str, stdout: &str, stderr: &str) -> String {
    format!("agent {}", bare_failure(cause, stdout, stderr))
}

/// The failure text of a bare synchronous command such as `chat_log_command`:
/// both streams trimmed and clipped, since some tools report errors on stdout.
pub fn bare_failure(cause: &str, stdout: &str, stderr: &str) -> String {
    format!(
        "command failed: {cause} (stdout: {}, stderr: {})",
        clip_for_error(stdout),
        clip_for_error(stderr)
    )
}

/// A stream trimmed and cut at 500 bytes for an error message.
fn clip_for_error(text: &str) -> String {
    let text = text.trim();
    if text.len() <= ERROR_CLIP {
        return text.to_owned();
    }
    let mut cut = ERROR_CLIP;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{}... (truncated, {} total bytes)",
        text.get(..cut).unwrap_or_default(),
        text.len()
    )
}

/// The trimmed last 50 lines of standard output.
fn stdout_tail(out: &str) -> String {
    let lines: Vec<&str> = out.trim_end_matches('\n').split('\n').collect();
    let start = lines.len().saturating_sub(TAIL_LINES);
    lines
        .get(start..)
        .unwrap_or_default()
        .join("\n")
        .trim()
        .to_owned()
}

/// A fresh directory under the system temp dir.
async fn scratch_dir() -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = std::env::temp_dir();
    let mut last = String::new();
    for _ in 0..16 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("sakusen-agent-{}-{n}-{nanos}", std::process::id()));
        match tokio::fs::create_dir(&dir).await {
            Ok(()) => return Ok(dir),
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("create scratch dir: {last}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(command: &str) -> AgentCall {
        AgentCall {
            command: command.into(),
            purpose: "title".into(),
            ..AgentCall::default()
        }
    }

    async fn go(command: &str) -> Result<String, String> {
        run_agent(
            call(command),
            "the prompt",
            Duration::from_secs(10),
            &CancellationToken::new(),
        )
        .await
    }

    #[tokio::test]
    async fn result_file_wins_over_stdout() {
        let got = go("cat \"$SAKUSEN_PROMPT_FILE\" > \"$SAKUSEN_RESULT_FILE\"; echo noise").await;
        assert_eq!(got.unwrap(), "the prompt");
    }

    #[tokio::test]
    async fn stdout_tail_is_the_fallback() {
        let got =
            go("for i in $(seq 1 60); do echo $i; done; printf '  \\n' > \"$SAKUSEN_RESULT_FILE\"")
                .await;
        let lines: Vec<String> = (11..=60).map(|i| i.to_string()).collect();
        assert_eq!(got.unwrap(), lines.join("\n"));
    }

    #[tokio::test]
    async fn failure_ignores_the_result_file() {
        let err = go("echo kept > \"$SAKUSEN_RESULT_FILE\"; echo out; echo err >&2; exit 7")
            .await
            .unwrap_err();
        assert_eq!(
            err,
            "agent command failed: exit status 7 (stdout: out, stderr: err)"
        );
    }

    #[tokio::test]
    async fn purpose_set_and_scratch_removed() {
        let got = go("echo \"$SAKUSEN_PURPOSE $(dirname \"$SAKUSEN_PROMPT_FILE\")\"")
            .await
            .unwrap();
        let (purpose, dir) = got.split_once(' ').unwrap();
        assert_eq!(purpose, "title");
        assert!(!Path::new(dir).exists());
    }

    #[tokio::test]
    async fn timeout_stops_the_call() {
        let err = run_agent(
            call("sleep 30"),
            "",
            Duration::from_millis(200),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(
            err.starts_with("agent command failed: context deadline exceeded"),
            "{err}"
        );
    }

    #[test]
    fn clips_long_streams() {
        let long = "x".repeat(600);
        assert_eq!(
            clip_for_error(&long),
            format!("{}... (truncated, 600 total bytes)", "x".repeat(500))
        );
    }
}
