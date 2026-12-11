//! Step output capture: the manual > result text > chat summary precedence of a finished headless
//! step and the deferred chat summary of an interactive step.

use crate::prompt::{self, Vars};
use crate::run::{RunContext, StepRun, step_timeout};
use config::{Config, Step, Workflow};
use domain::text::quote;
use domain::task::Status;
use exec::shell::{Gate, SplitEnd};
use std::path::Path;
use std::time::Duration;
use store::Task;
use tokio_util::sync::CancellationToken;

/// The marker of a required output that could not be captured.
pub(crate) const REQUIRED: &str = "required step output could not be captured";

/// No summarizer is set. The bare `command` key is removed, so only `agent` is named.
pub(crate) const NO_SUMMARIZER: &str = "no summarizer configured: set `summarizer.agent` (a slug from `agents:`) in .sakusen.yml (run `sakusen init` in a fresh project for a scaffolded default)";

/// Below this many bytes of chat a headless step keeps its result text.
const SMALL_CHAT_BYTES: usize = 4096;

/// Bounds a `chat_log_command` call.
const CHAT_LOG_TIMEOUT: Duration = Duration::from_secs(30);

/// Room left for the instructions when sizing map-reduce chunks.
const CHUNK_HEADROOM_BYTES: usize = 30 * 1024;

/// The effective strategy: empty means `summarize_chat`. Branches have `last_message` filled in
/// already.
pub(crate) fn strategy(step: &Step) -> &str {
    match step.summarization_strategy.as_str() {
        "" => "summarize_chat",
        s => s,
    }
}

/// The region of the latest run of `step` in the task log.
fn latest_region<'a>(lines: &[&'a str], step: &str) -> Vec<&'a str> {
    let header = format!("=== Step: {step} (task #");
    let footer = format!("=== Step {step} finished ");
    let mut last_header = None;
    let mut last_footer = None;
    for (i, line) in lines.iter().enumerate() {
        if line.contains(&header) {
            last_header = Some(i);
            last_footer = None;
        } else if last_header.is_some() && line.contains(&footer) {
            last_footer = Some(i);
        }
    }
    let Some(start) = last_header else {
        return Vec::new();
    };
    let end = last_footer.map_or(lines.len(), |f| f.saturating_add(1));
    lines.get(start..end).map(<[&str]>::to_vec).unwrap_or_default()
}

/// Only what the agent streamed in the latest run of `step`: the header, the echoed prompt up to
/// its empty-line terminator and the footer are dropped.
pub(crate) fn step_agent_output(content: &str, step: &str) -> String {
    let all: Vec<&str> = content.split('\n').collect();
    let region = latest_region(&all, step);
    let mut start = 1;
    if region.get(start).is_some_and(|l| l.ends_with("] Prompt:")) {
        let Some(terminator) = region
            .iter()
            .enumerate()
            .skip(start.saturating_add(1))
            .find_map(|(i, l)| l.is_empty().then_some(i))
        else {
            return String::new();
        };
        start = terminator.saturating_add(1);
    }
    let mut end = region.len();
    let footer = format!("=== Step {step} finished ");
    if end > start && region.get(end.saturating_sub(1)).is_some_and(|l| l.contains(&footer)) {
        end = end.saturating_sub(1);
    }
    if start >= end {
        return String::new();
    }
    region.get(start..end).map(|l| l.join("\n")).unwrap_or_default().trim().to_owned()
}

/// Whether a chat is worth a summary pass.
pub(crate) fn should_summarize(chat: &str, result: &str, tmux: bool) -> bool {
    tmux || result.trim().is_empty() || chat.len() >= SMALL_CHAT_BYTES
}

