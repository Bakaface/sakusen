//! Routines: reconciling `routines:` into stored records, the scheduler
//! pass, and the name-addressed requests.

use crate::handlers::{FollowUp, Handlers};
use config::Config;
use config::file::RoutineBody;
use domain::text::quote;
use domain::task::Status;
use jiff::Timestamp;
use proto::{CreateTaskRequest, RoutineInfo, TaskInfo};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use store::{DeclaredRoutine, Project, Routine};
use tokio_util::sync::CancellationToken;

/// The fixed scheduler interval.
const TICK: Duration = Duration::from_secs(30);

/// Loads the project's configuration off the runtime.
async fn load_config(h: &Handlers, project: &Project) -> Result<Config, String> {
    let (env, dir) = (h.env.clone(), PathBuf::from(&project.path));
    tokio::task::spawn_blocking(move || config::load(&env, &dir))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

fn log_prefix(project: &Project) -> String {
    format!("[{}] ", project.name)
}

/// Reconciles the project's declared routines into the store and returns
/// the configuration they came from. A load failure changes nothing.
async fn reconcile(h: &Handlers, project: &Project) -> Result<Config, String> {
    let cfg = load_config(h, project).await?;
    let now = Timestamp::now();
    let mut keep = Vec::new();
    for r in &cfg.routines {
        keep.push(r.name.clone());
        let next_fire_at = if r.cadence.is_empty() {
            None
        } else {
            match config::cadence::parse(&r.cadence) {
                Ok(c) => c.next_after(now),
                Err(e) => {
                    h.log.line(&format!("{}routine {}: invalid cadence: {e}", log_prefix(project), quote(&r.name)));
                    continue;
                }
            }
        };
        let declared = DeclaredRoutine {
            name: r.name.clone(),
            cadence: r.cadence.clone(),
            workflow: r.workflow.clone(),
            input: r.input.clone(),
            priority: r.priority.clone(),
            paused: r.paused,
            after: r.after.clone(),
            next_fire_at,
        };
        if let Err(e) = h.store.upsert_routine(project.id, declared).await {
            h.log.line(&format!("{}routine {}: failed to store: {e}", log_prefix(project), quote(&r.name)));
        }
    }
    match h.store.soft_delete_routines(project.id, keep).await {
        Ok(removed) => {
            for name in removed {
                h.log.line(&format!("{}routine {} removed from .sakusen.yml", log_prefix(project), quote(&name)));
            }
        }
        Err(e) => h.log.line(&format!("{}failed to remove undeclared routines: {e}", log_prefix(project))),
    }
    Ok(cfg)
}

fn declared<'a>(cfg: &'a Config, name: &str) -> Option<&'a RoutineBody> {
    cfg.routines.iter().find(|r| r.name == name)
}

/// The wire form; description and the input requirement come from the
/// current configuration when it declares the routine.
fn info(r: &Routine, cfg: Option<&Config>) -> RoutineInfo {
    let body = cfg.and_then(|c| declared(c, &r.name).map(|b| (c, b)));
    let requires_input = body
        .and_then(|(c, b)| c.workflow(&b.workflow).map(|wf| config::routines::requires_input(b, &wf)))
        .unwrap_or(false);
    RoutineInfo {
        id: r.id,
        name: r.name.clone(),
        description: body.map(|(_, b)| b.description.clone()).unwrap_or_default(),
        workflow: r.workflow.clone(),
        cadence: r.cadence.clone(),
        after: r.after.clone(),
        input: r.input.clone(),
        priority: r.priority.clone(),
        requires_input,
        paused: r.paused,
        next_fire_at: if r.cadence.is_empty() { None } else { r.next_fire_at },
        last_fired_at: r.last_fired_at,
        last_task_id: r.last_task_id,
    }
}

