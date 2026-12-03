//! The commit message, the final task summary and checkpoint squashing.

use super::{Finalizer, pass_digest};
use crate::commitmsg;
use crate::verify;
use domain::task::commit_message;
use exec::shell::{self, Gate, SplitEnd};
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;

impl Finalizer<'_> {
    /// The final task summary: its trimmed answer replaces the task context; a blank one leaves it.
    pub(super) async fn summarize(&self, diff_stat: &str, cancel: &CancellationToken) -> Result<(), String> {
        let id = self.task.id;
        let store = &self.ctx.store;
        let task = store.get_task(id).await.map_err(|e| e.to_string())?;
        // Top-level steps only: a parallel group's context already holds
        // its branches.
        let stored = match store.step_contexts(id).await {
            Ok(c) => c,
            Err(e) => {
                self.log(&format!("Warning: failed to get step contexts for task #{id}: {e}")).await;
                BTreeMap::new()
            }
        };
        let contexts: Vec<(&str, &str)> = self
            .workflow
            .steps
            .iter()
            .filter_map(|s| stored.get(&s.name).map(|c| (s.name.as_str(), c.as_str())))
            .collect();
        let diff_stat = diff_stat.trim();
        if contexts.is_empty() && diff_stat.is_empty() {
            self.log(&format!("No step contexts or changes found for task #{id}, skipping summarizer"))
                .await;
            return Ok(());
        }
        let prompt = if !self.workflow.summarizer_prompt.is_empty() {
            // The stored prompt has its includes expanded at creation; its source's includes must
            // still resolve now.
            let source = &self.workflow.summarizer_prompt_source;
            if config::prompts::has_include(source) {
                let (source, dirs) = (source.clone(), self.cfg.prompt_dirs.clone());
                tokio::task::spawn_blocking(move || config::prompts::expand_includes(&source, &dirs))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)
                    .map_err(|e| format!("workflow {}: summarizer_prompt: {e}", domain::text::quote(&self.workflow.name)))?;
            }
            let mut vars = crate::prompt::Vars::default();
            vars.set("task.id", id.to_string());
            vars.set("task.title", task.title.clone());
            vars.set("task.input", task.input.clone());
            vars.set("task.context", task.context.clone());
            vars.set("task.slug", task.slug.clone());
            vars.set("task.branch", task.branch.clone());
            for (name, context) in &contexts {
                vars.set_step(name, *context);
            }
            crate::prompt::render(&self.workflow.summarizer_prompt, &vars)
        } else if !contexts.is_empty() {
            let passes = match store.step_passes(id).await {
                Ok(p) => p,
                Err(e) => {
                    self.log(&format!("Warning: failed to get step passes for task #{id}: {e}")).await;
                    BTreeMap::new()
                }
            };
            let mut p = format!(
                "Summarize the progress made on task #{id}: {}\n\nUse the context from the following task step contexts:\n\n",
                task.title
            );
            for (name, context) in &contexts {
                p.push_str(&format!("### {name}\n\n{context}\n\n"));
                if let Some(records) = passes.get(*name) {
                    p.push_str(&pass_digest(name, records));
                }
            }
            p.push_str(
                "Provide a concise but comprehensive summary of what was accomplished, any decisions made, \
                 and the current state of the implementation. This summary will be used as context for future work on this task.",
            );
            p
        } else {
            format!(
                "Summarize the progress made on task #{id}: {}\n\nThe task input was:\n{}\n\nThe following files were changed:\n\n```\n{diff_stat}\n```\n\n\
                 Read the changed files listed above and review the actual code to understand what was implemented. \
                 Do NOT guess or assume — base your summary on the actual file contents and git changes in this repository. \
                 Provide a concise summary of what was accomplished. This summary will be used as context for future work on this task.",
                task.title, task.input
            )
        };
        self.log(&format!("Running summarizer for task #{id}")).await;
        let summary = self
            .summarizer_call(&prompt, cancel)
            .await
            .map_err(|e| format!("summarizer invocation failed: {e}"))?;
        let summary = summary.trim();
        if summary.is_empty() {
            self.log(&format!("Summarizer produced empty output for task #{id}")).await;
            return Ok(());
        }
        store
            .update_context(id, summary.to_owned())
            .await
            .map_err(|e| format!("failed to store task context: {e}"))?;
        self.log(&format!("Summarizer completed for task #{id} ({} chars)", summary.len())).await;
        Ok(())
    }

    /// One `summarize` call through the summarizer agent's file contract, in the task's checkout,
    /// with no deadline of its own.
    async fn summarizer_call(&self, prompt: &str, cancel: &CancellationToken) -> Result<String, String> {
        let reference = self.cfg.summarizer.agent.trim();
        let agent = (!reference.is_empty())
            .then(|| self.cfg.resolve_agent(reference))
            .flatten()
            .ok_or_else(|| crate::capture::NO_SUMMARIZER.to_owned())?;
        let cwd = if self.task.worktree_path.is_empty() {
            self.root.clone()
        } else {
            self.worktree()
        };
        let call = exec::sync::AgentCall {
            command: agent.command.clone(),
            env: agent.env.clone(),
            purpose: "summarize".to_owned(),
            project_path: self.root.to_string_lossy().into_owned(),
            cwd: Some(cwd),
        };
        exec::sync::run_agent(call, prompt, crate::run::step_timeout(""), cancel).await
    }

    /// The message for the worktree commit about to be made: the first line printed by
    /// `git.commit_message_command`, which gets the staged diff, else the title-derived one. The
    /// command never blocks a commit.
    pub(super) async fn commit_message(&self, cancel: &CancellationToken) -> String {
        let fallback = commit_message(&self.task.title);
        let command = self.git.commit_message_command.clone();
        if command.is_empty() {
            return fallback;
        }
        let dir = self.worktree();
        let diff = match exec::git::stage_all(&dir).await {
            Ok(()) => exec::git::staged_diff(&dir).await,
            Err(e) => Err(e),
        };
        let diff = match diff {
            Ok(d) => d,
            Err(e) => return self.message_fallback(&format!("skipped ({e})"), fallback).await,
        };
        // Nothing staged: the commit is a no-op.
        if diff.is_empty() {
            return fallback;
        }
        self.log(&format!("Running commit message command: {command}")).await;
        let mut env = BTreeMap::from([
            ("SAKUSEN_TASK_ID".to_owned(), self.task.id.to_string()),
            ("SAKUSEN_TASK_TITLE".to_owned(), self.task.title.clone()),
            ("SAKUSEN_WORKTREE".to_owned(), self.task.worktree_path.clone()),
            ("SAKUSEN_PROJECT_PATH".to_owned(), self.root.to_string_lossy().into_owned()),
            ("SAKUSEN_PURPOSE".to_owned(), "commit_message".to_owned()),
        ]);
        if let Some(track) = self.task.track_id {
            env.insert("SAKUSEN_TRACK_ID".to_owned(), track.to_string());
        }
        let gate = Gate {
            shell: "bash",
            command,
            cwd: dir,
            env,
            stdin: commitmsg::cap_diff(&diff),
            timeout: Some(self.git.commit_message_timeout),
            strip_claudecode: false,
        };
        let (stdout, stderr, reason) = match shell::run_split(gate, cancel).await {
            Ok(SplitEnd::Exited { code: 0, stdout, stderr }) => (stdout, stderr, None),
            Ok(SplitEnd::Exited { code, stderr, .. }) => {
                (String::new(), stderr, Some(format!("exited with code {code}")))
            }
            Ok(SplitEnd::TimedOut { stderr }) => (
                String::new(),
                stderr,
                Some(format!(
                    "timed out after {}",
                    domain::duration::format(self.git.commit_message_timeout)
                )),
            ),
            Ok(SplitEnd::Cancelled) => (String::new(), String::new(), Some("interrupted".to_owned())),
            Err(e) => (String::new(), String::new(), Some(format!("failed: {e}"))),
        };
        if let Some(reason) = reason {
            let tail = verify::output_tail(&stderr, commitmsg::MAX_STDERR_LOG_BYTES);
            if !tail.is_empty() {
                self.log(&format!("Commit message command stderr (tail):\n{tail}")).await;
            }
            return self.message_fallback(&reason, fallback).await;
        }
        let message = commitmsg::first_line(&stdout);
        if message.is_empty() {
            return self.message_fallback("printed nothing", fallback).await;
        }
        self.log(&format!("Commit message: {message}")).await;
        message.to_owned()
    }

    async fn message_fallback(&self, reason: &str, fallback: String) -> String {
        self.log(&format!("Commit message command {reason}; using title-derived message"))
            .await;
        fallback
    }

    /// Folds the task's trailing checkpoint commits back into the index, so the final commit covers
    /// the whole task.
    pub(super) async fn squash_checkpoints(&self) -> Result<(), String> {
        let n = exec::git::squash_trailing_checkpoints(&self.worktree(), self.task.id).await?;
        if n > 0 {
            self.log(&format!("Squashed {n} checkpoint commit(s) into the final commit")).await;
        }
        Ok(())
    }
}
