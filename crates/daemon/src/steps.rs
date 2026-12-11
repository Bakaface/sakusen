//! Step rows, step outputs and task logs.

use crate::messages;
use config::{StepKind, Workflow};
use domain::text::quote;
use domain::task::Status;
use domain::instance::{self, Env};
use proto::StepInfo;
use std::collections::BTreeMap;
use std::path::PathBuf;
use store::Store;

/// The task's project config (empty when it cannot be loaded) and its
/// workflow: the stored snapshot, else a live lookup.
pub(crate) async fn config_and_workflow(store: &Store, env: &Env, task: &store::Task) -> (config::Config, Option<Workflow>) {
    let project = store.get_project(task.project_id).await.ok();
    let cfg = match &project {
        Some(p) => {
            let env = env.clone();
            let dir = PathBuf::from(&p.path);
            tokio::task::spawn_blocking(move || config::load(&env, &dir))
                .await
                .ok()
                .and_then(Result::ok)
        }
        None => None,
    }
    .unwrap_or_default();
    let workflow = match task.workflow_version {
        Some(v) => store
            .workflow_version(v)
            .await
            .ok()
            .and_then(|text| Workflow::from_snapshot(&text).ok()),
        None => cfg.workflow(&task.workflow),
    };
    (cfg, workflow)
}

/// A task's steps in workflow order, `pending` where no record exists.
pub(crate) async fn steps(store: &Store, env: &Env, task_id: i64) -> Result<Vec<StepInfo>, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_get_task(&e.to_string()))?;
    let (cfg, workflow) = config_and_workflow(store, env, &task).await;
    let Some(workflow) = workflow else {
        return Ok(Vec::new());
    };
    let rows = store
        .step_rows(task_id)
        .await
        .map_err(|e| format!("failed to get step rows: {e}"))?;
    let info = |name: &str, parent: &str, agent: String| {
        let row = rows.get(name);
        StepInfo {
            name: name.to_owned(),
            status: row.map_or_else(|| "pending".to_owned(), |r| r.status.clone()),
            parent: parent.to_owned(),
            agent,
            output: row.map(|r| r.output.clone()).unwrap_or_default(),
            completed_at: row.and_then(|r| r.completed_at),
        }
    };
    // Each group is followed by its branches.
    let mut out = Vec::new();
    for step in &workflow.steps {
        let agent = match step.kind {
            StepKind::Parallel | StepKind::Fanout => String::new(),
            _ => cfg.step_agent_ref(&workflow, step),
        };
        out.push(info(&step.name, "", agent));
        for branch in step.effective_branches() {
            out.push(info(&branch.name, &step.name, cfg.step_agent_ref(&workflow, &branch)));
        }
    }
    Ok(out)
}

/// The step whose agent already has its prompt: the running step while the
/// task runs a step, else the interactive step a `tmux` task paused at.
/// Other statuses keep a stale `current_step`, which is not active.
fn running_step(task: &store::Task, workflow: &Workflow) -> Option<String> {
    match task.status {
        Status::Running | Status::SummarizingStep | Status::AwaitingChildren if !task.current_step.is_empty() => {
            Some(task.current_step.clone())
        }
        Status::Tmux => active_step(task, Some(workflow)).ok().map(|(name, _)| name),
        _ => None,
    }
}

/// Checks every `step_context` entry against the task's workflow and
/// its active step; the first failing entry gives the error.
pub(crate) fn check_step_context(
    task: &store::Task,
    workflow: &Workflow,
    entries: &BTreeMap<String, String>,
) -> Result<(), String> {
    if entries.is_empty() {
        return Err(messages::STEP_CONTEXT_EMPTY.to_owned());
    }
    let active = running_step(task, workflow);
    let active_group = active
        .as_deref()
        .and_then(|name| workflow.steps.iter().find(|s| s.name == name && s.kind == StepKind::Parallel));
    for (name, text) in entries {
        // A clear needs no step to exist, so an entry left behind by a
        // workflow change can still be removed.
        if !text.is_empty() {
            match workflow.steps.iter().find(|s| &s.name == name) {
                Some(step) if step.kind == StepKind::Parallel => {
                    return Err(messages::step_context_group(name));
                }
                Some(step) if step.kind == StepKind::Fanout => return Err(messages::step_context_fanout(name)),
                Some(_) => {}
                None if workflow.steps.iter().any(|s| s.branch_names().contains(name)) => {}
                None => return Err(messages::step_context_unknown_step(task.id, name)),
            }
            if text.trim().is_empty() {
                return Err(messages::step_context_blank(name));
            }
        }
        if active.as_ref() == Some(name) {
            return Err(messages::step_context_active(task.id, name));
        }
        if let Some(group) = active_group
            && group.branch_names().contains(name)
        {
            return Err(messages::step_context_active_branch(task.id, name, &group.name));
        }
    }
    Ok(())
}

