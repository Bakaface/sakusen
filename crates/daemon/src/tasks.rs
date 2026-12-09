//! Task requests: create, get and list.

use crate::messages;
use domain::text::quote;
use domain::instance::Env;
use domain::task::{Priority, Status, sanitize_title, slugify};
use jiff::Timestamp;
use proto::{CreateTaskRequest, TaskInfo};
use std::path::{Path, PathBuf};
use store::{NewTask, Project, Store, Task, TaskFilter};
use tokio_util::sync::CancellationToken;

/// The task record as clients see it. `project` adds the
/// project name and path when known.
pub fn task_info(t: &Task, project: Option<&Project>) -> TaskInfo {
    // A tmux task with no workflow is a human step; workflow steps are not
    // resolved yet, so any other tmux task reads as running.
    let step_human = t.status == Status::Tmux && t.workflow.is_empty();
    let effective_status = match t.status {
        Status::Tmux if step_human => Status::AwaitingApproval,
        Status::Tmux => Status::Running,
        other => other,
    };
    TaskInfo {
        id: t.id,
        project_id: t.project_id,
        project_name: project.map(|p| p.name.clone()).unwrap_or_default(),
        project_path: project.map(|p| p.path.clone()).unwrap_or_default(),
        title: t.title.clone(),
        input: t.input.clone(),
        slug: t.slug.clone(),
        workflow: t.workflow.clone(),
        workflow_overlay: t.workflow_overlay.clone(),
        step_context: t.step_context.clone(),
        track_id: t.track_id,
        track: String::new(),
        status: t.status.as_str().to_owned(),
        effective_status: effective_status.as_str().to_owned(),
        priority: t.priority.clone(),
        step_index: t.step_index,
        current_step: t.current_step.clone(),
        loop_iteration: t.loop_iteration,
        branch_name: t.branch_name.clone(),
        branch: t.branch.clone(),
        target_branch: t.target_branch.clone(),
        checkout_branch: t.checkout_branch.clone(),
        worktree: t.worktree,
        worktree_path: t.worktree_path.clone(),
        worktree_detached: t.worktree_detached,
        workdir: t.workdir.clone(),
        error_message: t.error_message.clone(),
        stranded_reason: String::new(),
        summary: t.summary.clone(),
        images: t.images.clone(),
        commits: t.commits.clone(),
        blocked_by: t.blocked_by.clone(),
        waits_on: t.waits_on.clone(),
        follow_up_of: t.follow_up_of,
        created_at: t.created_at,
        started_at: t.started_at,
        completed_at: t.completed_at,
        not_before: t.not_before,
        tmux_activity: if t.status == Status::Tmux { t.tmux_activity.clone() } else { String::new() },
        step_attempts: t.step_attempts,
        last_failure_class: t.last_failure_class.clone(),
        verify_note: t.verify_note.clone(),
        verify_fix_for: t.verify_fix_for,
        workdir_held_by: 0,
        step_human,
        branch_status: Default::default(),
        branch_worktrees: Default::default(),
        latest_chat: None,
        periodic_id: t.periodic_id,
        hibernated_at: t.hibernated_at,
        published_items: Default::default(),
        fanout_children: Vec::new(),
        fanout_parent: t.fanout_origin.as_ref().map(|o| proto::FanoutParentInfo {
            task_id: o.parent_id,
            step: o.step.clone(),
            item: o.item.clone(),
        }),
    }
}

/// [`task_info`] with the task's project looked up.
pub async fn task_info_with_project(store: &Store, t: &Task) -> TaskInfo {
    let project = store.get_project(t.project_id).await.ok();
    let mut info = task_info(t, project.as_ref());
    if let Some(track_id) = t.track_id {
        info.track = store.get_track(track_id).await.map(|tr| tr.slug).unwrap_or_default();
    }
    if let Some(workflow) = stored_workflow(store, t).await {
        // A paused tmux task's step is the one before the cursor; it gives
        // the step's name and whether it is human.
        if t.status == Status::Tmux
            && let Some(step) = usize::try_from(t.step_index - 1).ok().and_then(|i| workflow.steps.get(i))
        {
            info.step_human = step.human;
            if info.current_step.is_empty() {
                info.current_step.clone_from(&step.name);
            }
            let effective = if step.human { Status::AwaitingApproval } else { Status::Running };
            info.effective_status = effective.as_str().to_owned();
        }
        info.branch_status = branch_status(store, t, &workflow).await;
        info.branch_worktrees = branch_worktrees(t, &workflow).await;
    }
    info.stranded_reason = stranded_reason(store, t).await;
    info.latest_chat = store
        .latest_tmux_chat(t.id, None)
        .await
        .ok()
        .flatten()
        .map(|c| proto::ChatInfo {
            session_id: c.session_id,
            tmux_session_name: String::new(),
            step_name: c.step,
        });
    info
}

