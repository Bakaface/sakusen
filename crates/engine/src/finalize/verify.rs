//! The pre-merge verify command and its report.

use super::{Finalizer, append, merges_into_task_branch};
use crate::verify;
use crate::verify_report::{self, Outcome, Report};
use exec::shell::{self, Gate, GateEnd};
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;

impl Finalizer<'_> {
    /// The report of a fast-forwarded tip whose verify failed or passed
    /// only after failing; `None` otherwise.
    pub(super) async fn verify_report(&self, merged_commit: String, outcome: Option<Outcome>) -> Option<Report> {
        let outcome = outcome.filter(|o| o.failed || o.attempts > 1)?;
        Some(Report {
            outcome,
            merged_commit,
            base_branch: self.target.clone(),
            parent_merge: merges_into_task_branch(&self.ctx.store, &self.task, &self.target).await,
        })
    }

    /// Runs `git.verify_command` in the task worktree, re-running a failed (not timed-out) run up
    /// to `git.verify_retries` more times. Without a command, or when skipped, there is no outcome.
    /// A final failure is an error unless `git.verify_on_failure` lets the merge proceed; an
    /// interruption always is.
    pub(super) async fn verify(&self, cancel: &CancellationToken) -> Result<Option<Outcome>, String> {
        let command = self.git.verify_command.clone();
        if command.is_empty() {
            return Ok(None);
        }
        // `git.verify_parent_merges: false` skips merges into a parent task's branch.
        if !self.git.verify_parent_merges && merges_into_task_branch(&self.ctx.store, &self.task, &self.target).await {
            self.log(&format!(
                "Skipping verify command: {} is the branch of a parent task (git.verify_parent_merges: false)",
                self.target
            ))
            .await;
            return Ok(None);
        }
        let total = u32::try_from(self.git.verify_retries.max(0)).unwrap_or(u32::MAX).saturating_add(1);
        let suffix = |attempt: u32| {
            if total == 1 { String::new() } else { format!(" (attempt {attempt}/{total})") }
        };
        let (mut output, mut reason, mut log_path) = (String::new(), String::new(), String::new());
        let (mut failed_output, mut failed_log) = (String::new(), String::new());
        let mut attempts = 0;
        for attempt in 1..=total {
            attempts = attempt;
            self.log(&format!("Running verify command: {command}{}", suffix(attempt))).await;
            let gate = Gate {
                shell: "sh",
                command: command.clone(),
                cwd: self.worktree(),
                env: BTreeMap::new(),
                stdin: String::new(),
                timeout: self.git.verify_timeout,
                strip_claudecode: false,
            };
            let mut timed_out = false;
            (output, reason) = match shell::run(gate, cancel).await {
                Ok(GateEnd::Exited { code: 0, output }) => {
                    let output = verify::cap_output(output);
                    self.write_verify_log(attempt, total, &command, &output, "passed").await;
                    if attempt > 1 {
                        self.log(&format!("Verify command passed on attempt {attempt}/{total}")).await;
                    } else {
                        self.log("Verify command passed").await;
                    }
                    return Ok(Some(Outcome {
                        command,
                        failed: false,
                        reason,
                        attempts: attempt,
                        salient: verify::salient_lines(&failed_output),
                        log_path: failed_log,
                    }));
                }
                Ok(GateEnd::Cancelled) => {
                    self.write_verify_log(attempt, total, &command, "", "interrupted").await;
                    return Err("verify command interrupted: context canceled".to_owned());
                }
                Ok(GateEnd::Exited { code, output }) => (verify::cap_output(output), format!("exited with code {code}")),
                Ok(GateEnd::TimedOut { output }) => {
                    timed_out = true;
                    let limit = self.git.verify_timeout.map(domain::duration::format).unwrap_or_default();
                    (verify::cap_output(output), format!("timed out after {limit}"))
                }
                Err(e) => (String::new(), e),
            };
            log_path = self.write_verify_log(attempt, total, &command, &output, &reason).await;
            failed_output.clone_from(&output);
            failed_log.clone_from(&log_path);
            if timed_out || attempt == total {
                break;
            }
            self.log(&format!("Verify command {reason}{}; retrying on the same tip", suffix(attempt))).await;
            if !log_path.is_empty() {
                self.log(&format!("Full verify output: {log_path}")).await;
            }
        }
        let tail = verify::output_tail(&output, verify::LOG_TAIL_BYTES);
        if !tail.is_empty() {
            self.log(&format!("Verify command output (tail):\n{tail}")).await;
        }
        if !log_path.is_empty() {
            self.log(&format!("Full verify output: {log_path}")).await;
        }
        self.log(&format!("Verify command {reason}{}", verify::attempts_suffix(attempts))).await;
        if verify_report::non_blocking(&self.git.verify_on_failure) {
            self.log("Verify command failed; merging anyway (non-blocking verify)").await;
            return Ok(Some(Outcome {
                salient: verify::salient_lines(&output),
                command,
                failed: true,
                reason,
                attempts,
                log_path,
            }));
        }
        Err(format!(
            "verify command failed: {}",
            verify::failure_detail(&command, &reason, attempts, &output, &log_path)
        ))
    }

    /// Appends one run to `verify.log` beside the task log and returns its path, or empty when the
    /// write failed.
    async fn write_verify_log(&self, attempt: u32, total: u32, command: &str, output: &str, outcome: &str) -> String {
        let path = self.tlog.path.with_file_name("verify.log");
        let tip = exec::git::head(&self.worktree())
            .await
            .ok()
            .filter(|h| !h.is_empty())
            .map(|h| h.chars().take(12).collect::<String>())
            .unwrap_or_else(|| "unknown".to_owned());
        let block = verify::log_block(attempt, total, &verify::rfc3339_now(), &tip, command, output, outcome);
        match append(&path, &block).await {
            Ok(()) => path.to_string_lossy().into_owned(),
            Err(e) => {
                self.log(&format!("Warning: could not write verify log: {e}")).await;
                String::new()
            }
        }
    }
}
