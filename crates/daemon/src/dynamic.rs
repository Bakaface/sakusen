//! A task's own workflow definition: replacing it and reading it back.

use crate::messages;
use crate::tasks::{compile_submitted, task_info_with_project, with_includes};
use proto::TaskInfo;
use config::Workflow;
use domain::text::quote;
use domain::instance::Env;
use domain::task::Status;
use std::path::PathBuf;
use store::{ReplaceGuard, Store, StoreError, dynamic_name};

/// `update_task_workflow`: validates `yaml` and stores it as the task's
/// definition.
pub(crate) async fn replace(
    store: &Store,
    env: &Env,
    task_id: i64,
    yaml: &str,
) -> Result<(TaskInfo, Vec<proto::workflows::WorkflowWarning>), String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task: {e}"))?;
    let id = task.id;
    if task.workflow != dynamic_name(id) {
        return Err(format!(
            "task #{id} runs the named workflow {} and cannot be converted to a dynamic workflow",
            quote(&task.workflow)
        ));
    }
    if task.status == Status::Init {
        return Err(format!("task #{id} is still initializing; retry once it is pending"));
    }
    let rows = store.step_rows(id).await.map_err(|e| format!("failed to read task steps: {e}"))?;
    let started = !(task.status == Status::Pending && task.step_index == 0 && rows.is_empty());
    if started {
        if task.status.is_terminal() {
            return Err(format!(
                "task #{id} is {}; a finished task's workflow_yaml cannot be edited",
                task.status.as_str()
            ));
        }
        if matches!(
            task.status,
            Status::Finalizing | Status::Summarizing | Status::MergeBlocked | Status::ResolvingConflicts
        ) {
            return Err(format!(
                "task #{id} is {}; it has finished its steps, so an edited workflow would never run",
                task.status.as_str()
            ));
        }
    }
    let project = store
        .get_project(task.project_id)
        .await
        .map_err(|e| messages::cannot_validate_workflow_yaml(&e.to_string()))?;
    let crate::tasks::Compiled { cfg, wf, warnings } = compile_submitted(env, PathBuf::from(&project.path), yaml).await?;
    let stored = store
        .dynamic_workflow(id)
        .await
        .map_err(|e| format!("failed to read stored workflow: {e}"))?
        .unwrap_or_default();
    if started {
        let used = rows.into_keys().collect();
        replace_started(store, &task, &cfg, &stored, yaml, &wf, &used).await?;
        write_copy(&project.path, id, yaml).await;
        let task = store
            .get_task(id)
            .await
            .map_err(|e| format!("failed to load task: {e}"))?;
        return Ok((task_info_with_project(store, &task).await, warnings));
    }
    let old = config::submitted::compile_submitted(&cfg, &stored, "dynamic").ok();
    let changed = changed_pins(old.as_ref(), &wf);
    if !changed.is_empty() {
        return Err(format!(
            "workflow_yaml changes the pinned {}; pins are applied when a task is created, so create a new task instead",
            changed.join(", ")
        ));
    }
    let tmux_first = wf.steps.first().is_some_and(|s| cfg.step_is_tmux(&wf, s));
    if task.input.is_empty() && task.checkout_branch.is_empty() && !tmux_first {
        return Err(format!(
            "task #{id} has no input and this workflow's first step is not tmux; set the input in an earlier call"
        ));
    }
    let store_err = |e: StoreError| format!("failed to store workflow: {e}");
    let snapshot = with_includes(wf, cfg.prompt_dirs.clone()).await.snapshot().map_err(|e| format!("failed to store workflow: {e}"))?;
    let version = store.save_workflow_version(snapshot).await.map_err(store_err)?;
    let replaced = store
        .replace_dynamic_workflow(id, yaml.to_owned(), version, ReplaceGuard::NotStarted)
        .await
        .map_err(store_err)?;
    if !replaced {
        return Err(format!("task #{id} started or changed while being edited; its workflow was not changed"));
    }
    let task = store
        .get_task(id)
        .await
        .map_err(|e| format!("failed to load task: {e}"))?;
    Ok((task_info_with_project(store, &task).await, warnings))
}