/// Splits on line boundaries into chunks of at most `max` bytes; a longer
/// line is a chunk of its own.
fn split_lines(content: &str, max: usize) -> Vec<String> {
    if content.len() <= max {
        return vec![content.to_owned()];
    }
    let mut chunks = Vec::new();
    let mut cur = String::new();
    for line in content.split('\n') {
        if !cur.is_empty() && cur.len().saturating_add(1).saturating_add(line.len()) > max {
            chunks.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push('\n');
        }
        cur.push_str(line);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// One summarizer pass over a step's chat.
pub(crate) struct Summary<'a> {
    pub cfg: &'a Config,
    pub task: &'a Task,
    pub root: &'a Path,
    pub step: &'a Step,
    /// Values for a custom `summarization_prompt`.
    pub vars: &'a Vars,
}

impl Summary<'_> {
    fn prompt(&self, chat: &str) -> String {
        let custom = &self.step.summarization_prompt;
        if custom.is_empty() {
            return format!(
                "Summarize the following agent conversation log from step {} of task #{}: {}\n\n\
                 Output requirements:\n\
                 - Under 200 words.\n\
                 - Preserve file paths, function/symbol names, command lines, and error strings VERBATIM — do not paraphrase identifiers.\n\
                 - Cover what was accomplished, key decisions, files changed, and any blockers or unresolved issues.\n\
                 - Prioritise actionable detail over narrative; this summary becomes context for later workflow steps.\n\n\
                 --- CONVERSATION LOG ---\n{chat}",
                quote(&self.step.name),
                self.task.id,
                self.task.title
            );
        }
        let resolved = prompt::render(custom, &self.vars.for_summarization());
        if resolved.contains("{{chat}}") {
            resolved.replace("{{chat}}", chat)
        } else {
            format!("{resolved}\n\n--- CONVERSATION LOG ---\n{chat}")
        }
    }

    async fn call(&self, prompt: &str, purpose: &str, cancel: &CancellationToken) -> Result<String, String> {
        let reference = self.cfg.summarizer.agent.trim();
        let agent = (!reference.is_empty())
            .then(|| self.cfg.resolve_agent(reference))
            .flatten()
            .ok_or_else(|| NO_SUMMARIZER.to_owned())?;
        let call = exec::sync::AgentCall {
            command: agent.command.clone(),
            env: agent.env.clone(),
            purpose: purpose.to_owned(),
            project_path: self.root.to_string_lossy().into_owned(),
            cwd: (!self.task.worktree_path.is_empty()).then(|| self.task.worktree_path.clone().into()),
        };
        exec::sync::run_agent(call, prompt, step_timeout(""), cancel).await
    }

    /// The trimmed summary; empty when the chat is blank. Larger prompts than `max_prompt_bytes` go
    /// map-reduce.
    pub(crate) async fn run(&self, chat: &str, cancel: &CancellationToken) -> Result<String, String> {
        if chat.trim().is_empty() {
            return Ok(String::new());
        }
        let mut prompt = self.prompt(chat);
        let max = usize::try_from(self.cfg.summarizer.max_prompt_bytes).unwrap_or(0);
        if max > 0 && prompt.len() > max {
            let size = match max.checked_sub(CHUNK_HEADROOM_BYTES) {
                Some(n) if n >= 1024 => n,
                _ => max,
            };
            let chunks = split_lines(chat, size);
            let total = chunks.len();
            let mut parts = Vec::with_capacity(total);
            for (i, chunk) in chunks.iter().enumerate() {
                let n = i.saturating_add(1);
                let map = format!(
                    "This is chunk {n} of {total} from an agent conversation log (step {} of task #{}: {}).\n\
                     Extract the key information from this chunk: decisions made, file paths, function/symbol names, \
                     commands run, errors hit, blockers, and unresolved questions. Preserve identifiers VERBATIM. \
                     Under 300 words. This is a partial slice — a later pass will combine all chunk extracts into a final summary.\n\n\
                     --- CHUNK ---\n{chunk}",
                    quote(&self.step.name),
                    self.task.id,
                    self.task.title
                );
                let part = self
                    .call(&map, "summarize_chat_chunk", cancel)
                    .await
                    .map_err(|e| format!("summarize_chat map step {n}/{total} failed: {e}"))?;
                parts.push(part.trim().to_owned());
            }
            prompt = self.prompt(&parts.join("\n\n--- CHUNK BOUNDARY ---\n\n"));
        }
        let summary = self
            .call(&prompt, "summarize_chat", cancel)
            .await
            .map_err(|e| format!("summarize_chat invocation failed: {e}"))?;
        Ok(summary.trim().to_owned())
    }
}

