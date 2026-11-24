//! Headless agent sessions: recording a fresh session before launch, resuming a recorded one, and
//! the single fresh fallback when the agent no longer knows the session.

use crate::failure;
use crate::run::{SpawnEnd, Spawned, StepRun};
use crate::tasklog::stamp;
use domain::text::quote;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

/// The prompt a resumed session gets instead of the step prompt.
pub(crate) const CONTINUATION_PROMPT: &str = "The previous run of this step was interrupted before it finished.
Continue the step from where you left off.
First check the current state of the worktree (git status, git diff), since some of your earlier changes may already be in place.
Earlier changes may also already be committed in wip(sakusen) checkpoint commits at HEAD, so check git log and git show too.
Finish with the step's final result exactly as originally instructed.";

const NO_SESSION: &str = "no recorded session";
const COMPLETED: &str = "previous run completed";
const LIMIT_REACHED: &str = "resume limit reached";
const RESUME_DISABLED: &str = "resume disabled";
const INVALID_SESSION: &str = "invalid recorded session";
const NOT_FOUND: &str = "session not found on resume";
const EXPLICIT_RESTART: &str = "explicit restart";

/// Lines of the raw capture searched for a session-not-found error.
const STDERR_TAIL_LINES: usize = 20;

/// How a step's next run starts its session.
enum Decision {
    Fresh(&'static str),
    Resume { session_id: String, k: i64 },
}

/// A lowercase random UUIDv4.
async fn new_session_id() -> Result<String, String> {
    use tokio::io::AsyncReadExt;
    let mut bytes = [0u8; 16];
    let mut f = tokio::fs::File::open("/dev/urandom")
        .await
        .map_err(|e| format!("failed to read random bytes: {e}"))?;
    f.read_exact(&mut bytes)
        .await
        .map_err(|e| format!("failed to read random bytes: {e}"))?;
    if let Some(b) = bytes.get_mut(6) {
        *b = (*b & 0x0f) | 0x40;
    }
    if let Some(b) = bytes.get_mut(8) {
        *b = (*b & 0x3f) | 0x80;
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let part = |r: std::ops::Range<usize>| hex.get(r).unwrap_or_default().to_owned();
    Ok(format!("{}-{}-{}-{}-{}", part(0..8), part(8..12), part(12..16), part(16..20), part(20..32)))
}

/// Whether `s` parses as a UUID in any accepted spelling: plain, braced,
/// `urn:uuid:` or 32 bare hex digits.
pub(crate) fn valid_uuid(s: &str) -> bool {
    let inner = if let Some(rest) = s.strip_prefix("urn:uuid:").or_else(|| s.strip_prefix("URN:UUID:")) {
        rest
    } else if let Some(rest) = s.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
        rest
    } else {
        s
    };
    let hex = |c: char| c.is_ascii_hexdigit();
    match inner.len() {
        32 => inner.chars().all(hex),
        36 => inner.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => hex(c),
        }),
        _ => false,
    }
}

/// `(?i)no conversation found|session .*not found`, matched line by line because `.` does not cross
/// a newline.
fn session_not_found(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.to_lowercase();
        if line.contains("no conversation found") {
            return true;
        }
        line.find("session ")
            .and_then(|i| line.get(i.saturating_add(8)..))
            .is_some_and(|rest| rest.contains("not found"))
    })
}