/// `update_step_context`: validates every entry, then writes them
/// all at once.
pub(crate) async fn update_step_context(
    store: &Store,
    env: &Env,
    task_id: i64,
    entries: BTreeMap<String, String>,
) -> Result<proto::TaskInfo, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_get_task(&e.to_string()))?;
    let (_, workflow) = config_and_workflow(store, env, &task).await;
    let workflow = workflow.ok_or_else(|| messages::step_context_no_workflow(task_id))?;
    check_step_context(&task, &workflow, &entries)?;
    store
        .set_step_context(task_id, entries)
        .await
        .map_err(|e| messages::failed_to_update("step_context", &e.to_string()))?;
    crate::tasks::reload(store, task_id, "step_context update").await
}

/// A published output for a task's active step.
pub(crate) struct Publish {
    pub(crate) task_id: i64,
    pub(crate) step_name: String,
    pub(crate) output: String,
    pub(crate) mode: String,
}

/// A task's active step: the running one, else the interactive step the
/// cursor moved past when the task paused at `tmux` (then `true`).
pub(crate) fn active_step(task: &store::Task, workflow: Option<&Workflow>) -> Result<(String, bool), String> {
    if !task.current_step.is_empty() {
        return Ok((task.current_step.clone(), false));
    }
    if task.status == Status::Tmux {
        let step = workflow.and_then(|wf| {
            usize::try_from(task.step_index)
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| wf.steps.get(i))
        });
        if let Some(step) = step {
            return Ok((step.name.clone(), true));
        }
    }
    Err(format!("task #{} has no active step", task.id))
}

/// Writes a published output to the task's active step: its running
/// step, a branch of its running group, or the interactive step paused at
/// its gate. Returns the confirmation message.
pub(crate) async fn publish(store: &Store, env: &Env, req: Publish) -> Result<String, String> {
    let Publish { task_id, step_name, output, mode } = req;
    if step_name.trim().is_empty() {
        return Err("step_name is required".to_owned());
    }
    if task_id <= 0 {
        return Err("task_id is required".to_owned());
    }
    let normal = mode.trim().to_lowercase();
    let normal = if normal.is_empty() { "replace".to_owned() } else { normal };
    if normal != "replace" && normal != "append" {
        return Err(format!("invalid mode {}: must be \"replace\" or \"append\"", quote(&mode)));
    }
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task #{task_id}: {e}"))?;
    let (_, workflow) = config_and_workflow(store, env, &task).await;
    let (active, mut paused) = active_step(&task, workflow.as_ref())?;
    let find = |name: &str| workflow.as_ref().and_then(|wf| wf.steps.iter().find(|s| s.name == name));
    if active != step_name {
        // A branch of the running group writes to its own running record.
        let branch_of_active = find(&active).is_some_and(|group| group.branch_names().contains(&step_name));
        if !branch_of_active {
            return Err(messages::step_not_active(&step_name, &active));
        }
        paused = false;
    } else if find(&step_name).is_some_and(|s| s.kind == StepKind::Parallel) {
        // The group record holds the engine-built aggregate.
        return Err(format!(
            "{} is a parallel group; branches publish their own output",
            quote(&step_name)
        ));
    }
    let status = if paused { "completed" } else { "running" };
    let rows = store
        .publish_step_output(task_id, step_name.clone(), output, normal == "append", status)
        .await
        .map_err(|e| format!("failed to update step output: {e}"))?;
    if rows == 0 {
        return Err(format!(
            "step {} has no writable row for task #{task_id}",
            quote(&step_name)
        ));
    }
    Ok(format!("step {} output updated ({normal})", quote(&step_name)))
}

