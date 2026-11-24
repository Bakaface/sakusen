//! A loop's `exit_condition.command`.

use crate::failure::jitter;
use crate::run::StepRun;
use crate::tasklog::stamp;
use config::ExitCondition;
use domain::duration;
use domain::text::quote;
use exec::shell::{self, Gate, GateEnd};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The output tail written to the task log.
const LOG_TAIL_BYTES: usize = 16 << 10;
/// The output tail carried in the task error.
const ERROR_TAIL_BYTES: usize = 2 << 10;
/// Runs of a command that keeps exiting with another status or timing out.
const MAX_ATTEMPTS: u32 = 3;
/// The timeout when the condition sets none.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// At most `max` bytes from the end of the trimmed `s`, starting at a line
/// boundary when one is available.
fn tail(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.len() <= max {
        return s.to_owned();
    }
    let mut start = s.len().saturating_sub(max);
    while !s.is_char_boundary(start) {
        start = start.saturating_add(1);
    }
    let mut cut = s.get(start..).unwrap_or_default();
    if let Some(i) = cut.find('\n')
        && i < cut.len().saturating_sub(1)
    {
        cut = cut.get(i.saturating_add(1)..).unwrap_or_default();
    }
    format!("... (truncated)\n{cut}")
}

/// A duration rounded half up to the millisecond, as `1.5s` or `2m3.004s`.
fn rounded(d: Duration) -> String {
    let ms = d.as_millis().saturating_add(u128::from(d.subsec_nanos() % 1_000_000 >= 500_000));
    duration::format(Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX)))
}

impl StepRun<'_> {
    /// Runs the command and reports whether the loop exits, with the output tail for the pass
    /// record: exit 0 exits, 1 continues; anything else is retried, then fails the task.
    pub(crate) async fn exit_command(&self, ec: &ExitCondition, cancel: &CancellationToken) -> Result<(bool, String), String> {
        let cmd = &ec.command;
        let step = quote(&self.step.name);
        let fail = async |reason: String, output: Option<&str>| -> Result<(bool, String), String> {
            let ran = output.is_some();
            let output = output.unwrap_or_default();
            self.record_gate("fail", Some("command"), ran.then(|| tail(output, ERROR_TAIL_BYTES))).await;
            self.log_output(output).await;
            self.write_log(&[format!("{} Loop exit: command `{cmd}` {reason}", stamp())]).await;
            let mut message = format!("step {step}: loop exit command `{cmd}` {reason}");
            let t = tail(output, ERROR_TAIL_BYTES);
            if !t.is_empty() {
                message.push('\n');
                message.push_str(&t);
            }
            Err(message)
        };

        let cwd = match self.start_dir().await {
            Ok(dir) => dir,
            Err(e) => return fail(format!("could not start: {e}"), None).await,
        };
        let mut stdin = String::new();
        if !ec.stdin_from.is_empty() {
            match self.ctx.store.step_context(self.task.id, ec.stdin_from.clone()).await {
                Ok(text) => stdin = text,
                Err(e) => {
                    return fail(
                        format!("could not read stdin_from step {} context: {e}", quote(&ec.stdin_from)),
                        None,
                    )
                    .await;
                }
            }
        }
        let mut env = self.contract_env(&self.step.name);
        env.insert("SAKUSEN_PURPOSE".to_owned(), "loop_exit".to_owned());
        env.insert("SAKUSEN_LOOP_ITERATION".to_owned(), self.task.loop_iteration.to_string());
        let timeout = duration::parse(&ec.timeout)
            .ok()
            .and_then(|d| d.positive())
            .unwrap_or(DEFAULT_TIMEOUT);
        let policy = self.cfg.step_retry(self.workflow, self.step);
        let interrupted = || format!("step {step}: loop exit command interrupted: context canceled");

        for attempt in 1..=MAX_ATTEMPTS {
            let gate = Gate {
                shell: "bash",
                command: cmd.clone(),
                cwd: cwd.clone(),
                env: env.clone(),
                stdin: stdin.clone(),
                timeout: Some(timeout),
                strip_claudecode: false,
            };
            let end = match shell::run(gate, cancel).await {
                Ok(end) => end,
                Err(e) => return fail(format!("could not start: {e}"), None).await,
            };
            let (reason, output) = match end {
                GateEnd::Cancelled => return Err(interrupted()),
                GateEnd::Exited { code: 0, output } => {
                    self.write_log(&[format!("{} Loop exit: command `{cmd}` exited 0, exiting loop", stamp())])
                        .await;
                    self.log_output(&output).await;
                    return Ok((true, tail(&output, ERROR_TAIL_BYTES)));
                }
                GateEnd::Exited { code: 1, output } => {
                    self.write_log(&[format!("{} Loop exit: command `{cmd}` exited 1, continuing loop", stamp())])
                        .await;
                    self.log_output(&output).await;
                    return Ok((false, tail(&output, ERROR_TAIL_BYTES)));
                }
                GateEnd::Exited { code, output } => (
                    format!("exited {code} (want 0 to exit the loop or 1 to continue)"),
                    output,
                ),
                GateEnd::TimedOut { output } => {
                    (format!("timed out after {}", duration::format(timeout)), output)
                }
            };
            if attempt >= MAX_ATTEMPTS {
                return fail(format!("{reason} (after {MAX_ATTEMPTS} attempts)"), Some(&output)).await;
            }
            let delay = policy.next_delay(attempt, jitter());
            self.log_output(&output).await;
            self.write_log(&[format!(
                "{} Loop exit: command `{cmd}` {reason} (attempt {attempt}/{MAX_ATTEMPTS}), retrying in {}",
                stamp(),
                rounded(delay)
            )])
            .await;
            tokio::select! {
                () = cancel.cancelled() => return Err(interrupted()),
                () = tokio::time::sleep(delay) => {}
            }
        }
        Err(interrupted())
    }

    /// Records the loop's decision on this step's latest pass; a failure to store it is only
    /// logged.
    pub(crate) async fn record_gate(&self, verdict: &str, condition: Option<&str>, output_tail: Option<String>) {
        let gate = store::ExitGate {
            verdict: verdict.to_owned(),
            condition: condition.map(str::to_owned),
            output_tail,
        };
        if let Err(e) = self.ctx.store.set_exit_gate(self.task.id, self.step.name.clone(), gate).await {
            (self.ctx.log)(&format!(
                "Warning: failed to record the exit gate of step {} on task #{}: {e}",
                quote(&self.step.name),
                self.task.id
            ));
        }
    }

    /// Logs the tail of a command's output, when there is any.
    async fn log_output(&self, output: &str) {
        let t = tail(output, LOG_TAIL_BYTES);
        if t.is_empty() {
            return;
        }
        let mut lines = vec![format!("{} Loop exit: command output (tail):", stamp())];
        lines.extend(t.split('\n').map(str::to_owned));
        self.write_log(&lines).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_cuts_at_a_line() {
        assert_eq!(tail("  a\nb  ", 10), "a\nb");
        assert_eq!(tail("aaaa\nbbbb\ncc", 6), "... (truncated)\ncc");
    }

    #[test]
    fn rounding() {
        assert_eq!(rounded(Duration::from_micros(1_000_600)), "1.001s");
        let j = jitter();
        assert!((0.0..1.0).contains(&j));
    }
}
