//! The composer: the New Task window, also used to create a blocking task,
//! to continue a finished task and to give a routine its input. One prompt
//! box, a row of option chips that open popover pickers, a `/` command menu,
//! a collapsed advanced section, inline validation and a workflow preview.
//! Keys are the key names of [`crate::keys`]; the composer only edits its own
//! state and tells the caller what it needs through a [`Request`].

use crate::help::Group;
use crate::selector::Selector;
use jiff::Timestamp;
use ratatui_textarea::TextArea;

mod keys;
mod line;
mod render;

/// Single-line fields take at most this many characters.
const LIMIT: usize = 200;
/// From this width the workflow preview gets its own pane.
const TWO_PANE: usize = 110;
const PROMPT: &str = "❯ ";
const INPUT_PLACEHOLDER: &str = "Input for the agent...";
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
/// Chips and the advanced section start in this column.
const INDENT: &str = "   ";
const CHIP_GAP: &str = "   ";
const UNSET: &str = "—";
const PRIORITIES: &[&str] = &["default", "low", "medium", "high", "urgent"];
const WORKTREES: &[&str] = &["new branch", "existing branch", "off"];
/// The `/` menu: each command and what it does.
const COMMANDS: &[(&str, &str)] = &[
    ("/workflow", "pick the workflow"),
    ("/worktree", "new branch, existing branch or off"),
    ("/target", "branch to merge into"),
    ("/priority", "task priority"),
    ("/track", "track the task belongs to"),
    ("/schedule", "start no earlier than"),
    ("/title", "task title"),
    ("/slug", "task slug"),
    ("/branch", "new branch name"),
    ("/checkout", "existing branch to check out"),
    ("/workdir", "directory inside the checkout"),
];

/// What the composer is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Mode {
    New,
    /// A new task that will block task `id`.
    Blocking { id: i64, title: String },
    /// A new input and workflow for finished task `id`.
    Continue { id: i64, title: String },
    /// The input of routine `name`.
    Routine(String),
}

/// The option chips, in row order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chip {
    Workflow,
    Worktree,
    Target,
    Priority,
    Track,
    Schedule,
    Advanced,
}

impl Chip {
    fn name(self) -> &'static str {
        match self {
            Chip::Workflow => "workflow",
            Chip::Worktree => "worktree",
            Chip::Target => "target",
            Chip::Priority => "priority",
            Chip::Track => "track",
            Chip::Schedule => "schedule",
            Chip::Advanced => "advanced",
        }
    }
}

/// The advanced section's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Title,
    Slug,
    Workdir,
    Branch,
    Checkout,
}

impl Field {
    fn name(self) -> &'static str {
        match self {
            Field::Title => "title",
            Field::Slug => "slug",
            Field::Workdir => "workdir",
            Field::Branch => "branch",
            Field::Checkout => "checkout",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Prompt,
    /// The chip row; which chip is [`Form::chip`].
    Chips,
    Advanced(Field),
}

/// Which list an open popover picks from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picker {
    Chip(Chip),
    Checkout,
    /// The `/` menu, opened by the `/` at this prompt row and column.
    Commands(usize, usize),
}

/// What the caller must do after a key.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Request {
    None,
    Submit,
    /// Close the composer without creating anything.
    Cancel,
    /// Edit the input in `$EDITOR`.
    Editor,
    /// List local branches for a branch picker.
    LoadBranches,
    /// List the project's tracks for the track picker.
    LoadTracks,
}

/// A submitted composer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Submit {
    Create { req: Box<proto::task::CreateTaskRequest>, blocks: Option<i64> },
    Continue { task_id: i64, workflow: String, prompt: String },
    Routine { name: String, input: String },
}

/// The project's saved New Task choices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormDefaults {
    pub worktree: bool,
    /// 0 new branch, 1 existing branch.
    pub branch_mode: i64,
    pub workflow: String,
}

impl Default for FormDefaults {
    fn default() -> FormDefaults {
        FormDefaults { worktree: true, branch_mode: 0, workflow: String::new() }
    }
}

/// Which fields the selected workflow pins.
#[derive(Debug, Clone, Copy, Default)]
struct Pins {
    input: bool,
    worktree: bool,
    branch: bool,
    checkout: bool,
    target: bool,
    workdir: bool,
}

