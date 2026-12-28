//! Screen state and key handling, free of terminal and daemon I/O so it can
//! be tested directly. Keys are the key names of [`crate::keys`].
//! Work that needs the daemon, git or an editor is returned as an
//! [`Effect`]; the loop performs it and reports back.

use crate::anim::Anim;
use crate::chrome::{self, Hint, hint};
use crate::diff::view::{Action as DiffAction, DiffView, Source as DiffSource};
use crate::form::{Form, FormDefaults};
use crate::help;
use crate::history::History;
use crate::list::{self, ListView};
use crate::logs::{LogAction, LogView, Viewport};
use crate::radar::RadarView;
use crate::routines::RoutineView;
use crate::selector::{self, Kind, Selector};
use crate::sortie::{self, Sortie};
use crate::style;
use crate::task_info::TaskInfoView;
use crate::workflow_form::{NameDialog, WorkflowForm};
use crate::workflow_view::WorkflowView;
use config::edit::{Draft, Target, Undo};
use config::prompts::Passage;
use proto::StepInfo;
use proto::task::TaskInfo;
use std::collections::BTreeMap;
use std::path::PathBuf;

mod composer;
mod input;
mod routines;
mod steps;
mod view;
mod visual;
mod workflow_build;
mod workflows;
#[cfg(test)]
mod tests;

pub(crate) use workflow_build::{Job, NewText, STAND_IN};
pub(crate) use workflows::{USE_YAML, Unwritten};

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

/// The last edit of a workflow.
pub(crate) struct LastEdit {
    pub(crate) undo: Undo,
    /// The workflow it created, and the one shown before.
    pub(crate) created: Option<(String, String)>,
}