/// Why a `pending` task waits on direct blockers in `merge-failed`, or `""`.
/// Recomputed on every read, so it follows the blockers.
async fn stranded_reason(store: &Store, t: &Task) -> String {
    if t.status != Status::Pending {
        return String::new();
    }
    let mut ids = Vec::new();
    for &id in &t.blocked_by {
        if store.get_task(id).await.is_ok_and(|b| b.status == Status::MergeFailed) {
            ids.push(id);
        }
    }
    ids.sort_unstable();
    messages::stranded_reason(&ids)
}

/// The workflow definition the task stores, if any.
async fn stored_workflow(store: &Store, t: &Task) -> Option<config::Workflow> {
    let text = store.workflow_version(t.workflow_version?).await.ok()?;
    config::Workflow::from_snapshot(&text).ok()
}

/// Each isolated branch's worktree and whether it exists on disk.
async fn branch_worktrees(
    t: &Task,
    workflow: &config::Workflow,
) -> std::collections::BTreeMap<String, proto::BranchWorktreeInfo> {
    let mut out = std::collections::BTreeMap::new();
    for (name, path, git_branch) in engine::isolated_branch_worktrees(workflow, t) {
        let provisioned = tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_dir());
        let state = if provisioned { "provisioned" } else { "missing" };
        out.insert(
            name,
            proto::BranchWorktreeInfo {
                path,
                git_branch,
                state: state.to_owned(),
            },
        );
    }
    out
}

/// Each parallel branch of the task's stored workflow with its record
/// status, `pending` without one; empty without a group.
async fn branch_status(
    store: &Store,
    t: &Task,
    workflow: &config::Workflow,
) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let branches: Vec<String> = workflow.steps.iter().flat_map(config::Step::branch_names).collect();
    if branches.is_empty() {
        return out;
    }
    let Ok(rows) = store.step_rows(t.id).await else {
        return out;
    };
    for name in branches {
        let status = rows.get(&name).map_or_else(|| "pending".to_owned(), |r| r.status.clone());
        out.insert(name, status);
    }
    out
}

pub(crate) async fn get(store: &Store, task_id: i64) -> Result<TaskInfo, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_get_task(&e.to_string()))?;
    let mut info = task_info_with_project(store, &task).await;
    // The published items and fanout children are only on a single task's record; a failed read leaves them out.
    info.published_items = store
        .all_published_items(task_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(step, items)| (step, items.into_iter().map(crate::fanout::item_info).collect()))
        .collect();
    info.fanout_children = store
        .fanout_children(task_id, None)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|c| {
            let origin = c.fanout_origin.as_ref()?;
            Some(proto::FanoutChildInfo {
                step: origin.step.clone(),
                slug: origin.item.clone(),
                task_id: c.id,
                status: c.status.as_str().to_owned(),
                attempts: c.fanout_attempts,
            })
        })
        .collect();
    Ok(info)
}

pub(crate) async fn list(store: &Store, project_id: i64, project_name: String) -> Result<Vec<TaskInfo>, String> {
    let filter = if project_id > 0 {
        TaskFilter::Project(project_id)
    } else if !project_name.is_empty() {
        TaskFilter::ProjectName(project_name)
    } else {
        TaskFilter::All
    };
    let tasks = store
        .list_tasks(filter)
        .await
        .map_err(|e| messages::failed_to_get_tasks(&e.to_string()))?;
    let mut infos = Vec::with_capacity(tasks.len());
    for t in &tasks {
        infos.push(task_info_with_project(store, t).await);
    }
    Ok(infos)
}