/// Values a pin displaced, restored when the pin is lifted.
#[derive(Debug, Clone, Default)]
struct Saved {
    input: String,
    worktree: bool,
    existing: bool,
    branch: String,
    checkout: String,
    target: String,
    workdir: String,
}

/// A single-line field with a placeholder.
#[derive(Debug, Clone, Default)]
pub(crate) struct LineInput {
    chars: Vec<char>,
    cursor: usize,
    placeholder: String,
}

/// The prompt's text, edited through `ratatui-textarea` and drawn by
/// [`Form::render`].
pub(crate) struct Prompt {
    area: TextArea<'static>,
}

/// An open popover picker.
struct Popover {
    picker: Picker,
    sel: Selector,
}

/// The composer's state. The worktree and branch-mode choices and the
/// default workflow carry over between openings for the session.
pub(crate) struct Form {
    pub(crate) mode: Mode,
    pub(crate) input: Prompt,
    title: LineInput,
    slug: LineInput,
    workdir: LineInput,
    branch: LineInput,
    checkout: LineInput,
    /// The chosen target; empty is the configured base branch.
    target: String,
    base_branch: String,
    worktree: bool,
    /// Check out an existing branch rather than create one.
    existing: bool,
    priority: String,
    /// The track's slug; empty for none.
    track: String,
    /// The start time and how it shows.
    schedule: Option<(Timestamp, String)>,
    /// The saved default workflow, selected on open.
    pub(crate) default_workflow: String,
    /// The selected workflow.
    workflow: String,
    /// Non-hidden workflows: name and description.
    names: Vec<(String, String)>,
    /// Every configured workflow, for pins and the preview.
    defs: Vec<config::Workflow>,
    pub(crate) images: Vec<String>,
    pub(crate) focus: Focus,
    chip: usize,
    advanced: bool,
    popover: Option<Popover>,
    /// The picker waiting for branches or tracks to load.
    pending: Option<Picker>,
    branches: Option<Result<Vec<String>, String>>,
    /// Slug and description of each track, or the load error.
    tracks: Option<Result<Vec<(String, String)>, String>>,
    pub(crate) show_help: bool,
    /// A submit error, cleared by typing.
    pub(crate) error: String,
    pins: Pins,
    saved: Saved,
}

impl Form {
    pub(crate) fn new(defaults: &FormDefaults, base_branch: &str, branch_template: &str) -> Form {
        let or = |v: &str, d: &str| if v.is_empty() { d.to_owned() } else { v.to_owned() };
        Form {
            mode: Mode::New,
            input: Prompt::default(),
            title: LineInput::new("auto"),
            slug: LineInput::new("auto"),
            workdir: LineInput::new("checkout root"),
            branch: LineInput::new(&or(branch_template, &domain::instance::default_branch_template())),
            checkout: LineInput::new(UNSET),
            target: String::new(),
            base_branch: or(base_branch, "main"),
            worktree: defaults.worktree,
            existing: defaults.branch_mode == 1,
            priority: String::new(),
            track: String::new(),
            schedule: None,
            default_workflow: defaults.workflow.clone(),
            workflow: String::new(),
            names: Vec::new(),
            defs: Vec::new(),
            images: Vec::new(),
            focus: Focus::Prompt,
            chip: 0,
            advanced: false,
            popover: None,
            pending: None,
            branches: None,
            tracks: None,
            show_help: false,
            error: String::new(),
            pins: Pins::default(),
            saved: Saved::default(),
        }
    }

    /// Clears the composer for a new opening in `mode`, on `workflow` or
    /// else the default one. Values a pin displaced come back first, so a
    /// pin never outlives its workflow.
    pub(crate) fn open(
        &mut self,
        mode: Mode,
        names: Vec<(String, String)>,
        defs: Vec<config::Workflow>,
        workflow: Option<&str>,
    ) {
        self.restore_pins();
        for f in [&mut self.title, &mut self.slug, &mut self.workdir, &mut self.branch, &mut self.checkout] {
            f.set("");
        }
        self.input = Prompt::default();
        self.target.clear();
        self.priority.clear();
        self.track.clear();
        self.schedule = None;
        self.images.clear();
        self.error.clear();
        self.show_help = false;
        self.focus = Focus::Prompt;
        self.chip = 0;
        self.advanced = false;
        self.popover = None;
        self.pending = None;
        self.branches = None;
        self.tracks = None;
        self.mode = mode;
        self.names = names;
        self.defs = defs;
        let default = if self.names.iter().any(|(n, _)| *n == self.default_workflow) {
            self.default_workflow.clone()
        } else {
            self.names.first().map(|(n, _)| n.clone()).unwrap_or_default()
        };
        let name = workflow.map_or(default, str::to_owned);
        self.select_workflow(&name);
    }