/// Work the loop must do after a key.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    None,
    Quit,
    /// Reload the list now.
    Refresh,
    /// Load a task's submitted definition.
    LoadWorkflow { task_id: i64, name: String },
    /// Load the shown task's submitted definition for task info's graph.
    LoadTaskWorkflow(i64),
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
    /// Fetch the shown task's branch graph.
    LoadBranchGraph(i64),
    /// Load a task's diff: its branch, or one of its commits.
    LoadDiff { task_id: i64, commit: Option<String> },
    /// Load a task's commits for the commit picker.
    LoadCommits(i64),
    /// Copy text to the clipboard; `what` names it in the status.
    Copy { text: String, what: &'static str },
    /// Load a task's steps for the step output chords.
    LoadSteps { task_id: i64, action: &'static str },
    /// Edit a step's output in `$EDITOR`.
    EditStepOutput { task_id: i64, step: String, value: String },
    /// Create a task from the composer; `blocks` is the task the new
    /// one must block.
    CreateTask { req: Box<proto::task::CreateTaskRequest>, blocks: Option<i64> },
    /// Continue a task, with a new input and workflow for a finished one.
    ContinueTask { task_id: i64, workflow: String, prompt: String },
    /// Retry a task from a top-level step.
    Retry { task_id: i64, step: String },
    /// Set a task's priority.
    SetPriority { task_id: i64, priority: String },
    /// A confirmed visual mode batch: one request per task in `ids`;
    /// `skipped` tasks were not eligible.
    Bulk { action: visual::BulkAction, ids: Vec<i64>, skipped: usize },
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
    /// Reload the configuration if it changed, then open the workflow picker.
    OpenWorkflows,
    /// Find where an edit of a workflow's prompt can be saved.
    PlanEdit { workflow: String, target: Target },
    /// Edit `text` in `$EDITOR` and save it as the draft's prompt.
    EditDraft { draft: Box<Draft>, text: String },
    /// Edit the unsaved text again, over the files as they are now.
    ReopenEdit,
    /// Read or write workflow files for a change of a workflow's steps.
    Build(Box<workflow_build::Job>),
    /// Edit `text` in `$EDITOR` and save it as a new step's prompt.
    WriteText { what: workflow_build::NewText, text: String },
    /// Take the last workflow edit back.
    UndoEdit,
    /// Find the YAML files that define a workflow's node.
    LocateYaml { workflow: String, target: Target },
    /// Open a configuration or prompt file in `$EDITOR`, at a line.
    OpenFile { path: PathBuf, line: Option<usize> },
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

/// The step-output viewer, here showing a
/// submitted workflow definition read-only.
pub(crate) struct Viewer {
    /// Heading before the name; `Step Output` for a step's output.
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
    /// The radar; its state is [`App::radar`].
    Radar,
    /// The diff screen over task info; its state is [`App::diff`].
    Diff,
    /// The workflow screen; its state is [`App::workflow_view`].
    Workflow,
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
    /// The visual mode batch waiting for its confirmation.
    bulk: Option<visual::Bulk>,
    /// The fully pinned workflow `n` or `N` asks to create a task from, and
    /// the task the new one would block.
    pinned_confirm: Option<(String, Option<(i64, String)>)>,
    /// First body line of the open help overlay.
    help_top: usize,
    /// The open help overlay's search.
    help_search: help::Search,
    chord: Option<String>,
    command: Option<String>,
    command_history: History,
    search: Option<String>,
    search_forward: bool,
    search_history: History,
    /// The open selection dialog.
    selector: Option<Selector>,
    /// The steps last loaded for the step output chords.
    task_steps: Vec<StepInfo>,
    /// The log screen's state, kept between openings.
    pub(crate) logs: Option<LogView>,
    /// The task info screen's state.
    pub(crate) task_info: Option<TaskInfoView>,
    /// The diff screen's state.
    pub(crate) diff: Option<DiffView>,
    /// The commits last loaded for the commit picker.
    diff_commits: Vec<proto::task::CommitEntry>,
    /// Workflows of the loaded configuration, for task info progress.
    pub(crate) workflows: Vec<config::Workflow>,
    /// The loaded configuration, for the composer.
    pub(crate) config: Option<config::Config>,
    /// The passages the configuration's prompts include, by include name.
    pub(crate) passages: BTreeMap<String, Passage>,
    /// Why the configuration on disk does not load; `config` is then the last
    /// good one.
    pub(crate) config_error: Option<String>,
    /// The workflow screen's state, kept while a composer opened from it shows.
    pub(crate) workflow_view: Option<WorkflowView>,
    /// What the open workflow screen dialog chooses between.
    pending: Option<workflows::Pending>,
    /// The global file waiting for its confirmation, and its line.
    global_file: Option<(PathBuf, Option<usize>)>,
    /// An edited text that could not be saved.
    pub(crate) unsaved: Option<workflows::Unsaved>,
    /// The last workflow edit of this session, until it is undone.
    pub(crate) undo: Option<LastEdit>,
    /// The form over a step's fields.
    pub(crate) workflow_form: Option<WorkflowForm>,
    /// The dialog asking for a new step's or workflow's name.
    name_dialog: Option<(NameDialog, workflow_build::Naming)>,
    /// The home directory, shown as `~`.
    pub(crate) home: Option<PathBuf>,
    /// The composer, kept for the session.
    pub(crate) form: Form,
    /// The routine screens' state.
    pub(crate) routines: RoutineView,
    /// The animation option, terminal support and frame counter.
    pub(crate) anim: Anim,
    /// The launch animation after a create from the composer.
    pub(crate) sortie: Option<Sortie>,
    /// The radar's state while it, or task info opened from it, shows.
    pub(crate) radar: Option<RadarView>,
    /// When the last tick ran; animation frames draw the list at this time.
    pub(crate) ticked_at: jiff::Timestamp,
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
            bulk: None,
            pinned_confirm: None,
            help_top: 0,
            help_search: help::Search::default(),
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
            diff: None,
            diff_commits: Vec::new(),
            workflows: Vec::new(),
            config: None,
            passages: BTreeMap::new(),
            config_error: None,
            workflow_view: None,
            pending: None,
            global_file: None,
            unsaved: None,
            undo: None,
            workflow_form: None,
            name_dialog: None,
            home: None,
            form: Form::new(&FormDefaults::default(), "", ""),
            routines: RoutineView::default(),
            anim: Anim::default(),
            sortie: None,
            radar: None,
            ticked_at: jiff::Timestamp::now(),
        }
    }

    /// Whether anything on screen animates, which makes the loop run frames.
    /// Every animated screen adds its condition here.
    pub(crate) fn animating(&self) -> bool {
        self.anim.enabled()
            && (self.sortie.is_some()
                || (self.modal.is_none() && matches!(self.screen, Screen::List) && self.list.has_running())
                || (self.modal.is_none() && matches!(self.screen, Screen::Radar)))
    }

    /// Whether the loop should fetch activity samples on this tick.
    pub(crate) fn wants_activity(&self) -> bool {
        (self.list.show_activity && self.list.has_running())
            || (self.radar.is_some() && self.list.all_tasks.iter().any(|t| list::effective_status(t) == "running"))
    }

    fn sync_radar(&mut self) {
        if let Some(r) = &mut self.radar {
            r.sync(&self.list, self.anim.frame());
        }
    }

    /// The next animation frame; a finished sortie ends.
    pub(crate) fn advance_frame(&mut self) {
        self.anim.advance();
        if let Some(s) = &mut self.sortie {
            s.advance();
            if s.done() {
                self.sortie = None;
            }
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
        self.sync_radar();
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

    /// The definition request to make after a reload, while task info
    /// shows a dynamic task that has outrun its loaded definition.
    pub(crate) fn workflow_poll(&self) -> Option<Effect> {
        if !matches!(self.screen, Screen::TaskInfo) || !self.connected {
            return None;
        }
        let v = self.task_info.as_ref()?;
        (config::submitted::is_dynamic_name(&v.task.workflow) && v.outran_workflow())
            .then_some(Effect::LoadTaskWorkflow(v.task.id))
    }

    /// The branch graph request to make after a reload, while task info
    /// shows a task with a branch whose graph is due; marks it fetched.
    pub(crate) fn branch_poll(&mut self) -> Option<Effect> {
        if !matches!(self.screen, Screen::TaskInfo) || !self.connected {
            return None;
        }
        let v = self.task_info.as_mut()?;
        if v.task.branch.is_empty() || !v.branch_graph_due() {
            return None;
        }
        v.mark_graph_polled();
        Some(Effect::LoadBranchGraph(v.task.id))
    }

    /// Applies a branch graph fetch; a failed one keeps the previous
    /// graph.
    pub(crate) fn branch_graph_loaded(&mut self, task_id: i64, graph: Result<Option<proto::task::BranchGraph>, String>) {
        if let (Some(v), Ok(graph)) = (self.task_info.as_mut(), graph) {
            v.set_branch_graph(task_id, graph);
        }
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

    /// `gd`/`gc` on task info: the diff or commit request for the shown
    /// task, or an error while disconnected.
    fn request_diff(&mut self, commits: bool) -> Effect {
        let Some(task_id) = self.task_info.as_ref().map(|v| v.task.id) else {
            return Effect::None;
        };
        if !self.connected {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        if commits { Effect::LoadCommits(task_id) } else { Effect::LoadDiff { task_id, commit: None } }
    }

    /// A diff arrived: it opens over task info, unless the branch is gone
    /// or the load failed.
    pub(crate) fn diff_loaded(&mut self, task_id: i64, commit: Option<&str>, result: Result<proto::task::TaskDiff, String>) {
        let Some(task) = self.task_info.as_ref().map(|v| &v.task).filter(|t| t.id == task_id) else {
            return;
        };
        let name = if task.slug.is_empty() { format!("#{}", task.id) } else { task.slug.clone() };
        match result {
            Err(e) => self.fail(e),
            Ok(d) if d.state == proto::task::DiffState::Gone => self.set_status(GONE, 3),
            Ok(d) => {
                let source = match commit {
                    Some(sha) => DiffSource::Commit(
                        self.diff_commits
                            .iter()
                            .find(|c| c.sha == sha)
                            .map_or_else(|| sha.chars().take(7).collect(), |c| c.short.clone()),
                    ),
                    None => DiffSource::Branch,
                };
                self.diff = Some(DiffView::new(name, d, source));
                self.screen = Screen::Diff;
            }
        }
    }

    /// The commits arrived: the `Commits` picker, newest first.
    pub(crate) fn commits_loaded(&mut self, task_id: i64, result: Result<proto::task::TaskCommits, String>) {
        match result {
            Err(e) => self.fail(e),
            Ok(c) if c.state == proto::task::DiffState::Gone => self.set_status(GONE, 3),
            Ok(c) if c.commits.is_empty() => self.set_status("no commits on this branch", 3),
            Ok(c) => {
                let rows = c
                    .commits
                    .iter()
                    .map(|e| selector::Row {
                        label: format!("{} {}", e.short, e.subject),
                        description: String::new(),
                        style: style::fg,
                        disabled: false,
                    })
                    .collect();
                let mut sel = Selector::filterable(Kind::Commit, "Commits", rows).with_empty("no matching commits");
                sel.task_id = task_id;
                self.selector = Some(sel);
                self.diff_commits = c.commits;
            }
        }
    }

    /// The full SHA of the picker row labelled `label`.
    fn commit_of(&self, label: &str) -> Option<String> {
        self.diff_commits.iter().find(|c| format!("{} {}", c.short, c.subject) == label).map(|c| c.sha.clone())
    }

    /// Keys on the diff screen; leaving it shows task info as it was.
    fn diff_key(&mut self, key: &str) -> Effect {
        let (width, height) = (self.width, self.height);
        let Some(v) = self.diff.as_mut() else {
            self.screen = Screen::TaskInfo;
            return Effect::None;
        };
        if v.key(key, width, height) == DiffAction::Back {
            self.diff = None;
            self.screen = Screen::TaskInfo;
        }
        Effect::None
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
        self.sync_radar();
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

    /// A task the TUI created moves the cursor to the top; one created from
    /// the composer launches the sortie.
    pub(crate) fn task_created(&mut self, task: TaskInfo) {
        let from_composer = matches!(self.screen, Screen::Form);
        self.close_composer();
        self.list.update_task(task);
        self.list.goto_top();
        if from_composer && self.anim.enabled() && self.height > 0 {
            let planes = sortie::formation(self.form.workflow_def());
            self.sortie = Sortie::launch(planes, self.width, self.height - 1);
        }
    }

    /// Back to the list once a create from the composer or the workflow
    /// screen went through.
    pub(crate) fn close_composer(&mut self) {
        if matches!(self.screen, Screen::Form | Screen::Workflow) {
            self.screen = Screen::List;
        }
        self.end_workflow_flow();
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
            .map(|b| selector::Row { label: b, description: String::new(), style: style::fg, disabled: false })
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
        self.ticked_at = jiff::Timestamp::now();
        if let Some(s) = &mut self.status {
            s.ttl -= 1;
            if s.ttl <= 0 {
                self.status = None;
            }
        }
        if self.list.loading {
            self.list.tick_spinner();
        }
        if let Some(r) = &mut self.radar {
            r.tick();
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
                self.end_radar_flow();
            }
            Err(e) => self.fail(e),
        }
    }

    /// A dynamic task's definition arrived for task info: compile it and
    /// draw its graph, unless task info has moved off that task. Returns
    /// the fanout poll the compiled workflow calls for.
    pub(crate) fn task_workflow_loaded(&mut self, task_id: i64, result: Result<String, String>) -> Effect {
        if !matches!(self.screen, Screen::TaskInfo) {
            return Effect::None;
        }
        let Some(v) = self.task_info.as_mut().filter(|v| v.task.id == task_id) else {
            return Effect::None;
        };
        let yaml = match result {
            Ok(yaml) => yaml,
            Err(e) => {
                self.fail(format!("cannot draw workflow graph: {e}"));
                return Effect::None;
            }
        };
        let fallback = config::Config::default();
        let cfg = self.config.as_ref().unwrap_or(&fallback);
        match config::submitted::compile_submitted(cfg, &yaml, &v.task.workflow) {
            Ok(wf) => {
                v.set_workflow(wf);
                self.fanout_poll().unwrap_or(Effect::None)
            }
            Err(_) => {
                self.fail("cannot draw workflow graph: workflow YAML is invalid".to_owned());
                Effect::None
            }
        }
    }

    // --- keys ---

    pub(crate) fn handle_key(&mut self, key: &str) -> Effect {
        // A key during the sortie only skips it.
        if self.modal.is_none() && self.sortie.take().is_some() {
            return Effect::None;
        }
        // Any key clears the modal and the status message, and is then
        // handled normally.
        self.modal = None;
        self.status = None;
        match self.help() {
            Some((_, groups)) => {
                if self.help_search_key(key, &groups) {
                    return Effect::None;
                }
                let total = help::body_len(&groups);
                if let Some(top) = help::scroll(self.help_top, key, total, help::rows(self.height)) {
                    self.help_top = top;
                    return Effect::None;
                }
            }
            None => {
                self.help_top = 0;
                self.help_search = help::Search::default();
            }
        }
        let effect = match self.screen {
            Screen::List => self.list_key(key),
            Screen::Viewer(_) => self.viewer_key(key),
            Screen::Logs => self.logs_key(key),
            Screen::TaskInfo => self.task_info_key(key),
            Screen::Form => self.form_key(key),
            Screen::Routines => self.routine_list_key(key),
            Screen::RoutineRuns => self.routine_runs_key(key),
            Screen::Radar => self.radar_key(key),
            Screen::Diff => self.diff_key(key),
            Screen::Workflow => self.workflow_key(key),
        };
        self.end_radar_flow();
        self.end_workflow_flow();
        effect
    }

    /// Every screen but the radar and its task info returns to the list,
    /// so leaving them drops the radar's state and its activity fetch.
    fn end_radar_flow(&mut self) {
        if !matches!(self.screen, Screen::Radar | Screen::TaskInfo | Screen::Diff) {
            self.radar = None;
        }
    }
}

/// A diff or commit list whose branch and recorded commits are gone.
const GONE: &str = "branch and commits are gone, nothing to diff";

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
    matches!(
        name,
        "number"
            | "finished"
            | "branch"
            | "target"
            | "branchview"
            | "animation"
            | "activity"
            | "priority"
            | "project"
            | "status"
            | "step"
            | "age"
    )
}

/// The step output help groups; `Actions` only when the step is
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
    const ACTIONS: &[(&str, &str)] = &[("e", "edit output")];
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