/// A worktree task with no target of its own reads its project's
/// `git.base_branch`. A project whose configuration cannot
/// be loaded leaves the field empty. The daemon's replies and the
/// daemon-down CLI path share it, so both emit the same record.
pub async fn fill_inherited_target(env: &Env, tasks: &mut [TaskInfo]) {
    fill_from_config(env, None, tasks, false).await;
}

/// The daemon's replies: [`fill_inherited_target`], and a paused tmux
/// task's step read from the project's current configuration, so editing
/// a step's `human` flag shows in `step_human` and `effective_status`.
pub(crate) async fn fill_config_fields(env: &Env, cache: &engine::config_cache::ConfigCache, tasks: &mut [TaskInfo]) {
    fill_from_config(env, Some(cache), tasks, true).await;
}

async fn fill_from_config(
    env: &Env,
    cache: Option<&engine::config_cache::ConfigCache>,
    tasks: &mut [TaskInfo],
    paused_steps: bool,
) {
    let mut configs: std::collections::BTreeMap<String, Option<config::Config>> = std::collections::BTreeMap::new();
    for t in tasks.iter_mut() {
        let wants_target = t.target_branch.is_empty() && t.worktree;
        // An overlaid task's steps differ from the live workflow's, so its
        // step stays the one read from its stored definition.
        let wants_step = paused_steps
            && t.status == Status::Tmux.as_str()
            && !t.workflow.is_empty()
            && t.workflow_overlay.is_empty();
        if (!wants_target && !wants_step) || t.project_path.is_empty() {
            continue;
        }
        if !configs.contains_key(&t.project_path) {
            let dir = PathBuf::from(&t.project_path);
            let cfg = match cache {
                Some(cache) => match cache.load(env, &dir, config::Mode::Load).await {
                    Ok(Ok(cfg)) => Some((*cfg).clone()),
                    _ => None,
                },
                None => project_config(env, dir).await,
            };
            configs.insert(t.project_path.clone(), cfg);
        }
        let Some(Some(cfg)) = configs.get(&t.project_path) else {
            continue;
        };
        if wants_target {
            t.target_branch.clone_from(&cfg.base_branch);
        }
        if wants_step
            && let Some(step) = cfg.workflow(&t.workflow).and_then(|wf| {
                let i = usize::try_from(t.step_index - 1).ok()?;
                wf.steps.get(i).cloned()
            })
        {
            t.step_human = step.human;
            if t.current_step.is_empty() {
                t.current_step = step.name;
            }
            let effective = if step.human { Status::AwaitingApproval } else { Status::Running };
            t.effective_status = effective.as_str().to_owned();
        }
    }
}

/// The project's configuration, or `None` when it cannot be loaded. File
/// reads run off the async runtime because they block on file I/O.
pub(crate) async fn project_config(env: &Env, dir: PathBuf) -> Option<config::Config> {
    load_project_config(env, dir).await.ok()
}