/// Checks that `step_name` is a headless agent step the task is running now: its running step,
/// or a branch of its running group. `is_tmux` tells whether a step runs in tmux.
pub(crate) fn check_fail_target(
    task: &store::Task,
    workflow: Option<&Workflow>,
    step_name: &str,
    is_tmux: impl Fn(&config::Step) -> bool,
) -> Result<(), String> {
    if task.status != Status::Running || task.current_step.is_empty() {
        return Err(messages::fail_step_no_running_step(task.id));
    }
    let current = task.current_step.as_str();
    let Some(workflow) = workflow else {
        return if step_name == current {
            Ok(())
        } else {
            Err(messages::step_not_active(step_name, current))
        };
    };
    let active = workflow.steps.iter().find(|s| s.name == current);
    let target = if step_name == current {
        match active {
            Some(s) if s.kind == StepKind::Parallel => return Err(messages::fail_step_group(step_name)),
            other => other.cloned(),
        }
    } else {
        let branch = active
            .filter(|s| s.kind == StepKind::Parallel)
            .and_then(|g| g.effective_branches().into_iter().find(|b| b.name == step_name));
        match branch {
            Some(b) => Some(b),
            None => return Err(messages::step_not_active(step_name, current)),
        }
    };
    if let Some(step) = target {
        if step.kind != StepKind::Agent {
            return Err(messages::fail_step_not_agent(step_name));
        }
        if is_tmux(&step) {
            return Err(messages::fail_step_tmux(step_name));
        }
    }
    Ok(())
}

/// The trimmed step name and reason of a `fail_step` request, each required.
fn fail_args<'a>(task_id: i64, step_name: &'a str, reason: &'a str) -> Result<(&'a str, &'a str), String> {
    let step_name = step_name.trim();
    if step_name.is_empty() {
        return Err(messages::STEP_NAME_REQUIRED.to_owned());
    }
    if task_id <= 0 {
        return Err(messages::TASK_ID_REQUIRED.to_owned());
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(messages::REASON_REQUIRED.to_owned());
    }
    Ok((step_name, reason))
}

/// Records the reason the running headless step (or branch) fails with once its agent's turn
/// ends. Returns the confirmation message.
pub(crate) async fn fail(store: &Store, env: &Env, task_id: i64, step_name: &str, reason: &str) -> Result<String, String> {
    let (step_name, reason) = fail_args(task_id, step_name, reason)?;
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_get_task_id(task_id, &e.to_string()))?;
    let (cfg, workflow) = config_and_workflow(store, env, &task).await;
    check_fail_target(&task, workflow.as_ref(), step_name, |step| {
        workflow.as_ref().is_some_and(|wf| cfg.step_is_tmux(wf, step))
    })?;
    let rows = store
        .set_step_fail_reason(task_id, step_name.to_owned(), reason.to_owned())
        .await
        .map_err(|e| messages::fail_step_record_failed(&e.to_string()))?;
    if rows == 0 {
        return Err(messages::fail_step_no_row(step_name, task_id));
    }
    Ok(messages::fail_step_recorded(step_name, reason))
}

/// Replaces a completed step's output, as the TUI's step editor does. A step
/// with no completed record is left alone.
pub(crate) async fn update_completed(store: &Store, task_id: i64, step_name: String, output: String) -> Result<String, String> {
    if step_name.trim().is_empty() {
        return Err("step_name is required".to_owned());
    }
    let message = format!("step {} output updated", quote(&step_name));
    store
        .set_completed_step_output(task_id, step_name, output)
        .await
        .map_err(|e| format!("failed to update step output: {e}"))?;
    Ok(message)
}

/// Captured outputs by step name.
pub(crate) async fn outputs(store: &Store, task_id: i64) -> Result<BTreeMap<String, String>, String> {
    store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_get_task(&e.to_string()))?;
    store
        .step_outputs(task_id)
        .await
        .map_err(|e| format!("failed to get step outputs: {e}"))
}

