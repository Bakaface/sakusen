//! Screen state and key handling, free of terminal and daemon I/O so it can
//! be tested directly. Keys are the key names of [`crate::keys`].
//! Work that needs the daemon, git or an editor is returned as an
//! [`Effect`]; the loop performs it and reports back.

use crate::form::{Field, Form, FormDefaults, Pane};
use crate::help;
use crate::history::History;
use crate::keys::printable;
use crate::list::ListView;
use crate::logs::{LogAction, LogView};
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
const PRIORITY_HINT: &str = "j/k: navigate | enter: select | 1-4: quick select | esc: cancel";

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
    /// Create a task from the New Task form; `blocks` is the task the new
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
    /// Edit the form's input in `$EDITOR`.
    EditPrompt(String),
}

/// A bottom-line message and the ticks it has left.
pub(crate) struct Status {
    pub(crate) text: String,
    ttl: i32,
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
    /// The New Task form; its state is [`App::form`].
    Form,
    /// The routine list; its state is [`App::routines`].
    Routines,
    /// A routine's runs.
    RoutineRuns,
}

/// The branch picker.
pub(crate) struct BranchPicker {
    all: Vec<String>,
    filtered: Vec<String>,
    filter: String,
    cursor: usize,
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
    pub(crate) error: Option<String>,
    pub(crate) status: Option<Status>,
    pub(crate) quitting: bool,
    pub(crate) width: usize,
    pub(crate) height: usize,
    confirm: Option<(String, i64)>,
    chord: Option<String>,
    command: Option<String>,
    command_history: History,
    search: Option<String>,
    search_forward: bool,
    search_history: History,
    branches: Option<BranchPicker>,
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
    /// The loaded configuration, for the New Task form.
    pub(crate) config: Option<config::Config>,
    /// The New Task form, kept for the session.
    pub(crate) form: Form,
    /// The finished task the open form continues.
    continue_task: Option<i64>,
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
            error: None,
            status: None,
            quitting: false,
            width: 0,
            height: 0,
            confirm: None,
            chord: None,
            command: None,
            command_history: History::new(50),
            search: None,
            search_forward: true,
            search_history: History::new(50),
            branches: None,
            selector: None,
            task_steps: Vec::new(),
            logs: None,
            task_info: None,
            workflows: Vec::new(),
            config: None,
            form: Form::new(&FormDefaults::default(), "", ""),
            continue_task: None,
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