/// `list_periodics`.
pub(crate) async fn list(h: &Handlers, project_id: i64, project_path: &str) -> Result<Vec<RoutineInfo>, String> {
    let project = if project_id > 0 {
        h.store
            .get_project(project_id)
            .await
            .map_err(|e| format!("failed to resolve project: {e}"))?
    } else {
        let path = project_path.trim();
        if path.is_empty() {
            return Err("project_path or project_id is required".to_owned());
        }
        h.store
            .get_or_create_project(PathBuf::from(path))
            .await
            .map_err(|e| format!("failed to resolve project: {e}"))?
    };
    let cfg = reconcile(h, &project)
        .await
        .map_err(|e| format!("failed to load project config: {e}"))?;
    let routines = h
        .store
        .list_routines(project.id)
        .await
        .map_err(|e| format!("failed to list routines: {e}"))?;
    Ok(routines.iter().map(|r| info(r, Some(&cfg))).collect())
}

/// A routine addressed by project path and name, after reconciling the
/// project; removed routines are found too.
async fn by_name(h: &Handlers, project_path: &str, name: &str) -> Result<(Project, Option<Config>, Routine), String> {
    let path = project_path.trim();
    if path.is_empty() {
        return Err("project_path is required".to_owned());
    }
    if name.is_empty() {
        return Err("routine name is required".to_owned());
    }
    let project = h
        .store
        .get_or_create_project(PathBuf::from(path))
        .await
        .map_err(|e| format!("failed to resolve project: {e}"))?;
    let cfg = match reconcile(h, &project).await {
        Ok(cfg) => Some(cfg),
        Err(e) => {
            h.log.line(&format!("{}failed to reconcile routines: {e}", log_prefix(&project)));
            None
        }
    };
    match h.store.routine_by_name(project.id, name.to_owned()).await {
        Ok(Some(r)) => Ok((project, cfg, r)),
        Ok(None) => Err(format!(
            "no routine {} in {} (check the `routines:` list in .sakusen.yml)",
            quote(name),
            project.path
        )),
        Err(e) => Err(format!("failed to get routine: {e}")),
    }
}

/// `get_periodic`.
pub(crate) async fn get(h: &Handlers, project_path: &str, name: &str) -> Result<RoutineInfo, String> {
    let (_, cfg, r) = by_name(h, project_path, name).await?;
    Ok(info(&r, cfg.as_ref()))
}

/// `set_periodic_paused`.
pub(crate) async fn set_paused(h: &Handlers, project_path: &str, name: &str, paused: bool) -> Result<RoutineInfo, String> {
    let (_, cfg, r) = by_name(h, project_path, name).await?;
    if r.cadence.is_empty() && r.after.is_empty() {
        return Err(format!("routine {} has no cadence or after trigger; nothing to pause", quote(name)));
    }
    let r = h
        .store
        .set_routine_paused(r.id, paused)
        .await
        .map_err(|e| format!("failed to update routine: {e}"))?;
    Ok(info(&r, cfg.as_ref()))
}

/// `list_periodic_runs`.
pub(crate) async fn runs(h: &Handlers, project_path: &str, name: &str) -> Result<Vec<TaskInfo>, String> {
    let (_, _, r) = by_name(h, project_path, name).await?;
    let tasks = h
        .store
        .routine_runs(r.id)
        .await
        .map_err(|e| format!("failed to list routine runs: {e}"))?;
    let mut infos = Vec::with_capacity(tasks.len());
    for t in &tasks {
        infos.push(crate::tasks::task_info_with_project(&h.store, t).await);
    }
    Ok(infos)
}

/// `fire_periodic_now`: one task now, schedule untouched.
pub(crate) async fn fire_now(h: &Handlers, project_path: &str, name: &str, input: &str) -> Result<TaskInfo, String> {
    let (project, _, r) = by_name(h, project_path, name).await?;
    if r.deleted {
        return Err(format!(
            "routine {} was removed from .sakusen.yml; re-add it before running",
            quote(name)
        ));
    }
    fire(h, &project, &r, input)
        .await
        .map_err(|e| format!("routine {}: {e}", quote(name)))
}