/// A task's per-pass step records by step name.
pub(crate) async fn passes(
    store: &Store,
    task_id: i64,
) -> Result<BTreeMap<String, Vec<proto::wire::StepPassInfo>>, String> {
    store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_get_task(&e.to_string()))?;
    let records = store.step_passes(task_id).await.map_err(|e| e.to_string())?;
    Ok(records
        .into_iter()
        .map(|(name, list)| {
            let list = list
                .into_iter()
                .map(|p| proto::wire::StepPassInfo {
                    pass: p.pass,
                    status: p.status,
                    started_at: p.started_at,
                    completed_at: p.completed_at,
                    output: p.output,
                    exit_gate: p.exit_gate.map(|g| proto::wire::ExitGateInfo {
                        verdict: g.verdict,
                        condition: g.condition,
                        output_tail: g.output_tail,
                    }),
                })
                .collect();
            (name, list)
        })
        .collect())
}

/// The task log's lines and the file's total line count:
/// `offset` leading lines are skipped first, then the last `tail` of the
/// rest are kept; zero disables either. Lines of any length are returned.
/// An unknown task or a missing file has no lines.
pub(crate) async fn logs(store: &Store, env: &Env, task_id: i64, tail: i64, offset: i64) -> (Vec<String>, i64) {
    let Some(text) = task_log_text(store, env, task_id).await else {
        return (Vec::new(), 0);
    };
    let all: Vec<&str> = text.lines().collect();
    let total = i64::try_from(all.len()).unwrap_or(i64::MAX);
    (window(&all, tail, offset), total)
}

