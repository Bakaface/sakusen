//! Screen state and key handling, free of terminal and daemon I/O so it can
//! be tested directly. Keys are the key names of [`crate::keys`].
//! Work that needs the daemon, git or an editor is returned as an
//! [`Effect`]; the loop performs it and reports back.

use crate::chrome::{self, Hint, hint};
use crate::form::{Form, FormDefaults, Mode, Request, Submit};
use crate::help;
use crate::history::History;
use crate::keys::{delete_word_backward, printable};
use crate::list::ListView;
use crate::logs::{LogAction, LogView, Viewport};
use crate::overlay;
use crate::routines::RoutineView;
use crate::selector::{self, Kind, Outcome, Selector};
use crate::steps;
use crate::style;
use crate::task_info::TaskInfoView;
use crate::verbs;
use domain::text::quote;
use proto::StepInfo;
use proto::task::TaskInfo;
use ratatui::text::{Line, Span};

/// The priority picker's rows and hint.
const PRIORITIES: [&str; 4] = ["low", "medium", "high", "urgent"];
const PRIORITY_HINT: &[Hint] =
    &[hint("j/k", "navigate", 1), hint("enter", "select", 0), hint("1-4", "quick select", 1), hint("esc", "cancel", 0)];
/// The branch picker's footer.
const BRANCH_HINTS: &[Hint] = &[hint("type", "to filter", 0), hint("enter", "select", 0), hint("esc", "cancel", 0)];

/// Ticks an inline error stays.
const ERROR_TTL: i32 = 5;

/// Lines of the viewer screen around its body.
const VIEWER_CHROME: usize = 7;