/// RFC 3339 to the second in the local zone: `Z` for UTC, else `±hh:mm`.
fn local_rfc3339(t: Timestamp) -> String {
    let z = t.to_zoned(jiff::tz::TimeZone::system());
    if z.offset().seconds() == 0 {
        z.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
    } else {
        z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
    }
}

/// Creates the task of one fire through the ordinary create path, against
/// the current configuration.
async fn fire(h: &Handlers, project: &Project, r: &Routine, input: &str) -> Result<TaskInfo, String> {
    let cfg = load_config(h, project)
        .await
        .map_err(|e| format!("failed to load config for {}: {e}", project.path))?;
    let body = declared(&cfg, &r.name).ok_or_else(|| "no longer declared under routines: in .sakusen.yml".to_owned())?;
    let wf = cfg
        .workflow(&body.workflow)
        .ok_or_else(|| format!("references unknown workflow {}", quote(&body.workflow)))?;
    if input.is_empty() && config::routines::requires_input(body, &wf) {
        return Err(format!("routine {} requires an input argument", quote(&body.name)));
    }
    let pins = config::routines::effective_pins(body, &wf);
    let req = CreateTaskRequest {
        title: format!("{} @ {}", body.name, local_rfc3339(Timestamp::now())),
        input: if input.is_empty() { pins.input } else { input.to_owned() },
        workflow: body.workflow.clone(),
        priority: body.priority.clone(),
        project_path: project.path.clone(),
        worktree: pins.worktree,
        workdir: pins.workdir,
        branch_name: pins.branch,
        checkout_branch: pins.checkout,
        target_branch: pins.target,
        ..CreateTaskRequest::default()
    };
    let task = crate::tasks::create_with(&h.store, &h.env, &h.log, req, None, Some(r.id)).await?;
    if let Err(e) = h.store.set_routine_last_task(r.id, task.id).await {
        h.log.line(&format!("{}routine {}: failed to record last task #{}: {e}", log_prefix(project), quote(&r.name), task.id));
    }
    let refine = crate::tasks::Refine { task_id: task.id, title_given: true, slug: String::new(), tmux_direct: false };
    if let Err(e) = h.follow_up(FollowUp::PostCreate(refine)).await {
        h.log.line(&format!("daemon: follow-up failed: {e}"));
    }
    h.log.line(&format!("{}routine {}: fired task #{} (workflow {})", log_prefix(project), quote(&r.name), task.id, quote(&r.workflow)));
    Ok(task)
}

/// An automatic fire: skipped while the routine's latest task is still
/// active; failures are only logged.
async fn fire_automatic(h: &Handlers, r: &Routine) {
    let Ok(project) = h.store.get_project(r.project_id).await else {
        return;
    };
    if let Some(last) = r.last_task_id
        && let Ok(t) = h.store.get_task(last).await
        && !t.status.is_terminal()
    {
        h.log.line(&format!("{}routine {}: previous run #{last} still {}, skipping", log_prefix(&project), quote(&r.name), t.status));
        return;
    }
    if let Err(e) = fire(h, &project, r, "").await {
        h.log.line(&format!("{}routine {}: skipped: {e}", log_prefix(&project), quote(&r.name)));
    }
}

/// Reconciles every registered project once per canonical directory; the
/// aliases lose their live routines.
async fn reconcile_all(h: &Handlers) {
    let projects = match h.store.list_projects().await {
        Ok(p) => p,
        Err(e) => {
            h.log.line(&format!("routines: failed to list projects: {e}"));
            return;
        }
    };
    let mut by_dir: BTreeMap<PathBuf, Vec<Project>> = BTreeMap::new();
    for p in projects {
        let path = PathBuf::from(&p.path);
        let canonical = tokio::task::spawn_blocking(move || std::fs::canonicalize(&path).unwrap_or(path))
            .await
            .unwrap_or_else(|_| PathBuf::from(&p.path));
        by_dir.entry(canonical).or_default().push(p);
    }
    for (dir, mut group) in by_dir {
        // The stored-canonical path wins, else the lowest ID.
        group.sort_by_key(|p| (std::path::Path::new(&p.path) != dir.as_path(), p.id));
        let mut group = group.into_iter();
        let Some(winner) = group.next() else { continue };
        for alias in group {
            if let Err(e) = h.store.soft_delete_routines(alias.id, Vec::new()).await {
                h.log.line(&format!("{}failed to retire alias routines: {e}", log_prefix(&alias)));
            }
        }
        if let Err(e) = reconcile(h, &winner).await {
            h.log.line(&format!("{}routines not reconciled: {e}", log_prefix(&winner)));
        }
    }
}

