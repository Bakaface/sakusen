//! Terminal UI.
//!
//! The render loop runs on the calling thread, outside the async boundary.
//! Screens build their lines in [`app::App`]; daemon
//! requests, git, tmux and the editor go through [`service::Service`], and
//! configuration reloads through [`config_watch::ConfigWatch`].
#![forbid(unsafe_code)]

mod anim;
mod app;
mod chrome;
mod config_watch;
mod diff;
mod form;
mod graph;
mod help;
mod history;
mod input;
mod keys;
mod list;
mod logs;
mod overlay;
mod radar;
mod routines;
mod schedule;
mod selector;
mod service;
mod sortie;
mod steps;
mod style;
mod task_info;
mod theme;
mod tree;
mod verbs;
mod workflow_edit;
mod workflow_form;
mod workflow_view;
mod wrap;

use app::{App, Effect};
use input::Event;
use proto::wire::Request;
use ratatui::widgets::Paragraph;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use style::Background;

pub use form::FormDefaults;
pub use service::Scope;

/// What `sakusen tui` resolved before starting.
pub struct Options {
    /// The daemon socket.
    pub socket: PathBuf,
    /// Which tasks the list shows.
    pub scope: Scope,
    /// The project directory; `None` in global mode, where actions that need
    /// one do nothing.
    pub project_path: Option<PathBuf>,
    /// The display settings: the list's starting toggles and the theme.
    pub display: config::DisplayOptions,
    /// The configuration's workflows, for task info progress.
    pub workflows: Vec<config::Workflow>,
    /// `tmux_nested_attach_behavior`: `switch`, `nest` or empty.
    pub nested_attach: String,
    /// The project's saved New Task choices.
    pub form_defaults: FormDefaults,
    /// The loaded configuration, for the composer.
    pub config: Option<config::Config>,
    /// The environment the configuration loads under, for reloads.
    pub env: domain::instance::Env,
}

/// Runs the TUI until the user quits, then writes `Goodbye!` to `out`.
pub fn run(opts: Options, out: &mut dyn Write) -> Result<(), String> {
    let mode = opts.display.theme;
    let depth = style::Depth::detect(
        std::env::var("NO_COLOR").ok().as_deref(),
        std::env::var("COLORTERM").ok().as_deref(),
    );
    let named = Background::from_colorfgbg(std::env::var("COLORFGBG").ok().as_deref());
    style::set(style::Theme { depth, background: Background::choose(mode, None, named) });
    let mut service = service::Service::new()?;
    let mut input = input::Input::new()?;
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let live = theme::follows_terminal(mode, depth, terminal, input.watching());
    input.expect_replies(live);
    if live {
        theme::unwatch_on_panic();
    }
    let mut terminal = ratatui::try_init().map_err(|e| format!("failed to start terminal: {e}"))?;
    let root = opts.project_path.clone().unwrap_or_default();
    let watch = config_watch::ConfigWatch::new(opts.env.clone(), root);
    let mut tui = Loop { opts: &opts, service: &mut service, terminal: &mut terminal, input: &mut input, live, watch };
    let result = tui.run();
    tui.unwatch_theme();
    let restored = ratatui::try_restore().map_err(|e| format!("failed to restore terminal: {e}"));
    result?;
    restored?;
    writeln!(out, "Goodbye!").map_err(|e| e.to_string())
}

struct Loop<'a> {
    opts: &'a Options,
    service: &'a mut service::Service,
    terminal: &'a mut ratatui::DefaultTerminal,
    input: &'a mut input::Input,
    /// Whether the palette follows the terminal's background.
    live: bool,
    watch: config_watch::ConfigWatch,
}

fn io_err(e: std::io::Error) -> String {
    e.to_string()
}