    pub(crate) fn workflow(&self) -> &str {
        &self.workflow
    }

    pub(crate) fn workflow_def(&self) -> Option<&config::Workflow> {
        self.defs.iter().find(|w| w.name == self.workflow)
    }

    /// Selects `name` and applies its pins.
    fn select_workflow(&mut self, name: &str) {
        self.workflow = name.to_owned();
        if matches!(self.mode, Mode::Continue { .. } | Mode::Routine(_)) {
            return;
        }
        let pins = self.workflow_def().map(|w| w.pins.clone());
        self.apply_pins(pins.as_ref());
    }

    fn restore_pins(&mut self) {
        let (p, s) = (self.pins, std::mem::take(&mut self.saved));
        if p.input {
            self.input.set(&s.input);
        }
        if p.worktree {
            self.worktree = s.worktree;
        }
        if p.branch || p.checkout {
            self.existing = s.existing;
        }
        if p.branch {
            self.branch.set(&s.branch);
        }
        if p.checkout {
            self.checkout.set(&s.checkout);
        }
        if p.target {
            self.target = s.target;
        }
        if p.workdir {
            self.workdir.set(&s.workdir);
        }
        self.pins = Pins::default();
    }

    /// Applies a workflow's pins, saving what they displace. A pin that
    /// lands in the advanced section opens it.
    fn apply_pins(&mut self, pins: Option<&config::Pins>) {
        self.restore_pins();
        let Some(w) = pins else { return };
        if !w.input.is_empty() {
            self.saved.input = self.input.value();
            self.input.set(&w.input);
            self.pins.input = true;
        }
        if let Some(wt) = w.worktree {
            self.saved.worktree = self.worktree;
            self.worktree = wt;
            self.pins.worktree = true;
        }
        if !w.branch.is_empty() {
            self.saved.existing = self.existing;
            self.saved.branch = self.branch.value();
            self.existing = false;
            self.branch.set(&w.branch);
            self.pins.branch = true;
        } else if !w.checkout.is_empty() {
            self.saved.existing = self.existing;
            self.saved.checkout = self.checkout.value();
            self.existing = true;
            self.checkout.set(&w.checkout);
            self.pins.checkout = true;
        }
        if !w.target.is_empty() {
            self.saved.target = std::mem::take(&mut self.target);
            self.target.clone_from(&w.target);
            self.pins.target = true;
        }
        if !w.workdir.is_empty() {
            self.saved.workdir = self.workdir.value();
            self.workdir.set(&w.workdir);
            self.pins.workdir = true;
        }
        if self.pins.workdir || (self.worktree && (self.pins.branch || self.pins.checkout)) {
            self.advanced = true;
        }
        self.clamp_focus();
    }

    /// The branch mode to save as a default: the user's own choice, never
    /// one a pin implied.
    pub(crate) fn chosen_branch_mode(&self) -> i64 {
        let existing = if self.pins.branch || self.pins.checkout { self.saved.existing } else { self.existing };
        i64::from(existing)
    }

    fn effective_target(&self) -> &str {
        if self.target.is_empty() { &self.base_branch } else { &self.target }
    }

    /// `✗ branch equals target`: a new branch named as the target.
    fn branch_conflict(&self) -> bool {
        let branch = self.branch.value();
        self.worktree && !self.existing && !branch.trim().is_empty() && branch.trim() == self.effective_target()
    }

    // --- chips and fields ---

