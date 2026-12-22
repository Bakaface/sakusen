//! Request handlers. Each request is answered from the component that owns
//! the state it touches, so that state has a single owner; the handlers
//! only route.

use crate::tasks;
use domain::instance::Env;
use proto::{Reply, Request, WireError};
use store::Store;
use tokio_util::sync::CancellationToken;

/// What the handlers can reach. Cheap to clone; one per connection.
#[derive(Clone)]
pub(crate) struct Handlers {
    /// Cancelling it starts the daemon's one shutdown.
    pub(crate) shutdown: CancellationToken,
    pub(crate) store: Store,
    pub(crate) env: Env,
    pub(crate) scheduler: engine::scheduler::Handle,
    /// The tmux monitor, which owns live session state.
    pub(crate) monitor: crate::tmux_monitor::MonitorHandle,
    pub(crate) log: crate::log::Log,
    /// Owns the background work handlers start, so shutdown drains it.
    pub(crate) tracker: tokio_util::task::TaskTracker,
    /// Creates fanout children.
    pub(crate) spawner: engine::Spawner,
    /// Creates or reuses verify fix tasks.
    pub(crate) verify_fix: engine::VerifyFixHost,
    /// The live output of running tasks.
    pub(crate) live: engine::live::Live,
    /// Worker slots shared with isolated branches.
    pub(crate) slots: engine::slots::Slots,
    /// Serializes merges landing in one checkout.
    pub(crate) checkout_locks: engine::checkout_locks::CheckoutLocks,
    /// The last successful configuration load per project.
    pub(crate) config_cache: engine::config_cache::ConfigCache,
}

/// A reply and the work that follows it once it is queued.
pub(crate) struct Handled {
    pub(crate) reply: Result<Reply, WireError>,
    pub(crate) then: Option<FollowUp>,
}

/// Work a handler starts after its reply, such as the title and slug work
/// that follows a create reply.
pub(crate) enum FollowUp {
    PostCreate(tasks::Refine),
    /// Disk resources of deleted tasks in the project at `root`.
    Release {
        root: std::path::PathBuf,
        tasks: Vec<store::Task>,
    },
}

impl Handlers {
    /// A `pending` task waiting for the project root carries its holder.
    fn fill_workdir_wait(&self, task: &mut proto::TaskInfo) {
        if task.status == "pending" {
            task.workdir_held_by = self.scheduler.workdir_held_by(task.id);
        }
    }