/// Reshapes the steps after the frozen prefix of a started task. The write re-checks the
/// status and cursor read here, so a task that moved meanwhile rejects the edit.
async fn replace_started(
    store: &Store,
    task: &store::Task,
    cfg: &config::Config,
    stored: &str,
    yaml: &str,
    wf: &Workflow,
    used: &std::collections::BTreeSet<String>,
) -> Result<(), String> {
    let id = task.id;
    let prior = config::submitted::compile_submitted(cfg, stored, "dynamic").map_err(|issues| {
        format!(
            "task #{id}'s stored workflow no longer validates, so an edit cannot be compared with it: {}",
            config::submitted::invalid_message(&issues)
        )
    })?;
    let at_gate = matches!(task.status, Status::AwaitingApproval | Status::Tmux);
    let step_index = usize::try_from(task.step_index).unwrap_or(0);
    if !at_gate && step_index >= prior.steps.len() {
        return Err(format!("task #{id} has finished all its steps; an edited workflow would never run"));
    }
    // At a gate the cursor is past the step owning the pause.
    let anchor = if at_gate { step_index.saturating_sub(1) } else { step_index };
    let frozen_end = prior.frozen_through(anchor);
    let issues = config::submitted::frozen_edit_issues(stored, yaml, wf, frozen_end, used);
    if !issues.is_empty() {
        return Err(config::submitted::invalid_message(&issues));
    }
    let store_err = |e: StoreError| format!("failed to store workflow: {e}");
    let snapshot = with_includes(wf.clone(), cfg.prompt_dirs.clone())
        .await
        .snapshot()
        .map_err(|e| format!("failed to store workflow: {e}"))?;
    let version = store.save_workflow_version(snapshot).await.map_err(store_err)?;
    let guard = ReplaceGuard::Started {
        status: task.status.as_str().to_owned(),
        step_index: task.step_index,
        current_step: task.current_step.clone(),
    };
    let replaced = store
        .replace_dynamic_workflow(id, yaml.to_owned(), version, guard)
        .await
        .map_err(store_err)?;
    if !replaced {
        return Err(format!(
            "task #{id} advanced or changed while being edited; its workflow was not changed; re-read it and resubmit"
        ));
    }
    Ok(())
}

/// Refreshes the copy of a started task's definition beside its logs,
/// best effort.
async fn write_copy(project_path: &str, id: i64, yaml: &str) {
    let dir = domain::instance::repo_logs_dir(std::path::Path::new(project_path)).join(id.to_string());
    if tokio::fs::create_dir_all(&dir).await.is_ok() {
        let _written = tokio::fs::write(dir.join("workflow.yml"), yaml).await;
    }
}

/// `get_dynamic_workflow`: the stored text of a task's own definition.
pub(crate) async fn get(store: &Store, task_id: i64) -> Result<String, String> {
    match store.dynamic_workflow(task_id).await {
        Ok(Some(yaml)) => Ok(yaml),
        Ok(None) => Err(format!("task #{task_id} has no dynamic workflow")),
        Err(e) => Err(format!("failed to read dynamic workflow: {e}")),
    }
}

/// The pins that differ between two definitions, in this order: input,
/// branch, checkout, target, worktree, workdir. `input`
/// compares trimmed and `workdir` cleaned.
fn changed_pins(old: Option<&Workflow>, new: &Workflow) -> Vec<&'static str> {
    let empty = config::Pins::default();
    let (a, b) = (old.map_or(&empty, |w| &w.pins), &new.pins);
    [
        ("input", a.input.trim() != b.input.trim()),
        ("branch", a.branch != b.branch),
        ("checkout", a.checkout != b.checkout),
        ("target", a.target != b.target),
        ("worktree", a.worktree != b.worktree),
        ("workdir", crate::tasks::clean_workdir(&a.workdir) != crate::tasks::clean_workdir(&b.workdir)),
    ]
    .into_iter()
    .filter_map(|(name, differs)| differs.then_some(name))
    .collect()
}