/// The text of a task's log, or `None` for an unknown task or no log.
async fn task_log_text(store: &Store, env: &Env, task_id: i64) -> Option<String> {
    let task = store.get_task(task_id).await.ok()?;
    let dir = match store.get_project(task.project_id).await {
        Ok(p) => instance::repo_logs_dir(&PathBuf::from(p.path)),
        Err(_) => instance::global_logs_dir(env),
    };
    let bytes = tokio::fs::read(dir.join(task_id.to_string()).join("task.log")).await.ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A running agent's live output from `from_line` on. With no live run and a
/// task number for `agent_id`, the task's log is read instead; anything else
/// returns no lines. The flag is set when the live buffer answered.
pub(crate) async fn output(
    store: &Store,
    env: &Env,
    live: &engine::live::Live,
    agent_id: &str,
    from_line: i64,
) -> (Vec<String>, i64, bool) {
    let from = usize::try_from(from_line).unwrap_or(0);
    let Ok(task_id) = agent_id.parse::<i64>() else {
        return (Vec::new(), 0, false);
    };
    if let Some((lines, total)) = live.get(task_id, from).await {
        return (lines, i64::try_from(total).unwrap_or(i64::MAX), true);
    }
    let Some(text) = task_log_text(store, env, task_id).await else {
        return (Vec::new(), 0, false);
    };
    let all: Vec<&str> = text.lines().collect();
    let total = i64::try_from(all.len()).unwrap_or(i64::MAX);
    (window(&all, 0, i64::try_from(from).unwrap_or(i64::MAX)), total, false)
}

/// Applies `offset`, then `tail`, to `lines`.
fn window(lines: &[&str], tail: i64, offset: i64) -> Vec<String> {
    let skip = usize::try_from(offset).unwrap_or(0);
    let rest = lines.get(skip..).unwrap_or_default();
    let keep = usize::try_from(tail).unwrap_or(0);
    let start = if keep > 0 { rest.len().saturating_sub(keep) } else { 0 };
    rest.get(start..).unwrap_or_default().iter().map(|l| (*l).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::{check_fail_target, check_step_context, fail_args, window};
    use config::{Fanout, FanoutNode, Parallel, Step, StepKind, Workflow};
    use domain::task::Status;
    use std::collections::BTreeMap;

    /// Steps `one`, `two`, group `g` (branches `b1`, `b2`), fanout `f`
    /// (node `n1`), then `last`.
    fn workflow() -> Workflow {
        let mut wf = Workflow::from_snapshot(r#"{"name":"w"}"#).unwrap();
        let mut group = Step::pseudo("g");
        group.kind = StepKind::Parallel;
        group.parallel = Some(Parallel { branches: vec![Step::pseudo("b1"), Step::pseudo("b2")], ..Parallel::default() });
        let mut fan = Step::pseudo("f");
        fan.kind = StepKind::Fanout;
        fan.fanout = Some(Fanout {
            nodes: vec![FanoutNode { name: "n1".into(), ..FanoutNode::default() }],
            ..Fanout::default()
        });
        wf.steps = vec![Step::pseudo("one"), Step::pseudo("two"), group, fan, Step::pseudo("last")];
        wf
    }

    fn task(status: Status, current_step: &str, step_index: i64) -> store::Task {
        let now = jiff::Timestamp::UNIX_EPOCH;
        store::Task {
            id: 7,
            project_id: 1,
            track_id: None,
            periodic_id: None,
            title: String::new(),
            input: String::new(),
            slug: String::new(),
            workflow: String::new(),
            workflow_version: None,
            status,
            priority: String::new(),
            step_index,
            current_step: current_step.to_owned(),
            loop_iteration: 0,
            branch_name: String::new(),
            branch: String::new(),
            target_branch: String::new(),
            target_from_follow_up: false,
            checkout_branch: String::new(),
            worktree: false,
            worktree_path: String::new(),
            worktree_detached: false,
            workdir: String::new(),
            error_message: String::new(),
            summary: String::new(),
            step_attempts: 0,
            timeout_attempts: 0,
            last_failure_class: String::new(),
            verify_note: String::new(),
            verify_fix_for: 0,
            blocked_by: Vec::new(),
            waits_on: Vec::new(),
            created_at: now,
            started_at: None,
            completed_at: None,
            not_before: None,
            hibernated_at: None,
            tmux_activity: String::new(),
            images: Vec::new(),
            commits: Vec::new(),
            fanout_origin: None,
            fanout_attempts: 0,
            follow_up_of: None,
            workflow_overlay: String::new(),
            step_context: BTreeMap::new(),
        }
    }

    fn check(task: &store::Task, step: &str, text: &str) -> Result<(), String> {
        let entries = BTreeMap::from([(step.to_owned(), text.to_owned())]);
        check_step_context(task, &workflow(), &entries)
    }

    #[test]
    fn step_context_accepts_steps_that_are_not_active() {
        let running = task(Status::Running, "two", 2);
        assert_eq!(check(&running, "last", "x"), Ok(()));
        assert_eq!(check(&running, "b1", "x"), Ok(()));
        assert_eq!(check(&running, "one", "x"), Ok(()));
        assert_eq!(check(&running, "last", ""), Ok(()));
        assert_eq!(check(&task(Status::Running, "", 0), "one", "x"), Ok(()));
        assert_eq!(check(&running, "gone", ""), Ok(()));
        for status in [
            Status::Failed,
            Status::AwaitingApproval,
            Status::Pending,
            Status::Completed,
            Status::Summarizing,
            Status::Finalizing,
            Status::Init,
            Status::MergeBlocked,
            Status::ResolvingConflicts,
            Status::MergeFailed,
        ] {
            assert_eq!(check(&task(status, "two", 2), "two", "x"), Ok(()), "{status:?}");
        }
        assert_eq!(check(&task(Status::Failed, "g", 3), "b1", "x"), Ok(()));
    }

    #[test]
    fn step_context_rejects_names_without_a_prompt() {
        let t = task(Status::Pending, "", 0);
        assert_eq!(check(&t, "nope", "x").unwrap_err(), "task #7's workflow has no step or parallel branch \"nope\"");
        assert_eq!(check(&t, "n1", "x").unwrap_err(), "task #7's workflow has no step or parallel branch \"n1\"");
        assert_eq!(
            check(&t, "g", "x").unwrap_err(),
            "step \"g\" is a parallel group and has no prompt of its own; name one of its branches"
        );
        assert_eq!(check(&t, "f", "x").unwrap_err(), "step \"f\" is a fanout step and has no prompt of its own");
        assert_eq!(
            check(&t, "two", " \n").unwrap_err(),
            "step_context for step \"two\" must not be blank; pass an empty string to clear it"
        );
    }

    #[test]
    fn step_context_rejects_the_active_step() {
        let active = "step \"two\" is task #7's active step; its agent already has its prompt";
        assert_eq!(check(&task(Status::Running, "two", 2), "two", "x").unwrap_err(), active);
        assert_eq!(check(&task(Status::Running, "two", 2), "two", "").unwrap_err(), active);
        assert_eq!(check(&task(Status::SummarizingStep, "two", 2), "two", "x").unwrap_err(), active);
        assert_eq!(check(&task(Status::AwaitingChildren, "two", 2), "two", "x").unwrap_err(), active);
        assert_eq!(check(&task(Status::Tmux, "", 2), "two", "x").unwrap_err(), active);
        assert_eq!(
            check(&task(Status::Running, "g", 3), "b2", "x").unwrap_err(),
            "step \"b2\" is a branch of task #7's active step \"g\"; its agent already has its prompt"
        );
    }

    #[test]
    fn step_context_rejects_the_whole_map_on_one_bad_entry() {
        let running = task(Status::Running, "two", 2);
        let active = "step \"two\" is task #7's active step; its agent already has its prompt";
        let entries = BTreeMap::from([("last".to_owned(), "x".to_owned()), ("two".to_owned(), "x".to_owned())]);
        assert_eq!(check_step_context(&running, &workflow(), &entries).unwrap_err(), active);
        let entries = BTreeMap::from([("one".to_owned(), "x".to_owned()), ("two".to_owned(), "x".to_owned())]);
        assert_eq!(check_step_context(&running, &workflow(), &entries).unwrap_err(), active);
        assert_eq!(
            check(&running, "two", " ").unwrap_err(),
            "step_context for step \"two\" must not be blank; pass an empty string to clear it"
        );
        assert_eq!(
            check_step_context(&running, &workflow(), &BTreeMap::new()).unwrap_err(),
            "step_context must name at least one step"
        );
    }

    #[test]
    fn offset_then_tail() {
        let lines = ["a", "b", "c", "d"];
        assert_eq!(window(&lines, 0, 0), ["a", "b", "c", "d"]);
        assert_eq!(window(&lines, 2, 0), ["c", "d"]);
        assert_eq!(window(&lines, 0, 1), ["b", "c", "d"]);
        assert_eq!(window(&lines, 1, 1), ["d"]);
        assert!(window(&lines, 0, 4).is_empty());
        assert!(window(&lines, 2, 9).is_empty());
    }

    fn fail_target(task: &store::Task, step: &str) -> Result<(), String> {
        check_fail_target(task, Some(&workflow()), step, |s| s.name == "two")
    }

    #[test]
    fn fail_target_accepts_the_running_step_and_a_branch_of_the_running_group() {
        assert_eq!(fail_target(&task(Status::Running, "one", 0), "one"), Ok(()));
        assert_eq!(fail_target(&task(Status::Running, "g", 2), "b2"), Ok(()));
        assert_eq!(check_fail_target(&task(Status::Running, "one", 0), None, "one", |_| false), Ok(()));
    }

    #[test]
    fn fail_target_rejects_what_is_not_a_running_headless_agent_step() {
        let running = |cur: &str| task(Status::Running, cur, 0);
        assert_eq!(fail_target(&running("g"), "g").unwrap_err(), r#""g" is a parallel group; fail the branch instead"#);
        assert_eq!(
            fail_target(&running("one"), "last").unwrap_err(),
            r#"step "last" is not the active step (current: "one")"#
        );
        assert_eq!(
            fail_target(&running("one"), "b1").unwrap_err(),
            r#"step "b1" is not the active step (current: "one")"#
        );
        assert_eq!(fail_target(&running("f"), "f").unwrap_err(), r#"step "f" is not an agent step"#);
        assert_eq!(
            fail_target(&running("two"), "two").unwrap_err(),
            r#"step "two" runs in tmux; fail_step is only for headless steps"#
        );
        assert_eq!(fail_target(&running(""), "one").unwrap_err(), "task #7 has no running step");
        for status in [
            Status::Tmux,
            Status::AwaitingApproval,
            Status::Completed,
            Status::Failed,
            Status::Pending,
            Status::SummarizingStep,
        ] {
            assert_eq!(fail_target(&task(status, "one", 1), "one").unwrap_err(), "task #7 has no running step", "{status:?}");
        }
    }

    #[test]
    fn fail_args_are_trimmed_and_required() {
        assert_eq!(fail_args(3, " a ", " red CI \n"), Ok(("a", "red CI")));
        assert_eq!(fail_args(3, "a", " \n"), Err("reason is required".to_owned()));
        assert_eq!(fail_args(3, "  ", "r"), Err("step_name is required".to_owned()));
        assert_eq!(fail_args(0, "a", "r"), Err("task_id is required".to_owned()));
    }
}