    fn flow(&self) -> crate::flow::Flow<'_> {
        crate::flow::Flow {
            store: &self.store,
            env: &self.env,
            scheduler: &self.scheduler,
            log: &self.log,
            spawner: &self.spawner,
            verify_fix: &self.verify_fix,
            live: &self.live,
            slots: &self.slots,
            checkout_locks: &self.checkout_locks,
            config_cache: &self.config_cache,
        }
    }

    pub(crate) async fn handle(&self, req: Request) -> Handled {
        let mut then = None;
        let reply = match req {
            Request::Shutdown => {
                self.shutdown.cancel();
                Ok(Reply::Ok { message: None })
            }
            Request::CreateTask(req) => {
                let title_given = !req.title.trim().is_empty();
                let (slug, tmux_direct) = (req.slug.clone(), req.tmux_direct);
                tasks::create_warned(&self.store, &self.env, &self.log, *req).await.map(|(task, warnings)| {
                    then = Some(FollowUp::PostCreate(tasks::Refine { task_id: task.id, title_given, slug, tmux_direct }));
                    task_reply(task, warnings)
                })
            }
            Request::GetTask { task_id } => match tasks::get(&self.store, task_id).await {
                Ok(mut task) => {
                    self.fill_workdir_wait(&mut task);
                    tasks::fill_config_fields(&self.env, &self.config_cache, std::slice::from_mut(&mut task)).await;
                    Ok(Reply::Task { task: Box::new(task) })
                }
                Err(e) => Err(e),
            },
            Request::ListTasks {
                project_id,
                project_name,
            } => match tasks::list(&self.store, project_id, project_name).await {
                Ok(mut tasks) => {
                    tasks.iter_mut().for_each(|t| self.fill_workdir_wait(t));
                    tasks::fill_config_fields(&self.env, &self.config_cache, &mut tasks).await;
                    Ok(Reply::TaskList { tasks })
                }
                Err(e) => Err(e),
            },
            Request::UpdatePriority { task_id, priority } => tasks::update_priority(&self.store, task_id, &priority)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::UpdateField { task_id, field, value } => tasks::update_field(&self.store, task_id, &field, value)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::UpdateNotBefore { task_id, not_before } => tasks::update_not_before(&self.store, task_id, not_before)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::UpdateTaskWorkflow { task_id, workflow_yaml } => {
                crate::dynamic::replace(&self.store, &self.env, task_id, &workflow_yaml)
                    .await
                    .map(|(task, warnings)| task_reply(task, warnings))
            }
            Request::UpdateStepContext { task_id, entries } => {
                crate::steps::update_step_context(&self.store, &self.env, task_id, entries)
                    .await
                    .map(|task| Reply::Task { task: Box::new(task) })
            }
            Request::GetDynamicWorkflow { task_id } => crate::dynamic::get(&self.store, task_id)
                .await
                .map(|yaml| Reply::DynamicWorkflow { yaml }),
            Request::GetTaskSteps { task_id } => crate::steps::steps(&self.store, &self.env, task_id)
                .await
                .map(|steps| Reply::Steps { steps }),
            Request::GetStepOutputs { task_id } => crate::steps::outputs(&self.store, task_id)
                .await
                .map(|outputs| Reply::StepOutputs { outputs }),
            Request::GetStepPasses { task_id } => crate::steps::passes(&self.store, task_id)
                .await
                .map(|passes| Reply::StepPasses { passes }),
            Request::UpdateStepOutput { task_id, step_name, output } => {
                crate::steps::update_completed(&self.store, task_id, step_name, output)
                    .await
                    .map(|message| Reply::Ok { message: Some(message) })
            }
            Request::UpdateActiveStepOutput {
                task_id,
                step_name,
                output,
                mode,
            } => crate::steps::publish(
                &self.store,
                &self.env,
                crate::steps::Publish { task_id, step_name, output, mode },
            )
            .await
            .map(|message| Reply::Ok { message: Some(message) }),
            Request::FailStep { task_id, step_name, reason } => {
                crate::steps::fail(&self.store, &self.env, task_id, &step_name, &reason)
                    .await
                    .map(|message| Reply::Ok { message: Some(message) })
            }
            Request::PublishItems { task_id, step_name, items } => {
                crate::fanout::publish(&self.store, &self.env, task_id, &step_name, items)
                    .await
                    .map(|items| Reply::PublishedItems {
                        count: i64::try_from(items.len()).unwrap_or(i64::MAX),
                        items,
                    })
            }
            Request::RetryTask {
                task_id,
                step_name,
                resume,
            } => crate::retry::retry(&self.store, &self.env, &self.scheduler, task_id, &step_name, resume)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::RetryMerge { task_id } => crate::retry::retry_merge(&self.store, &self.scheduler, task_id)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::RevertTask { task_id } => crate::retry::revert(&self.store, task_id)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::CreateTrack(req) => crate::tracks::create(&self.store, *req)
                .await
                .map(|track| Reply::Track { track: Box::new(track) }),
            Request::GetTrack { project_path, track } => crate::tracks::get(&self.store, &project_path, &track)
                .await
                .map(|detail| Reply::TrackDetail(Box::new(detail))),
            Request::SetTrackDescription {
                project_path,
                track,
                description,
            } => crate::tracks::set_description(&self.store, &project_path, &track, description)
                .await
                .map(|message| Reply::Ok { message: Some(message) }),
            Request::UpdateTaskTrackContext { task_id, context, mode } => {
                crate::tracks::update_task_context(&self.store, &self.env, task_id, context, &mode)
                    .await
                    .map(|message| Reply::Ok { message: Some(message) })
            }
            Request::UpdateTaskTrackDescription { task_id, description } => {
                crate::tracks::update_task_description(&self.store, &self.env, task_id, description)
                    .await
                    .map(|message| Reply::Ok { message: Some(message) })
            }
            Request::ListTracks { project_path } => crate::tracks::list(&self.store, &project_path)
                .await
                .map(|tracks| Reply::TrackList { tracks }),
            Request::SetTrackContext {
                project_path,
                track,
                context,
                mode,
            } => crate::tracks::set_context(&self.store, &project_path, &track, context, &mode)
                .await
                .map(|message| Reply::Ok { message: Some(message) }),
            Request::DetachBranch { task_id } => crate::detach::detach(&self.store, task_id)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::AttachBranch { task_id } => crate::detach::attach(&self.store, &self.log, task_id)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::ContinueTask {
                task_id,
                workflow,
                prompt,
                terminal_only,
            } => self
                .flow()
                .continue_task(crate::flow::ContinueRequest {
                    task_id,
                    workflow,
                    prompt,
                    terminal_only,
                })
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::AdvanceTask { task_id } => self
                .flow()
                .advance(task_id)
                .await
                .map(|message| Reply::Ok { message: Some(message) }),
            Request::StopTask { task_id } => crate::retry::stop(&self.store, &self.scheduler, task_id)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::GetLogs { task_id, tail, offset } => {
                let (lines, total_lines) = crate::steps::logs(&self.store, &self.env, task_id, tail, offset).await;
                Ok(Reply::Logs { lines, total_lines })
            }
            Request::GetOutput { agent_id, from_line } => {
                let (lines, total_lines, live) =
                    crate::steps::output(&self.store, &self.env, &self.live, &agent_id, from_line).await;
                Ok(Reply::OutputChunk {
                    agent_id,
                    lines,
                    total_lines,
                    live,
                })
            }
            Request::ListWorkflows { project_path } => crate::workflows::list(&self.store, &self.env, &project_path)
                .await
                .map(|list| Reply::Workflows { list: Box::new(list) }),
            Request::DeleteTask { task_id } => crate::registry::delete(&self.store, &self.log, &self.scheduler, task_id)
                .await
                .map(|(message, task, root)| {
                    if let Some(root) = root {
                        then = Some(FollowUp::Release { root, tasks: vec![task] });
                    }
                    Reply::Ok { message: Some(message) }
                }),
            Request::UpdateDependency {
                task_id,
                blocked_by,
                action,
            } => crate::registry::update_dependency(&self.store, task_id, blocked_by, &action)
                .await
                .map(|task| Reply::Task { task: Box::new(task) }),
            Request::ListAgents => Ok(Reply::AgentList {
                agents: crate::registry::list_agents(&self.store, &self.scheduler).await,
            }),
            Request::WorkerUsage => self.slots.usage().await.map(|u| {
                Reply::WorkerUsage(proto::wire::WorkerUsage {
                    in_use: u.in_use,
                    max_workers: u.max,
                })
            }),
            Request::TaskActivity => {
                Ok(Reply::TaskActivity { tasks: self.live.activity().await.into_iter().collect() })
            }
            Request::GetBranchGraph { task_id } => {
                crate::branch_graph::get(self, task_id).await.map(|graph| Reply::BranchGraph { graph })
            }
            Request::GetTaskCommits { task_id } => crate::diff::commits(self, task_id).await.map(Reply::TaskCommits),
            Request::GetTaskDiff { task_id, commit } => crate::diff::diff(self, task_id, commit.as_deref()).await.map(Reply::TaskDiff),
            Request::StartAgent { task_id } => crate::registry::start(&self.store, &self.scheduler, &self.flow().run_context(), task_id)
                .await
                .map(|message| Reply::Ok { message: Some(message) }),
            Request::WakeTask { task_id } => self
                .monitor
                .wake(task_id)
                .await
                .map(|message| Reply::Ok { message: Some(message) }),
            Request::Cleanup { task_id } => crate::registry::cleanup(&self.store, &self.log, task_id)
                .await
                .map(|(count, tasks)| Reply::Cleanup { count, tasks }),
            Request::ListProjects => crate::registry::list_projects(&self.store)
                .await
                .map(|projects| Reply::Projects { projects }),
            Request::RemoveProject { project_id } => crate::registry::remove_project(&self.store, project_id)
                .await
                .map(|removed| {
                    if !removed.release.is_empty() {
                        then = Some(FollowUp::Release {
                            root: std::path::PathBuf::from(&removed.info.path),
                            tasks: removed.release,
                        });
                    }
                    Reply::ProjectRemoved {
                        project: removed.info,
                        tasks_removed: removed.tasks_removed,
                    }
                }),
            Request::ListPeriodics { project_id, project_path } => crate::routines::list(self, project_id, &project_path)
                .await
                .map(|periodics| Reply::Periodics { periodics }),
            Request::GetPeriodic { project_path, name } => crate::routines::get(self, &project_path, &name)
                .await
                .map(|r| Reply::Periodic { periodic: Box::new(r) }),
            Request::SetPeriodicPaused { project_path, name, paused } => {
                crate::routines::set_paused(self, &project_path, &name, paused)
                    .await
                    .map(|r| Reply::Periodic { periodic: Box::new(r) })
            }
            Request::ListPeriodicRuns { project_path, name } => crate::routines::runs(self, &project_path, &name)
                .await
                .map(|tasks| Reply::TaskList { tasks }),
            Request::FirePeriodicNow { project_path, name, input } => {
                crate::routines::fire_now(self, &project_path, &name, &input)
                    .await
                    .map(|task| Reply::Task { task: Box::new(task) })
            }
        };
        Handled {
            reply: reply.map_err(WireError::failed),
            then,
        }
    }

    /// Runs a handler's follow-up work.
    pub(crate) async fn follow_up(&self, work: FollowUp) -> Result<(), String> {
        match work {
            FollowUp::PostCreate(refine) => {
                // Summarizer calls may take a while, so refinement runs
                // beside the connection rather than holding it.
                let (ctx, log) = (self.flow().run_context(), self.log.clone());
                let cancel = self.shutdown.child_token();
                self.tracker.spawn(async move {
                    match tasks::post_create(&ctx.store, &ctx.env, &log, refine, cancel).await {
                        Ok(Some(direct)) => tasks::start_direct(&ctx, &log, &direct).await,
                        Ok(None) => {}
                        Err(e) => log.line(&format!("daemon: follow-up failed: {e}")),
                    }
                });
                Ok(())
            }
            FollowUp::Release { root, tasks } => {
                for task in tasks {
                    crate::registry::release_deleted(&self.store, &self.log, &task, &root).await;
                }
                Ok(())
            }
        }
    }
}

/// A task reply, carrying a submitted definition's warnings when it has any.
fn task_reply(task: proto::TaskInfo, warnings: Vec<proto::workflows::WorkflowWarning>) -> Reply {
    if warnings.is_empty() {
        Reply::Task { task: Box::new(task) }
    } else {
        Reply::TaskWarned { task: Box::new(task), warnings }
    }
}