/// [`project_config`] with the load error.
pub(crate) async fn load_project_config(env: &Env, dir: PathBuf) -> Result<config::Config, String> {
    let env = env.clone();
    match tokio::task::spawn_blocking(move || config::load(&env, &dir)).await {
        Ok(loaded) => loaded.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Compiles a submitted definition against the project at `dir`.
pub(crate) async fn compile_submitted(env: &Env, dir: PathBuf, yaml: &str) -> Result<Compiled, String> {
    let cfg = load_project_config(env, dir)
        .await
        .map_err(|e| messages::cannot_validate_workflow_yaml(&e))?;
    let checked = config::submitted::check_submitted(&cfg, yaml, "dynamic");
    let Some(wf) = checked.workflow else {
        return Err(config::submitted::invalid_message(&checked.errors));
    };
    let warnings = checked
        .warnings
        .into_iter()
        .map(|w| proto::workflows::WorkflowWarning {
            severity: w.severity.to_owned(),
            message: w.message,
            path: w.path,
            line: i64::try_from(w.line).unwrap_or(i64::MAX),
        })
        .collect();
    Ok(Compiled { cfg, wf, warnings })
}

/// An accepted submitted definition, with the configuration it was checked
/// against and its warnings.
pub(crate) struct Compiled {
    pub cfg: config::Config,
    pub wf: config::Workflow,
    pub warnings: Vec<proto::workflows::WorkflowWarning>,
}

/// The definition a task stores, with its prompt includes expanded at
/// creation. An expansion that fails keeps the placeholders, so
/// the step fails with the cause when it launches.
pub(crate) async fn with_includes(w: config::Workflow, dirs: Vec<PathBuf>) -> config::Workflow {
    let fallback = w.clone();
    tokio::task::spawn_blocking(move || w.with_includes_expanded(&dirs))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(fallback)
}

/// Validates `{{tasks.<id>.<field>}}` references in `value` and returns
/// the referenced tasks that must become blockers.
async fn validate_task_refs(
    store: &Store,
    value: &str,
    project_id: i64,
    self_id: i64,
    field: &str,
) -> Result<Vec<i64>, String> {
    let refs = domain::task::extract_task_refs(value);
    if let Some(bad) = refs
        .iter()
        .find(|r| !domain::task::TASK_REF_FIELDS.contains(&r.field.as_str()))
    {
        return Err(format!(
            "unsupported task ref field {} in {} (supported: {})",
            quote(&bad.field),
            bad.raw,
            domain::task::TASK_REF_FIELDS.join(", ")
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut blockers = Vec::new();
    for r in refs {
        if !seen.insert(r.id) || r.id == self_id {
            continue;
        }
        let Ok(other) = store.get_task(r.id).await else {
            return Err(format!("task #{} referenced in {field} does not exist", r.id));
        };
        if other.project_id != project_id {
            return Err(format!("task #{} referenced in {field} belongs to another project", r.id));
        }
        match other.status {
            Status::Failed | Status::MergeFailed => {
                return Err(format!("task #{} referenced in {field} is {}", r.id, other.status));
            }
            Status::Completed => {}
            _ => blockers.push(r.id),
        }
    }
    Ok(blockers)
}

pub(crate) use config::submitted::clean_workdir;

/// A workdir must stay inside the checkout.
fn validate_workdir(workdir: &str) -> Result<(), String> {
    let c = clean_workdir(workdir);
    if !c.is_empty() && (c.starts_with('/') || c == ".." || c.starts_with("../")) {
        return Err(format!("workdir {} must be a relative path inside the checkout", quote(workdir)));
    }
    Ok(())
}

/// Validates and stores a new task.
/// The task is written as `init` and returned in that state; the caller
/// then moves it on with [`post_create`].
pub(crate) async fn create(
    store: &Store,
    env: &Env,
    log: &crate::log::Log,
    req: CreateTaskRequest,
    origin: Option<store::FanoutOrigin>,
) -> Result<TaskInfo, String> {
    create_with(store, env, log, req, origin, None).await
}

/// [`create`] for a client request: the task and its submitted
/// definition's warnings.
pub(crate) async fn create_warned(
    store: &Store,
    env: &Env,
    log: &crate::log::Log,
    req: CreateTaskRequest,
) -> Result<(TaskInfo, Vec<proto::workflows::WorkflowWarning>), String> {
    create_full(store, env, log, req, None, None).await
}

/// [`create`], linking the task to the routine that fired it.
pub(crate) async fn create_with(
    store: &Store,
    env: &Env,
    log: &crate::log::Log,
    req: CreateTaskRequest,
    origin: Option<store::FanoutOrigin>,
    periodic_id: Option<i64>,
) -> Result<TaskInfo, String> {
    create_full(store, env, log, req, origin, periodic_id).await.map(|(task, _)| task)
}

async fn create_full(
    store: &Store,
    env: &Env,
    log: &crate::log::Log,
    req: CreateTaskRequest,
    origin: Option<store::FanoutOrigin>,
    periodic_id: Option<i64>,
) -> Result<(TaskInfo, Vec<proto::workflows::WorkflowWarning>), String> {
    let track = req.track.trim();
    let track = if track.eq_ignore_ascii_case("none") { "" } else { track };
    let workflow_yaml = !req.workflow_yaml.trim().is_empty();
    if workflow_yaml && !req.workflow.is_empty() {
        return Err(messages::WORKFLOW_AND_YAML.to_owned());
    }
    if workflow_yaml && req.tmux_direct {
        return Err(messages::YAML_AND_TMUX_DIRECT.to_owned());
    }
    let overlay = !req.workflow_overlay.trim().is_empty();
    if overlay && workflow_yaml {
        return Err(messages::OVERLAY_AND_YAML.to_owned());
    }
    if overlay && req.tmux_direct {
        return Err(messages::OVERLAY_AND_TMUX_DIRECT.to_owned());
    }
    if req.project_path.is_empty() {
        return Err(messages::PROJECT_PATH_REQUIRED.to_owned());
    }
    let project = store
        .get_or_create_project(PathBuf::from(&req.project_path))
        .await
        .map_err(|e| messages::failed_to_resolve_project(&e.to_string()))?;
    // An unknown track fails the create.
    let track = if track.is_empty() {
        None
    } else {
        Some(crate::tracks::resolve_ref(store, Some(project.id), track).await?)
    };
    // A submitted definition must compile against a loadable configuration.
    let submitted = if workflow_yaml {
        Some(compile_submitted(env, PathBuf::from(&project.path), &req.workflow_yaml).await?)
    } else {
        None
    };
    // The definition the task will run is stored now.
    // An unloadable configuration stores none; the run then fails with
    // the load error.
    let (cfg, submitted, warnings) = match submitted {
        Some(c) => (Some(c.cfg), Some(c.wf), c.warnings),
        None => (project_config(env, PathBuf::from(&project.path)).await, None, Vec::new()),
    };
    // Workflow: the explicit request, then the track's, then the project
    // default.
    let mut workflow_name = req.workflow.clone();
    let workflow = match track.as_ref() {
        Some(t) if workflow_name.is_empty() && !t.workflow.is_empty() && !workflow_yaml => {
            workflow_name = t.workflow.clone();
            let found = cfg.as_ref().and_then(|c| c.workflow(&workflow_name));
            if found.is_none() || workflow_name.starts_with("dynamic:") {
                return Err(crate::tracks::unknown_track_workflow(&t.slug, &workflow_name));
            }
            found
        }
        _ if submitted.is_some() => submitted,
        _ => cfg.as_ref().and_then(|c| c.workflow(&workflow_name)),
    };
    if !workflow_name.is_empty() && workflow.is_none() {
        return Err(messages::unknown_workflow(&workflow_name, &project.path));
    }
    // The resolved named workflow already carries any project overlay; the
    // task's overlay goes on top of it.
    let workflow = match workflow {
        Some(w) if overlay => {
            let cfg = cfg.as_ref().ok_or_else(|| messages::OVERLAY_NO_WORKFLOW.to_owned())?;
            Some(config::apply_task_overlay(cfg, &w, &req.workflow_overlay)?)
        }
        None if overlay => return Err(messages::OVERLAY_NO_WORKFLOW.to_owned()),
        other => other,
    };
    let pins = workflow.as_ref().map(|w| w.pins.clone()).unwrap_or_default();
    // A workflow whose first step runs a tmux agent may start with no
    // input; its provisional title names the workflow.
    let tmux_first = match (cfg.as_ref(), workflow.as_ref()) {
        (Some(c), Some(w)) => w.steps.first().is_some_and(|s| c.step_is_tmux(w, s)),
        _ => false,
    };
    let tmux_first_title = match workflow.as_ref().map(|w| w.name.as_str()) {
        Some(name) if !name.is_empty() => format!("tmux: {name}"),
        _ => "tmux session".to_owned(),
    };
    let workflow_version = match workflow.clone() {
        Some(w) => {
            let dirs = cfg.as_ref().map(|c| c.prompt_dirs.clone()).unwrap_or_default();
            let snapshot = with_includes(w, dirs).await.snapshot().map_err(|e| messages::failed_to_create_task(&e))?;
            Some(
                store
                    .save_workflow_version(snapshot)
                    .await
                    .map_err(|e| messages::failed_to_create_task(&e.to_string()))?,
            )
        }
        None => None,
    };
    // Workflow pins fill what the request left out; branch and
    // checkout apply as a pair.
    let mut input = req.input.trim().to_owned();
    if input.is_empty() {
        input = pins.input.trim().to_owned();
    }
    let (branch_name, checkout) = if req.branch_name.is_empty() && req.checkout_branch.is_empty() {
        (pins.branch.clone(), pins.checkout.clone())
    } else {
        (req.branch_name.clone(), req.checkout_branch.clone())
    };
    let target_branch = if req.target_branch.is_empty() {
        pins.target.clone()
    } else {
        req.target_branch.clone()
    };
    // A routine fire may run with empty input.
    if input.is_empty() && checkout.is_empty() && !tmux_first && periodic_id.is_none() {
        return Err(messages::INPUT_EMPTY.to_owned());
    }
    let auto_blockers = validate_task_refs(store, &input, project.id, 0, "input").await?;
    // An explicit blocker that has already failed would strand the task, and an
    // unknown one fails the create rather than dropping every blocker.
    for &id in &req.blocked_by {
        match store.get_task(id).await {
            Ok(blocker) if blocker.status == Status::Failed => {
                return Err(messages::blocker_is(id, blocker.status.as_str()));
            }
            Ok(_) => {}
            Err(store::StoreError::NotFound) => return Err(messages::blocker_missing(id)),
            Err(e) => return Err(messages::failed_to_create_task(&e.to_string())),
        }
    }
    // Any origin status is accepted; only a non-terminal origin blocks.
    let follow_up_origin = match req.follow_up_of {
        Some(id) => match store.get_task(id).await {
            Ok(o) if o.project_id != project.id => return Err(messages::follow_up_other_project(id)),
            Ok(o) => Some(o),
            Err(store::StoreError::NotFound) => return Err(messages::follow_up_missing(id)),
            Err(e) => return Err(messages::failed_to_create_task(&e.to_string())),
        },
        None => None,
    };
    let origin_blocker = follow_up_origin.as_ref().and_then(|o| (!o.status.is_terminal()).then_some(o.id));
    let title = if !req.title.trim().is_empty() {
        req.title.trim().to_owned()
    } else if input.is_empty() && !checkout.is_empty() {
        format!("⎇ {checkout}")
    } else if input.is_empty() {
        tmux_first_title
    } else {
        sanitize_title(&input)
    };
    let explicit_slug = slugify(&req.slug);
    let slug = if explicit_slug.is_empty() { slugify(&title) } else { explicit_slug };
    // The configured `default_priority` applies before the stored
    // project default.
    let priority = Priority::parse(&req.priority)
        .or_else(|| cfg.as_ref().and_then(|c| Priority::parse(&c.default_priority)))
        .or_else(|| Priority::parse(&project.default_priority))
        .unwrap_or(Priority::Medium);
    if !req.checkout_branch.is_empty() && !req.branch_name.is_empty() {
        return Err(messages::CHECKOUT_AND_BRANCH.to_owned());
    }
    let worktree = req.worktree.or(pins.worktree).unwrap_or(project.default_worktree);
    let workdir = if req.workdir.trim().is_empty() {
        pins.workdir.trim()
    } else {
        req.workdir.trim()
    };
    validate_workdir(workdir)?;
    let not_before = req
        .not_before
        .as_deref()
        .map(|nb| nb.trim().parse::<Timestamp>().map_err(|_| messages::invalid_not_before(nb)))
        .transpose()?;
    // The New Task form saves its choices as the project's defaults. Only an
    // explicit worktree value is saved, never one a pin supplied. A failed save
    // does not stop the create.
    if req.persist_defaults {
        let saved_worktree = req.worktree.unwrap_or(project.default_worktree);
        let branch_mode = req.branch_mode.unwrap_or(0);
        let _saved = store
            .update_project_defaults(project.id, saved_worktree, branch_mode, req.workflow.clone())
            .await;
    }
    // Shown from creation; re-decided when the worktree is created.
    let mut target_branch = target_branch;
    let mut target_from_follow_up = false;
    if let (Some(origin), Some(cfg)) = (&follow_up_origin, cfg.as_ref())
        && target_branch.is_empty()
        && checkout.is_empty()
        && worktree
        && let Some(planned) = engine::planned_follow_up_target(origin, cfg, Path::new(&project.path)).await
    {
        target_branch = planned;
        target_from_follow_up = true;
    }
    let new = NewTask {
        project_id: project.id,
        title,
        input,
        slug,
        workflow: workflow_name,
        workflow_version,
        branch_name,
        target_branch,
        target_from_follow_up,
        checkout_branch: checkout,
        status: Status::Init,
        priority,
        worktree,
        workdir: clean_workdir(workdir),
        not_before,
        images: req.images,
        fanout_origin: origin,
        track_id: track.as_ref().map(|t| t.id),
        periodic_id,
        follow_up_of: req.follow_up_of,
        workflow_overlay: if overlay { req.workflow_overlay.clone() } else { String::new() },
    };
    let created = if workflow_yaml {
        store.create_dynamic_task(new, req.workflow_yaml.clone()).await
    } else {
        store.create_task(new).await
    };
    let task = created.map_err(|e| messages::failed_to_create_task(&e.to_string()))?;
    // Explicit blockers first, then the referenced ones, then the origin,
    // without duplicates. A failed insert drops the whole list and is only
    // logged.
    let mut blockers: Vec<i64> = Vec::new();
    for id in req.blocked_by.iter().chain(&auto_blockers).chain(&origin_blocker) {
        if !blockers.contains(id) {
            blockers.push(*id);
        }
    }
    let task = if blockers.is_empty() {
        task
    } else {
        if let Err(e) = store.add_dependencies(task.id, blockers).await {
            log.line(&format!("Failed to set dependencies for task #{}: {e}", task.id));
            return Ok((task_info(&task, Some(&project)), warnings));
        }
        store
            .get_task(task.id)
            .await
            .map_err(|e| messages::failed_to_create_task(&e.to_string()))?
    };
    Ok((task_info(&task, Some(&project)), warnings))
}

/// Re-reads a task after an update and returns its record.
pub(crate) async fn reload(store: &Store, task_id: i64, what: &str) -> Result<TaskInfo, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| messages::failed_to_load_after(what, &e.to_string()))?;
    Ok(task_info_with_project(store, &task).await)
}

/// `update_priority`.
pub(crate) async fn update_priority(store: &Store, task_id: i64, priority: &str) -> Result<TaskInfo, String> {
    let Some(p) = Priority::parse(priority) else {
        return Err(messages::invalid_priority(priority));
    };
    store
        .update_priority(task_id, p)
        .await
        .map_err(|e| messages::failed_to_update("priority", &e.to_string()))?;
    reload(store, task_id, "priority update").await
}

/// `update_field`. References in `input` and `summary` are validated first, and
/// active referenced tasks become blockers.
pub(crate) async fn update_field(store: &Store, task_id: i64, field: &str, value: String) -> Result<TaskInfo, String> {
    let mut blockers = Vec::new();
    if field == "input" || field == "summary" {
        let task = store
            .get_task(task_id)
            .await
            .map_err(|e| messages::failed_to_get_task(&e.to_string()))?;
        blockers = validate_task_refs(store, &value, task.project_id, task_id, field).await?;
    }
    let updated = match field {
        "title" => store.update_title(task_id, value).await,
        "input" => store.update_input(task_id, value).await,
        "summary" => store.update_summary(task_id, value).await,
        "track" => {
            // `none` detaches; anything else resolves from the task's own
            // project.
            let task = store
                .get_task(task_id)
                .await
                .map_err(|e| messages::failed_to_update(field, &format!("failed to get task: {e}")))?;
            let track_id = if value.trim().eq_ignore_ascii_case("none") {
                None
            } else {
                let track = crate::tracks::resolve_ref(store, Some(task.project_id), &value)
                    .await
                    .map_err(|e| messages::failed_to_update(field, &e))?;
                Some(track.id)
            };
            store.set_task_track(task_id, track_id).await
        }
        _ => return Err(messages::unknown_field(field)),
    };
    updated.map_err(|e| messages::failed_to_update(field, &e.to_string()))?;
    if !blockers.is_empty() {
        store
            .add_dependencies(task_id, blockers)
            .await
            .map_err(|e| messages::failed_to_update(field, &e.to_string()))?;
    }
    reload(store, task_id, "field update").await
}

/// `update_not_before`.
pub(crate) async fn update_not_before(store: &Store, task_id: i64, not_before: Option<String>) -> Result<TaskInfo, String> {
    let not_before = not_before
        .as_deref()
        .map(|nb| nb.trim().parse::<Timestamp>().map_err(|_| messages::invalid_not_before(nb)))
        .transpose()?;
    let changed = store
        .set_pending_not_before(task_id, not_before)
        .await
        .map_err(|e| messages::failed_to_update("not_before", &e.to_string()))?;
    if !changed {
        let status = match store.get_task(task_id).await {
            Ok(t) => t.status.as_str().to_owned(),
            Err(_) => "not found".to_owned(),
        };
        return Err(messages::not_before_not_pending(task_id, &status));
    }
    reload(store, task_id, "not_before update").await
}

/// What refinement needs from the create request.
#[derive(Debug, Clone)]
pub(crate) struct Refine {
    pub(crate) task_id: i64,
    /// The caller gave a title.
    pub(crate) title_given: bool,
    /// The caller's slug as given.
    pub(crate) slug: String,
    /// A direct tmux session keeps its title and makes no summarizer call.
    pub(crate) tmux_direct: bool,
}

/// Refines a created task's title and slug through the summarizer, claims its
/// slug and branch, then moves it out of `init`. A daemon shutdown cancels the
/// summarizer calls. A task that already left `init` keeps its status.
///
/// A direct tmux task is returned with its claimed identity, for the caller
/// to start its session ([`start_direct`]).
pub(crate) async fn post_create(
    store: &Store,
    env: &Env,
    log: &crate::log::Log,
    req: Refine,
    cancel: CancellationToken,
) -> Result<Option<Task>, String> {
    let task = store.get_task(req.task_id).await.map_err(|e| e.to_string())?;
    let project = store.get_project(task.project_id).await.map_err(|e| e.to_string())?;
    let cfg = project_config(env, PathBuf::from(&project.path)).await;
    let template = cfg
        .as_ref()
        .map_or_else(domain::instance::default_branch_template, |c| c.branch_template.clone());
    let refine = engine::summarizer::Request {
        task_id: task.id,
        input: task.input.clone(),
        provisional_title: task.title.clone(),
        title_given: req.title_given,
        slug: req.slug.clone(),
    };
    let daemon_log = log.clone();
    let log_fn: engine::DaemonLog = std::sync::Arc::new(move |line: &str| daemon_log.line(line));
    let (title, slug) = if req.tmux_direct {
        (task.title.clone(), slugify(&task.title))
    } else {
        engine::summarizer::refine(cfg.as_ref(), Path::new(&project.path), &refine, &cancel, &log_fn).await
    };
    let refined = store.refine_identity(task.id, title, slug, template).await;
    if let Err(e) = &refined {
        log.line(&format!("Failed to update title for task #{}: {e}", task.id));
    }
    if req.tmux_direct {
        return Ok(Some(refined.unwrap_or(task)));
    }
    if let Err(e) = store.transition(task.id, Status::Init, Status::Pending).await {
        log.line(&format!("Failed to transition task #{} to pending: {e}", task.id));
    }
    Ok(None)
}

/// Starts a direct tmux task's session and moves it to `tmux`. A setup failure
/// fails the task with the reason rather than leaving it in `init`.
pub(crate) async fn start_direct(ctx: &engine::RunContext, log: &crate::log::Log, task: &Task) {
    let store = &ctx.store;
    match engine::tmux_session::start_direct_session(ctx, task).await {
        Ok(slug) => match store.transition(task.id, Status::Init, Status::Tmux).await {
            Ok(true) => log.line(&format!("Tmux-direct session started for task #{} (agent: {slug})", task.id)),
            Ok(false) => log.line(&format!("Tmux-direct task #{} left init before its session started", task.id)),
            Err(e) => log.line(&format!("Failed to update status for tmux-direct task #{}: {e}", task.id)),
        },
        Err(e) => {
            log.line(&format!("Failed to set up tmux-direct task #{}: {e}", task.id));
            if let Err(e) = store.fail_task(task.id, e).await {
                log.line(&format!("Failed to mark tmux-direct task #{} failed: {e}", task.id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workdirs() {
        assert_eq!(clean_workdir("./a//b/../c/"), "a/c");
        assert_eq!(clean_workdir("."), "");
        assert!(validate_workdir("sub/dir").is_ok());
        assert!(validate_workdir("../up").is_err());
        assert!(validate_workdir("/abs").is_err());
        assert!(validate_workdir("a/../..").is_err());
    }
}