    /// A failed connection shows the error screen once; the quiet retries
    /// that follow do not raise it again.
    pub(crate) fn connect_failed(&mut self, error: String) {
        if !self.connect_reported {
            self.connect_reported = true;
            self.error = Some(error);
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

    /// Text back from the editor replaces a non-empty form input.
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

    /// A failed reload shows the error screen once per outage; polling
    /// carries on.
    pub(crate) fn refresh_failed(&mut self, error: String) {
        self.list.refreshing = false;
        if !self.refresh_reported {
            self.refresh_reported = true;
            self.error = Some(error);
        }
    }

    pub(crate) fn fail(&mut self, error: String) {
        self.error = Some(error);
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
        let rows = self.log_rows();
        if let Some(v) = self.logs.as_mut() {
            v.apply(task_id, offset, lines, total, rows);
        }
    }

    fn log_rows(&self) -> usize {
        self.logs.as_ref().map_or(1, |v| v.rows(self.width, self.height))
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
        let rows = self.log_rows();
        let Some(v) = self.logs.as_mut() else {
            self.screen = Screen::List;
            return Effect::None;
        };
        match v.key(key, rows) {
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
        self.list.update_task(task);
        self.list.goto_top();
    }

    /// `<Field> updated` for 2 ticks.
    pub(crate) fn field_updated(&mut self, field: &str) {
        self.set_status(&format!("{} updated", capitalize(field)), 2);
    }

    pub(crate) fn branches_loaded(&mut self, branches: Vec<String>) {
        self.branches =
            Some(BranchPicker { filtered: branches.clone(), all: branches, filter: String::new(), cursor: 0 });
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
        self.status = Some(Status { text: text.to_owned(), ttl });
    }

    /// The definition arrived: open it read-only in the viewer, or show
    /// the load error.
    pub(crate) fn workflow_loaded(&mut self, name: &str, result: Result<String, String>) {
        match result {
            Ok(yaml) => {
                let task_id = self.shown_task().map_or(0, |t| t.id);
                self.screen = Screen::Viewer(Viewer::new("Workflow YAML", name, yaml, false, task_id));
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// `oa` and `ea`: load the shown task's steps.
    fn open_steps(&mut self, action: &'static str) -> Effect {
        let Some(task_id) = self.shown_task().map(|t| t.id) else {
            return Effect::None;
        };
        if !self.connected {
            self.error = Some("not connected to daemon".to_owned());
            return Effect::None;
        }
        Effect::LoadSteps { task_id, action }
    }

    /// The steps arrived: a single openable step opens
    /// directly, otherwise the picker shows them all.
    pub(crate) fn steps_loaded(&mut self, task_id: i64, action: &str, result: Result<Vec<StepInfo>, String>) -> Effect {
        let steps = match result {
            Ok(s) if s.is_empty() => {
                self.error = Some(format!("task #{task_id} has no workflow steps"));
                return Effect::None;
            }
            Ok(s) => s,
            Err(e) => {
                self.error = Some(format!("failed to get task steps: {e}"));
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
            self.error = Some(format!("step {} not found", quote(name)));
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
                let action = if matches!(kind, Kind::Workflow | Kind::Routine) {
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
                }
            }
        }
    }

    // --- keys ---

    pub(crate) fn handle_key(&mut self, key: &str) -> Effect {
        // Any key clears the error and the status message, and is then
        // handled normally.
        self.error = None;
        self.status = None;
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
            self.error = Some(format!("unknown routine: {name}"));
            return Effect::None;
        };
        if config.workflow(&r.workflow).is_some_and(|w| config::routines::requires_input(r, &w)) {
            self.continue_task = None;
            self.form.reset(Vec::new());
            self.form.routine = Some(name.to_owned());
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
            self.error = Some("not connected to daemon".to_owned());
            return Effect::None;
        }
        let Some(config) = &self.config else {
            self.error = Some("no config loaded".to_owned());
            return Effect::None;
        };
        if !arg.is_empty() {
            if !config.routines.iter().any(|r| r.name == arg) {
                self.error = Some(format!("unknown routine: {arg}"));
                return Effect::None;
            }
            return self.launch_routine(arg);
        }
        if config.routines.is_empty() {
            self.error = Some("no routines configured".to_owned());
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

    /// Routine input mode: cancel, run, the editor, and
    /// otherwise typing into the input box.
    fn routine_form_key(&mut self, name: String, key: &str) -> Effect {
        match key {
            "esc" => {
                self.form.routine = None;
                self.screen = Screen::List;
                Effect::None
            }
            "enter" => {
                let input = self.form.input.value().trim().to_owned();
                if input.is_empty() {
                    self.form.error = "input required".to_owned();
                    return Effect::None;
                }
                self.form.routine = None;
                self.screen = Screen::List;
                self.set_status(&format!("ran routine {}", quote(&name)), 1);
                Effect::FireRoutine { name, input }
            }
            "ctrl+g" => Effect::EditPrompt(self.form.input.value()),
            _ => {
                self.form.edit(key);
                Effect::None
            }
        }
    }

    /// Non-hidden workflow names, or `default` when none is configured.
    fn workflow_names(&self) -> Vec<String> {
        match &self.config {
            Some(c) if !c.workflows.is_empty() => {
                c.workflows.iter().filter(|w| !w.hidden).map(|w| w.name.clone()).collect()
            }
            _ => vec!["default".to_owned()],
        }
    }

    fn config_workflow(&self, name: &str) -> Option<config::Workflow> {
        self.config.as_ref().and_then(|c| c.workflows.iter().find(|w| w.name == name).cloned())
    }

    /// `n` and `N`: needs a connection and a
    /// project. A fully pinned workflow creates the task at once.
    fn open_new_task(&mut self, blocks: Option<(i64, String)>) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        let names = self.workflow_names();
        let selected = names
            .iter()
            .find(|n| **n == self.form.default_workflow)
            .or_else(|| names.first())
            .cloned()
            .unwrap_or_default();
        let workflow = self.config_workflow(&selected);
        if let Some(w) = workflow.as_ref().filter(|w| w.is_fully_spec()) {
            let req = self.pinned_request(w);
            return Effect::CreateTask { req: Box::new(req), blocks: blocks.map(|(id, _)| id) };
        }
        self.continue_task = None;
        self.form.reset(names);
        self.form.blocking = blocks;
        if let Some(w) = &workflow {
            self.form.apply_pins(Some(&w.pins));
        }
        self.screen = Screen::Form;
        Effect::None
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
            branch_mode: Some(i64::from(self.form.existing)),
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
            self.error = Some("not connected to daemon".to_owned());
            return Effect::None;
        }
        let Some(config) = &self.config else {
            self.error = Some("no config loaded".to_owned());
            return Effect::None;
        };
        let names = self.all_workflow_names();
        if !arg.is_empty() {
            if !names.iter().any(|n| n == arg) {
                self.error = Some(format!("unknown workflow: {arg}"));
                return Effect::None;
            }
            return self.launch_workflow(arg);
        }
        if names.is_empty() {
            self.error = Some("no workflows configured".to_owned());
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
    /// creates its task at once, any other opens the form locked to it.
    fn launch_workflow(&mut self, name: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        let Some(w) = self.config_workflow(name) else {
            self.error = Some(format!("unknown workflow: {name}"));
            return Effect::None;
        };
        if w.is_fully_spec() {
            let req = self.pinned_request(&w);
            return Effect::CreateTask { req: Box::new(req), blocks: None };
        }
        self.continue_task = None;
        self.form.reset(vec![name.to_owned()]);
        self.form.blocking = None;
        self.form.apply_pins(Some(&w.pins));
        self.screen = Screen::Form;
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
            self.error = Some("not connected to daemon".to_owned());
            return Effect::None;
        }
        match verbs::parse(verb, args) {
            Ok(v) => Effect::Verb(v),
            Err(e) => {
                self.error = Some(e);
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
    /// the form for a finished one, and asks to advance or finalize a
    /// paused tmux task.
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
                let names = self.workflow_names();
                self.form.reset(names);
                self.form.cursor = 0;
                self.continue_task = Some(t.id);
                self.screen = Screen::Form;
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

    /// Keys on the form: help first, then the
    /// keys both panes share, then the pane's own.
    fn form_key(&mut self, key: &str) -> Effect {
        let f = &mut self.form;
        if f.show_help {
            if matches!(key, "ctrl+h" | "esc") {
                f.show_help = false;
            }
            return Effect::None;
        }
        if let Some(name) = f.routine.clone() {
            return self.routine_form_key(name, key);
        }
        match key {
            "ctrl+h" => f.show_help = true,
            "esc" => {
                self.continue_task = None;
                f.blocking = None;
                self.screen = Screen::List;
            }
            "tab" | "ctrl+n" => f.switch_focus(true),
            "shift+tab" | "ctrl+p" => f.switch_focus(false),
            "alt+t" => f.focus_on(Field::Title),
            "alt+s" => f.focus_on(Field::Slug),
            "alt+i" | "alt+enter" => f.focus_on(Field::Input),
            "alt+g" => f.focus_git(),
            "alt+w" => f.focus_workflow(),
            "alt+W" => f.toggle_worktree(),
            "alt+M" => f.toggle_branch_mode(),
            "alt+tab" | "alt+]" => f.cycle_pane(true),
            "alt+shift+tab" | "alt+[" => f.cycle_pane(false),
            _ if f.pane == Pane::Workflow => {
                if key == "enter" {
                    f.pane = Pane::Task;
                } else if let Some(idx) = f.workflow_key(key) {
                    self.cycle_to_workflow(idx);
                }
            }
            "enter" => return self.form_submit(),
            "ctrl+x" => f.remove_last_image(),
            "ctrl+g" if f.focus == Field::Input => return Effect::EditPrompt(f.input.value()),
            _ => f.edit(key),
        }
        Effect::None
    }

    /// Moves the workflow cursor and applies that workflow's pins, keeping
    /// focus in the workflow pane.
    fn cycle_to_workflow(&mut self, idx: usize) {
        self.form.cursor = idx;
        let pins = self.config_workflow(&self.form.selected_workflow()).map(|w| w.pins);
        self.form.apply_pins(pins.as_ref());
        self.form.pane = Pane::Workflow;
    }

    /// Whether the workflow lets the form submit an empty input: it pins
    /// one, or its first step runs in tmux.
    fn allows_empty_input(&self, name: &str) -> bool {
        let (Some(c), Some(w)) = (self.config.as_ref(), self.config_workflow(name)) else {
            return false;
        };
        !w.pins.input.is_empty() || w.steps.first().is_some_and(|s| c.step_is_tmux(&w, s))
    }

    /// `enter` in the task pane.
    fn form_submit(&mut self) -> Effect {
        let f = &self.form;
        let input = f.input.value().trim().to_owned();
        let workflow = f.selected_workflow();
        // A continue runs the workflow picked in the form.
        if let Some(task_id) = self.continue_task
            && !f.workflows.is_empty()
        {
            self.continue_task = None;
            self.screen = Screen::List;
            return Effect::ContinueTask { task_id, workflow, prompt: input };
        }
        let checkout = if f.existing { f.checkout.value().trim().to_owned() } else { String::new() };
        if input.is_empty() && checkout.is_empty() && !self.allows_empty_input(&workflow) {
            self.form.error = "description required".to_owned();
            return Effect::None;
        }
        let req = proto::task::CreateTaskRequest {
            title: f.title.value().trim().to_owned(),
            slug: f.slug.value().trim().to_owned(),
            input,
            workflow: workflow.clone(),
            branch_name: if f.existing { String::new() } else { f.branch.value().trim().to_owned() },
            target_branch: f.target.value().trim().to_owned(),
            checkout_branch: checkout,
            project_path: self.project_path.clone(),
            // A pinned worktree is the workflow's; the daemon applies it
            // and does not save it as a default.
            worktree: (!f.worktree_pinned()).then_some(f.worktree),
            workdir: f.workdir.value().trim().to_owned(),
            images: f.images.clone(),
            branch_mode: Some(f.chosen_branch_mode()),
            persist_defaults: true,
            ..Default::default()
        };
        let blocks = f.blocking.as_ref().map(|(id, _)| *id);
        // The form's choices become the session's defaults.
        self.form.default_workflow = workflow;
        self.form.blocking = None;
        self.continue_task = None;
        self.screen = Screen::List;
        Effect::CreateTask { req: Box::new(req), blocks }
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
        if self.branches.is_some() {
            return self.branch_key(key);
        }
        if self.confirm.is_some() {
            return self.confirm_key(key);
        }
        if self.list.show_help {
            if key == "ctrl+h" || key == "esc" {
                self.list.show_help = false;
            }
            return Effect::None;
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
            "l" => return self.open_logs(),
            "enter" => return self.open_task_info(),
            "pgdown" | "ctrl+d" => self.list.page_down(),
            "pgup" | "ctrl+u" => self.list.page_up(),
            "M" => self.confirm_for(|t| t.status == "merge-failed", "retry merge"),
            "R" => self.confirm_for(|t| matches!(t.status.as_str(), "completed" | "failed"), "revert"),
            "s" => self.confirm_for(|_| true, "stop"),
            "n" | "N" if !self.list.matched.is_empty() => {
                let forward = (key == "n") == self.search_forward;
                self.list.next_match(forward);
            }
            "n" => return self.open_new_task(None),
            "N" => {
                if let Some(t) = self.list.selected() {
                    let blocks = (t.id, t.title.clone());
                    return self.open_new_task(Some(blocks));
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
        if matches!(key, "d" | "g" | "o" | "e") {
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
        self.error = Some(format!("unknown command: {input}"));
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

    /// The branch picker. `g` and `G` are typed into the
    /// filter like any other character.
    fn branch_key(&mut self, key: &str) -> Effect {
        let Some(p) = self.branches.as_mut() else {
            return Effect::None;
        };
        let last = p.filtered.len().saturating_sub(1);
        let half = (p.filtered.len() / 2).max(1);
        match key {
            "up" | "ctrl+k" | "ctrl+p" => p.cursor = p.cursor.saturating_sub(1),
            "down" | "ctrl+j" | "ctrl+n" => p.cursor = (p.cursor + 1).min(last),
            "ctrl+d" | "pgdown" => p.cursor = (p.cursor + half).min(last),
            "ctrl+u" | "pgup" => p.cursor = p.cursor.saturating_sub(half),
            "enter" => {
                if let Some(branch) = p.filtered.get(p.cursor).cloned() {
                    self.branches = None;
                    return Effect::CreateBranchTask(branch);
                }
            }
            "esc" => self.branches = None,
            "backspace" => {
                if p.filter.pop().is_some() {
                    p.refilter();
                }
            }
            _ => {
                if let Some(c) = printable(key) {
                    p.filter.push(c);
                    p.refilter();
                }
            }
        }
        Effect::None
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
                        self.error = Some(format!("step {} not found", quote(&name)));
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

    /// The frame's lines. The bottom lines (confirmation, status) are
    /// pinned to the last rows.
    pub(crate) fn render(&mut self) -> Vec<Line<'static>> {
        if let Some(e) = &self.error {
            return vec![
                Line::raw(format!("  Error: {e}")),
                Line::raw(""),
                Line::raw("  Press any key to continue."),
            ];
        }
        if self.list.show_help && matches!(self.screen, Screen::List) {
            return help::list_overlay();
        }
        if matches!(self.screen, Screen::Logs)
            && let Some(v) = &self.logs
            && v.show_help
        {
            return v.render(self.width, self.height);
        }
        if matches!(self.screen, Screen::TaskInfo)
            && let Some(v) = &self.task_info
            && v.show_help
        {
            return v.render(self.width, self.height);
        }
        if let Screen::Viewer(v) = &self.screen
            && v.show_help
        {
            return viewer_help(v.editable);
        }
        if matches!(self.screen, Screen::Form) {
            if self.form.show_help {
                return Form::help_overlay();
            }
            if let Some(name) = &self.form.routine {
                return self.form.render_routine(name, self.width, self.height);
            }
            return self.form.render(self.width, self.height);
        }
        // The routine screens are full-screen, with the status message
        // pinned to the bottom.
        if matches!(self.screen, Screen::Routines | Screen::RoutineRuns) {
            let mut lines = if matches!(self.screen, Screen::Routines) {
                self.routines.render_list()
            } else {
                self.routines.render_runs()
            };
            if let Some(s) = &self.status {
                let pad = self.height.saturating_sub(lines.len() + 1);
                lines.extend(std::iter::repeat_n(Line::raw(""), pad));
                lines.push(Line::raw(format!("  {}", s.text)));
            }
            return lines;
        }
        if let Some(sel) = &self.selector
            && matches!(self.screen, Screen::List | Screen::TaskInfo)
        {
            return sel.render();
        }
        if let Some(p) = &self.branches {
            return self.render_branches(p);
        }
        let mut bottom = Vec::new();
        if let Some((action, id)) = &self.confirm {
            bottom.push(Line::raw(format!("  {} task #{id}? (y/n)", capitalize(action))));
        }
        let help_override = if let Some(input) = &self.command {
            Some(format!("  :{input}█"))
        } else if let Some(query) = &self.search {
            let c = if self.search_forward { '/' } else { '?' };
            let info = if self.list.matched.is_empty() {
                String::new()
            } else {
                format!(" [{}/{}]", self.list.current_match + 1, self.list.matched.len())
            };
            Some(format!("  {c}{query}█{info}"))
        } else {
            None
        };
        if let Some(s) = &self.status {
            bottom.push(Line::raw(format!("  {}", s.text)));
        }
        self.list.extra_lines = bottom.len();
        let mut lines = match &self.screen {
            Screen::List => self.list.render(help_override),
            Screen::Viewer(v) => self.render_viewer(v),
            Screen::Logs => match &self.logs {
                Some(v) => v.render(self.width, self.height),
                None => vec![Line::raw("No task selected")],
            },
            Screen::TaskInfo => match &self.task_info {
                Some(v) => v.render(self.width, self.height),
                None => vec![Line::raw("No task selected")],
            },
            Screen::Form => self.form.render(self.width, self.height),
            Screen::Routines => self.routines.render_list(),
            Screen::RoutineRuns => self.routines.render_runs(),
        };
        if !bottom.is_empty() {
            let pad = self.height.saturating_sub(lines.len() + bottom.len());
            lines.extend(std::iter::repeat_n(Line::raw(""), pad));
            lines.extend(bottom);
        }
        lines
    }

    fn render_branches(&self, p: &BranchPicker) -> Vec<Line<'static>> {
        let mut lines = vec![Line::styled("  Select Branch  ", style::title()), Line::raw("")];
        if !p.filter.is_empty() {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled("filter: ", style::dim()),
                Span::raw(format!("{}█", p.filter)),
            ]));
            lines.push(Line::raw(""));
        }
        let max_visible = match self.height.checked_sub(7) {
            Some(n) if n >= 1 => n,
            _ => 10,
        };
        let start = (p.cursor + 1).saturating_sub(max_visible);
        if p.filtered.is_empty() {
            lines.push(Line::from(vec![Span::raw("  "), Span::styled("no matching branches", style::dim())]));
        }
        for (i, b) in p.filtered.iter().enumerate().skip(start).take(max_visible) {
            if i == p.cursor {
                lines.push(Line::styled(format!(">   {b}"), style::selected()));
            } else {
                lines.push(Line::raw(format!("      {b}")));
            }
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled("  type to filter | enter: select | esc: cancel", style::dim()));
        lines
    }

    /// The step context screen, with the workflow heading when
    /// it shows a submitted definition.
    fn render_viewer(&self, v: &Viewer) -> Vec<Line<'static>> {
        let mut lines = vec![self.list_title(), Line::raw("")];
        lines.push(Line::styled(
            format!("  {}: {}", v.heading, v.name),
            ratatui::style::Style::new().add_modifier(ratatui::style::Modifier::BOLD),
        ));
        let rows = self.viewer_rows();
        let body: Vec<String> = self.viewer_lines().into_iter().skip(v.offset).take(rows).collect();
        let shown = body.len();
        lines.extend(body.into_iter().map(|l| Line::raw(format!("  {l}"))));
        lines.extend(std::iter::repeat_n(Line::raw(""), rows.saturating_sub(shown)));
        lines.push(Line::raw(""));
        let mut hints = vec!["gg top", "G bottom", "j down", "k up", "ctrl+d half down", "ctrl+u half up"];
        if v.editable {
            hints.push("e edit context");
        }
        hints.extend(["esc/q back", "ctrl+h help"]);
        lines.push(Line::styled(format!("  {}", hints.join(" | ")), style::dim()));
        lines
    }

    fn list_title(&self) -> Line<'static> {
        let text = if self.list.global {
            format!("  {} (Global)  ", style::APP_TITLE)
        } else {
            format!("  {}  ", style::APP_TITLE)
        };
        Line::styled(text, style::title())
    }
}

impl BranchPicker {
    /// Case-insensitive in-order character match; resets the cursor.
    fn refilter(&mut self) {
        let pattern: Vec<char> = self.filter.to_lowercase().chars().collect();
        self.filtered = self.all.iter().filter(|b| fuzzy_match(&b.to_lowercase(), &pattern)).cloned().collect();
        self.cursor = 0;
    }
}

fn fuzzy_match(s: &str, pattern: &[char]) -> bool {
    let mut it = pattern.iter().peekable();
    for c in s.chars() {
        if it.peek() == Some(&&c) {
            it.next();
        }
    }
    it.peek().is_none()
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

/// Removes the last word and the spaces after it (`ctrl+w`).
fn delete_word_backward(s: &str) -> String {
    let trimmed = s.trim_end_matches(' ');
    match trimmed.rfind(' ') {
        Some(i) => trimmed.get(..=i).unwrap_or_default().to_owned(),
        None => String::new(),
    }
}

/// The step context help overlay; `Actions` only when the step is
/// editable.
fn viewer_help(editable: bool) -> Vec<Line<'static>> {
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
    let mut groups: Vec<(&str, &[(&str, &str)])> = vec![("Navigation", NAVIGATION)];
    if editable {
        groups.push(("Actions", ACTIONS));
    }
    groups.push(("General", GENERAL));
    help::overlay("Step Context Help", &groups)
}

/// `yd`/`yc`: an empty value does nothing.
fn copy(text: &str, what: &'static str) -> Effect {
    if text.is_empty() {
        return Effect::None;
    }
    Effect::Copy { text: text.to_owned(), what }
}

pub(crate) fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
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
        assert!(text(&a.render()).contains("Delete task #3? (y/n)"));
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
        assert_eq!(a.error.as_deref(), Some("unknown command: bogus"));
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
        assert_eq!(a.error.as_deref(), Some("failed to connect to daemon: x"));
        assert_eq!(keys(&mut a, &["o", "w"]), Effect::None);
        assert!(a.error.is_none());
    }

    #[test]
    fn branch_filter_takes_g() {
        let mut a = app(vec![]);
        a.branches_loaded(vec!["main".into(), "feature-g".into()]);
        keys(&mut a, &["g"]);
        assert!(text(&a.render()).contains("filter: g█"));
        assert_eq!(keys(&mut a, &["enter"]), Effect::CreateBranchTask("feature-g".into()));
    }
}