/// Shows the summarizing phase while `f` runs, then puts the status back:
/// `summarizing` for a one-step workflow, else `summarizing_step`.
pub(crate) async fn summarizing<T>(ctx: &RunContext, id: i64, single: bool, f: impl Future<Output = T>) -> T {
    let status = if single { Status::Summarizing } else { Status::SummarizingStep };
    let prev = match ctx.store.get_task(id).await {
        Ok(task) => Some(task.status),
        Err(_) => None,
    };
    let marked = match ctx.store.set_status(id, status).await {
        Ok(true) => true,
        Ok(false) => false,
        Err(e) => {
            (ctx.log)(&format!("Warning: failed to set {status} status for task #{id}: {e}"));
            false
        }
    };
    let out = f.await;
    if marked && let Some(prev) = prev
        && let Err(e) = ctx.store.set_status(id, prev).await
    {
        (ctx.log)(&format!(
            "Warning: failed to restore status {} for task #{id} after step summarization: {e}",
            quote(prev.as_str())
        ));
    }
    out
}

impl StepRun<'_> {
    /// The non-blank output published to the step's running record; a failed read is logged and
    /// counts as none.
    async fn running_output(&self) -> Option<String> {
        let (id, name) = (self.task.id, &self.step.name);
        match self.ctx.store.step_output_in(id, name.clone(), "running").await {
            Ok(v) => v.filter(|v| !v.trim().is_empty()),
            Err(e) => {
                (self.ctx.log)(&format!(
                    "Warning: failed to read running step output for step {} of task #{id}: {e}",
                    quote(name)
                ));
                None
            }
        }
    }

    /// Marks the self-failed step's record and pass failed, keeping its published output, else
    /// its result.
    pub(crate) async fn fail_reported(&self, result: &str) {
        let (id, name) = (self.task.id, &self.step.name);
        let output = self.running_output().await.or_else(|| {
            let r = result.trim();
            (!r.is_empty()).then(|| r.to_owned())
        });
        if let Err(e) = self.ctx.store.fail_step(id, name.clone(), output).await {
            (self.ctx.log)(&format!(
                "Warning: failed to mark step {} failed for task #{id}: {e}",
                quote(name)
            ));
        }
    }

    /// Completes a finished headless step with its output: a non-blank manual value, else the
    /// result text unless the strategy is `none`, then a best-effort summary for `summarize_chat`.
    /// A tmux step is completed the same way at spawn, with no result; its chat rarely exists yet,
    /// and the real capture runs when the task moves on.
    pub(crate) async fn capture(&self, result: String, tmux: bool, cancel: &CancellationToken) -> Result<(), String> {
        let store = &self.ctx.store;
        let (id, name) = (self.task.id, &self.step.name);
        let manual = self.running_output().await;
        let strategy = strategy(self.step);
        let initial = match &manual {
            Some(v) => Some(v.clone()),
            None => (strategy != "none" && !result.is_empty()).then(|| result.clone()),
        };
        store
            .complete_step(id, name.clone(), initial)
            .await
            .map_err(|e| e.to_string())?;
        if manual.is_some() || strategy != "summarize_chat" {
            return Ok(());
        }
        let chat = if tmux {
            match tmux_chat(self.ctx, self.cfg, self.workflow, self.task, self.step, cancel).await {
                Ok(chat) => chat,
                Err(e) => {
                    (self.ctx.log)(&format!(
                        "Warning: failed to load chat content for step {} of task #{id}: {e}",
                        quote(name)
                    ));
                    return Ok(());
                }
            }
        } else {
            let content = tokio::fs::read_to_string(&self.tlog.path).await.unwrap_or_default();
            step_agent_output(&content, name)
        };
        if chat.is_empty() || !should_summarize(&chat, &result, tmux) {
            return Ok(());
        }
        let vars = self.vars().await;
        let summary = Summary { cfg: self.cfg, task: self.task, root: self.root, step: self.step, vars: &vars };
        let single = self.workflow.steps.len() == 1;
        match summarizing(self.ctx, id, single, summary.run(&chat, cancel)).await {
            Ok(text) if !text.is_empty() => {
                if let Err(e) = store.set_completed_step_output(id, name.clone(), text).await {
                    (self.ctx.log)(&format!(
                        "Warning: failed to update step output after summarize_chat for step {} of task #{id}: {e}",
                        quote(name)
                    ));
                }
            }
            Ok(_) => {}
            Err(e) => (self.ctx.log)(&format!(
                "Warning: summarize_chat failed for step {} of task #{id}: {e}",
                quote(name)
            )),
        }
        Ok(())
    }
}