/// Work the loop must do after a key.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    None,
    Quit,
    /// Reload the list now.
    Refresh,
    /// Load a task's submitted definition.
    LoadWorkflow { task_id: i64, name: String },
    /// A confirmed task action.
    Confirmed { action: String, task_id: i64 },
    DetachBranch(i64),
    AttachBranch(i64),
    /// Edit a task field in `$EDITOR`.
    EditField { task_id: i64, field: &'static str, value: String },
    /// List local branches for the picker.
    LoadBranches,
    /// List local branches for a composer branch picker.
    LoadComposerBranches,
    /// List the project's tracks for the composer.
    LoadTracks,
    CreateBranchTask(String),
    /// Fetch the shown task's log from an offset.
    LoadLogs { task_id: i64, offset: i64 },
    /// Open the task's log file in `$EDITOR`.
    EditLog(Box<TaskInfo>),
    /// Attach to the task's tmux session.
    Attach(Box<TaskInfo>),
    /// Fetch the shown task's fanout children.
    LoadFanout(i64),
    /// Copy text to the clipboard; `what` names it in the status.
    Copy { text: String, what: &'static str },
    /// Load a task's steps for the step context chords.
    LoadSteps { task_id: i64, action: &'static str },
    /// Edit a step's context in `$EDITOR`.
    EditStepContext { task_id: i64, step: String, value: String },
    /// Create a task from the composer; `blocks` is the task the new
    /// one must block.
    CreateTask { req: Box<proto::task::CreateTaskRequest>, blocks: Option<i64> },
    /// Continue a task, with a new input and workflow for a finished one.
    ContinueTask { task_id: i64, workflow: String, prompt: String },
    /// Retry a task from a top-level step.
    Retry { task_id: i64, step: String },
    /// Set a task's priority.
    SetPriority { task_id: i64, priority: String },
    /// Run an action verb from the command line.
    Verb(crate::verbs::Verb),
    /// Load the project's routines.
    LoadRoutines,
    /// Load a routine's runs.
    LoadRoutineRuns(String),
    /// Pause or resume a routine, then reload the list.
    SetRoutinePaused { name: String, paused: bool },
    /// Fire a routine now, then reload the list.
    FireRoutine { name: String, input: String },
    /// Edit the composer's input in `$EDITOR`.
    EditPrompt(String),
}

/// A bottom-line message and the ticks it has left; an error shows as
/// `Error: <text>` in `danger`.
pub(crate) struct Status {
    pub(crate) text: String,
    ttl: i32,
    pub(crate) error: bool,
}

impl Status {
    fn error(text: String) -> Status {
        Status { text, ttl: ERROR_TTL, error: true }
    }
}

/// The step-context viewer, here showing a
/// submitted workflow definition read-only.
pub(crate) struct Viewer {
    /// Heading before the name; `Step Context` for a step's context.
    pub(crate) heading: String,
    pub(crate) name: String,
    pub(crate) body: String,
    pub(crate) editable: bool,
    /// The task whose step is shown.
    pub(crate) task_id: i64,
    /// First body line shown.
    pub(crate) offset: usize,
    pending_g: bool,
    /// The help overlay is open.
    show_help: bool,
}

impl Viewer {
    fn new(heading: &str, name: &str, body: String, editable: bool, task_id: i64) -> Viewer {
        Viewer {
            heading: heading.to_owned(),
            name: name.to_owned(),
            body,
            editable,
            task_id,
            offset: 0,
            pending_g: false,
            show_help: false,
        }
    }
}

pub(crate) enum Screen {
    List,
    Viewer(Viewer),
    /// The log screen; its state is [`App::logs`].
    Logs,
    /// The task info screen; its state is [`App::task_info`].
    TaskInfo,
    /// The composer; its state is [`App::form`].
    Form,
    /// The routine list; its state is [`App::routines`].
    Routines,
    /// A routine's runs.
    RoutineRuns,
}

pub(crate) struct App {
    pub(crate) list: ListView,
    pub(crate) screen: Screen,
    /// A daemon connection is open.
    pub(crate) connected: bool,
    /// The project directory; empty in global mode.
    pub(crate) project_path: String,
    connect_reported: bool,
    refresh_reported: bool,
    /// The full-screen error shown while the daemon is not reachable.
    pub(crate) modal: Option<String>,
    pub(crate) status: Option<Status>,
    pub(crate) quitting: bool,
    pub(crate) width: usize,
    pub(crate) height: usize,
    confirm: Option<(String, i64)>,
    /// The fully pinned workflow `n` or `N` asks to create a task from, and
    /// the task the new one would block.
    pinned_confirm: Option<(String, Option<(i64, String)>)>,
    /// First body line of the open help overlay.
    help_top: usize,
    chord: Option<String>,
    command: Option<String>,
    command_history: History,
    search: Option<String>,
    search_forward: bool,
    search_history: History,
    /// The open selection dialog.
    selector: Option<Selector>,
    /// The steps last loaded for the step context chords.
    task_steps: Vec<StepInfo>,
    /// The log screen's state, kept between openings.
    pub(crate) logs: Option<LogView>,
    /// The task info screen's state.
    pub(crate) task_info: Option<TaskInfoView>,
    /// Workflows of the loaded configuration, for task info progress.
    pub(crate) workflows: Vec<config::Workflow>,
    /// The loaded configuration, for the composer.
    pub(crate) config: Option<config::Config>,
    /// The composer, kept for the session.
    pub(crate) form: Form,
    /// The routine screens' state.
    pub(crate) routines: RoutineView,
}

impl App {
    pub(crate) fn new(list: ListView, project_path: String) -> App {
        App {
            list,
            screen: Screen::List,
            connected: false,
            project_path,
            connect_reported: false,
            refresh_reported: false,
            modal: None,
            status: None,
            quitting: false,
            width: 0,
            height: 0,
            confirm: None,
            pinned_confirm: None,
            help_top: 0,
            chord: None,
            command: None,
            command_history: History::new(50),
            search: None,
            search_forward: true,
            search_history: History::new(50),
            selector: None,
            task_steps: Vec::new(),
            logs: None,
            task_info: None,
            workflows: Vec::new(),
            config: None,
            form: Form::new(&FormDefaults::default(), "", ""),
            routines: RoutineView::default(),
        }
    }

    /// Takes the configuration and the project's saved form defaults.
    pub(crate) fn configure(&mut self, config: Option<config::Config>, defaults: &FormDefaults) {
        let (base, template) =
            config.as_ref().map(|c| (c.base_branch.clone(), c.branch_template.clone())).unwrap_or_default();
        self.form = Form::new(defaults, &base, &template);
        self.config = config;
    }

    // --- results from the loop ---

    pub(crate) fn connected(&mut self, tasks: Vec<TaskInfo>) {
        self.connected = true;
        self.list.set_tasks(tasks);
    }

    /// A failed connection shows the modal once; the quiet retries
    /// that follow do not raise it again.
    pub(crate) fn connect_failed(&mut self, error: String) {
        if !self.connect_reported {
            self.connect_reported = true;
            self.modal = Some(error);
        }
    }

    /// A background reload.
    pub(crate) fn tasks_loaded(&mut self, tasks: Vec<TaskInfo>) {
        self.refresh_reported = false;
        self.list.set_tasks(tasks);
        self.refresh_log_header();
        self.refresh_task_info();
    }

    /// The open task info follows reloads; a task no longer listed keeps
    /// its last state.
    fn refresh_task_info(&mut self) {
        if !matches!(self.screen, Screen::TaskInfo) {
            return;
        }
        let Some(v) = self.task_info.as_mut() else {
            return;
        };
        if let Some(t) = self.list.all_tasks.iter().find(|t| t.id == v.task.id) {
            v.set_task(t.clone());
        }
    }

    /// The children request to make after a reload, while task info shows a
    /// task whose workflow has a fanout step.
    pub(crate) fn fanout_poll(&self) -> Option<Effect> {
        if !matches!(self.screen, Screen::TaskInfo) || !self.connected {
            return None;
        }
        let v = self.task_info.as_ref()?;
        v.has_fanout().then_some(Effect::LoadFanout(v.task.id))
    }

    pub(crate) fn fanout_loaded(&mut self, task_id: i64, children: Vec<proto::task::FanoutChildInfo>) {
        if let Some(v) = self.task_info.as_mut() {
            v.set_children(task_id, children);
        }
    }

    /// The routine list arrived; off the routine screens it
    /// only updates the kept state.
    pub(crate) fn routines_loaded(&mut self, defs: Vec<proto::routine::RoutineInfo>) {
        self.routines.set_defs(defs);
    }

    /// A routine's runs arrived.
    pub(crate) fn routine_runs_loaded(&mut self, runs: Vec<TaskInfo>) {
        self.routines.set_runs(runs);
    }

    /// Text back from the editor replaces a non-empty composer input.
    pub(crate) fn prompt_edited(&mut self, text: &str) {
        let text = text.trim();
        if !text.is_empty() {
            self.form.set_input(text);
        }
    }

    /// A copy succeeded.
    pub(crate) fn copied(&mut self, what: &str) {
        self.set_status(&format!("Copied {what} to clipboard"), 2);
    }

    /// The log header follows title changes from reloads.
    fn refresh_log_header(&mut self) {
        let Some(v) = self.logs.as_mut() else {
            return;
        };
        if let Some(t) = self.list.all_tasks.iter().find(|t| t.id == v.task.id) {
            v.task.title.clone_from(&t.title);
            v.task.input.clone_from(&t.input);
        }
    }

    /// A failed reload shows the modal once per outage; polling
    /// carries on.
    pub(crate) fn refresh_failed(&mut self, error: String) {
        self.list.refreshing = false;
        if !self.refresh_reported {
            self.refresh_reported = true;
            self.modal = Some(error);
        }
    }

    /// An inline error on the bottom line.
    pub(crate) fn fail(&mut self, error: String) {
        self.status = Some(Status::error(error));
    }

    /// A failed log poll: an inline error unless a message already shows,
    /// so the poll repeating each second cannot cut that message short.
    pub(crate) fn log_poll_failed(&mut self, error: String) {
        if self.status.is_none() {
            self.fail(error);
        }
    }

    pub(crate) fn task_updated(&mut self, task: TaskInfo) {
        self.list.update_task(task);
        self.refresh_log_header();
        self.refresh_task_info();
    }

    /// The log request to make on this tick, while the log screen shows.
    pub(crate) fn log_poll(&self) -> Option<Effect> {
        if !matches!(self.screen, Screen::Logs) || !self.connected {
            return None;
        }
        let (task_id, offset) = self.logs.as_ref()?.next_request();
        Some(Effect::LoadLogs { task_id, offset })
    }

    /// A log response.
    pub(crate) fn logs_loaded(&mut self, task_id: i64, offset: i64, lines: Vec<String>, total: i64) {
        let view = self.log_view();
        if let Some(v) = self.logs.as_mut() {
            v.apply(task_id, offset, lines, total, view);
        }
    }

    fn log_view(&self) -> Viewport {
        self.logs
            .as_ref()
            .map_or(Viewport { rows: 1, inner: 1 }, |v| v.viewport_size(self.width, self.height))
    }

    /// `l` opens the log screen in follow mode and asks for the whole log.
    fn open_logs(&mut self) -> Effect {
        let Some(task) = self.shown_task().cloned() else {
            return Effect::None;
        };
        let task_id = task.id;
        match self.logs.as_mut() {
            Some(v) => v.reopen(task),
            None => self.logs = Some(LogView::new(task)),
        }
        self.screen = Screen::Logs;
        if !self.connected {
            return Effect::None;
        }
        Effect::LoadLogs { task_id, offset: 0 }
    }

    /// Keys on the log screen; the confirmation prompt comes first.
    fn logs_key(&mut self, key: &str) -> Effect {
        if self.confirm.is_some() {
            return self.confirm_key(key);
        }
        let view = self.log_view();
        let Some(v) = self.logs.as_mut() else {
            self.screen = Screen::List;
            return Effect::None;
        };
        match v.key(key, view) {
            LogAction::None => Effect::None,
            LogAction::Attach => Effect::Attach(Box::new(v.task.clone())),
            LogAction::Back => {
                self.screen = Screen::List;
                Effect::None
            }
            LogAction::Stop => {
                if self.connected {
                    self.confirm = Some(("stop".to_owned(), v.task.id));
                }
                Effect::None
            }
            LogAction::EditLog => Effect::EditLog(Box::new(v.task.clone())),
        }
    }

    pub(crate) fn task_deleted(&mut self, id: i64) {
        self.list.remove_task(id);
    }

    /// A task the TUI created moves the cursor to the top.
    pub(crate) fn task_created(&mut self, task: TaskInfo) {
        self.close_composer();
        self.list.update_task(task);
        self.list.goto_top();
    }

    /// Back to the list once the composer's create went through.
    pub(crate) fn close_composer(&mut self) {
        if matches!(self.screen, Screen::Form) {
            self.screen = Screen::List;
        }
    }

    /// A rejected create: inline in the composer when it is open, else on
    /// the bottom line.
    pub(crate) fn create_failed(&mut self, error: String) {
        if matches!(self.screen, Screen::Form) {
            self.form.error = error;
        } else {
            self.fail(error);
        }
    }

    /// `<Field> updated` for 2 ticks.
    pub(crate) fn field_updated(&mut self, field: &str) {
        self.set_status(&format!("{} updated", chrome::capitalize(field)), 2);
    }

    /// `b`: the `Select Branch` popover over the loaded branches.
    pub(crate) fn branches_loaded(&mut self, branches: Vec<String>) {
        let rows = branches
            .into_iter()
            .map(|b| selector::Row { label: b, description: String::new(), style: style::fg(), disabled: false })
            .collect();
        self.selector = Some(
            Selector::filterable(Kind::Branch, "Select Branch", rows)
                .fuzzy()
                .with_hints(BRANCH_HINTS)
                .esc_cancels()
                .with_empty("no matching branches"),
        );
    }

    /// Branches for the composer's open branch picker.
    pub(crate) fn composer_branches_loaded(&mut self, result: Result<Vec<String>, String>) {
        self.form.branches_loaded(result);
    }

    /// Tracks for the composer's track picker: slug and description.
    pub(crate) fn tracks_loaded(&mut self, result: Result<Vec<proto::track::TrackInfo>, String>) {
        self.form.tracks_loaded(result.map(|t| t.into_iter().map(|t| (t.slug, t.description)).collect()));
    }

    /// One second passed: age the status message.
    pub(crate) fn tick(&mut self) {
        if let Some(s) = &mut self.status {
            s.ttl -= 1;
            if s.ttl <= 0 {
                self.status = None;
            }
        }
        if self.list.loading {
            self.list.tick_spinner();
        }
    }

    pub(crate) fn set_status(&mut self, text: &str, ttl: i32) {
        self.status = Some(Status { text: text.to_owned(), ttl, error: false });
    }

    /// The definition arrived: open it read-only in the viewer, or show
    /// the load error.
    pub(crate) fn workflow_loaded(&mut self, name: &str, result: Result<String, String>) {
        match result {
            Ok(yaml) => {
                let task_id = self.shown_task().map_or(0, |t| t.id);
                self.screen = Screen::Viewer(Viewer::new("Workflow YAML", name, yaml, false, task_id));
            }
            Err(e) => self.fail(e),
        }
    }

    /// `oa` and `ea`: load the shown task's steps.
    fn open_steps(&mut self, action: &'static str) -> Effect {
        let Some(task_id) = self.shown_task().map(|t| t.id) else {
            return Effect::None;
        };
        if !self.connected {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        Effect::LoadSteps { task_id, action }
    }

    /// The steps arrived: a single openable step opens
    /// directly, otherwise the picker shows them all.
    pub(crate) fn steps_loaded(&mut self, task_id: i64, action: &str, result: Result<Vec<StepInfo>, String>) -> Effect {
        let steps = match result {
            Ok(s) if s.is_empty() => {
                self.fail(format!("task #{task_id} has no workflow steps"));
                return Effect::None;
            }
            Ok(s) => s,
            Err(e) => {
                self.fail(format!("failed to get task steps: {e}"));
                return Effect::None;
            }
        };
        if action == "retry" {
            return self.retry_steps_loaded(task_id, steps);
        }
        self.task_steps = steps;
        let openable: Vec<&StepInfo> = self.task_steps.iter().filter(|s| steps::openable(s)).collect();
        if let [only] = openable.as_slice()
            && (action == "view" || steps::editable(only))
        {
            let name = only.name.clone();
            return self.step_action(task_id, &name, action);
        }
        self.selector = Some(steps::picker(task_id, &self.task_steps, action));
        Effect::None
    }

    /// `r`: a finished or paused task loads its steps.
    fn retry_selected(&mut self) -> Effect {
        let Some(t) = self.list.selected() else {
            return Effect::None;
        };
        if !self.connected || !matches!(t.status.as_str(), "failed" | "merge-failed" | "completed" | "tmux") {
            return Effect::None;
        }
        Effect::LoadSteps { task_id: t.id, action: "retry" }
    }

    /// The retry steps arrived: one top-level step retries at
    /// once, several open the `Retry From Step` picker.
    fn retry_steps_loaded(&mut self, task_id: i64, steps: Vec<StepInfo>) -> Effect {
        self.task_steps = steps::top_level(steps);
        if let [only] = self.task_steps.as_slice() {
            return Effect::Retry { task_id, step: only.name.clone() };
        }
        let current = self.list.all_tasks.iter().find(|t| t.id == task_id).map(|t| t.current_step.clone()).unwrap_or_default();
        self.selector = Some(steps::retry_picker(task_id, &current, &self.task_steps));
        Effect::None
    }

    /// `p`: the priority picker, its cursor on `low`.
    fn open_priority(&mut self) {
        let Some(t) = self.list.selected() else {
            return;
        };
        if !self.connected {
            return;
        }
        let rows = PRIORITIES
            .iter()
            .map(|p| selector::Row {
                label: (*p).to_owned(),
                description: String::new(),
                style: style::priority(p),
                disabled: false,
            })
            .collect();
        self.selector = Some(Selector::new(Kind::Priority, "Select Priority", rows, PRIORITY_HINT, t.id, ""));
    }

    /// Views or edits a step's context.
    fn step_action(&mut self, task_id: i64, name: &str, action: &str) -> Effect {
        let Some(step) = self.task_steps.iter().find(|s| s.name == name) else {
            self.fail(format!("step {} not found", quote(name)));
            return Effect::None;
        };
        if action == "edit" {
            if !steps::editable(step) {
                self.set_status(&format!("step {} is not editable yet", quote(name)), 3);
                return Effect::None;
            }
            return Effect::EditStepContext { task_id, step: name.to_owned(), value: step.context.clone() };
        }
        let viewer = Viewer::new("Step Context", name, steps::body(step), steps::editable(step), task_id);
        self.screen = Screen::Viewer(viewer);
        Effect::None
    }

    /// A step's context was saved: the step counts as
    /// completed and the viewer shows the new text.
    pub(crate) fn step_context_saved(&mut self, name: &str, context: &str) {
        if let Some(step) = self.task_steps.iter_mut().find(|s| s.name == name) {
            step.context = context.to_owned();
            step.status = "completed".to_owned();
            if let Screen::Viewer(v) = &mut self.screen
                && v.heading == "Step Context"
                && v.name == name
            {
                v.body = context.to_owned();
                v.editable = !context.is_empty();
            }
        }
        self.set_status(&format!("step {} context saved · already-run steps won't see this", quote(name)), 4);
    }

    /// Keys of an open selection dialog.
    fn selector_key(&mut self, key: &str) -> Effect {
        let Some(sel) = self.selector.as_mut() else {
            return Effect::None;
        };
        match sel.key(key) {
            Outcome::None => Effect::None,
            Outcome::Cancelled => {
                self.selector = None;
                Effect::None
            }
            Outcome::Chosen => {
                let (kind, task_id, cursor) = (sel.kind, sel.task_id, sel.cursor);
                // A filterable dialog's choice is its row's label.
                let action = if matches!(kind, Kind::Workflow | Kind::Routine | Kind::Branch) {
                    sel.current_label().unwrap_or_default().to_owned()
                } else {
                    sel.action.clone()
                };
                self.selector = None;
                match kind {
                    Kind::StepContext => {
                        let name = self.task_steps.get(cursor).map(|s| s.name.clone()).unwrap_or_default();
                        self.step_action(task_id, &name, &action)
                    }
                    Kind::RetryStep => {
                        let step = self.task_steps.get(cursor).map(|s| s.name.clone()).unwrap_or_default();
                        Effect::Retry { task_id, step }
                    }
                    Kind::Priority => {
                        let priority = PRIORITIES.get(cursor).copied().unwrap_or_default().to_owned();
                        Effect::SetPriority { task_id, priority }
                    }
                    Kind::Workflow => self.launch_workflow(&action),
                    Kind::Routine => self.launch_routine(&action),
                    Kind::Branch => Effect::CreateBranchTask(action),
                    Kind::Pick => Effect::None,
                }
            }
        }
    }

    // --- keys ---

    pub(crate) fn handle_key(&mut self, key: &str) -> Effect {
        // Any key clears the modal and the status message, and is then
        // handled normally.
        self.modal = None;
        self.status = None;
        match self.help() {
            Some((_, groups)) => {
                let total = help::body_len(&groups);
                if let Some(top) = help::scroll(self.help_top, key, total, help::rows(self.height)) {
                    self.help_top = top;
                    return Effect::None;
                }
            }
            None => self.help_top = 0,
        }
        match self.screen {
            Screen::List => self.list_key(key),
            Screen::Viewer(_) => self.viewer_key(key),
            Screen::Logs => self.logs_key(key),
            Screen::TaskInfo => self.task_info_key(key),
            Screen::Form => self.form_key(key),
            Screen::Routines => self.routine_list_key(key),
            Screen::RoutineRuns => self.routine_runs_key(key),
        }
    }

    /// `P`: the routine list, loading, when connected in a
    /// project.
    fn open_routines(&mut self) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        self.screen = Screen::Routines;
        self.routines.loading = true;
        Effect::LoadRoutines
    }

    /// Keys on the routine list.
    fn routine_list_key(&mut self, key: &str) -> Effect {
        if self.routines.move_list(key) {
            return Effect::None;
        }
        match key {
            "q" | "ctrl+c" => {
                self.quitting = true;
                Effect::Quit
            }
            "esc" => {
                self.screen = Screen::List;
                Effect::None
            }
            "enter" => {
                let Some(name) = self.routines.selected().map(|r| r.name.clone()) else {
                    return Effect::None;
                };
                self.routines.selected_name.clone_from(&name);
                self.routines.runs_cursor = 0;
                self.routines.runs_loading = true;
                self.screen = Screen::RoutineRuns;
                Effect::LoadRoutineRuns(name)
            }
            " " => {
                let Some(r) = self.routines.selected() else {
                    return Effect::None;
                };
                // An on-demand routine has no trigger to stop.
                if r.cadence.is_empty() && r.after.is_empty() {
                    let text = format!("routine {} is on-demand — nothing to pause", quote(&r.name));
                    self.set_status(&text, 1);
                    return Effect::None;
                }
                Effect::SetRoutinePaused { name: r.name.clone(), paused: !r.paused }
            }
            "r" => match self.routines.selected().map(|r| r.name.clone()) {
                Some(name) => self.launch_routine(&name),
                None => Effect::None,
            },
            _ => Effect::None,
        }
    }

    /// Keys on a routine's runs; runs cannot be opened.
    fn routine_runs_key(&mut self, key: &str) -> Effect {
        if self.routines.move_runs(key) {
            return Effect::None;
        }
        match key {
            "q" | "ctrl+c" => {
                self.quitting = true;
                Effect::Quit
            }
            "esc" => {
                self.screen = Screen::Routines;
                Effect::LoadRoutines
            }
            _ => Effect::None,
        }
    }

    /// Runs a routine by name: one needing an input opens the
    /// routine input mode, any other fires at once.
    fn launch_routine(&mut self, name: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        let Some(config) = &self.config else {
            return Effect::None;
        };
        let Some(r) = config.routines.iter().find(|r| r.name == name) else {
            self.fail(format!("unknown routine: {name}"));
            return Effect::None;
        };
        if config.workflow(&r.workflow).is_some_and(|w| config::routines::requires_input(r, &w)) {
            self.form.open(Mode::Routine(name.to_owned()), Vec::new(), Vec::new(), None);
            self.screen = Screen::Form;
            return Effect::None;
        }
        self.set_status(&format!("ran routine {}", quote(name)), 1);
        Effect::FireRoutine { name: name.to_owned(), input: String::new() }
    }

    /// `:RunRoutine [name]`: the `Run Routine` picker, or the
    /// named routine launched at once.
    fn run_routine_command(&mut self, arg: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        let Some(config) = &self.config else {
            self.fail("no config loaded".to_owned());
            return Effect::None;
        };
        if !arg.is_empty() {
            if !config.routines.iter().any(|r| r.name == arg) {
                self.fail(format!("unknown routine: {arg}"));
                return Effect::None;
            }
            return self.launch_routine(arg);
        }
        if config.routines.is_empty() {
            self.fail("no routines configured".to_owned());
            return Effect::None;
        }
        let rows = config
            .routines
            .iter()
            .map(|r| selector::Row {
                label: r.name.clone(),
                description: r.description.clone(),
                style: ratatui::style::Style::default(),
                disabled: false,
            })
            .collect();
        self.selector = Some(Selector::filterable(Kind::Routine, "Run Routine", rows));
        Effect::None
    }

    /// Non-hidden workflow names, or `default` when none is configured.
    fn workflow_names(&self) -> Vec<String> {
        self.workflow_rows().into_iter().map(|(n, _)| n).collect()
    }

    /// Non-hidden workflows with their descriptions, or `default` when none
    /// is configured.
    fn workflow_rows(&self) -> Vec<(String, String)> {
        match &self.config {
            Some(c) if !c.workflows.is_empty() => {
                c.workflows.iter().filter(|w| !w.hidden).map(|w| (w.name.clone(), w.description.clone())).collect()
            }
            _ => vec![("default".to_owned(), String::new())],
        }
    }

    /// Opens the composer in `mode`, on `workflow` or the default one.
    fn open_composer(&mut self, mode: Mode, workflow: Option<&str>) {
        let defs = self.config.as_ref().map(|c| c.workflows.clone()).unwrap_or_default();
        self.form.open(mode, self.workflow_rows(), defs, workflow);
        self.screen = Screen::Form;
    }

    fn config_workflow(&self, name: &str) -> Option<config::Workflow> {
        self.config.as_ref().and_then(|c| c.workflows.iter().find(|w| w.name == name).cloned())
    }

    /// `n` and `N`: needs a connection and a
    /// project. A fully pinned workflow asks before creating the task.
    fn open_new_task(&mut self, blocks: Option<(i64, String)>) {
        if !self.connected || self.project_path.is_empty() {
            return;
        }
        let names = self.workflow_names();
        let selected = names
            .iter()
            .find(|n| **n == self.form.default_workflow)
            .or_else(|| names.first())
            .cloned()
            .unwrap_or_default();
        if self.config_workflow(&selected).is_some_and(|w| w.is_fully_spec()) {
            self.pinned_confirm = Some((selected, blocks));
            return;
        }
        self.open_new_task_form(blocks, None);
    }

    /// The composer for a new task, blocking `blocks` when set.
    fn open_new_task_form(&mut self, blocks: Option<(i64, String)>, workflow: Option<&str>) {
        let mode = match blocks {
            Some((id, title)) => Mode::Blocking { id, title },
            None => Mode::New,
        };
        self.open_composer(mode, workflow);
    }

    /// The fully pinned workflow prompt: `y` creates the task, `e` opens
    /// the composer with the pins locked.
    fn pinned_confirm_key(&mut self, key: &str) -> Effect {
        match key {
            "y" => {
                let Some((name, blocks)) = self.pinned_confirm.take() else {
                    return Effect::None;
                };
                let Some(w) = self.config_workflow(&name) else {
                    return Effect::None;
                };
                let req = self.pinned_request(&w);
                Effect::CreateTask { req: Box::new(req), blocks: blocks.map(|(id, _)| id) }
            }
            "e" => {
                if let Some((name, blocks)) = self.pinned_confirm.take() {
                    self.open_new_task_form(blocks, Some(&name));
                }
                Effect::None
            }
            "n" | "esc" => {
                self.pinned_confirm = None;
                Effect::None
            }
            _ => Effect::None,
        }
    }

    /// The request creating a task from a fully pinned workflow. The pin's
    /// worktree is the workflow's, so it is left to the daemon and never
    /// saved as the project default.
    fn pinned_request(&self, w: &config::Workflow) -> proto::task::CreateTaskRequest {
        let p = &w.pins;
        proto::task::CreateTaskRequest {
            input: p.input.clone(),
            workflow: w.name.clone(),
            branch_name: p.branch.clone(),
            target_branch: p.target.clone(),
            checkout_branch: p.checkout.clone(),
            workdir: p.workdir.clone(),
            project_path: self.project_path.clone(),
            branch_mode: Some(self.form.chosen_branch_mode()),
            persist_defaults: true,
            ..Default::default()
        }
    }

    /// Every workflow name, hidden ones included, or `default` when none
    /// is configured.
    fn all_workflow_names(&self) -> Vec<String> {
        match &self.config {
            Some(c) if !c.workflows.is_empty() => c.workflows.iter().map(|w| w.name.clone()).collect(),
            _ => vec!["default".to_owned()],
        }
    }

    fn routine_names(&self) -> Vec<String> {
        self.config.as_ref().map(|c| c.routines.iter().map(|r| r.name.clone()).collect()).unwrap_or_default()
    }

    /// `:RunTask [name]`: the `Run Task` picker, or the named
    /// workflow launched at once.
    fn run_task_command(&mut self, arg: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        let Some(config) = &self.config else {
            self.fail("no config loaded".to_owned());
            return Effect::None;
        };
        let names = self.all_workflow_names();
        if !arg.is_empty() {
            if !names.iter().any(|n| n == arg) {
                self.fail(format!("unknown workflow: {arg}"));
                return Effect::None;
            }
            return self.launch_workflow(arg);
        }
        if names.is_empty() {
            self.fail("no workflows configured".to_owned());
            return Effect::None;
        }
        let rows = names
            .iter()
            .map(|n| selector::Row {
                label: n.clone(),
                description: config.workflows.iter().find(|w| &w.name == n).map(|w| w.description.clone()).unwrap_or_default(),
                style: ratatui::style::Style::default(),
                disabled: false,
            })
            .collect();
        self.selector = Some(Selector::filterable(Kind::Workflow, "Run Task", rows));
        Effect::None
    }

    /// Starts a workflow chosen by name: a fully pinned one
    /// creates its task at once, any other opens the composer on it.
    fn launch_workflow(&mut self, name: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        let Some(w) = self.config_workflow(name) else {
            self.fail(format!("unknown workflow: {name}"));
            return Effect::None;
        };
        if w.is_fully_spec() {
            let req = self.pinned_request(&w);
            return Effect::CreateTask { req: Box::new(req), blocks: None };
        }
        self.open_new_task_form(None, Some(name));
        Effect::None
    }

    /// An action verb's result: the returned task updates its
    /// row, removed tasks leave the list, and the message shows for 4
    /// ticks.
    pub(crate) fn verb_done(&mut self, done: verbs::Done) {
        if let Some(t) = done.task {
            self.list.update_task(t);
        }
        for id in done.removed {
            self.list.remove_task(id);
        }
        if !done.message.is_empty() {
            self.set_status(&done.message, 4);
        }
    }

    /// `:<verb> [args]`: the entered text reaches
    /// the verb.
    fn verb_command(&mut self, verb: &str, args: &str) -> Effect {
        if !self.connected && verbs::needs_daemon(verb) {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        match verbs::parse(verb, args) {
            Ok(v) => Effect::Verb(v),
            Err(e) => {
                self.fail(e);
                Effect::None
            }
        }
    }

    /// `tab` at the command line: completes the arguments of
    /// `RunTask` and `RunRoutine`.
    fn complete_command(&self, input: &str) -> Option<String> {
        self.config.as_ref()?;
        complete_run(input, "RunTask", &self.all_workflow_names())
            .or_else(|| complete_run(input, "RunRoutine", &self.routine_names()))
    }

    /// `c`: asks to continue a task awaiting approval, opens
    /// the continue composer for a finished one, and asks to advance or
    /// finalize a paused tmux task.
    fn continue_selected(&mut self) -> Effect {
        let Some(t) = self.list.selected().cloned() else {
            return Effect::None;
        };
        if !self.connected {
            return Effect::None;
        }
        match t.status.as_str() {
            "awaiting-approval" => self.confirm = Some(("continue".to_owned(), t.id)),
            "completed" | "failed" | "merge-failed" => {
                self.open_composer(Mode::Continue { id: t.id, title: t.title.clone() }, Some(&t.workflow));
            }
            "tmux" => {
                let more = self
                    .config_workflow(&t.workflow)
                    .is_some_and(|w| usize::try_from(t.step_index).is_ok_and(|i| i < w.steps.len()));
                let action = if more { "advance" } else { "finalize" };
                self.confirm = Some((action.to_owned(), t.id));
            }
            _ => {}
        }
        Effect::None
    }

    /// Keys on the composer: its help overlay first, then the composer's
    /// own keys.
    fn form_key(&mut self, key: &str) -> Effect {
        let f = &mut self.form;
        if f.show_help {
            if matches!(key, "ctrl+h" | "esc") {
                f.show_help = false;
            }
            return Effect::None;
        }
        // The routine input has no help; there ctrl+h is the terminal's
        // backspace.
        let key = match (key, &f.mode) {
            ("ctrl+h", Mode::Routine(_)) => "backspace",
            ("ctrl+h", _) => {
                f.show_help = true;
                return Effect::None;
            }
            _ => key,
        };
        match f.key(key) {
            Request::None => Effect::None,
            Request::Submit => self.form_submit(),
            Request::Cancel => {
                self.screen = Screen::List;
                Effect::None
            }
            Request::Editor => Effect::EditPrompt(self.form.input.value()),
            Request::LoadBranches => Effect::LoadComposerBranches,
            Request::LoadTracks => Effect::LoadTracks,
        }
    }

    /// Whether the workflow lets the composer submit an empty input: it pins
    /// one, or its first step runs in tmux.
    fn allows_empty_input(&self, name: &str) -> bool {
        let (Some(c), Some(w)) = (self.config.as_ref(), self.config_workflow(name)) else {
            return false;
        };
        !w.pins.input.is_empty() || w.steps.first().is_some_and(|s| c.step_is_tmux(&w, s))
    }

    /// `enter` in the composer.
    fn form_submit(&mut self) -> Effect {
        let empty_ok = self.allows_empty_input(self.form.workflow());
        let Some(submit) = self.form.submit(empty_ok, &self.project_path) else {
            return Effect::None;
        };
        // A create keeps the composer until it succeeds, so a failure
        // shows inline with the prompt intact.
        if let Submit::Create { req, blocks } = submit {
            return Effect::CreateTask { req, blocks };
        }
        self.screen = Screen::List;
        match submit {
            Submit::Create { req, blocks } => Effect::CreateTask { req, blocks },
            Submit::Continue { task_id, workflow, prompt } => Effect::ContinueTask { task_id, workflow, prompt },
            Submit::Routine { name, input } => {
                self.set_status(&format!("ran routine {}", quote(&name)), 1);
                Effect::FireRoutine { name, input }
            }
        }
    }

    /// The task the current screen acts on: task info's task, else the
    /// list's selection.
    fn shown_task(&self) -> Option<&TaskInfo> {
        match self.screen {
            Screen::TaskInfo => self.task_info.as_ref().map(|v| &v.task),
            _ => self.list.selected(),
        }
    }

    /// `enter` on the list: shows the selected task with its
    /// workflow resolved by name, and fetches fanout children.
    fn open_task_info(&mut self) -> Effect {
        let Some(task) = self.list.selected().cloned() else {
            return Effect::None;
        };
        let workflow = self.workflows.iter().find(|w| w.name == task.workflow).cloned();
        self.task_info = Some(TaskInfoView::new(task, workflow));
        self.screen = Screen::TaskInfo;
        self.fanout_poll().unwrap_or(Effect::None)
    }

    /// Keys on task info: the confirmation
    /// prompt, then help, then chords, then the screen's keys.
    fn task_info_key(&mut self, key: &str) -> Effect {
        if self.confirm.is_some() {
            return self.confirm_key(key);
        }
        if self.selector.is_some() {
            return self.selector_key(key);
        }
        let (width, height) = (self.width, self.height);
        let Some(v) = self.task_info.as_mut() else {
            self.screen = Screen::List;
            return Effect::None;
        };
        if v.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                v.show_help = false;
            }
            return Effect::None;
        }
        if key == "ctrl+h" {
            v.show_help = true;
            return Effect::None;
        }
        if let Some(first) = self.chord.take() {
            return match (first.as_str(), key) {
                ("g", "g") => {
                    v.scroll("top", width, height);
                    Effect::None
                }
                ("o", "w") => self.open_workflow(),
                ("o", "a") => self.open_steps("view"),
                ("e", "a") => self.open_steps("edit"),
                ("e", "d") => self.edit_field("input"),
                ("e", "t") => self.edit_field("title"),
                ("e", "c") => self.edit_field("context"),
                ("y", "d") => copy(&v.task.input, "input"),
                ("y", "c") => copy(&v.task.context, "context"),
                _ => Effect::None,
            };
        }
        match key {
            "g" | "o" | "e" | "y" => self.chord = Some(key.to_owned()),
            "esc" | "q" => self.screen = Screen::List,
            "ctrl+c" => {
                if self.connected {
                    self.confirm = Some(("stop".to_owned(), v.task.id));
                }
            }
            "t" => return Effect::Attach(Box::new(v.task.clone())),
            "l" => return self.open_logs(),
            _ => v.scroll(key, width, height),
        }
        Effect::None
    }

    /// Key dispatch on the list.
    fn list_key(&mut self, key: &str) -> Effect {
        if self.search.is_some() {
            return self.search_key(key);
        }
        if self.command.is_some() {
            return self.command_key(key);
        }
        if self.selector.is_some() {
            return self.selector_key(key);
        }
        if self.confirm.is_some() {
            return self.confirm_key(key);
        }
        if self.pinned_confirm.is_some() {
            return self.pinned_confirm_key(key);
        }
        if self.list.show_help {
            if key == "ctrl+h" || key == "esc" {
                self.list.show_help = false;
            }
            return Effect::None;
        }
        // A search stays active only through the keys that work it; any
        // other key ends it, then acts as usual.
        if self.list.has_active_search() && !matches!(key, "n" | "N" | "/" | "?") {
            self.list.clear_matches();
            if key == "esc" {
                return Effect::None;
            }
        }
        if let Some(effect) = self.chord_key(key) {
            return effect;
        }
        match key {
            "q" | "ctrl+c" => {
                self.quitting = true;
                return Effect::Quit;
            }
            "up" | "k" => self.list.move_up(),
            "down" | "j" => self.list.move_down(),
            "G" => self.list.goto_bottom(),
            " " => self.list.toggle_fold(),
            "l" => return self.open_logs(),
            "enter" => return self.open_task_info(),
            "pgdown" | "ctrl+d" => self.list.page_down(),
            "pgup" | "ctrl+u" => self.list.page_up(),
            "M" => self.confirm_for(|t| t.status == "merge-failed", "retry merge"),
            "R" => self.confirm_for(|t| matches!(t.status.as_str(), "completed" | "failed"), "revert"),
            "s" => self.confirm_for(|_| true, "stop"),
            "n" | "N" if self.list.has_active_search() => self.list.next_match(key == "N"),
            "n" => self.open_new_task(None),
            "N" => {
                if let Some(t) = self.list.selected() {
                    let blocks = (t.id, t.title.clone());
                    self.open_new_task(Some(blocks));
                }
            }
            "c" => return self.continue_selected(),
            "t" => {
                if let Some(t) = self.list.selected() {
                    return Effect::Attach(Box::new(t.clone()));
                }
            }
            "r" => return self.retry_selected(),
            "p" => self.open_priority(),
            "P" => return self.open_routines(),
            "D" | "A" => {
                if let Some(t) = self.list.selected()
                    && self.connected
                    && t.worktree
                    && !t.worktree_path.is_empty()
                {
                    if key == "D" && !t.worktree_detached {
                        return Effect::DetachBranch(t.id);
                    }
                    if key == "A" && t.worktree_detached {
                        return Effect::AttachBranch(t.id);
                    }
                }
            }
            "alt+b" => {
                self.list.branch_view = !self.list.branch_view;
                if self.list.branch_view {
                    self.list.show_branch = true;
                }
                self.list.apply_filter();
            }
            "b" => {
                if self.connected && !self.project_path.is_empty() {
                    return Effect::LoadBranches;
                }
            }
            "ctrl+h" => self.list.show_help = !self.list.show_help,
            "ctrl+r" => {
                if self.connected {
                    return Effect::Refresh;
                }
            }
            "/" | "?" => {
                self.search = Some(String::new());
                self.search_forward = key == "/";
            }
            ":" => self.command = Some(String::new()),
            "esc" => self.clear_search(),
            _ => {}
        }
        Effect::None
    }

    fn confirm_for(&mut self, applies: impl Fn(&TaskInfo) -> bool, action: &str) {
        if let Some(t) = self.list.selected()
            && self.connected
            && applies(t)
        {
            self.confirm = Some((action.to_owned(), t.id));
        }
    }

    fn clear_search(&mut self) {
        self.list.clear_matches();
    }

    /// Two-key chords. `Some` when the chord took the key.
    fn chord_key(&mut self, key: &str) -> Option<Effect> {
        if let Some(first) = self.chord.take() {
            let effect = match (first.as_str(), key) {
                ("d", "d") => {
                    self.confirm_for(|_| true, "delete");
                    Effect::None
                }
                ("g", "g") => {
                    self.list.goto_top();
                    Effect::None
                }
                ("z", "M") => {
                    self.list.fold_all(true);
                    Effect::None
                }
                ("z", "R") => {
                    self.list.fold_all(false);
                    Effect::None
                }
                ("z", "a") => {
                    self.list.toggle_fold();
                    Effect::None
                }
                ("z", "o") => {
                    self.list.set_fold(false);
                    Effect::None
                }
                ("z", "c") => {
                    self.list.set_fold(true);
                    Effect::None
                }
                ("z", "O") => {
                    self.list.set_subtree_fold(false);
                    Effect::None
                }
                ("z", "C") => {
                    self.list.set_subtree_fold(true);
                    Effect::None
                }
                ("z", "A") => {
                    self.list.toggle_subtree_fold();
                    Effect::None
                }
                ("z", "x") => {
                    self.list.reset_folds();
                    Effect::None
                }
                ("z", "j") => {
                    self.list.next_parent(true);
                    Effect::None
                }
                ("z", "k") => {
                    self.list.next_parent(false);
                    Effect::None
                }
                ("[", "z") => {
                    self.list.goto_parent();
                    Effect::None
                }
                ("]", "z") => {
                    self.list.goto_subtree_end();
                    Effect::None
                }
                ("o", "w") => self.open_workflow(),
                ("o", "a") => self.open_steps("view"),
                ("e", "a") => self.open_steps("edit"),
                ("e", "d") => self.edit_field("input"),
                ("e", "t") => self.edit_field("title"),
                ("e", "c") => self.edit_field("context"),
                _ => Effect::None,
            };
            return Some(effect);
        }
        if matches!(key, "d" | "g" | "o" | "e" | "z" | "[" | "]") {
            self.chord = Some(key.to_owned());
            return Some(Effect::None);
        }
        None
    }

    fn edit_field(&self, field: &'static str) -> Effect {
        let Some(t) = self.shown_task() else {
            return Effect::None;
        };
        let value = match field {
            "input" => t.input.clone(),
            "title" => t.title.clone(),
            _ => t.context.clone(),
        };
        Effect::EditField { task_id: t.id, field, value }
    }

    /// `ow`: a task with a submitted definition loads it;
    /// any other shows a status message.
    fn open_workflow(&mut self) -> Effect {
        if !self.connected {
            return Effect::None;
        }
        let Some(task) = self.shown_task() else {
            return Effect::None;
        };
        if !config::submitted::is_dynamic_name(&task.workflow) {
            self.set_status("task has no dynamic workflow", 3);
            return Effect::None;
        }
        Effect::LoadWorkflow { task_id: task.id, name: task.workflow.clone() }
    }

    /// Confirmation prompts.
    fn confirm_key(&mut self, key: &str) -> Effect {
        match key {
            "y" => match self.confirm.take() {
                Some((action, task_id)) => Effect::Confirmed { action, task_id },
                None => Effect::None,
            },
            "n" | "esc" => {
                self.confirm = None;
                Effect::None
            }
            _ => Effect::None,
        }
    }

    /// Search input.
    fn search_key(&mut self, key: &str) -> Effect {
        let Some(query) = self.search.as_mut() else {
            return Effect::None;
        };
        match key {
            "esc" => {
                self.search = None;
                self.search_history.reset();
            }
            "enter" => {
                let query = std::mem::take(query);
                self.search = None;
                self.search_history.push(&query);
                if !query.is_empty() {
                    self.list.search_and_jump(&query, self.search_forward);
                }
            }
            "up" | "ctrl+p" => {
                if let Some(e) = self.search_history.up(query) {
                    *query = e;
                }
            }
            "down" | "ctrl+n" => {
                if let Some(e) = self.search_history.down() {
                    *query = e;
                }
            }
            "ctrl+w" | "backspace" => {
                if key == "ctrl+w" {
                    *query = delete_word_backward(query);
                } else {
                    query.pop();
                }
                if query.is_empty() {
                    self.search = None;
                }
            }
            _ => {
                if let Some(c) = printable(key) {
                    query.push(c);
                }
            }
        }
        Effect::None
    }

    /// Command input.
    fn command_key(&mut self, key: &str) -> Effect {
        let Some(input) = self.command.as_mut() else {
            return Effect::None;
        };
        match key {
            "esc" => {
                self.command = None;
                self.command_history.reset();
            }
            "enter" => {
                let input = std::mem::take(input);
                self.command = None;
                self.command_history.push(&input);
                return self.execute_command(&input);
            }
            "tab" => {
                let current = input.clone();
                if let Some(done) = self.complete_command(&current) {
                    self.command = Some(done);
                }
            }
            "up" | "ctrl+p" => {
                if let Some(e) = self.command_history.up(input) {
                    *input = e;
                }
            }
            "down" | "ctrl+n" => {
                if let Some(e) = self.command_history.down() {
                    *input = e;
                }
            }
            "ctrl+w" | "backspace" => {
                if key == "ctrl+w" {
                    *input = delete_word_backward(input);
                } else {
                    input.pop();
                }
                if input.is_empty() {
                    self.command = None;
                }
            }
            _ => {
                if let Some(c) = printable(key) {
                    input.push(c);
                }
            }
        }
        Effect::None
    }

    /// Runs an entered command line.
    fn execute_command(&mut self, input: &str) -> Effect {
        let input = input.trim();
        if input.is_empty() {
            return Effect::None;
        }
        if QUIT_COMMANDS.contains(&input) {
            self.quitting = true;
            return Effect::Quit;
        }
        if let Ok(n) = input.parse::<i64>()
            && n > 0
        {
            self.list.goto_index(usize::try_from(n - 1).unwrap_or(usize::MAX));
            return Effect::None;
        }
        if let Some(arg) = run_command_arg(input, "RunTask") {
            return self.run_task_command(arg);
        }
        if let Some(arg) = run_command_arg(input, "RunRoutine") {
            return self.run_routine_command(arg);
        }
        if let Some((verb, args)) = verbs::split(input) {
            return self.verb_command(verb, args);
        }
        if let Some(arg) = input.strip_prefix("set ")
            && self.set_option(arg.trim())
        {
            return Effect::None;
        }
        if input == "noh" || input == "nohlsearch" {
            self.clear_search();
            return Effect::None;
        }
        self.fail(format!("unknown command: {input}"));
        Effect::None
    }

    /// `:set`; false when the option is not known.
    fn set_option(&mut self, arg: &str) -> bool {
        let (name, value): (&str, Option<bool>) = if let Some(n) = arg.strip_suffix('!') {
            (n, None)
        } else if let Some(n) = arg.strip_prefix("no").filter(|n| is_bool_option(n)) {
            (n, Some(false))
        } else {
            (arg, Some(true))
        };
        if !is_bool_option(name) {
            return false;
        }
        let l = &mut self.list;
        let slot = match name {
            "number" => &mut l.show_line_numbers,
            "finished" => &mut l.show_finished,
            "branch" => &mut l.show_branch,
            "target" => &mut l.show_target,
            _ => &mut l.branch_view,
        };
        *slot = value.unwrap_or(!*slot);
        if name == "branchview" && l.branch_view {
            l.show_branch = true;
        }
        l.apply_filter();
        true
    }

    pub(crate) fn viewer_rows(&self) -> usize {
        self.height.saturating_sub(VIEWER_CHROME).max(1)
    }

    /// Viewer body width: the terminal less four columns.
    pub(crate) fn viewer_width(&self) -> usize {
        self.width.saturating_sub(4).max(1)
    }

    /// Lines of the wrapped viewer body.
    pub(crate) fn viewer_lines(&self) -> Vec<String> {
        match &self.screen {
            Screen::Viewer(v) => crate::wrap::wrap(&v.body, self.viewer_width()),
            Screen::List
            | Screen::Logs
            | Screen::TaskInfo
            | Screen::Form
            | Screen::Routines
            | Screen::RoutineRuns => Vec::new(),
        }
    }

    /// Keys on the step context screen.
    fn viewer_key(&mut self, key: &str) -> Effect {
        let rows = self.viewer_rows();
        let max_offset = self.viewer_lines().len().saturating_sub(rows);
        let Screen::Viewer(v) = &mut self.screen else {
            return Effect::None;
        };
        if v.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                v.show_help = false;
            }
            return Effect::None;
        }
        // These keys are handled before the pending `g` and leave it set.
        match key {
            "ctrl+h" => {
                v.show_help = true;
                return Effect::None;
            }
            "esc" | "q" => {
                self.screen = Screen::List;
                return Effect::None;
            }
            "e" => {
                if !v.editable {
                    self.set_status("step context not editable", 2);
                    return Effect::None;
                }
                let (task_id, name) = (v.task_id, v.name.clone());
                return match self.task_steps.iter().find(|s| s.name == name) {
                    Some(step) => Effect::EditStepContext { task_id, step: name, value: step.context.clone() },
                    None => {
                        self.fail(format!("step {} not found", quote(&name)));
                        Effect::None
                    }
                };
            }
            _ => {}
        }
        let pending_g = std::mem::take(&mut v.pending_g);
        let half = (rows / 2).max(1);
        match key {
            "g" if pending_g => v.offset = 0,
            "g" => v.pending_g = true,
            "G" => v.offset = max_offset,
            "j" | "down" => v.offset = (v.offset + 1).min(max_offset),
            "k" | "up" => v.offset = v.offset.saturating_sub(1),
            "ctrl+d" | "pgdown" => v.offset = (v.offset + half).min(max_offset),
            "ctrl+u" | "pgup" => v.offset = v.offset.saturating_sub(half),
            _ => {}
        }
        Effect::None
    }

    // --- rendering ---

    /// The open help overlay's title and groups.
    fn help(&self) -> Option<(&'static str, Vec<help::Group>)> {
        match &self.screen {
            Screen::List if self.list.show_help => Some(("Help", help::LIST_GROUPS.to_vec())),
            Screen::TaskInfo if self.task_info.as_ref().is_some_and(|v| v.show_help) => {
                Some(("Task Info Help", crate::task_info::HELP_GROUPS.to_vec()))
            }
            Screen::Logs if self.logs.as_ref().is_some_and(|v| v.show_help) => {
                Some(("Logs Help", crate::logs::HELP_GROUPS.to_vec()))
            }
            Screen::Viewer(v) if v.show_help => Some(("Step Context Help", viewer_help(v.editable))),
            Screen::Form if self.form.show_help => Some(("New Task Help", crate::form::HELP_GROUPS.to_vec())),
            _ => None,
        }
    }

    /// The header line with `crumbs` after the scope.
    fn header(&self, crumbs: &[&str]) -> Line<'static> {
        self.header_with(crumbs, Vec::new())
    }

    fn header_with(&self, crumbs: &[&str], right: Vec<Span<'static>>) -> Line<'static> {
        let scope = if self.list.global { "Global" } else { self.list.project_name.as_str() };
        chrome::header(scope, crumbs, right, self.width)
    }

    /// The title of task `id` for the confirmation prompt.
    fn task_title(&self, id: i64) -> String {
        let shown = [self.task_info.as_ref().map(|v| &v.task), self.logs.as_ref().map(|v| &v.task)];
        self.list
            .all_tasks
            .iter()
            .find(|t| t.id == id)
            .or_else(|| shown.into_iter().flatten().find(|t| t.id == id))
            .map(|t| if t.title.is_empty() { t.input.clone() } else { t.title.clone() })
            .unwrap_or_default()
    }

    /// The which-key line while a chord is pending on the list or task
    /// info.
    fn which_key(&self) -> Option<Line<'static>> {
        let task_info = matches!(self.screen, Screen::TaskInfo);
        help::which_key(self.chord.as_deref()?, task_info, self.width)
    }

    /// The frame's lines, never taller than the terminal. The bottom lines
    /// (confirmation, status) are pinned to the last rows.
    pub(crate) fn render(&mut self) -> Vec<Line<'static>> {
        let (width, height) = (self.width, self.height);
        if let Some(e) = &self.modal {
            let body = vec![
                self.header(&[]),
                Line::raw(""),
                chrome::fit(Line::styled(format!("  Error: {e}"), style::danger()), width),
                Line::raw(""),
                Line::styled("  Press any key to continue.", style::subtle()),
            ];
            return chrome::pin_bottom(body, Vec::new(), height);
        }
        if let Some((title, groups)) = self.help() {
            return help::overlay(self.header(&[title]), &groups, self.help_top, width, height);
        }
        let mut bottom = Vec::new();
        if let Some((action, id)) = &self.confirm {
            bottom.push(chrome::confirm(action, *id, &self.task_title(*id), width));
        }
        if let Some((workflow, _)) = &self.pinned_confirm {
            bottom.push(chrome::confirm_pinned(workflow, width));
        }
        if let Some(s) = &self.status {
            let line = if s.error {
                Line::styled(format!("  Error: {}", s.text), style::danger())
            } else {
                Line::styled(format!("  {}", s.text), style::fg())
            };
            bottom.push(chrome::fit(line, width));
        }
        let body = self.render_body(bottom.len());
        chrome::pin_bottom(body, bottom, height)
    }

    /// The current screen's lines above the bottom lines.
    fn render_body(&mut self, bottom: usize) -> Vec<Line<'static>> {
        let (width, height) = (self.width, self.height);
        // The height left above the bottom lines; 0 stays unbounded.
        let room = if height == 0 { 0 } else { height.saturating_sub(bottom).max(1) };
        if matches!(self.screen, Screen::Form) {
            let crumbs = self.form.crumbs();
            let crumbs: Vec<&str> = crumbs.iter().map(String::as_str).collect();
            return self.form.render(self.header(&crumbs), width, room);
        }
        if matches!(self.screen, Screen::Routines) {
            return self.routines.render_list(self.header(&["Routines"]), width, room);
        }
        if matches!(self.screen, Screen::RoutineRuns) {
            let crumb = format!("Runs: {}", self.routines.selected_name);
            return self.routines.render_runs(self.header(&[&crumb]), width, room);
        }
        let base = self.render_screen(bottom);
        match &self.selector {
            Some(sel) if matches!(self.screen, Screen::List | Screen::TaskInfo) => {
                let screen_h = if room == 0 { base.len() } else { room };
                let boxed = sel.popover(width, screen_h.saturating_sub(2).max(3));
                let mut lines = overlay::splice(overlay::dim(base), &boxed, overlay::Anchor::Centre, width, screen_h);
                if room > 0 {
                    lines.truncate(room);
                }
                lines
            }
            _ => base,
        }
    }

    /// The list, viewer, log or task info screen.
    fn render_screen(&mut self, bottom: usize) -> Vec<Line<'static>> {
        let (width, height) = (self.width, self.height);
        match &self.screen {
            Screen::List => {
                let footer = if let Some(input) = &self.command {
                    Some(Line::raw(format!("  :{input}█")))
                } else if let Some(query) = &self.search {
                    let c = if self.search_forward { '/' } else { '?' };
                    let info = if self.list.matched.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}/{}]", self.list.current_match + 1, self.list.matched.len())
                    };
                    Some(Line::raw(format!("  {c}{query}█{info}")))
                } else {
                    self.which_key()
                };
                let right = if self.list.refreshing && !self.list.loading {
                    vec![Span::styled("⟳", style::subtle())]
                } else {
                    Vec::new()
                };
                let header = self.header_with(&[], right);
                self.list.extra_lines = bottom;
                self.list.render(header, footer)
            }
            Screen::Viewer(v) => self.render_viewer(v),
            Screen::Logs => match &self.logs {
                Some(v) => v.render(self.header(&["Logs"]), width, height),
                None => vec![self.header(&["Logs"]), Line::raw("No task selected")],
            },
            Screen::TaskInfo => match &self.task_info {
                // Task info keeps its last row free; only further bottom
                // lines shorten it.
                Some(v) => {
                    let height = height.saturating_sub(bottom.saturating_sub(1));
                    v.render(self.header(&["Task Info"]), self.which_key(), width, height)
                }
                None => vec![self.header(&["Task Info"]), Line::raw("No task selected")],
            },
            Screen::Form | Screen::Routines | Screen::RoutineRuns => Vec::new(),
        }
    }

    /// The step context screen, with the workflow heading when
    /// it shows a submitted definition.
    fn render_viewer(&self, v: &Viewer) -> Vec<Line<'static>> {
        const HINTS: &[Hint] = &[
            hint("gg", "top", 3),
            hint("G", "bottom", 3),
            hint("j", "down", 2),
            hint("k", "up", 2),
            hint("ctrl+d", "half down", 4),
            hint("ctrl+u", "half up", 4),
        ];
        let mut lines = vec![self.header(&[&v.heading]), Line::raw("")];
        lines.push(chrome::fit(Line::styled(format!("  {}: {}", v.heading, v.name), style::heading()), self.width));
        let rows = self.viewer_rows();
        let body: Vec<String> = self.viewer_lines().into_iter().skip(v.offset).take(rows).collect();
        let shown = body.len();
        lines.extend(body.into_iter().map(|l| Line::raw(format!("  {l}"))));
        lines.extend(std::iter::repeat_n(Line::raw(""), rows.saturating_sub(shown)));
        lines.push(Line::raw(""));
        let mut hints = HINTS.to_vec();
        if v.editable {
            hints.push(hint("e", "edit context", 0));
        }
        hints.extend([hint("esc/q", "back", 0), hint("ctrl+h", "help", 0)]);
        lines.push(chrome::footer(&hints, self.width));
        lines
    }
}

