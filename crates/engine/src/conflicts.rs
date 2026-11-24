//! The merge-conflict resolver: a headless agent run in the task worktree when a rebase stops on
//! conflicts. Its prompt gets the finalization placeholders; track placeholders render empty.

use crate::prompt::{self, Vars};
use crate::run::{RunContext, SpawnEnd, Spawned, StepRun};
use crate::tasklog::TaskLog;
use config::{Config, Step, Workflow};
use domain::duration;
use std::path::Path;
use std::time::Duration;
use store::Task;
use tokio_util::sync::CancellationToken;

/// The pseudo-step the resolver runs as.
pub(crate) const STEP: &str = "resolve-conflicts";

/// A resolver pass's limit when `merge_conflicts.timeout` is unset.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Log lines kept in a failed pass's error.
const ERROR_TAIL_LINES: usize = 20;

/// The built-in prompt. It names the rebase target and describes a rebase.
const DEFAULT_PROMPT: &str = "You are resolving rebase conflicts in an automated merge pipeline.\n\
\n\
The branch `{{task.branch}}` is being rebased onto `{{git.target_branch}}`, and the following files have conflicts:\n\
\n\
{{conflict.files}}\n\
\n\
Your job:\n\
1. Open each conflicted file and resolve all `<<<<<<<`, `=======`, `>>>>>>>` conflict markers\n\
2. Choose the correct resolution by understanding both sides of the conflict\n\
3. Run `git add <file>` on each resolved file\n\
4. Do NOT run `git commit` or `git rebase --continue` — the rebase continues automatically\n\
5. Do NOT modify any files that are not conflicted\n\
6. Verify the code compiles after resolving conflicts (run `go build ./...` or equivalent)\n";

/// What one resolver pass needs from finalization.
pub(crate) struct Resolver<'a> {
    pub ctx: &'a RunContext,
    pub task: &'a Task,
    pub cfg: &'a Config,
    pub workflow: &'a Workflow,
    pub root: &'a Path,
    pub tlog: &'a TaskLog,
    /// The branch the task is rebased onto.
    pub target: &'a str,
}

impl Resolver<'_> {
    /// Runs one resolver pass over `files`.
    pub(crate) async fn resolve(&self, files: &[String], cancel: &CancellationToken) -> Result<(), String> {
        let (agent_ref, agent) = self
            .cfg
            .merge_conflict_agent(self.workflow)
            .map_err(|e| format!("failed to resolve merge conflicts: {e}"))?;
        let body = if self.cfg.merge_conflicts.prompt.trim().is_empty() {
            DEFAULT_PROMPT
        } else {
            self.cfg.merge_conflicts.prompt.as_str()
        };
        let body = if config::prompts::has_include(body) {
            let (owned, dirs) = (body.to_owned(), self.cfg.prompt_dirs.clone());
            tokio::task::spawn_blocking(move || config::prompts::expand_includes(&owned, &dirs))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .map_err(|e| format!("merge_conflicts.prompt: {e}"))?
        } else {
            body.to_owned()
        };
        let prompt_text = prompt::render(&body, &self.vars(files).await);
        let timeout = duration::parse(&self.cfg.merge_conflicts.timeout)
            .ok()
            .and_then(|d| d.positive())
            .unwrap_or(DEFAULT_TIMEOUT);
        let step = Step::pseudo(STEP);
        let checkout = Path::new(&self.task.worktree_path);
        let run = StepRun {
            ctx: self.ctx,
            task: self.task,
            cfg: self.cfg,
            workflow: self.workflow,
            step: &step,
            index: 0,
            checkout,
            root: self.root,
            tlog: self.tlog,
            project_name: "",
            images: &[],
        };
        let spawned = Spawned {
            name: STEP,
            agent_ref,
            agent,
            prompt_text,
            timeout,
            idle_timeout: self.cfg.step_idle_timeout(self.workflow, &step),
            log: self.tlog,
            raw_output: checkout.join(".sakusen-output.log"),
            session_id: None,
            purpose: "merge_conflict",
        };
        let failed = |cause: String| format!("conflict resolution agent failed: {cause}");
        match run.spawn(spawned, cancel).await.map_err(failed)? {
            SpawnEnd::Exited { code: 0, .. } => Ok(()),
            SpawnEnd::Exited { code, region, .. } => {
                let mut message = format!("conflict resolution exited with code {code}");
                let tail = self.tlog.tail_from(region, ERROR_TAIL_LINES).await.join("\n");
                if !tail.is_empty() {
                    message.push('\n');
                    message.push_str(&tail);
                }
                Err(message)
            }
            SpawnEnd::TimedOut(limit) => Err(failed(format!(
                "timed out after {}: context deadline exceeded",
                duration::format(limit)
            ))),
            SpawnEnd::IdleTimedOut { idle, .. } => Err(failed(format!(
                "no agent output for {}: idle timeout",
                duration::format(idle)
            ))),
            SpawnEnd::Cancelled => Err(failed("context canceled".to_owned())),
        }
    }

    /// Task, git and conflict variables; no step ran, so step references render empty and the loop
    /// variables 0.
    async fn vars(&self, files: &[String]) -> Vars {
        let t = self.task;
        let mut v = Vars::default();
        v.set("task.id", t.id.to_string());
        v.set("task.title", t.title.clone());
        v.set("task.input", t.input.clone());
        v.set("task.context", t.context.clone());
        v.set("task.slug", t.slug.clone());
        v.set("task.branch", t.branch.clone());
        v.set("git.base_branch", self.cfg.base_branch.clone());
        v.set("git.target_branch", self.target);
        v.set("git.repo_root", self.root.to_string_lossy());
        v.set("loop.iteration", "0");
        v.set("loop.max_iterations", "0");
        v.set("conflict.files", conflict_list(files));
        crate::finalize::set_vars(&mut v, &self.ctx.store, t, self.workflow, self.cfg).await;
        v
    }
}

/// One ``- `<file>` `` line per file.
fn conflict_list(files: &[String]) -> String {
    files.iter().map(|f| format!("- `{f}`")).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_one_file_per_line() {
        let files = ["a.txt".to_owned(), "b/c.rs".to_owned()];
        assert_eq!(conflict_list(&files), "- `a.txt`\n- `b/c.rs`");
    }
}