    /// The chips shown in this mode, in row order.
    fn chips(&self) -> Vec<Chip> {
        match self.mode {
            Mode::Routine(_) => Vec::new(),
            Mode::Continue { .. } => vec![Chip::Workflow],
            Mode::New | Mode::Blocking { .. } => [
                Chip::Workflow,
                Chip::Worktree,
                Chip::Target,
                Chip::Priority,
                Chip::Track,
                Chip::Schedule,
                Chip::Advanced,
            ]
            .into_iter()
            .filter(|c| *c != Chip::Target || self.worktree)
            .collect(),
        }
    }

    /// Worktree rows the pins leave choosable.
    fn worktree_allowed(&self) -> [bool; 3] {
        let p = self.pins;
        let on = !(p.worktree && !self.worktree);
        [on && !p.checkout, on && !p.branch, !p.worktree]
    }

    /// Whether a chip is locked by a pin.
    fn locked(&self, chip: Chip) -> bool {
        match chip {
            Chip::Target => self.pins.target,
            Chip::Worktree => self.worktree_allowed().iter().filter(|a| **a).count() <= 1,
            _ => false,
        }
    }

    fn worktree_label(&self) -> &'static str {
        match (self.worktree, self.existing) {
            (false, _) => "off",
            (true, false) => "new branch",
            (true, true) => "existing branch",
        }
    }

    /// The chip's value as shown.
    fn chip_value(&self, chip: Chip) -> String {
        let or_unset = |v: &str| if v.is_empty() { UNSET.to_owned() } else { v.to_owned() };
        match chip {
            Chip::Workflow => or_unset(&self.workflow),
            Chip::Worktree => self.worktree_label().to_owned(),
            Chip::Target => self.effective_target().to_owned(),
            Chip::Priority => or_unset(&self.priority),
            Chip::Track => or_unset(&self.track),
            Chip::Schedule => self.schedule.as_ref().map_or("now".to_owned(), |(_, l)| l.clone()),
            Chip::Advanced => if self.advanced { "▾" } else { "…" }.to_owned(),
        }
    }

    /// Advanced fields in focus order, without pinned ones.
    fn fields(&self) -> Vec<Field> {
        self.shown_fields().into_iter().filter(|f| !self.field_pinned(*f)).collect()
    }

    /// Advanced fields shown for the worktree choice.
    fn shown_fields(&self) -> Vec<Field> {
        if !matches!(self.mode, Mode::New | Mode::Blocking { .. }) {
            return Vec::new();
        }
        let mut f = vec![Field::Title, Field::Slug, Field::Workdir];
        if self.worktree {
            f.push(if self.existing { Field::Checkout } else { Field::Branch });
        }
        f
    }

    fn field_pinned(&self, field: Field) -> bool {
        match field {
            Field::Workdir => self.pins.workdir,
            Field::Branch => self.pins.branch,
            Field::Checkout => self.pins.checkout,
            Field::Title | Field::Slug => false,
        }
    }

    fn field_input(&mut self, field: Field) -> &mut LineInput {
        match field {
            Field::Title => &mut self.title,
            Field::Slug => &mut self.slug,
            Field::Workdir => &mut self.workdir,
            Field::Branch => &mut self.branch,
            Field::Checkout => &mut self.checkout,
        }
    }

    /// Focus left on a chip or field that is gone moves to a shown one.
    fn clamp_focus(&mut self) {
        let chips = self.chips().len();
        if self.chip >= chips {
            self.chip = chips.saturating_sub(1);
        }
        match self.focus {
            Focus::Chips if chips == 0 => self.focus = Focus::Prompt,
            Focus::Advanced(f) if !self.advanced || !self.fields().contains(&f) => {
                self.focus = if chips == 0 { Focus::Prompt } else { Focus::Chips };
            }
            _ => {}
        }
    }

    /// `tab` and `shift+tab`: prompt, chip row, advanced fields.
    fn cycle(&mut self, forward: bool) {
        let fields = if self.advanced { self.fields() } else { Vec::new() };
        let has_chips = !self.chips().is_empty();
        self.focus = match (self.focus, forward) {
            (Focus::Prompt, true) if has_chips => Focus::Chips,
            (Focus::Prompt, false) => match fields.last() {
                Some(&f) => Focus::Advanced(f),
                None if has_chips => Focus::Chips,
                None => Focus::Prompt,
            },
            (Focus::Chips, true) => fields.first().map_or(Focus::Prompt, |&f| Focus::Advanced(f)),
            (Focus::Chips, false) => Focus::Prompt,
            (Focus::Advanced(f), _) => {
                let i = fields.iter().position(|x| *x == f).unwrap_or(0);
                let next = if forward { fields.get(i + 1) } else { i.checked_sub(1).and_then(|j| fields.get(j)) };
                match next {
                    Some(&n) => Focus::Advanced(n),
                    None if forward => Focus::Prompt,
                    None => Focus::Chips,
                }
            }
            (Focus::Prompt, true) => Focus::Prompt,
        };
    }

    fn toggle_advanced(&mut self) {
        if matches!(self.mode, Mode::New | Mode::Blocking { .. }) {
            self.advanced = !self.advanced;
            self.clamp_focus();
        }
    }

    // --- submit ---

    /// The submitted composer, or `None` with the error shown.
    /// `empty_ok`: the workflow lets the input be empty.
    pub(crate) fn submit(&mut self, empty_ok: bool, project_path: &str) -> Option<Submit> {
        let input = self.input.value().trim().to_owned();
        match &self.mode {
            Mode::Continue { id, .. } => {
                return Some(Submit::Continue { task_id: *id, workflow: self.workflow.clone(), prompt: input });
            }
            Mode::Routine(name) => {
                if input.is_empty() {
                    self.error = "input required".to_owned();
                    return None;
                }
                return Some(Submit::Routine { name: name.clone(), input });
            }
            Mode::New | Mode::Blocking { .. } => {}
        }
        if self.branch_conflict() {
            self.advanced = true;
            return None;
        }
        let checkout = if self.worktree && self.existing { self.checkout.value().trim().to_owned() } else { String::new() };
        if self.worktree && self.existing && checkout.is_empty() {
            self.error = "checkout branch required".to_owned();
            self.advanced = true;
            if self.fields().contains(&Field::Checkout) {
                self.focus = Focus::Advanced(Field::Checkout);
            }
            return None;
        }
        if input.is_empty() && checkout.is_empty() && !empty_ok {
            self.error = "input required".to_owned();
            return None;
        }
        if let Some((at, _)) = self.schedule
            && at < Timestamp::now()
        {
            self.error = "schedule is in the past".to_owned();
            return None;
        }
        let req = proto::task::CreateTaskRequest {
            title: self.title.value().trim().to_owned(),
            slug: self.slug.value().trim().to_owned(),
            input,
            workflow: self.workflow.clone(),
            priority: self.priority.clone(),
            branch_name: if self.worktree && !self.existing { self.branch.value().trim().to_owned() } else { String::new() },
            target_branch: if self.worktree { self.target.trim().to_owned() } else { String::new() },
            checkout_branch: checkout,
            project_path: project_path.to_owned(),
            // A pinned worktree is the workflow's; the daemon applies it
            // and does not save it as a default.
            worktree: (!self.pins.worktree).then_some(self.worktree),
            workdir: self.workdir.value().trim().to_owned(),
            images: self.images.clone(),
            branch_mode: Some(self.chosen_branch_mode()),
            persist_defaults: true,
            track: self.track.clone(),
            not_before: self.schedule.as_ref().map(|(t, _)| t.to_string()),
            ..Default::default()
        };
        let blocks = match &self.mode {
            Mode::Blocking { id, .. } => Some(*id),
            _ => None,
        };
        self.default_workflow.clone_from(&self.workflow);
        Some(Submit::Create { req: Box::new(req), blocks })
    }
}

/// The help overlay's groups.
pub(crate) const HELP_GROUPS: &[Group] = &[
    (
        "Prompt",
        &[
            ("enter", "create"),
            ("ctrl+j", "newline"),
            ("/", "commands at line start"),
            ("ctrl+g", "editor"),
            ("ctrl+x", "remove last image"),
            ("esc", "cancel"),
        ],
    ),
    (
        "Options",
        &[
            ("tab/s-tab", "prompt, chips, advanced"),
            ("←/→ h/l", "move between chips"),
            ("enter/space", "open the chip's picker"),
            ("alt+a", "advanced fields"),
            ("esc", "back to the prompt"),
        ],
    ),
    ("General", &[("ctrl+h", "help")]),
];