/// What the deferred capture of a paused interactive step needs.
pub(crate) struct Paused<'a> {
    pub ctx: &'a RunContext,
    pub cfg: &'a Config,
    pub workflow: &'a Workflow,
    pub root: &'a Path,
    pub vars: &'a Vars,
}

impl Paused<'_> {
    /// Captures the chat summary of the interactive step the cursor just moved past, when it uses
    /// `summarize_chat`. A failure is a warning, unless the step sets `require_output`, when it is
    /// the returned error.
    pub(crate) async fn capture(&self, task: &Task, cancel: &CancellationToken) -> Result<(), String> {
        let Some(step) = usize::try_from(task.step_index)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.workflow.steps.get(i))
        else {
            return Ok(());
        };
        if !self.cfg.step_is_tmux(self.workflow, step) || strategy(step) != "summarize_chat" {
            return Ok(());
        }
        let store = &self.ctx.store;
        let (id, name) = (task.id, &step.name);
        if let Ok(Some(existing)) = store.step_output_in(id, name.clone(), "completed").await
            && !existing.trim().is_empty()
        {
            (self.ctx.log)(&format!(
                "Step {} of task #{id} already has a manually-folded output ({} chars); skipping summarize_chat",
                quote(name),
                existing.chars().count()
            ));
            return Ok(());
        }
        let fail = |detail: String| -> Result<(), String> {
            if step.require_output {
                return Err(format!("step {}: {REQUIRED}: {detail}", quote(name)));
            }
            (self.ctx.log)(&format!("Warning: {detail}"));
            Ok(())
        };
        let chat = match tmux_chat(self.ctx, self.cfg, self.workflow, task, step, cancel).await {
            Ok(chat) => chat,
            Err(e) => return fail(format!("failed to load chat for tmux step {} of task #{id}: {e}", quote(name))),
        };
        if chat.is_empty() {
            return fail(format!(
                "tmux step {} of task #{id} produced no chat content; its step output will be empty",
                quote(name)
            ));
        }
        let summary = Summary { cfg: self.cfg, task, root: self.root, step, vars: self.vars };
        let single = self.workflow.steps.len() == 1;
        let text = match summarizing(self.ctx, id, single, summary.run(&chat, cancel)).await {
            Ok(text) => text,
            Err(e) => return fail(format!("summarize_chat failed for tmux step {} of task #{id}: {e}", quote(name))),
        };
        if text.is_empty() {
            return fail(format!(
                "summarize_chat produced an empty summary for tmux step {} of task #{id}",
                quote(name)
            ));
        }
        if let Err(e) = store.set_completed_step_output(id, name.clone(), text).await {
            return fail(format!(
                "failed to write step output for tmux step {} of task #{id}: {e}",
                quote(name)
            ));
        }
        Ok(())
    }
}