impl Loop<'_> {
    /// [`theme::watch`], when the palette follows the terminal.
    fn watch_theme(&mut self) -> Result<(), String> {
        self.live &= self.input.watching();
        if !self.live {
            return Ok(());
        }
        theme::watch(self.terminal.backend_mut(), self.input, theme::TIMEOUT).map_err(io_err)
    }

    /// [`theme::unwatch`], when the palette follows the terminal.
    fn unwatch_theme(&mut self) {
        if self.live {
            theme::unwatch(self.terminal.backend_mut());
        }
    }

    /// Gives the terminal up to another program.
    fn suspend(&mut self) -> Result<(), String> {
        self.unwatch_theme();
        ratatui::try_restore().map_err(io_err)
    }

    /// Takes the terminal back after [`Loop::suspend`].
    fn resume(&mut self) -> Result<(), String> {
        self.input.reset();
        *self.terminal = ratatui::try_init().map_err(io_err)?;
        self.terminal.clear().map_err(io_err)?;
        self.watch_theme()
    }

    fn run(&mut self) -> Result<(), String> {
        self.watch_theme()?;
        let (global, project_name) = match &self.opts.scope {
            Scope::Global => (true, String::new()),
            Scope::Project(name) => (false, name.clone()),
        };
        let list = list::ListView::new(global, project_name, &self.opts.display);
        let path = self.opts.project_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        let mut app = App::new(list, path);
        app.set_workflows(&self.opts.workflows);
        app.configure(self.opts.config.clone(), &self.opts.form_defaults);
        app.home = self.opts.env.home().map(Path::to_path_buf);
        app.anim = anim::Anim::new(
            self.opts.display.animation,
            anim::supported(std::io::stdout().is_terminal(), std::env::var("NO_COLOR").ok().as_deref()),
        );
        self.draw(&mut app)?;
        self.connect(&mut app);
        let mut last_tick = Instant::now();
        let mut last_frame = Instant::now();
        loop {
            self.draw(&mut app)?;
            if app.quitting {
                return Ok(());
            }
            let animating = app.animating();
            let timeout = anim::wait(animating, last_tick.elapsed(), last_frame.elapsed());
            match self.input.next(timeout).map_err(io_err)? {
                Some(Event::Key(key)) => {
                    let effect = app.handle_key(&key);
                    self.perform(&mut app, effect)?;
                }
                Some(reply) if self.live => theme::apply(&reply),
                _ => {}
            }
            if last_tick.elapsed() >= anim::TICK {
                last_tick = Instant::now();
                self.tick(&mut app);
            }
            if animating && last_frame.elapsed() >= anim::FRAME {
                last_frame = Instant::now();
                app.advance_frame();
            }
        }
    }

    fn draw(&mut self, app: &mut App) -> Result<(), String> {
        let size = self.terminal.size().map_err(io_err)?;
        app.width = usize::from(size.width);
        app.height = usize::from(size.height);
        app.list.width = app.width;
        app.list.height = app.height;
        let mut lines = app.render();
        // A guard only: every screen renders within the height.
        let excess = lines.len().saturating_sub(app.height);
        lines.drain(..excess);
        self.terminal.draw(|f| f.render_widget(Paragraph::new(lines), f.area())).map_err(io_err)?;
        Ok(())
    }

    /// Connects and loads the first list. A failure shows the modal
    /// and is retried on each tick.
    fn connect(&mut self, app: &mut App) {
        if let Err(e) = self.service.connect(&self.opts.socket) {
            app.connect_failed(e);
            return;
        }
        match self.service.list_tasks(&self.opts.scope) {
            Ok(tasks) => {
                app.connected(tasks);
                self.load_workers(app);
            }
            Err(e) => app.connect_failed(e),
        }
        self.check_tmux(app);
    }

    /// Once a second: age the status, reload the list and check tmux
    /// sessions.
    fn tick(&mut self, app: &mut App) {
        app.tick();
        // Before the connection check: the workflow screen works offline.
        self.watch.follow(app);
        if !app.connected {
            if !self.service.connected() || app.list.loading {
                self.connect(app);
            }
            return;
        }
        self.refresh(app);
        self.check_tmux(app);
        if let Some(Effect::LoadTaskWorkflow(id)) = app.workflow_poll() {
            // The fanout poll below covers the reply's follow-up.
            app.task_workflow_loaded(id, self.service.dynamic_workflow(id));
        }
        if let Some(effect) = app.fanout_poll() {
            self.load_fanout(app, effect);
        }
        if let Some(effect) = app.branch_poll() {
            self.load_branch_graph(app, effect);
        }
        if let Some(effect) = app.log_poll() {
            // A log poll only fetches; it cannot fail the terminal.
            self.load_logs(app, effect);
        }
    }

    /// Fetches log lines; a failure shows an inline error unless another
    /// message is showing.
    fn load_logs(&mut self, app: &mut App, effect: Effect) {
        let Effect::LoadLogs { task_id, offset } = effect else {
            return;
        };
        match self.service.logs(task_id, offset) {
            Ok((lines, total)) => app.logs_loaded(task_id, offset, lines, total),
            Err(e) => app.log_poll_failed(e),
        }
    }

    /// Fetches the shown task's fanout children; a failure keeps the
    /// previous rows.
    fn load_fanout(&mut self, app: &mut App, effect: Effect) {
        let Effect::LoadFanout(task_id) = effect else {
            return;
        };
        if let Ok(Some(t)) = self.service.task_request(Request::GetTask { task_id }) {
            app.fanout_loaded(task_id, t.fanout_children);
        }
    }

    /// Fetches the shown task's branch graph.
    fn load_branch_graph(&mut self, app: &mut App, effect: Effect) {
        if let Effect::LoadBranchGraph(task_id) = effect {
            app.branch_graph_loaded(task_id, self.service.branch_graph(task_id));
        }
    }

    fn refresh(&mut self, app: &mut App) {
        app.list.refreshing = true;
        match self.service.list_tasks(&self.opts.scope) {
            Ok(tasks) => app.tasks_loaded(tasks),
            Err(e) => app.refresh_failed(e),
        }
        self.load_workers(app);
        self.load_activity(app);
    }

    /// Fetches the running tasks' activity while the column can show; a failure, an older daemon
    /// included, leaves the cells blank.
    fn load_activity(&mut self, app: &mut App) {
        let wanted = app.wants_activity();
        app.list.activity = if wanted { self.service.task_activity().unwrap_or_default() } else { Default::default() };
    }

    /// Fetches the daemon's worker usage; a failure, an older daemon
    /// included, hides the indicator.
    fn load_workers(&mut self, app: &mut App) {
        app.list.workers = self.service.worker_usage().ok();
    }

    /// Projects of the listed tasks, or the TUI's own when none is listed.
    fn check_tmux(&mut self, app: &mut App) {
        let mut projects: Vec<String> = Vec::new();
        for t in &app.list.all_tasks {
            if !t.project_name.is_empty() && !projects.contains(&t.project_name) {
                projects.push(t.project_name.clone());
            }
        }
        if projects.is_empty()
            && let Scope::Project(name) = &self.opts.scope
        {
            projects.push(name.clone());
        }
        if let Some(sessions) = self.service.tmux_sessions(&projects) {
            app.list.tmux_sessions = sessions;
        }
    }

    fn perform(&mut self, app: &mut App, effect: Effect) -> Result<(), String> {
        match effect {
            Effect::None | Effect::Quit => {}
            Effect::Refresh => self.refresh(app),
            Effect::LoadLogs { .. } => self.load_logs(app, effect),
            Effect::EditLog(task) => self.edit_log(app, &task)?,
            Effect::LoadFanout(_) => self.load_fanout(app, effect),
            Effect::LoadBranchGraph(_) => self.load_branch_graph(app, effect),
            Effect::LoadDiff { task_id, commit } => {
                let result = self.service.task_diff(task_id, commit.clone());
                app.diff_loaded(task_id, commit.as_deref(), result);
            }
            Effect::LoadCommits(task_id) => app.commits_loaded(task_id, self.service.task_commits(task_id)),
            Effect::Attach(task) => self.attach(app, &task)?,
            Effect::Copy { text, what } => match self.service.copy(&text) {
                Ok(()) => app.copied(what),
                Err(e) => app.fail(format!("clipboard: {e}")),
            },
            Effect::LoadSteps { task_id, action } => {
                let next = app.steps_loaded(task_id, action, self.service.task_steps(task_id));
                self.perform(app, next)?;
            }
            Effect::EditStepOutput { task_id, step, value } => self.edit_step_output(app, task_id, &step, &value)?,
            Effect::LoadWorkflow { task_id, name } => {
                app.workflow_loaded(&name, self.service.dynamic_workflow(task_id));
            }
            Effect::LoadTaskWorkflow(task_id) => {
                let next = app.task_workflow_loaded(task_id, self.service.dynamic_workflow(task_id));
                self.perform(app, next)?;
            }
            Effect::Confirmed { action, task_id } => self.confirmed(app, &action, task_id),
            Effect::DetachBranch(id) => self.task_action(app, Request::DetachBranch { task_id: id }, ""),
            Effect::AttachBranch(id) => self.task_action(app, Request::AttachBranch { task_id: id }, ""),
            Effect::EditField { task_id, field, value } => self.edit_field(app, task_id, field, &value)?,
            Effect::LoadBranches => {
                let path = PathBuf::from(&app.project_path);
                match self.service.local_branches(&path) {
                    Ok(b) if b.is_empty() => app.fail("no local branches found".to_owned()),
                    Ok(b) => app.branches_loaded(b),
                    Err(e) => app.fail(format!("failed to list branches: {e}")),
                }
            }
            Effect::LoadComposerBranches => {
                let path = PathBuf::from(&app.project_path);
                app.composer_branches_loaded(self.service.local_branches(&path));
            }
            Effect::LoadTracks => {
                let tracks = self.service.tracks(&app.project_path);
                app.tracks_loaded(tracks);
            }
            Effect::CreateTask { req, blocks } => self.create_task(app, req, blocks),
            Effect::ContinueTask { task_id, workflow, prompt } => {
                let req = Request::ContinueTask { task_id, workflow, prompt, terminal_only: false };
                self.task_action(app, req, "");
            }
            Effect::Retry { task_id, step } => {
                let req = Request::RetryTask { task_id, step_name: step, resume: false };
                self.task_action(app, req, &format!("retry task {task_id}: "));
            }
            Effect::SetPriority { task_id, priority } => {
                let req = Request::UpdatePriority { task_id, priority };
                self.task_action(app, req, &format!("update priority on task {task_id}: "));
            }
            Effect::Bulk { action, ids, skipped } => {
                let results = ids.into_iter().map(|id| (id, self.service.task_request(action.request(id)))).collect();
                app.bulk_done(&action, skipped, results);
            }
            Effect::LoadRoutines => self.load_routines(app),
            Effect::LoadRoutineRuns(name) => {
                let req = Request::ListPeriodicRuns { project_path: app.project_path.clone(), name };
                match self.service.task_list_request(req) {
                    Ok(runs) => app.routine_runs_loaded(runs),
                    Err(e) => app.fail(e),
                }
            }
            Effect::SetRoutinePaused { name, paused } => {
                let req = Request::SetPeriodicPaused { project_path: app.project_path.clone(), name, paused };
                match self.service.request_ok(req) {
                    Ok(()) => self.load_routines(app),
                    Err(e) => app.fail(e),
                }
            }
            Effect::FireRoutine { name, input } => {
                let req = Request::FirePeriodicNow { project_path: app.project_path.clone(), name, input };
                match self.service.request_ok(req) {
                    Ok(()) => self.load_routines(app),
                    Err(e) => app.fail(e),
                }
            }
            Effect::OpenWorkflows => self.watch.open_picker(app),
            Effect::PlanEdit { workflow, target } => {
                let next = workflow_edit::plan(app, &self.watch, &workflow, &target);
                self.perform(app, next)?;
            }
            Effect::EditDraft { draft, text } => {
                let edited = self.edit_text("prompt", &text)?;
                workflow_edit::edited(app, &mut self.watch, draft, edited);
            }
            Effect::ReopenEdit => {
                let next = workflow_edit::reopen(app, &self.watch);
                self.perform(app, next)?;
            }
            Effect::Build(job) => {
                let next = workflow_edit::build(app, &mut self.watch, *job);
                self.perform(app, next)?;
            }
            Effect::WriteText { what, text } => {
                let edited = self.edit_text("prompt", &text)?;
                workflow_edit::written(app, &mut self.watch, what, edited);
            }
            Effect::UndoEdit => workflow_edit::undo(app, &mut self.watch),
            Effect::LocateYaml { workflow, target } => {
                let next = workflow_edit::locate(app, &workflow, &target);
                self.perform(app, next)?;
            }
            Effect::OpenFile { path, line } => {
                if let Err(e) = self.with_editor(&path, line)? {
                    app.fail(e);
                }
                self.watch.refresh(app);
            }
            Effect::EditPrompt(value) => self.edit_prompt(app, &value)?,
            Effect::Verb(verb) => match verbs::run(self.service, verb) {
                Ok(done) => app.verb_done(done),
                Err(e) => app.fail(e),
            },
            Effect::CreateBranchTask(branch) => {
                let req = proto::task::CreateTaskRequest {
                    checkout_branch: branch,
                    project_path: app.project_path.clone(),
                    worktree: Some(true),
                    tmux_direct: true,
                    ..Default::default()
                };
                match self.service.task_request(Request::CreateTask(Box::new(req))) {
                    Ok(Some(t)) => app.task_created(t),
                    Ok(None) => {}
                    Err(e) => app.fail(format!("failed to create branch task: {e}")),
                }
            }
        }
        Ok(())
    }

    /// Loads the routine list; a failure shows the error
    /// screen and leaves the list loading.
    fn load_routines(&mut self, app: &mut App) {
        let req = Request::ListPeriodics { project_id: 0, project_path: app.project_path.clone() };
        match self.service.routines(req) {
            Ok(defs) => app.routines_loaded(defs),
            Err(e) => app.fail(e),
        }
    }

    /// `ctrl+g` on the composer's input: edits it in
    /// `$EDITOR`; non-empty text replaces it.
    fn edit_prompt(&mut self, app: &mut App, value: &str) -> Result<(), String> {
        // The editor starts from the trimmed input.
        match self.edit_text("prompt", value.trim())? {
            Ok(text) => app.prompt_edited(&text),
            Err(e) => app.fail(e),
        }
        Ok(())
    }

    /// Runs a confirmed action; a failure shows the error
    /// screen with the CLI's wording.
    fn confirmed(&mut self, app: &mut App, action: &str, id: i64) {
        match action {
            "delete" => match self.service.task_request(Request::DeleteTask { task_id: id }) {
                Ok(_) => app.task_deleted(id),
                Err(e) => app.fail(format!("delete task {id}: {e}")),
            },
            "stop" => self.task_action(app, Request::StopTask { task_id: id }, &format!("stop task {id}: ")),
            "revert" => self.task_action(app, Request::RevertTask { task_id: id }, &format!("revert task {id}: ")),
            "retry merge" => {
                self.task_action(app, Request::RetryMerge { task_id: id }, &format!("retry merge of task {id}: "));
            }
            "advance" | "finalize" => self.task_action(app, Request::AdvanceTask { task_id: id }, ""),
            "continue" => {
                let req = Request::ContinueTask {
                    task_id: id,
                    workflow: String::new(),
                    prompt: String::new(),
                    terminal_only: false,
                };
                self.task_action(app, req, "");
            }
            _ => {}
        }
    }

    /// Creates a task from the composer. A blocking-mode task is
    /// then made a blocker of the selected task.
    fn create_task(&mut self, app: &mut App, req: Box<proto::task::CreateTaskRequest>, blocks: Option<i64>) {
        match self.service.task_request(Request::CreateTask(req)) {
            Ok(Some(t)) => {
                let id = t.id;
                app.task_created(t);
                if let Some(blocked) = blocks {
                    let req = Request::UpdateDependency { task_id: blocked, blocked_by: id, action: "add".to_owned() };
                    self.task_action(app, req, "failed to add dependency: ");
                }
            }
            Ok(None) => app.close_composer(),
            Err(e) => app.create_failed(format!("failed to create task: {e}")),
        }
    }

    /// Sends a request answered with a task and updates the row in place.
    fn task_action(&mut self, app: &mut App, req: Request, error_prefix: &str) {
        match self.service.task_request(req) {
            Ok(Some(t)) => app.task_updated(t),
            Ok(None) => {}
            Err(e) => app.fail(format!("{error_prefix}{e}")),
        }
    }

    /// `ed`, `et`, `ec`: edits the field in `$EDITOR` through a
    /// temporary file, saving a non-empty result.
    fn edit_field(&mut self, app: &mut App, task_id: i64, field: &str, value: &str) -> Result<(), String> {
        let text = match self.edit_text(field, value)? {
            Ok(t) => t.trim().to_owned(),
            Err(e) => {
                app.fail(e);
                return Ok(());
            }
        };
        if text.is_empty() || !app.connected {
            return Ok(());
        }
        let req = Request::UpdateField { task_id, field: field.to_owned(), value: text };
        match self.service.task_request(req) {
            Ok(_) => {
                app.field_updated(field);
                self.refresh(app);
            }
            Err(e) => app.fail(format!("failed to update {field}: update {field} on task {task_id}: {e}")),
        }
        Ok(())
    }

    /// Edits a step's output in `$EDITOR` and saves the file exactly as
    /// written, so an empty file clears it.
    fn edit_step_output(&mut self, app: &mut App, task_id: i64, step: &str, value: &str) -> Result<(), String> {
        let safe = step.replace('/', "-").replace(' ', "_");
        let text = match self.edit_text(&format!("step-{safe}"), value)? {
            Ok(t) => t,
            Err(e) => {
                app.fail(e);
                return Ok(());
            }
        };
        if !app.connected {
            return Ok(());
        }
        match self.service.update_step_output(task_id, step, &text) {
            Ok(()) => app.step_output_saved(step, &text),
            Err(e) => app.fail(format!("failed to update step output: {e}")),
        }
        Ok(())
    }

    /// `e` on the log screen: the real log file, opened in
    /// `$EDITOR`; nothing is read back.
    fn edit_log(&mut self, app: &mut App, task: &proto::task::TaskInfo) -> Result<(), String> {
        let path = domain::instance::repo_logs_dir(Path::new(&task.project_path))
            .join(task.id.to_string())
            .join("task.log");
        if !path.is_file() {
            app.fail("no log file found for this task".to_owned());
            return Ok(());
        }
        if let Err(e) = self.with_editor(&path, None)? {
            app.fail(e);
        }
        Ok(())
    }

    /// `t`: attaches to, or switches to, the task's tmux
    /// session, waking it first when it is missing and the task is `tmux`.
    fn attach(&mut self, app: &mut App, task: &proto::task::TaskInfo) -> Result<(), String> {
        let project = if task.project_name.is_empty() {
            match &self.opts.scope {
                Scope::Project(name) => name.clone(),
                Scope::Global => String::new(),
            }
        } else {
            task.project_name.clone()
        };
        let prefix = domain::instance::tmux_session_prefix(&domain::task::sanitize_name(&project));
        let bare = format!("{prefix}{}", task.id);
        let slug = domain::task::slugify(&task.slug);
        let slugged = if slug.is_empty() { bare.clone() } else { format!("{bare}-{slug}") };
        let session = if self.service.has_session(&slugged) || slug.is_empty() {
            slugged.clone()
        } else if self.service.has_session(&bare) {
            bare
        } else {
            slugged.clone()
        };
        if !self.service.has_session(&session) {
            if task.status != "tmux" {
                app.fail(format!("no tmux session found for task #{}", task.id));
                return Ok(());
            }
            if let Err(e) = self.service.task_request(Request::WakeTask { task_id: task.id }) {
                app.fail(format!("failed to wake tmux session for task #{}: {e}", task.id));
                return Ok(());
            }
        }
        let target = format!("={session}");
        let inside = std::env::var("TMUX").is_ok_and(|v| !v.is_empty());
        if inside && self.opts.nested_attach != "nest" {
            if let Err(e) = self.service.tmux_run(&["switch-client", "-t", &target]) {
                app.fail(format!("failed to switch to tmux session: {e}"));
                return Ok(());
            }
        } else {
            self.suspend()?;
            // The attach's own failure is not reported.
            let _attached = self.service.run_interactive("tmux", &["attach-session", "-t", &target], inside);
            self.resume()?;
        }
        self.refresh(app);
        Ok(())
    }

    /// `text` after editing it in `$EDITOR` through a temporary file. The outer
    /// result is a terminal failure; the inner one the editor's or the file's.
    fn edit_text(&mut self, name: &str, text: &str) -> Result<Result<String, String>, String> {
        let path = temp_path(name);
        let edited = match std::fs::write(&path, text) {
            Ok(()) => self.with_editor(&path, None).map(|edited| {
                edited.and_then(|()| std::fs::read_to_string(&path).map_err(|e| format!("failed to read temp file: {e}")))
            }),
            Err(e) => Ok(Err(format!("failed to write temp file: {e}"))),
        };
        let _removed = std::fs::remove_file(&path);
        edited
    }

    /// Hands the terminal to `$EDITOR` (default `vi`), at `line` when it takes
    /// one, and takes it back.
    /// The outer result is a terminal failure; the inner one the editor's.
    fn with_editor(&mut self, path: &Path, line: Option<usize>) -> Result<Result<(), String>, String> {
        let editor = std::env::var("EDITOR").ok().filter(|e| !e.is_empty()).unwrap_or_else(|| "vi".to_owned());
        self.suspend()?;
        let result =
            self.service.run_editor(&editor, path, line).map_err(|e| format!("editor exited with error: {e}"));
        self.resume()?;
        Ok(result)
    }
}

/// A fresh temporary file name, `sakusen-<field>-<n>.md`.
fn temp_path(field: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!("sakusen-{field}-{}-{nanos}.md", std::process::id()))
}
