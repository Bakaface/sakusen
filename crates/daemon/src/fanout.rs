//! Published items and fanout children.

use crate::log::Log;
use crate::tasks::{Refine, create, post_create};
use domain::fanout::{Item, normalize};
use domain::text::quote;
use domain::instance::Env;
use proto::{CreateTaskRequest, PublishedItem};
use store::{FanoutOrigin, Store};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// An item as clients see it.
pub(crate) fn item_info(it: Item) -> PublishedItem {
    PublishedItem { slug: it.slug, title: it.title, input: it.input, needs: it.needs }
}

/// Stores the list a running source step publishes, replacing its earlier
/// one, and returns it normalized.
pub(crate) async fn publish(store: &Store, env: &Env, task_id: i64, step_name: &str, items: Vec<PublishedItem>) -> Result<Vec<PublishedItem>, String> {
    if task_id <= 0 {
        return Err("task_id is required".to_owned());
    }
    if step_name.trim().is_empty() {
        return Err("step_name is required".to_owned());
    }
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task #{task_id}: {e}"))?;
    if items.is_empty() {
        return Err("publish_items: items list is empty".to_owned());
    }
    let items = normalize(
        items
            .into_iter()
            .map(|p| Item { slug: p.slug, title: p.title, input: p.input, needs: p.needs })
            .collect(),
    )?;
    // A workflow that no longer resolves is checked against the default one.
    let (cfg, workflow) = crate::steps::config_and_workflow(store, env, &task).await;
    let workflow = workflow
        .or_else(|| cfg.workflow(""))
        .unwrap_or_else(config::Workflow::builtin);
    if !workflow.is_fanout_source(step_name) {
        return Err(format!(
            "step {} in workflow {} is not a fanout source: no fanout step names it in its from field",
            quote(step_name),
            quote(&workflow.name)
        ));
    }
    let rows = store
        .step_rows(task_id)
        .await
        .map_err(|e| format!("failed to read steps of task #{task_id}: {e}"))?;
    match rows.get(step_name) {
        None => return Err(format!("step {} is not running (not started)", quote(step_name))),
        Some(row) if row.status != "running" => {
            return Err(format!("step {} is not running (status: {})", quote(step_name), row.status));
        }
        Some(_) => {}
    }
    store
        .publish_items(task_id, step_name.to_owned(), items.clone())
        .await
        .map_err(|e| format!("failed to store published items: {e}"))?;
    Ok(items.into_iter().map(item_info).collect())
}

/// What the spawner reaches.
#[derive(Clone)]
pub(crate) struct Host {
    pub(crate) store: Store,
    pub(crate) env: Env,
    pub(crate) log: Log,
    pub(crate) tracker: TaskTracker,
    pub(crate) cancel: CancellationToken,
}

/// Creates fanout children through the ordinary create path, so they get
/// its validation, blocker wiring and post-create work.
pub(crate) fn spawner(host: Host) -> engine::Spawner {
    std::sync::Arc::new(move |spec: engine::ChildSpec| {
        let host = host.clone();
        Box::pin(async move { spawn(host, spec).await })
    })
}

async fn spawn(host: Host, spec: engine::ChildSpec) -> Result<i64, String> {
    let parent = host.store.get_task(spec.parent_id).await.map_err(|e| e.to_string())?;
    let project = host
        .store
        .get_project(parent.project_id)
        .await
        .map_err(|e| format!("failed to resolve parent project: {e}"))?;
    let req = CreateTaskRequest {
        title: spec.title,
        slug: spec.item.clone(),
        input: spec.input,
        workflow: spec.workflow,
        priority: spec.priority,
        target_branch: spec.target_branch,
        project_path: project.path,
        // A fan-out child takes its parent's track, by ID.
        track: parent.track_id.map_or_else(|| "none".to_owned(), |id| id.to_string()),
        blocked_by: spec.blocked_by,
        ..CreateTaskRequest::default()
    };
    let origin = FanoutOrigin { parent_id: spec.parent_id, step: spec.step, item: spec.item.clone() };
    let child = create(&host.store, &host.env, &host.log, req, Some(origin)).await?;
    let refine = Refine { task_id: child.id, title_given: true, slug: spec.item, tmux_direct: false };
    let (store, env, log, cancel) = (host.store.clone(), host.env.clone(), host.log.clone(), host.cancel.child_token());
    host.tracker.spawn(async move {
        if let Err(e) = post_create(&store, &env, &log, refine, cancel).await {
            log.line(&format!("daemon: follow-up failed: {e}"));
        }
    });
    Ok(child.id)
}
