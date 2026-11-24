//! The daemon's verify fix host: reuses a project's open fix task, appending
//! the new failure to its input, or creates one through the ordinary create
//! path, marked with the merged task's id.

use crate::fanout::Host;
use crate::tasks::{Refine, create, post_create};
use engine::{VerifyFixHost, VerifyFixOutcome, VerifyFixRequest};
use proto::CreateTaskRequest;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// One request and where its outcome goes.
type Job = (VerifyFixRequest, oneshot::Sender<VerifyFixOutcome>);

/// The host: an actor serving one request at a time, so concurrent
/// failures in a project create one fix task.
pub(crate) fn host(host: Host) -> VerifyFixHost {
    let (tx, mut rx) = mpsc::channel::<Job>(16);
    let cancel = host.cancel.clone();
    let actor = host.clone();
    host.tracker.spawn(async move {
        loop {
            let (req, reply) = tokio::select! {
                () = cancel.cancelled() => return,
                job = rx.recv() => match job {
                    Some(job) => job,
                    None => return,
                },
            };
            // The asker may have gone; nothing to do then.
            let _sent = reply.send(ensure(&actor, req).await);
        }
    });
    Arc::new(move |req: VerifyFixRequest| {
        let tx = tx.clone();
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            if tx.send((req, reply)).await.is_err() {
                return failed(0, false, "daemon is shutting down".to_owned());
            }
            rx.await
                .unwrap_or_else(|_| failed(0, false, "daemon is shutting down".to_owned()))
        })
    })
}

fn failed(id: i64, created: bool, error: String) -> VerifyFixOutcome {
    VerifyFixOutcome { id, created, error: Some(error) }
}

async fn ensure(host: &Host, req: VerifyFixRequest) -> VerifyFixOutcome {
    let store = &host.store;
    match store.open_verify_fix_task(req.project_id).await {
        Err(e) => return failed(0, false, format!("failed to look up open fix task: {e}")),
        Ok(Some(open)) => {
            if !req.dedupe_key.is_empty() && open.input.contains(&req.dedupe_key) {
                return VerifyFixOutcome { id: open.id, created: false, error: None };
            }
            if let Err(e) = store.append_task_input(open.id, req.addendum).await {
                return failed(open.id, false, format!("failed to append to fix task #{}: {e}", open.id));
            }
            return VerifyFixOutcome { id: open.id, created: false, error: None };
        }
        Ok(None) => {}
    }
    let project = match store.get_project(req.project_id).await {
        Ok(p) => p,
        Err(e) => return failed(0, false, format!("failed to resolve project: {e}")),
    };
    let create_req = CreateTaskRequest {
        title: req.title,
        input: req.input,
        workflow: req.workflow,
        priority: req.priority,
        project_path: project.path,
        target_branch: req.target_branch,
        track: "none".to_owned(),
        ..CreateTaskRequest::default()
    };
    let child = match create(store, &host.env, &host.log, create_req, None).await {
        Ok(child) => child,
        Err(e) => return failed(0, false, e),
    };
    // Marked before post-create makes it claimable. A failure still starts
    // the task, unmarked, so it is not left in `init`.
    let marked = store.set_verify_fix_for(child.id, req.merged_id).await;
    let refine = Refine { task_id: child.id, title_given: true, slug: String::new(), tmux_direct: false };
    let (store2, env, log, cancel) = (store.clone(), host.env.clone(), host.log.clone(), host.cancel.child_token());
    host.tracker.spawn(async move {
        if let Err(e) = post_create(&store2, &env, &log, refine, cancel).await {
            log.line(&format!("daemon: follow-up failed: {e}"));
        }
    });
    if let Err(e) = marked {
        return failed(child.id, true, format!("created task #{} but failed to mark it as a fix task: {e}", child.id));
    }
    host.log
        .line(&format!("Task #{}: verify failed; spawned fix task #{}", req.merged_id, child.id));
    VerifyFixOutcome { id: child.id, created: true, error: None }
}