impl StepRun<'_> {
    fn warn(&self, text: &str) {
        (self.ctx.log)(text);
    }

    /// Decides how the step or branch `name` starts its session; every
    /// store error starts fresh.
    async fn decide(&self, name: &str, max_resumes: i64) -> Decision {
        let id = self.task.id;
        let store = &self.ctx.store;
        if max_resumes == 0 {
            return Decision::Fresh(RESUME_DISABLED);
        }
        let session = match store.headless_session(id, name.to_owned()).await {
            Ok(s) => s,
            Err(e) => {
                self.warn(&format!(
                    "Warning: failed to read headless session for step {} of task #{id}: {e}",
                    quote(name)
                ));
                return Decision::Fresh(NO_SESSION);
            }
        };
        let Some(session) = session else {
            return match store.consume_headless_restart(id, name.to_owned()).await {
                Ok(true) => Decision::Fresh(EXPLICIT_RESTART),
                Ok(false) => Decision::Fresh(NO_SESSION),
                Err(e) => {
                    self.warn(&format!(
                        "Warning: failed to read restart marker for step {} of task #{id}: {e}",
                        quote(name)
                    ));
                    Decision::Fresh(NO_SESSION)
                }
            };
        };
        if session.completed {
            return Decision::Fresh(COMPLETED);
        }
        if !valid_uuid(&session.session_id) {
            return Decision::Fresh(INVALID_SESSION);
        }
        if session.resume_count >= max_resumes {
            return Decision::Fresh(LIMIT_REACHED);
        }
        if let Err(e) = store.bump_resume_count(id, name.to_owned()).await {
            self.warn(&format!(
                "Warning: failed to bump resume count for step {} of task #{id}: {e}",
                quote(name)
            ));
            return Decision::Fresh(NO_SESSION);
        }
        Decision::Resume { session_id: session.session_id, k: session.resume_count.saturating_add(1) }
    }

    async fn session_line(&self, run: &Spawned<'_>, text: &str) {
        self.write_to(run.log, &[format!("{} === Step {}: {text} ===", stamp(), run.name)])
            .await;
        self.warn(&format!("Task #{} step {}: {text}", self.task.id, quote(run.name)));
    }

    /// Runs a headless step or branch, recording or resuming its agent
    /// session when the agent has a `resume_command`. The error is the
    /// bare cause.
    pub(crate) async fn spawn_session(
        &self,
        run: Spawned<'_>,
        max_resumes: i64,
        cancel: &CancellationToken,
    ) -> Result<SpawnEnd, String> {
        if run.agent.resume_command.is_empty() {
            return self.spawn(run, cancel).await;
        }
        let id = self.task.id;
        let name = run.name.to_owned();
        let timeout = run.timeout;
        let started = Instant::now();
        let decision = self.decide(&name, max_resumes).await;

        let (end, recorded) = match decision {
            Decision::Fresh(reason) => self.run_fresh(&run, reason, timeout, started, cancel).await?,
            Decision::Resume { session_id, k } => {
                self.session_line(&run, &format!("resuming agent session (resume {k}/{max_resumes})"))
                    .await;
                let mut resume = run.clone();
                resume.agent.command = run.agent.resume_command.clone();
                resume.prompt_text = CONTINUATION_PROMPT.to_owned();
                resume.session_id = Some(session_id);
                let end = self.spawn(resume, cancel).await?;
                if self.resume_not_found(&run, &end).await {
                    self.run_fresh(&run, NOT_FOUND, timeout, started, cancel).await?
                } else {
                    (end, true)
                }
            }
        };

        if recorded
            && let SpawnEnd::Exited { code: 0, result, .. } = &end
        {
            let raw = failure::read_raw_result(&self.raw_stream(run.log, &name)).await;
            if !failure::exit_zero_error_result(result, raw.as_ref())
                && let Err(e) = self.ctx.store.complete_headless_session(id, name.clone()).await
            {
                self.warn(&format!(
                    "Warning: failed to mark headless session completed for step {} of task #{id}: {e}",
                    quote(&name)
                ));
            }
        }
        Ok(end)
    }

    /// A fresh run under a new recorded session; the flag tells whether the
    /// session was recorded. The run gets only what is left of `timeout`.
    async fn run_fresh(
        &self,
        run: &Spawned<'_>,
        reason: &str,
        timeout: std::time::Duration,
        started: Instant,
        cancel: &CancellationToken,
    ) -> Result<(SpawnEnd, bool), String> {
        let id = self.task.id;
        let mut fresh = run.clone();
        fresh.session_id = None;
        let recorded = match new_session_id().await {
            Ok(session_id) => match self
                .ctx
                .store
                .record_headless_session(id, run.name.to_owned(), session_id.clone())
                .await
            {
                Ok(()) => {
                    fresh.session_id = Some(session_id);
                    true
                }
                Err(e) => {
                    self.warn(&format!(
                        "Warning: failed to record headless session for step {} of task #{id}: {e}",
                        quote(run.name)
                    ));
                    false
                }
            },
            Err(e) => {
                self.warn(&format!(
                    "Warning: failed to record headless session for step {} of task #{id}: {e}",
                    quote(run.name)
                ));
                false
            }
        };
        self.session_line(run, &format!("starting fresh agent session ({reason})")).await;
        let Some(left) = timeout.checked_sub(started.elapsed()).filter(|d| !d.is_zero()) else {
            return Ok((SpawnEnd::TimedOut(timeout), recorded));
        };
        fresh.timeout = left;
        let end = match self.spawn(fresh, cancel).await? {
            SpawnEnd::TimedOut(_) => SpawnEnd::TimedOut(timeout),
            other => other,
        };
        Ok((end, recorded))
    }

    /// Whether a resume failed because the agent no longer knows the session: its log region, the
    /// tail of its raw capture, its result and the raw stream's result are searched.
    async fn resume_not_found(&self, run: &Spawned<'_>, end: &SpawnEnd) -> bool {
        let SpawnEnd::Exited { code, region, result } = end else {
            return false;
        };
        let raw = failure::read_raw_result(&self.raw_stream(run.log, run.name)).await;
        if *code == 0 && !failure::exit_zero_error_result(result, raw.as_ref()) {
            return false;
        }
        let region_text = run.log.tail_from(*region, usize::MAX).await.join("\n");
        let capture = tokio::fs::read_to_string(&run.raw_output).await.unwrap_or_default();
        let lines: Vec<&str> = capture.lines().collect();
        let stderr_tail = lines
            .get(lines.len().saturating_sub(STDERR_TAIL_LINES)..)
            .unwrap_or_default()
            .join("\n");
        session_not_found(&region_text)
            || session_not_found(&stderr_tail)
            || session_not_found(result)
            || raw.is_some_and(|r| session_not_found(&r.result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn new_ids_are_v4() {
        let id = new_session_id().await.unwrap();
        assert!(valid_uuid(&id), "{id}");
        assert_eq!(id.len(), 36);
        assert_eq!(id.get(14..15), Some("4"));
        assert_eq!(id, id.to_lowercase());
        assert_ne!(id, new_session_id().await.unwrap());
    }

    #[test]
    fn uuid_forms() {
        assert!(valid_uuid("123e4567-e89b-12d3-a456-426614174000"));
        assert!(valid_uuid("{123e4567-e89b-12d3-a456-426614174000}"));
        assert!(valid_uuid("urn:uuid:123e4567-e89b-12d3-a456-426614174000"));
        assert!(valid_uuid("123e4567e89b12d3a456426614174000"));
        assert!(!valid_uuid("not-a-uuid"));
        assert!(!valid_uuid(""));
    }

    #[test]
    fn not_found_matching() {
        assert!(session_not_found("No conversation found with session ID: x"));
        assert!(session_not_found("Error: Session abc NOT FOUND"));
        assert!(session_not_found("session not found"));
        assert!(!session_not_found("session\nnot found"));
        assert!(!session_not_found("resume broke"));
    }
}