const QUIT_COMMANDS: &[&str] =
    &["q", "q!", "qa", "qa!", "qall", "qall!", "wq", "wq!", "wqa", "wqa!", "x", "x!", "xa", "xa!", "xall", "xall!"];

/// The argument of `name` or `name <arg>`, trimmed.
fn run_command_arg<'a>(input: &'a str, name: &str) -> Option<&'a str> {
    if input == name {
        return Some("");
    }
    input.strip_prefix(name)?.strip_prefix(' ').map(str::trim)
}

/// Tab completion of one `Run…` command: the exact name gains
/// a space; a partial argument matching one name, case-insensitively by
/// prefix, becomes it, and several extend it to their longest common
/// prefix.
fn complete_run(input: &str, name: &str, names: &[String]) -> Option<String> {
    if input == name {
        return Some(format!("{name} "));
    }
    let partial = input.strip_prefix(name)?.strip_prefix(' ')?;
    let lower = partial.to_lowercase();
    let matches: Vec<&String> = names.iter().filter(|n| n.to_lowercase().starts_with(&lower)).collect();
    let (first, rest) = matches.split_first()?;
    if rest.is_empty() {
        return Some(format!("{name} {first}"));
    }
    let prefix = rest.iter().fold(first.as_str(), |acc, n| common_prefix(acc, n));
    (prefix.len() > partial.len()).then(|| format!("{name} {prefix}"))
}