/// Fires due cadence routines, earliest first.
async fn fire_due(h: &Handlers) {
    let now = Timestamp::now();
    let due = match h.store.due_routines(now).await {
        Ok(due) => due,
        Err(e) => {
            h.log.line(&format!("routines: failed to list due routines: {e}"));
            return;
        }
    };
    for r in due {
        let Some(next) = config::cadence::parse(&r.cadence).ok().and_then(|c| c.next_after(now)) else {
            continue;
        };
        match h.store.claim_routine_fire(r.id, now, next).await {
            Ok(true) => fire_automatic(h, &r).await,
            Ok(false) => {}
            Err(e) => h.log.line(&format!("routine {}: failed to claim: {e}", quote(&r.name))),
        }
    }
}

/// Fires `after` routines for each upstream run that ended since they last
/// looked, oldest first. Every run is consumed once, even one
/// superseded as the upstream's latest before a pass saw it;
/// an unfinished run holds back the runs after it.
async fn fire_after(h: &Handlers) {
    let routines = match h.store.after_routines().await {
        Ok(r) => r,
        Err(e) => {
            h.log.line(&format!("routines: failed to list after routines: {e}"));
            return;
        }
    };
    for r in routines {
        let upstream = match h.store.routine_by_name(r.project_id, r.after.clone()).await {
            Ok(Some(u)) if !u.deleted => u,
            _ => {
                h.log.line(&format!("routine {}: upstream routine {} not found, skipping", quote(&r.name), quote(&r.after)));
                continue;
            }
        };
        if upstream.last_task_id.is_some() && r.after_last_task_id == upstream.last_task_id {
            continue;
        }
        let runs = match h.store.routine_runs(upstream.id).await {
            Ok(runs) => runs,
            Err(e) => {
                h.log.line(&format!("routine {}: failed to list upstream runs: {e}", quote(&r.name)));
                continue;
            }
        };
        let mut seen = r.after_last_task_id;
        let start = r.after_last_task_id;
        // Newest first from the store; consume oldest first.
        for run in runs.iter().rev().filter(|t| start.is_none_or(|s| t.id > s)) {
            if !run.status.is_terminal() {
                break;
            }
            let fires = run.status == Status::Completed;
            match h.store.claim_after_fire(r.id, seen, run.id, fires).await {
                Ok(true) => seen = Some(run.id),
                Ok(false) => break,
                Err(e) => {
                    h.log.line(&format!("routine {}: failed to claim: {e}", quote(&r.name)));
                    break;
                }
            }
            if !fires {
                h.log.line(&format!(
                    "routine {}: upstream run #{} ended {}, not firing",
                    quote(&r.name),
                    run.id,
                    run.status
                ));
                continue;
            }
            // Re-read, so the overlap check sees a run fired earlier in
            // this pass.
            match h.store.routine_by_name(r.project_id, r.name.clone()).await {
                Ok(Some(current)) => fire_automatic(h, &current).await,
                _ => fire_automatic(h, &r).await,
            }
        }
    }
}

/// One scheduler pass: reconcile, then due routines, then `after` ones.
async fn pass(h: &Handlers) {
    reconcile_all(h).await;
    fire_due(h).await;
    fire_after(h).await;
}

/// Runs a pass now, the startup catch-up, then one every
/// 30 seconds until `cancel` fires.
pub(crate) async fn run(h: Handlers, cancel: CancellationToken) {
    pass(&h).await;
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            _ = tick.tick() => pass(&h).await,
        }
    }
}
