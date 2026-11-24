//! Step rows, step contexts and task logs.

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
            context: row.map(|r| r.context.clone()).unwrap_or_default(),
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

/// A published context for a task's active step.
pub(crate) struct Publish {
    pub(crate) task_id: i64,
    pub(crate) step_name: String,
    pub(crate) context: String,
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

/// Writes a published context to the task's active step: its running
/// step, a branch of its running group, or the interactive step paused at
/// its gate. Returns the confirmation message.
pub(crate) async fn publish(store: &Store, env: &Env, req: Publish) -> Result<String, String> {
    let Publish { task_id, step_name, context, mode } = req;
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
            return Err(format!(
                "step {} is not the active step (current: {})",
                quote(&step_name),
                quote(&active)
            ));
        }
        paused = false;
    } else if find(&step_name).is_some_and(|s| s.kind == StepKind::Parallel) {
        // The group record holds the engine-built aggregate.
        return Err(format!(
            "{} is a parallel group; branches publish their own context",
            quote(&step_name)
        ));
    }
    let status = if paused { "completed" } else { "running" };
    let rows = store
        .publish_step_context(task_id, step_name.clone(), context, normal == "append", status)
        .await
        .map_err(|e| format!("failed to update step context: {e}"))?;
    if rows == 0 {
        return Err(format!(
            "step {} has no writable row for task #{task_id}",
            quote(&step_name)
        ));
    }
    Ok(format!("step {} context updated ({normal})", quote(&step_name)))
}

/// Replaces a completed step's context, as the TUI's step editor does. A step
/// with no completed record is left alone.
pub(crate) async fn update_completed(store: &Store, task_id: i64, step_name: String, context: String) -> Result<String, String> {
    if step_name.trim().is_empty() {
        return Err("step_name is required".to_owned());
    }
    let message = format!("step {} context updated", quote(&step_name));
    store
        .set_completed_step_context(task_id, step_name, context)
        .await
        .map_err(|e| format!("failed to update step context: {e}"))?;
    Ok(message)
}

/// Captured contexts by step name.
pub(crate) async fn contexts(store: &Store, task_id: i64) -> Result<BTreeMap<String, String>, String> {
    store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_get_task(&e.to_string()))?;
    store
        .step_contexts(task_id)
        .await
        .map_err(|e| format!("failed to get step contexts: {e}"))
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
                    context: p.context,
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
    use super::window;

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
}