/// The longest common prefix of `a` and `b`, compared case-insensitively
/// and kept in `a`'s case.
fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let end = a
        .char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| !x.eq_ignore_ascii_case(y))
        .map_or_else(|| a.len().min(b.len()), |((i, _), _)| i);
    a.get(..end).unwrap_or(a)
}

fn is_bool_option(name: &str) -> bool {
    matches!(name, "number" | "finished" | "branch" | "target" | "branchview")
}

/// The step context help groups; `Actions` only when the step is
/// editable.
fn viewer_help(editable: bool) -> Vec<help::Group> {
    const NAVIGATION: &[(&str, &str)] = &[
        ("k", "up"),
        ("j", "down"),
        ("ctrl+u", "half up"),
        ("ctrl+d", "half down"),
        ("gg", "top"),
        ("G", "bottom"),
    ];
    const ACTIONS: &[(&str, &str)] = &[("e", "edit context")];
    const GENERAL: &[(&str, &str)] = &[("esc/q", "back"), ("ctrl+h", "help")];
    let mut groups: Vec<help::Group> = vec![("Navigation", NAVIGATION)];
    if editable {
        groups.push(("Actions", ACTIONS));
    }
    groups.push(("General", GENERAL));
    groups
}

/// `yd`/`yc`: an empty value does nothing.
fn copy(text: &str, what: &'static str) -> Effect {
    if text.is_empty() {
        return Effect::None;
    }
    Effect::Copy { text: text.to_owned(), what }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: i64, workflow: &str) -> TaskInfo {
        TaskInfo {
            id,
            workflow: workflow.to_owned(),
            title: format!("t{id}"),
            status: "pending".into(),
            ..TaskInfo::default()
        }
    }

    fn app(tasks: Vec<TaskInfo>) -> App {
        let list = ListView::new(false, "p".into(), &config::DisplayOptions::default());
        let mut app = App::new(list, "/p".into());
        app.width = 120;
        app.height = 40;
        app.list.width = 120;
        app.list.height = 40;
        app.connected(tasks);
        app
    }

    fn keys(app: &mut App, keys: &[&str]) -> Effect {
        let mut last = Effect::None;
        for k in keys {
            last = app.handle_key(k);
        }
        last
    }

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn ow_on_dynamic_task_requests_its_definition() {
        let mut a = app(vec![task(2, "dynamic:2"), task(1, "simple")]);
        let got = keys(&mut a, &["o", "w"]);
        assert_eq!(got, Effect::LoadWorkflow { task_id: 2, name: "dynamic:2".to_owned() });
        a.workflow_loaded("dynamic:2", Ok("steps: []\n".to_owned()));
        let Screen::Viewer(v) = &a.screen else { panic!("viewer not open") };
        assert_eq!((v.heading.as_str(), v.name.as_str(), v.editable), ("Workflow YAML", "dynamic:2", false));
        keys(&mut a, &["e"]);
        assert_eq!(a.status.as_ref().map(|s| s.text.as_str()), Some("step context not editable"));
        keys(&mut a, &["q"]);
        assert!(matches!(a.screen, Screen::List));
        assert!(!a.quitting);
    }

    #[test]
    fn ow_on_named_task_shows_status() {
        let mut a = app(vec![task(1, "simple")]);
        assert_eq!(keys(&mut a, &["o", "w"]), Effect::None);
        assert_eq!(a.status.as_ref().map(|s| s.text.as_str()), Some("task has no dynamic workflow"));
        a.tick();
        a.tick();
        assert!(a.status.is_some());
        a.tick();
        assert!(a.status.is_none());
    }

    #[test]
    fn chords_and_confirm() {
        let mut a = app((1..=3).map(|i| task(i, "w")).collect());
        keys(&mut a, &["G"]);
        assert_eq!(a.list.cursor, 2);
        keys(&mut a, &["g", "x"]);
        assert_eq!(a.list.cursor, 2, "an unknown second key is swallowed");
        keys(&mut a, &["g", "g"]);
        assert_eq!(a.list.cursor, 0);
        keys(&mut a, &["d", "q"]);
        assert!(!a.quitting, "q after a chord start is swallowed");
        keys(&mut a, &["d", "d"]);
        assert!(text(&a.render()).contains("  Delete #3 \"t3\"?  y yes · n no"));
        assert_eq!(keys(&mut a, &["j"]), Effect::None);
        assert_eq!(keys(&mut a, &["y"]), Effect::Confirmed { action: "delete".into(), task_id: 3 });
        assert_eq!(keys(&mut a, &["q"]), Effect::Quit);
    }

    #[test]
    fn command_and_search_replace_help_bar() {
        let mut a = app(vec![task(2, "w"), task(1, "w")]);
        keys(&mut a, &[":", "q"]);
        assert!(text(&a.render()).contains("  :q█"));
        keys(&mut a, &["esc", "/", "t", "1", "enter"]);
        assert_eq!(a.list.cursor, 1);
        keys(&mut a, &[":", "n", "o", "h", "enter"]);
        assert!(a.list.matched.is_empty());
        keys(&mut a, &[":", "b", "o", "g", "u", "s", "enter"]);
        let s = a.status.as_ref().map(|s| (s.text.as_str(), s.error));
        assert_eq!(s, Some(("unknown command: bogus", true)));
    }

    fn titled(id: i64, title: &str) -> TaskInfo {
        TaskInfo { title: title.into(), ..task(id, "w") }
    }

    fn footer(a: &mut App) -> String {
        let lines = a.render();
        lines.last().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).unwrap_or_default()
    }

    #[test]
    fn search_then_other_key_ends_it_and_n_opens_new_task() {
        let mut a = app(vec![titled(3, "alpha b"), titled(2, "x"), titled(1, "alpha a")]);
        keys(&mut a, &["/", "a", "l", "p", "h", "a", "enter"]);
        assert_eq!(a.list.matched.len(), 2);
        assert!(footer(&mut a).starts_with("  /alpha [1/2]  n next match · N prev match · esc clear"), "{}", footer(&mut a));
        keys(&mut a, &["j"]);
        assert!(a.list.matched.is_empty() && !a.list.has_active_search());
        assert_eq!(a.list.cursor, 1, "j still moved");
        assert!(footer(&mut a).contains("n new task"));
        keys(&mut a, &["n"]);
        assert!(matches!(a.screen, Screen::Form) && matches!(a.form.mode, Mode::New));
    }

    #[test]
    fn search_n_and_shift_n_navigate_while_active() {
        let mut a = app(vec![titled(3, "alpha b"), titled(2, "x"), titled(1, "alpha a")]);
        keys(&mut a, &["/", "a", "l", "p", "h", "a", "enter"]);
        assert_eq!(a.list.cursor, 0);
        keys(&mut a, &["n"]);
        assert_eq!(a.list.cursor, 2);
        assert!(footer(&mut a).starts_with("  /alpha [2/2]"));
        keys(&mut a, &["N"]);
        assert_eq!(a.list.cursor, 0);
        keys(&mut a, &["/", "esc"]);
        assert!(a.list.has_active_search(), "esc in the prompt keeps the matches");
        keys(&mut a, &["/", "enter"]);
        assert!(a.list.has_active_search(), "an empty query keeps the matches");
        keys(&mut a, &["?", "a", "enter"]);
        assert!(footer(&mut a).starts_with("  ?a [1/2]"), "{}", footer(&mut a));
        keys(&mut a, &["esc"]);
        assert!(!a.list.has_active_search());
        assert!(matches!(a.screen, Screen::List), "esc only cleared");
        keys(&mut a, &["N"]);
        assert!(matches!(a.screen, Screen::Form) && matches!(a.form.mode, Mode::Blocking { .. }));
    }

    #[test]
    fn wide_titles_fit_the_full_screen() {
        let mut tasks = vec![
            titled(4, "日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます、終わりはまだ見えません"),
            titled(3, "🚀 deploy 🚀 the rocket 🚀"),
            titled(2, "plain"),
        ];
        tasks[2].status = "completed".into();
        for (width, height) in [(80, 24), (120, 40)] {
            let mut a = sized(app(tasks.clone()), width, height);
            for line in a.render() {
                assert!(line.width() <= width, "{width}: {:?}", line);
            }
            keys(&mut a, &["/", "r", "o", "c", "k", "e", "t", "enter"]);
            assert!(a.list.has_active_search());
            for line in a.render() {
                assert!(line.width() <= width, "{width}: {:?}", line);
            }
        }
    }

    #[test]
    fn set_options() {
        let mut a = app(vec![]);
        assert!(a.set_option("nofinished"));
        assert!(!a.list.show_finished);
        assert!(a.set_option("finished!"));
        assert!(a.list.show_finished);
        assert!(!a.set_option("bogus"));
        assert!(!a.set_option("number=3"));
    }

    #[test]
    fn help_overlay_swallows_keys() {
        let mut a = app(vec![task(1, "w")]);
        keys(&mut a, &["ctrl+h", "q", "ctrl+c"]);
        assert!(!a.quitting);
        assert!(text(&a.render()).contains("Press ctrl+h or esc to close"));
        keys(&mut a, &["esc"]);
        assert!(!a.list.show_help);
    }

    #[test]
    fn status_pins_to_bottom() {
        let mut a = app(vec![task(1, "w")]);
        a.field_updated("title");
        let lines = a.render();
        assert_eq!(lines.len(), 40);
        assert_eq!(text(&lines[39..]), "  Title updated");
    }

    #[test]
    fn disconnected_quiet_retries() {
        let list = ListView::new(true, String::new(), &config::DisplayOptions::default());
        let mut a = App::new(list, String::new());
        a.connect_failed("failed to connect to daemon: x".to_owned());
        a.connect_failed("again".to_owned());
        assert_eq!(text(&a.render()[2..3]), "  Error: failed to connect to daemon: x");
        assert_eq!(keys(&mut a, &["o", "w"]), Effect::None);
        assert!(!text(&a.render()).contains("Error:"));
    }

    #[test]
    fn branch_filter_takes_g() {
        let mut a = app(vec![]);
        a.branches_loaded(vec!["main".into(), "feature-g".into()]);
        keys(&mut a, &["g"]);
        assert!(text(&a.render()).contains("filter: g█"));
        assert_eq!(keys(&mut a, &["enter"]), Effect::CreateBranchTask("feature-g".into()));
    }

    fn long_task(id: i64, status: &str, workflow: &str) -> TaskInfo {
        TaskInfo { title: format!("{id}-{}", "long title ".repeat(20)), ..TaskInfo { status: status.into(), ..task(id, workflow) } }
    }

    fn sized(mut a: App, width: usize, height: usize) -> App {
        a.width = width;
        a.height = height;
        a.list.width = width;
        a.list.height = height;
        a
    }

    fn step(name: &str, status: &str, context: &str) -> StepInfo {
        StepInfo {
            name: name.into(),
            status: status.into(),
            parent: String::new(),
            agent: String::new(),
            context: context.into(),
            completed_at: None,
        }
    }

    fn routine(name: &str) -> proto::routine::RoutineInfo {
        proto::routine::RoutineInfo {
            name: name.into(),
            workflow: "w".into(),
            cadence: "@daily".into(),
            ..Default::default()
        }
    }

    type Setup = fn(&mut App);

    /// Every screen the app can show without a loaded configuration.
    const SCREENS: &[(&str, Setup)] = &[
        ("list", |_| {}),
        ("empty list", |a| a.tasks_loaded(Vec::new())),
        ("chord d", |a| drop(keys(a, &["d"]))),
        ("chord g", |a| drop(keys(a, &["g"]))),
        ("chord o", |a| drop(keys(a, &["o"]))),
        ("chord e", |a| drop(keys(a, &["e"]))),
        ("chord z", |a| drop(keys(a, &["z"]))),
        ("chord [", |a| drop(keys(a, &["["]))),
        ("chord ]", |a| drop(keys(a, &["]"]))),
        ("confirm delete", |a| drop(keys(a, &["d", "d"]))),
        ("confirm stop", |a| drop(keys(a, &["s"]))),
        ("confirm retry merge", |a| drop(keys(a, &["j", "M"]))),
        ("confirm revert", |a| drop(keys(a, &["j", "j", "R"]))),
        ("confirm continue", |a| drop(keys(a, &["j", "j", "j", "c"]))),
        ("confirm advance", |a| a.confirm = Some(("advance".into(), 4))),
        ("confirm finalize", |a| a.confirm = Some(("finalize".into(), 4))),
        ("confirm pinned", |a| a.pinned_confirm = Some(("w".repeat(200), None))),
        ("long error", |a| a.fail("e".repeat(300))),
        ("status", |a| a.set_status(&"s ".repeat(150), 2)),
        ("error and confirm", |a| {
            keys(a, &["d", "d"]);
            a.fail("bad".into());
        }),
        ("modal", |a| a.refresh_failed("failed to connect to daemon: down".into())),
        ("task info", |a| drop(keys(a, &["enter"]))),
        ("task info chord y", |a| drop(keys(a, &["enter", "y"]))),
        ("task info chord e", |a| drop(keys(a, &["enter", "e"]))),
        ("task info stop", |a| drop(keys(a, &["enter", "ctrl+c"]))),
        ("logs follow", |a| {
            keys(a, &["l"]);
            a.logs_loaded(1, 0, (0..100).map(|i| format!("line {i} {}", "x".repeat(i))).collect(), 100);
        }),
        ("logs normal", |a| {
            keys(a, &["l"]);
            a.logs_loaded(1, 0, (0..100).map(|i| format!("line {i}")).collect(), 100);
            keys(a, &["esc"]);
        }),
        ("logs wide wrapped search", |a| {
            keys(a, &["l"]);
            let lines = (0..60).map(|i| format!("[12:00:00] {i} 日本語のログ 🚀 {}", "幅広い文字 ".repeat(i % 20))).collect();
            a.logs_loaded(1, 0, lines, 60);
            keys(a, &["w", "/", "1", "enter"]);
        }),
        ("list search active", |a| {
            a.tasks_loaded(vec![
                TaskInfo { title: "日本語のタイトルがとても長いですね、本当に長いタイトルですよ".repeat(3), ..long_task(5, "running", "w") },
                TaskInfo { title: "🚀 deploy 🚀".into(), ..long_task(6, "completed", "w") },
                long_task(7, "pending", "w"),
            ]);
            keys(a, &["/", "d", "e", "p", "l", "o", "y", "enter"]);
        }),
        ("routines wide", |a| {
            keys(a, &["P"]);
            a.routines_loaded(vec![routine("日本語のルーチン名前です長い"), routine("🚀 deploy")]);
        }),
        ("viewer", |a| a.workflow_loaded("dynamic:1", Ok("steps:\n".repeat(80)))),
        ("viewer editable", |a| {
            let effect = a.steps_loaded(1, "view", Ok(vec![step("only", "completed", &"ctx ".repeat(300))]));
            assert_eq!(effect, Effect::None);
        }),
        ("step picker", |a| {
            a.steps_loaded(1, "view", Ok(vec![step("a", "completed", "x"), step("b", "running", "")]));
        }),
        ("retry picker", |a| {
            a.steps_loaded(1, "retry", Ok(vec![step("a", "completed", "x"), step("b", "failed", "")]));
        }),
        ("priority", |a| drop(keys(a, &["p"]))),
        ("branches", |a| a.branches_loaded((0..60).map(|i| format!("branch-{i}")).collect())),
        ("routines", |a| {
            keys(a, &["P"]);
            a.routines_loaded(vec![routine("nightly"), routine("weekly")]);
        }),
        ("empty routines", |a| {
            keys(a, &["P"]);
            a.routines_loaded(Vec::new());
        }),
        ("runs", |a| {
            keys(a, &["P"]);
            a.routines_loaded(vec![routine("nightly")]);
            keys(a, &["enter"]);
            a.routine_runs_loaded(vec![long_task(9, "completed", "w")]);
            a.set_status("ran", 2);
        }),
        ("form", |a| drop(keys(a, &["n"]))),
        ("blocking form", |a| drop(keys(a, &["N"]))),
        ("form error", |a| {
            keys(a, &["n"]);
            a.fail("no".into());
        }),
        ("list help", |a| drop(keys(a, &["ctrl+h"]))),
        ("list help end", |a| drop(keys(a, &["ctrl+h", "ctrl+d", "ctrl+d", "ctrl+d", "ctrl+d", "ctrl+d"]))),
        ("task info help", |a| drop(keys(a, &["enter", "ctrl+h", "ctrl+d", "ctrl+d"]))),
        ("logs help", |a| drop(keys(a, &["l", "ctrl+h", "j"]))),
        ("viewer help", |a| {
            a.steps_loaded(1, "view", Ok(vec![step("only", "completed", "ctx")]));
            keys(a, &["ctrl+h", "pgdown"]);
        }),
        ("form help", |a| drop(keys(a, &["n", "ctrl+h", "j", "j", "j"]))),
        ("run routine input", |a| {
            a.form.open(Mode::Routine("r".repeat(200)), Vec::new(), Vec::new(), None);
            a.screen = Screen::Form;
            a.form.set_input(&"long input ".repeat(100));
            a.fail("e".repeat(300));
        }),
        ("routine input error", |a| {
            a.form.open(Mode::Routine("nightly".into()), Vec::new(), Vec::new(), None);
            a.screen = Screen::Form;
            keys(a, &["enter"]);
        }),
        ("composer long input", |a| {
            composer(a, &["n"]);
            a.form.set_input(&"long wrapped input ".repeat(80));
        }),
        ("composer all chips set", |a| {
            composer(a, &["n", "tab", "l", "l", "l", "enter", "u", "r", "enter", "l", "enter"]);
            a.tracks_loaded(Ok(vec![track("release-train")]));
            keys(a, &["r", "e", "enter", "l", "enter", "+", "2", "h", "enter", "h", "h", "h", "enter"]);
            a.composer_branches_loaded(Ok(vec!["main".into()]));
            keys(a, &["r", "e", "l", "enter"]);
            if matches!(a.screen, Screen::Form) {
                let out = text(&a.render());
                assert!(out.contains("priority ▸ urgent") && out.contains("track ▸ release-train"), "{out}");
                assert!(out.contains("target ▸ rel") && !out.contains("schedule ▸ now"), "{out}");
            }
        }),
        ("composer pinned chips", |a| composer(a, &["n", "tab", "enter", "p", "i", "n", "s", "enter"])),
        ("composer advanced", |a| composer(a, &["n", "alt+a", "tab", "tab", "x"])),
        ("composer existing branch", |a| {
            composer(a, &["n", "tab", "l", "enter", "e", "x", "enter", "alt+a", "esc"]);
            a.form.set_input("needs a checkout");
            keys(a, &["enter"]);
        }),
        ("composer workflow popover", |a| composer(a, &["n", "tab", "enter"])),
        ("composer worktree popover", |a| composer(a, &["n", "tab", "l", "enter"])),
        ("composer target popover", |a| {
            composer(a, &["n", "tab", "l", "l", "enter"]);
            a.composer_branches_loaded(Ok((0..40).map(|i| format!("feature/branch-{i}")).collect()));
            keys(a, &["n", "e", "w"]);
        }),
        ("composer target load error", |a| {
            composer(a, &["n", "tab", "l", "l", "enter"]);
            a.composer_branches_loaded(Err("git: ".repeat(40)));
        }),
        ("composer priority popover", |a| composer(a, &["n", "tab", "l", "l", "l", "enter"])),
        ("composer track popover", |a| {
            composer(a, &["n", "tab", "l", "l", "l", "l", "enter"]);
            a.tracks_loaded(Ok(vec![track("t-one"), track("作戦作戦作戦作戦")]));
        }),
        ("composer track error", |a| {
            composer(a, &["n", "tab", "l", "l", "l", "l", "enter"]);
            a.tracks_loaded(Err("down".into()));
        }),
        ("composer schedule popover", |a| composer(a, &["n", "tab", "l", "l", "l", "l", "l", "enter", "z"])),
        ("composer checkout popover", |a| {
            composer(a, &["n", "tab", "l", "enter", "e", "x", "enter", "alt+a", "tab", "tab", "tab", "tab", "tab", "enter"]);
            a.composer_branches_loaded(Ok(vec!["main".into(), "existing".into()]));
        }),
        ("composer command menu", |a| composer(a, &["n", "/"])),
        ("composer command filtered", |a| composer(a, &["n", "/", "t"])),
        ("composer input required", |a| composer(a, &["n", "enter"])),
        ("composer branch equals target", |a| {
            composer(a, &["n", "alt+a", "tab", "tab", "tab", "tab", "tab", "m", "a", "i", "n"]);
        }),
        ("composer continue", |a| {
            configure(a);
            keys(a, &["j", "j", "c"]);
        }),
        ("composer blocking", |a| composer(a, &["N"])),
        ("composer images", |a| {
            composer(a, &["n"]);
            a.form.images = vec!["/tmp/作戦-shot.png".into(); 3];
        }),
    ];

    /// A configuration with a free, a multi-step and a partly pinned
    /// workflow.
    fn configure(a: &mut App) {
        let base = config::Workflow::builtin().steps.remove(0);
        let step = |name: &str| config::Step { name: name.into(), ..base.clone() };
        let long = config::Workflow {
            name: "w".into(),
            description: "plan, implement and review ".repeat(6),
            steps: vec![step("plan"), step("implement"), step("review"), step("merge-prep")],
            ..config::Workflow::builtin()
        };
        let pins = config::Workflow {
            name: "pins".into(),
            pins: config::Pins {
                target: "release/very-long-target-branch-name".into(),
                workdir: "sub/dir".into(),
                branch: "pin/branch".into(),
                ..Default::default()
            },
            ..config::Workflow::builtin()
        };
        let free = config::Workflow { name: "free".into(), ..config::Workflow::builtin() };
        let c = config::Config { workflows: vec![long, pins, free], ..config::Config::default() };
        a.configure(Some(c), &FormDefaults::default());
    }

    fn composer(a: &mut App, k: &[&str]) {
        configure(a);
        keys(a, k);
    }

    fn track(slug: &str) -> proto::track::TrackInfo {
        proto::track::TrackInfo {
            id: 1,
            project_id: None,
            global: false,
            parent_id: None,
            parent_slug: String::new(),
            name: slug.into(),
            slug: slug.into(),
            description: "a track description ".repeat(5),
            workflow: String::new(),
            context: String::new(),
            context_preview: String::new(),
            context_len: 0,
            created_at: jiff::Timestamp::UNIX_EPOCH,
            updated_at: jiff::Timestamp::UNIX_EPOCH,
        }
    }

    fn base(global: bool) -> App {
        let tasks = vec![
            long_task(1, "running", "dynamic:1"),
            long_task(2, "merge-failed", "w"),
            long_task(3, "completed", "w"),
            long_task(4, "awaiting-approval", "w"),
        ];
        let name = if global { String::new() } else { "a-project".into() };
        let list = ListView::new(global, name, &config::DisplayOptions::default());
        let mut a = App::new(list, if global { String::new() } else { "/p".into() });
        a.connected(tasks);
        a
    }

    /// `base` configured with a fully pinned workflow `pinned` and a free one.
    fn pinned_app() -> App {
        let mut a = base(false);
        let pinned = config::Workflow {
            name: "pinned".into(),
            pins: config::Pins { input: "pinned text".into(), worktree: Some(false), ..Default::default() },
            ..config::Workflow::builtin()
        };
        let free = config::Workflow { name: "free".into(), ..config::Workflow::builtin() };
        let defaults = FormDefaults { workflow: "pinned".into(), ..Default::default() };
        a.configure(Some(config::Config { workflows: vec![pinned, free], ..config::Config::default() }), &defaults);
        a
    }

    #[test]
    fn fully_pinned_new_task_asks_first() {
        let mut a = pinned_app();
        assert_eq!(keys(&mut a, &["n"]), Effect::None);
        assert!(matches!(a.screen, Screen::List));
        assert_eq!(a.pinned_confirm.as_ref().map(|(w, _)| w.as_str()), Some("pinned"));
        a.width = 80;
        a.height = 24;
        let last = a.render().pop().map(|l| l.spans.iter().map(|s| s.content.to_string()).collect::<String>());
        assert_eq!(
            last.as_deref(),
            Some("  Create task from \"pinned\" (all fields pinned)?  y yes · n no · e edit")
        );

        let Effect::CreateTask { req, blocks } = keys(&mut a, &["y"]) else { panic!("y must create the task") };
        assert_eq!((req.workflow.as_str(), req.input.as_str(), blocks), ("pinned", "pinned text", None));
        assert!(a.pinned_confirm.is_none());

        for cancel in ["n", "esc"] {
            keys(&mut a, &["n"]);
            assert_eq!(keys(&mut a, &[cancel]), Effect::None);
            assert!(a.pinned_confirm.is_none() && matches!(a.screen, Screen::List), "{cancel}");
        }
    }

    #[test]
    fn fully_pinned_prompt_edit_opens_the_form() {
        let mut a = pinned_app();
        let selected = a.list.selected().map(|t| t.id);
        assert_eq!(keys(&mut a, &["N", "e"]), Effect::None);
        assert!(a.pinned_confirm.is_none());
        assert!(matches!(a.screen, Screen::Form));
        assert_eq!(a.form.workflow(), "pinned");
        assert!(matches!(&a.form.mode, Mode::Blocking { id, .. } if Some(*id) == selected));
        assert_eq!(a.form.input.value(), "pinned text");
        let mut a = sized(a, 120, 40);
        let out = text(&a.render());
        assert!(out.contains("input · pinned by workflow") && out.contains("worktree off · pinned"), "{out}");
    }

    #[test]
    fn composer_load_errors_show_in_the_popover() {
        let mut a = sized(base(false), 80, 24);
        composer(&mut a, &["n", "tab", "l", "l", "l", "l", "enter"]);
        a.tracks_loaded(Err("down".into()));
        let out = text(&a.render());
        assert!(out.contains("╭─ track ") && out.contains("failed to list tracks: down"), "{out}");

        keys(&mut a, &["esc", "esc", "esc"]);
        composer(&mut a, &["n", "tab", "l", "l", "enter"]);
        a.composer_branches_loaded(Err("git broke".into()));
        let out = text(&a.render());
        assert!(out.contains("╭─ target ") && out.contains("failed to list branches: git broke"), "{out}");
        keys(&mut a, &["d", "e", "v", "enter"]);
        let out = text(&a.render());
        assert!(out.contains("target ▸ dev"), "a typed target still works after a failed load: {out}");
    }

    #[test]
    fn wide_single_line_value_fits_with_the_cursor_shown() {
        for (width, height) in [(80, 24), (120, 40)] {
            let mut a = sized(base(false), width, height);
            composer(&mut a, &["n", "alt+a", "tab", "tab"]);
            let typed: Vec<String> = "日本語のタイトル🚀とても長い名前です、まだ続きます日本語のタイトル🚀とても長い名前です、まだまだ".chars().map(String::from).collect();
            for (i, k) in typed.iter().enumerate() {
                keys(&mut a, &[k.as_str()]);
                if i % 7 == 0 {
                    keys(&mut a, &["left", "right"]);
                }
                let lines = a.render();
                let row = lines.iter().find(|l| text(std::slice::from_ref(*l)).contains("title")).unwrap();
                assert!(row.width() <= width, "{width}: {:?}", text(std::slice::from_ref(row)));
                assert!(!text(std::slice::from_ref(row)).ends_with('…'), "the field fits without a cut");
                let cursor = row.spans.iter().any(|s| s.style.add_modifier.contains(ratatui::style::Modifier::REVERSED));
                assert!(cursor, "{width}: cursor hidden after {i} keys");
            }
            keys(&mut a, &["home"]);
            let lines = a.render();
            let row = lines.iter().find(|l| text(std::slice::from_ref(*l)).contains("title")).unwrap();
            let cell = row.spans.iter().find(|s| s.style.add_modifier.contains(ratatui::style::Modifier::REVERSED)).unwrap();
            assert_eq!(cell.content, "日");
        }
    }

    #[test]
    fn create_failure_keeps_the_composer() {
        let mut a = sized(base(false), 80, 24);
        composer(&mut a, &["n"]);
        a.form.set_input("keep me");
        assert!(matches!(keys(&mut a, &["enter"]), Effect::CreateTask { .. }));
        assert!(matches!(a.screen, Screen::Form), "the composer stays until the create succeeds");
        a.create_failed("failed to create task: boom".into());
        let out = text(&a.render());
        assert!(matches!(a.screen, Screen::Form));
        assert!(out.contains("✗ failed to create task: boom") && out.contains("❯ keep me"), "{out}");
        a.task_created(long_task(9, "pending", "w"));
        assert!(matches!(a.screen, Screen::List));
    }

    #[test]
    fn command_menu_offers_only_what_the_mode_shows() {
        let mut a = sized(base(false), 80, 24);
        configure(&mut a);
        a.open_composer(Mode::Continue { id: 3, title: "done".into() }, Some("w"));
        keys(&mut a, &["/"]);
        let out = text(&a.render());
        assert!(out.contains("/workflow") && !out.contains("/title") && !out.contains("/branch"), "{out}");
        keys(&mut a, &["b"]);
        let out = text(&a.render());
        assert!(!out.contains("╭─ commands ") && !out.contains("── advanced"), "{out}");
        assert!(out.contains("❯ /b"), "the typed text stays: {out}");
        let Effect::ContinueTask { prompt, .. } = keys(&mut a, &["enter"]) else { panic!("enter continues the task") };
        assert_eq!(prompt, "/b");

        a.open_composer(Mode::New, Some("free"));
        keys(&mut a, &["tab", "l", "enter", "o", "f", "f", "enter", "esc", "/"]);
        let out = text(&a.render());
        assert!(out.contains("/worktree") && !out.contains("/target"), "no target chip with worktree off: {out}");
    }

    #[test]
    fn pinned_input_opens_no_editor() {
        let mut a = pinned_app();
        keys(&mut a, &["n", "e"]);
        assert_eq!(keys(&mut a, &["ctrl+g"]), Effect::None);
        a.open_composer(Mode::New, Some("free"));
        assert!(matches!(keys(&mut a, &["ctrl+g"]), Effect::EditPrompt(_)));
    }

    #[test]
    fn every_screen_fits_the_terminal() {
        for (width, height) in [(60, 20), (80, 24), (120, 40)] {
            for global in [false, true] {
                for (name, setup) in SCREENS {
                    let mut a = sized(base(global), width, height);
                    setup(&mut a);
                    let lines = a.render();
                    let what = format!("{name} at {width}x{height} global={global}");
                    assert!(lines.len() <= height, "{what}: {} lines", lines.len());
                    assert!(text(&lines[..1]).contains(style::APP_TITLE), "{what}: {:?}", text(&lines[..1]));
                    for line in &lines {
                        assert!(line.width() <= width, "{what}: {:?}", text(std::slice::from_ref(line)));
                    }
                    chrome::assert_borders_align(&lines, &what);
                }
            }
        }
    }

    #[test]
    fn help_fits_scrolls_and_resets() {
        let mut a = sized(base(false), 80, 24);
        keys(&mut a, &["ctrl+h"]);
        let lines = a.render();
        assert!(text(&lines[..1]).contains("Help"));
        assert!(text(&lines).contains("Navigation"));
        assert!(!text(&lines).contains("ctrl+r refresh"));
        keys(&mut a, &["k"]);
        assert_eq!(text(&a.render()), text(&lines), "k at the top stays");
        for _ in 0..100 {
            keys(&mut a, &["j"]);
        }
        let end = a.render();
        assert!(text(&end).contains("ctrl+r refresh") && text(&end).contains("General"));
        assert!(text(&end[..1]).contains("Help"));
        keys(&mut a, &["j"]);
        assert_eq!(text(&a.render()), text(&end), "j past the end clamps");
        keys(&mut a, &["q"]);
        assert!(!a.quitting);
        keys(&mut a, &["esc", "ctrl+h"]);
        assert_eq!(text(&a.render()), text(&lines), "reopening starts at the top");
    }

    #[test]
    fn inline_error_pins_to_the_last_row_and_expires() {
        let mut a = sized(base(false), 80, 24);
        a.fail("boom".into());
        let lines = a.render();
        assert_eq!(lines.len(), 24);
        assert_eq!(text(&lines[23..]), "  Error: boom");
        assert_eq!(lines[23].style, style::danger());
        assert!(text(&lines).contains("q quit"), "the list stays");
        for _ in 1..ERROR_TTL {
            a.tick();
        }
        assert_eq!(text(&a.render()[23..]), "  Error: boom", "shown until the TTL runs out");
        a.tick();
        assert!(!text(&a.render()).contains("Error:"));
        a.fail("boom".into());
        assert_eq!(keys(&mut a, &["j"]), Effect::None);
        assert_eq!(a.list.cursor, 1, "the clearing key still acts");
        assert!(!text(&a.render()).contains("Error:"));
        for opener in ["n", "p"] {
            let mut a = sized(base(false), 80, 24);
            keys(&mut a, &[opener]);
            a.fail("boom".into());
            assert_eq!(text(&a.render()[23..]), "  Error: boom", "{opener}");
        }
    }

    #[test]
    fn modal_shows_alone() {
        let mut a = sized(base(false), 80, 24);
        keys(&mut a, &["ctrl+h"]);
        a.refresh_failed("failed to connect to daemon: down".into());
        let out = text(&a.render());
        assert!(out.contains("Error: failed to connect to daemon: down"));
        assert!(out.contains("Press any key to continue."));
        assert!(!out.contains("Navigation") && !out.contains("q quit"));
    }

    #[test]
    fn which_key_replaces_the_footer() {
        let mut a = sized(base(false), 80, 24);
        keys(&mut a, &["d"]);
        let lines = a.render();
        assert_eq!(text(&lines[lines.len() - 1..]), "  d → d delete");
        keys(&mut a, &["z"]);
        assert!(text(&a.render()).contains("q quit"));
        keys(&mut a, &["enter", "y"]);
        let lines = a.render();
        assert_eq!(text(&lines[lines.len() - 1..]), "  y → d copy desc · c copy context");
    }

    /// 1 with running fanout child 2 and follow-up 3, which has follow-up 4.
    fn family() -> App {
        let fan = TaskInfo {
            fanout_parent: Some(proto::task::FanoutParentInfo { task_id: 1, step: "s".into(), item: "i".into() }),
            status: "running".into(),
            ..task(2, "w")
        };
        let follow = |id, of| TaskInfo { follow_up_of: Some(of), ..task(id, "w") };
        app(vec![task(1, "w"), fan, follow(3, 1), follow(4, 3)])
    }

    fn shown(a: &App) -> Vec<i64> {
        a.list.tasks.iter().map(|t| t.id).collect()
    }

    #[test]
    fn space_toggles_the_fold() {
        let mut a = family();
        assert_eq!(shown(&a), vec![1, 2, 3, 4]);
        keys(&mut a, &[" "]);
        assert_eq!(shown(&a), vec![1]);
        assert!(text(&a.render()).contains("▸3 t1"));
        keys(&mut a, &[" "]);
        assert_eq!(shown(&a), vec![1, 2, 3, 4]);
        keys(&mut a, &["G", " "]);
        assert_eq!(shown(&a), vec![1, 2, 3]);
        assert_eq!(a.list.selected().map(|t| t.id), Some(3), "a childless child folds its parent");
    }

    #[test]
    fn space_ends_a_search_then_folds() {
        let mut a = family();
        keys(&mut a, &["/", "t", "1", "enter"]);
        assert!(a.list.has_active_search());
        keys(&mut a, &[" "]);
        assert!(!a.list.has_active_search());
        assert_eq!(shown(&a), vec![1]);
    }

    #[test]
    fn z_chords_fold_and_unfold_every_parent() {
        let mut a = family();
        keys(&mut a, &["G", "z", "M"]);
        assert_eq!(shown(&a), vec![1]);
        assert_eq!(a.list.selected().map(|t| t.id), Some(1));
        keys(&mut a, &["z", "q"]);
        assert_eq!(shown(&a), vec![1], "an unknown second key is swallowed");
        assert!(a.chord.is_none() && !a.quitting);
        keys(&mut a, &["z", "R"]);
        assert_eq!(shown(&a), vec![1, 2, 3, 4]);
        let mut b = sized(base(false), 80, 24);
        keys(&mut b, &["z"]);
        let lines = b.render();
        assert_eq!(
            text(&lines[lines.len() - 1..]),
            "  z → a toggle · o open · c close · M fold all · R unfold all · x reset"
        );
    }

    #[test]
    fn vim_fold_chords_route_to_the_list() {
        let mut a = family();
        let sel = |a: &App| a.list.selected().map(|t| t.id);
        keys(&mut a, &["z", "a"]);
        assert_eq!(shown(&a), vec![1], "za toggles like space");
        keys(&mut a, &["z", "o"]);
        assert_eq!(shown(&a), vec![1, 2, 3, 4]);
        keys(&mut a, &["z", "c"]);
        assert_eq!(shown(&a), vec![1]);
        keys(&mut a, &["z", "O"]);
        assert_eq!(shown(&a), vec![1, 2, 3, 4]);
        keys(&mut a, &["z", "C"]);
        assert_eq!(shown(&a), vec![1]);
        keys(&mut a, &["z", "o"]);
        assert_eq!(shown(&a), vec![1, 2, 3], "zC closed the nested parent too");
        keys(&mut a, &["z", "A"]);
        assert_eq!(shown(&a), vec![1]);
        keys(&mut a, &["z", "A"]);
        assert_eq!(shown(&a), vec![1, 2, 3, 4]);
        keys(&mut a, &["z", "M", "z", "x"]);
        assert_eq!(shown(&a), vec![1, 2, 3, 4], "zx restores the default");
        keys(&mut a, &["z", "j"]);
        assert_eq!(sel(&a), Some(3));
        keys(&mut a, &["z", "k"]);
        assert_eq!(sel(&a), Some(1));
        keys(&mut a, &["]", "z"]);
        assert_eq!(sel(&a), Some(4));
        keys(&mut a, &["[", "z"]);
        assert_eq!(sel(&a), Some(3));
        for prefix in ["[", "]"] {
            keys(&mut a, &[prefix, "q"]);
            assert_eq!((shown(&a), sel(&a)), (vec![1, 2, 3, 4], Some(3)), "{prefix}: unknown key swallowed");
            assert!(a.chord.is_none() && !a.quitting);
        }
        let mut b = sized(base(false), 80, 24);
        for (prefix, want) in [("[", "  [ → z parent"), ("]", "  ] → z subtree end")] {
            keys(&mut b, &[prefix]);
            let lines = b.render();
            assert_eq!(text(&lines[lines.len() - 1..]), want);
            keys(&mut b, &["esc"]);
        }
    }

    #[test]
    fn header_names_scope_and_screen() {
        let mut a = sized(base(false), 80, 24);
        assert!(text(&a.render()[..1]).starts_with("  作戦  a-project ─"));
        keys(&mut a, &["enter"]);
        assert!(text(&a.render()[..1]).starts_with("  作戦  a-project › Task Info ─"));
        let mut g = sized(base(true), 80, 24);
        assert!(text(&g.render()[..1]).starts_with("  作戦  Global ─"));
    }

    #[test]
    fn every_help_overlay_scrolls_without_moving_the_screen_under_it() {
        let viewer = |a: &mut App| drop(a.steps_loaded(1, "view", Ok(vec![step("only", "completed", "ctx")])));
        let logs = |a: &mut App| {
            keys(a, &["l"]);
            a.logs_loaded(1, 0, (0..100).map(|i| format!("line {i}")).collect(), 100);
            keys(a, &["esc"]);
        };
        let screens: [(&str, Setup); 4] = [
            ("task info", |a| drop(keys(a, &["enter"]))),
            ("logs", logs),
            ("viewer", viewer),
            ("form", |a| drop(keys(a, &["n"]))),
        ];
        for (name, open) in screens {
            let mut a = sized(base(false), 80, 10);
            open(&mut a);
            let under = text(&a.render());
            keys(&mut a, &["ctrl+h"]);
            let first = text(&a.render());
            assert!(first.lines().last().is_some_and(|l| l.contains("j/k scroll · 1-")), "{name}: {first}");
            keys(&mut a, &["j"]);
            let scrolled = text(&a.render());
            assert!(scrolled.lines().last().is_some_and(|l| l.contains("j/k scroll · 2-")), "{name}: {scrolled}");
            keys(&mut a, &["k"]);
            assert_eq!(text(&a.render()), first, "{name}: k scrolls back");
            keys(&mut a, &["j", "esc"]);
            assert_eq!(text(&a.render()), under, "{name}: the screen under the overlay did not move");
        }
    }

    #[test]
    fn confirm_title_falls_back_to_input_and_the_shown_task() {
        let untitled = TaskInfo { title: String::new(), input: "do the thing".into(), ..task(1, "w") };
        let bare = TaskInfo { title: String::new(), ..task(2, "w") };
        let mut a = app(vec![bare, untitled]);
        keys(&mut a, &["j", "d", "d"]);
        assert!(text(&a.render()).contains("  Delete #1 \"do the thing\"?  y yes · n no"));
        keys(&mut a, &["n", "k", "d", "d"]);
        assert!(text(&a.render()).contains("  Delete #2?  y yes · n no"));
        keys(&mut a, &["n", "enter"]);
        a.tasks_loaded(Vec::new());
        keys(&mut a, &["ctrl+c"]);
        let out = text(&a.render());
        assert!(out.contains("  Stop #2?  y yes · n no"), "{out}");
        let mut a = app(vec![task(5, "w")]);
        keys(&mut a, &["enter"]);
        a.tasks_loaded(Vec::new());
        keys(&mut a, &["ctrl+c"]);
        assert!(text(&a.render()).contains("  Stop #5 \"t5\"?  y yes · n no"), "the shown task's title");
    }

    #[test]
    fn status_slot_last_writer_wins_and_help_hides_it() {
        let mut a = sized(base(false), 80, 24);
        a.fail("bad".into());
        a.set_status("fine", 2);
        assert_eq!(text(&a.render()[23..]), "  fine");
        a.fail("bad".into());
        assert_eq!(text(&a.render()[23..]), "  Error: bad");
        a.confirm = Some(("delete".into(), 1));
        let lines = a.render();
        assert!(text(&lines[22..23]).starts_with("  Delete #1 "), "{}", text(&lines[22..]));
        assert_eq!(text(&lines[23..]), "  Error: bad");
        keys(&mut a, &["n", "enter"]);
        a.confirm = Some(("stop".into(), 1));
        a.fail("bad".into());
        let lines = a.render();
        assert!(text(&lines[21..22]).contains("ctrl+h help"), "task info keeps its footer: {}", text(&lines[20..]));
        let mut a = sized(base(false), 80, 24);
        a.list.show_help = true;
        a.fail("hidden".into());
        assert!(!text(&a.render()).contains("hidden"));
    }

    #[test]
    fn a_failing_log_poll_keeps_the_shown_message() {
        let mut a = sized(base(false), 80, 24);
        a.fail("stop task 1: down".into());
        a.log_poll_failed("logs: down".into());
        assert_eq!(text(&a.render()[23..]), "  Error: stop task 1: down");
        a.status = None;
        a.log_poll_failed("logs: down".into());
        assert_eq!(text(&a.render()[23..]), "  Error: logs: down");
    }
}