/// The step's chat from its agent's `chat_log_command`, run where the session ran; empty when the
/// agent has none.
async fn tmux_chat(
    ctx: &RunContext,
    cfg: &Config,
    workflow: &Workflow,
    task: &Task,
    step: &Step,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let agent_ref = cfg.step_agent_ref(workflow, step);
    let agent = cfg
        .resolve_agent(&agent_ref)
        .ok_or_else(|| config::no_agent_configured(&agent_ref))?;
    if agent.chat_log_command.trim().is_empty() {
        (ctx.log)(&format!(
            "Step {} of task #{}: agent has no chat_log_command; no chat content available for summarize_chat",
            quote(&step.name),
            task.id
        ));
        return Ok(String::new());
    }
    let checkout = Path::new(&task.worktree_path);
    let mut env = agent.env.clone();
    env.insert("SAKUSEN_TASK_ID".to_owned(), task.id.to_string());
    env.insert("SAKUSEN_STEP".to_owned(), step.name.clone());
    env.insert("SAKUSEN_WORKTREE".to_owned(), task.worktree_path.clone());
    // The session is the step's recorded chat row, set even when its id
    // is empty; the transcript path is never stored and comes from the
    // newest sentinel each time.
    match ctx.store.tmux_chat(task.id, step.name.clone()).await {
        Ok(Some(chat)) => {
            env.insert("SAKUSEN_SESSION_ID".to_owned(), chat.session_id);
        }
        Ok(None) => {}
        Err(e) => {
            return Err(format!(
                "failed to look up chat session for tmux step {}: {e}",
                quote(&step.name)
            ));
        }
    }
    if let Some((path, payload)) = crate::sentinel::latest(checkout, &step.name).await {
        env.insert("SAKUSEN_SENTINEL_FILE".to_owned(), path.to_string_lossy().into_owned());
        if !payload.transcript_path.is_empty() {
            env.insert("SAKUSEN_TRANSCRIPT_PATH".to_owned(), payload.transcript_path);
        }
    }
    let cwd = if task.workdir.is_empty() { checkout.to_path_buf() } else { checkout.join(&task.workdir) };
    let gate = Gate {
        shell: "sh",
        command: agent.chat_log_command.clone(),
        cwd,
        env,
        stdin: String::new(),
        timeout: Some(CHAT_LOG_TIMEOUT),
        strip_claudecode: true,
    };
    let failed = |cause: &str, stdout: &str, stderr: &str| {
        format!(
            "chat_log_command failed for tmux step {}: {}",
            quote(&step.name),
            exec::sync::bare_failure(cause, stdout, stderr)
        )
    };
    match exec::shell::run_split(gate, cancel).await? {
        SplitEnd::Exited { code: 0, stdout, .. } => Ok(stdout.trim().to_owned()),
        SplitEnd::Exited { code, stdout, stderr } => {
            let cause = if code < 0 { "terminated by a signal".to_owned() } else { format!("exit status {code}") };
            Err(failed(&cause, &stdout, &stderr))
        }
        SplitEnd::TimedOut { stderr } => Err(failed("context deadline exceeded", "", &stderr)),
        SplitEnd::Cancelled => Err("context canceled".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_output_drops_header_prompt_and_footer() {
        let log = "[1] === Step: a (task #1) ===\n[1] Prompt:\n[1]   do it\n\n[1] out one\n[1] out two\n[1] === Step a finished (exit=0) ===\n";
        assert_eq!(step_agent_output(log, "a"), "[1] out one\n[1] out two");
        let silent = "[1] === Step: a (task #1) ===\n[1] Prompt:\n[1]   do it\n\n[1] === Step a finished (exit=0) ===";
        assert_eq!(step_agent_output(silent, "a"), "");
        assert_eq!(step_agent_output(log, "b"), "");
    }

    #[test]
    fn latest_run_wins() {
        let log = "[1] === Step: a (task #1) ===\n[1] Prompt:\n\n[1] old\n[1] === Step a finished (exit=1) ===\n[2] === Step: a (task #1) ===\n[2] Prompt:\n\n[2] new\n[2] === Step a finished (exit=0) ===";
        assert_eq!(step_agent_output(log, "a"), "[2] new");
    }

    #[test]
    fn summary_gate() {
        assert!(should_summarize("x", "result", true));
        assert!(should_summarize("x", "  ", false));
        assert!(!should_summarize("x", "result", false));
        assert!(should_summarize(&"x".repeat(SMALL_CHAT_BYTES), "result", false));
    }

    #[test]
    fn splits_on_lines() {
        assert_eq!(split_lines("ab\ncd\nef", 5), ["ab\ncd", "ef"]);
        assert_eq!(split_lines("abcdefgh\nij", 4), ["abcdefgh", "ij"]);
        assert_eq!(split_lines("short", 10), ["short"]);
    }
}
