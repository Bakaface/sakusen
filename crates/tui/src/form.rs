//! The composer: the New Task window, also used to create a blocking task,
//! to continue a finished task and to give a routine its input. One prompt
//! box, a row of option chips that open popover pickers, a `/` command menu,
//! a collapsed advanced section, inline validation and a workflow preview.
//! Keys are the key names of [`crate::keys`]; the composer only edits its own
//! state and tells the caller what it needs through a [`Request`].

use crate::chrome::{self, Hint, hint};
use crate::graph;
use crate::help::Group;
use crate::overlay::{self, Anchor};
use crate::schedule;
use crate::selector::{Kind, Outcome, Row, Selector};
use crate::style;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui_textarea::{CursorMove, TextArea};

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

/// A character the user typed, as opposed to a bound key.
fn typed(key: &str) -> Option<char> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => Some(c),
        _ => None,
    }
}

fn word_left(chars: &[char], mut col: usize) -> usize {
    while col > 0 && chars.get(col - 1).is_some_and(|c| c.is_whitespace()) {
        col -= 1;
    }
    while col > 0 && chars.get(col - 1).is_some_and(|c| !c.is_whitespace()) {
        col -= 1;
    }
    col
}

fn word_right(chars: &[char], mut col: usize) -> usize {
    while chars.get(col).is_some_and(|c| c.is_whitespace()) {
        col += 1;
    }
    while chars.get(col).is_some_and(|c| !c.is_whitespace()) {
        col += 1;
    }
    col
}

/// Edits one line of text at a cursor. `None` when the key is not an
/// editing key.
fn edit_line(chars: &mut Vec<char>, col: &mut usize, key: &str, limit: usize) -> Option<()> {
    match key {
        "backspace" => {
            if *col > 0 {
                *col -= 1;
                chars.remove(*col);
            }
        }
        "left" | "ctrl+b" => *col = col.saturating_sub(1),
        "right" | "ctrl+f" => *col = (*col + 1).min(chars.len()),
        "home" | "ctrl+a" => *col = 0,
        "end" | "ctrl+e" => *col = chars.len(),
        "alt+left" | "ctrl+left" | "alt+b" => *col = word_left(chars, *col),
        "alt+right" | "ctrl+right" | "alt+f" => *col = word_right(chars, *col),
        "delete" | "ctrl+d" => {
            if *col < chars.len() {
                chars.remove(*col);
            }
        }
        "ctrl+k" => chars.truncate(*col),
        "ctrl+u" => {
            chars.drain(..*col);
            *col = 0;
        }
        "ctrl+w" | "alt+backspace" => {
            let start = word_left(chars, *col);
            chars.drain(start..*col);
            *col = start;
        }
        "alt+delete" | "alt+d" => {
            let end = word_right(chars, *col);
            chars.drain(*col..end);
        }
        _ => {
            let c = typed(key)?;
            if chars.len() < limit {
                chars.insert(*col, c);
                *col += 1;
            }
        }
    }
    Some(())
}

/// A single-line field with a placeholder.
#[derive(Debug, Clone, Default)]
pub(crate) struct LineInput {
    chars: Vec<char>,
    cursor: usize,
    placeholder: String,
}

impl LineInput {
    fn new(placeholder: &str) -> LineInput {
        LineInput { placeholder: placeholder.to_owned(), ..LineInput::default() }
    }

    pub(crate) fn value(&self) -> String {
        self.chars.iter().collect()
    }

    fn set(&mut self, value: &str) {
        self.chars = value.chars().take(LIMIT).collect();
        self.cursor = self.chars.len();
    }

    fn key(&mut self, key: &str) -> bool {
        edit_line(&mut self.chars, &mut self.cursor, key, LIMIT).is_some()
    }

    /// The value scrolled to keep the cursor in `width` columns, or the
    /// placeholder in `subtle`.
    fn spans(&self, width: usize, focused: bool) -> Vec<Span<'static>> {
        let width = width.max(1);
        if self.chars.is_empty() {
            let clipped = chrome::clip(Line::raw(self.placeholder.clone()), width);
            let shown: String = clipped.spans.iter().map(|s| s.content.as_ref()).collect();
            let mut chars = shown.chars();
            let first = chars.next().map_or(" ".to_owned(), String::from);
            let first_style = if focused { Style::new().add_modifier(Modifier::REVERSED) } else { style::subtle() };
            return vec![Span::styled(first, first_style), Span::styled(chars.collect::<String>(), style::subtle())];
        }
        // The widest run of chars around the cursor that fits `width`
        // columns, cursor cell included, starting as far left as it can.
        let cell = |i: usize| self.chars.get(i).map_or(1, |c| chrome::char_width(*c));
        let mut used = cell(self.cursor);
        let mut start = self.cursor;
        while start > 0 && used + cell(start - 1) <= width {
            start -= 1;
            used += cell(start);
        }
        let mut end = (self.cursor + 1).min(self.chars.len());
        while end < self.chars.len() && used + cell(end) <= width {
            used += cell(end);
            end += 1;
        }
        let shown = self.chars.get(start..end).unwrap_or_default();
        if !focused {
            return vec![Span::styled(shown.iter().collect::<String>(), style::fg())];
        }
        cursor_spans(shown, self.cursor - start, style::fg())
    }
}

/// Spans of `chars` with the cell at `at` drawn as the cursor; a cursor
/// past the end is a reversed space.
fn cursor_spans(chars: &[char], at: usize, base: Style) -> Vec<Span<'static>> {
    let before: String = chars.iter().take(at).collect();
    let cell = chars.get(at).map_or(" ".to_owned(), char::to_string);
    let after: String = chars.iter().skip(at + 1).collect();
    vec![
        Span::styled(before, base),
        Span::styled(cell, base.add_modifier(Modifier::REVERSED)),
        Span::styled(after, base),
    ]
}

/// The prompt's text, edited through `ratatui-textarea` and drawn by
/// [`Form::render`].
pub(crate) struct Prompt {
    area: TextArea<'static>,
}

impl Default for Prompt {
    fn default() -> Prompt {
        Prompt { area: TextArea::new(vec![String::new()]) }
    }
}

fn jump(row: usize, col: usize) -> CursorMove {
    CursorMove::Jump(u16::try_from(row).unwrap_or(u16::MAX), u16::try_from(col).unwrap_or(u16::MAX))
}

impl Prompt {
    pub(crate) fn value(&self) -> String {
        self.area.lines().join("\n")
    }

    /// Replaces the text, the cursor at its end.
    pub(crate) fn set(&mut self, value: &str) {
        self.area = TextArea::new(value.split('\n').map(str::to_owned).collect());
        self.area.move_cursor(CursorMove::Bottom);
        self.area.move_cursor(CursorMove::End);
    }

    fn is_empty(&self) -> bool {
        self.area.lines().iter().all(String::is_empty) && self.area.lines().len() == 1
    }

    fn cursor(&self) -> (usize, usize) {
        let c = self.area.cursor();
        (c.0, c.1)
    }

    fn line(&self, row: usize) -> Vec<char> {
        self.area.lines().get(row).map(|l| l.chars().collect()).unwrap_or_default()
    }

    fn repeat(&mut self, n: usize, f: fn(&mut TextArea<'static>) -> bool) {
        for _ in 0..n {
            f(&mut self.area);
        }
    }

    /// An editing key; false when the key is not one.
    fn key(&mut self, key: &str) -> bool {
        let (row, col) = self.cursor();
        let line = self.line(row);
        match key {
            "ctrl+j" | "shift+enter" | "alt+enter" => self.area.insert_newline(),
            "backspace" => drop(self.area.delete_char()),
            "delete" | "ctrl+d" => drop(self.area.delete_next_char()),
            "left" | "ctrl+b" => self.area.move_cursor(CursorMove::Back),
            "right" | "ctrl+f" => self.area.move_cursor(CursorMove::Forward),
            "up" => self.area.move_cursor(CursorMove::Up),
            "down" => self.area.move_cursor(CursorMove::Down),
            "home" | "ctrl+a" => self.area.move_cursor(CursorMove::Head),
            "end" | "ctrl+e" => self.area.move_cursor(CursorMove::End),
            "alt+left" | "ctrl+left" | "alt+b" => self.area.move_cursor(jump(row, word_left(&line, col))),
            "alt+right" | "ctrl+right" | "alt+f" => self.area.move_cursor(jump(row, word_right(&line, col))),
            "ctrl+k" => self.repeat(line.len().saturating_sub(col), TextArea::delete_next_char),
            "ctrl+u" => self.repeat(col, TextArea::delete_char),
            "ctrl+w" | "alt+backspace" => self.repeat(col - word_left(&line, col), TextArea::delete_char),
            "alt+delete" | "alt+d" => self.repeat(word_right(&line, col) - col, TextArea::delete_next_char),
            _ => match typed(key) {
                Some(c) => self.area.insert_char(c),
                None => return false,
            },
        }
        true
    }

    /// Visual rows at `width` columns: (line, first char, end char), and
    /// the row holding the cursor.
    fn rows(&self, width: usize) -> (Vec<(usize, usize, usize)>, usize) {
        let width = width.max(1);
        let (crow, ccol) = self.cursor();
        let mut rows = Vec::new();
        let mut cursor_row = 0;
        for (i, line) in self.area.lines().iter().enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut start = 0;
            loop {
                let (mut end, mut w) = (start, 0);
                while let Some(&c) = chars.get(end) {
                    let cw = chrome::char_width(c);
                    if w + cw > width && end > start {
                        break;
                    }
                    w += cw;
                    end += 1;
                }
                if i == crow && ccol >= start && (ccol < end || end == chars.len()) {
                    cursor_row = rows.len();
                }
                rows.push((i, start, end));
                start = end;
                if start >= chars.len() {
                    break;
                }
            }
        }
        (rows, cursor_row)
    }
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

    fn workflow_def(&self) -> Option<&config::Workflow> {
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

    // --- keys ---

    /// A key while the composer shows.
    pub(crate) fn key(&mut self, key: &str) -> Request {
        if self.popover.is_some() {
            return self.popover_key(key);
        }
        if key == "alt+a" {
            self.toggle_advanced();
            return Request::None;
        }
        if matches!(key, "tab" | "shift+tab") {
            self.cycle(key == "tab");
            return Request::None;
        }
        match self.focus {
            Focus::Prompt => self.prompt_key(key),
            Focus::Chips => self.chip_key(key),
            Focus::Advanced(f) => self.field_key(f, key),
        }
    }

    fn prompt_key(&mut self, key: &str) -> Request {
        match key {
            "enter" => return Request::Submit,
            "esc" => return Request::Cancel,
            "ctrl+g" if !self.pins.input => return Request::Editor,
            "ctrl+x" => {
                self.images.pop();
                return Request::None;
            }
            _ => {}
        }
        if self.pins.input {
            return Request::None;
        }
        let (row, col) = self.input.cursor();
        let commands = self.commands();
        if key == "/" && col == 0 && !commands.is_empty() {
            self.input.key(key);
            self.error.clear();
            let rows = commands.iter().map(|(c, d)| plain_row(c, d)).collect();
            let sel = Selector::filterable(Kind::Pick, "commands", rows).without_filter_line();
            self.popover = Some(Popover { picker: Picker::Commands(row, col), sel });
            return Request::None;
        }
        if self.input.key(key) {
            self.error.clear();
            self.detect_images();
        }
        Request::None
    }

    fn chip_key(&mut self, key: &str) -> Request {
        let n = self.chips().len();
        match key {
            "esc" => self.focus = Focus::Prompt,
            "left" | "h" => self.chip = self.chip.saturating_sub(1),
            "right" | "l" => self.chip = (self.chip + 1).min(n.saturating_sub(1)),
            "enter" | " " => {
                if let Some(&chip) = self.chips().get(self.chip) {
                    return self.open_chip(chip);
                }
            }
            _ => {}
        }
        Request::None
    }

    fn field_key(&mut self, field: Field, key: &str) -> Request {
        match key {
            "esc" => self.focus = Focus::Prompt,
            "enter" | " " if field == Field::Checkout => return self.open_picker(Picker::Checkout),
            "enter" => return Request::Submit,
            _ if field == Field::Checkout => {}
            _ => {
                if self.field_input(field).key(key) {
                    self.error.clear();
                    if self.branch_conflict() {
                        self.advanced = true;
                    }
                }
            }
        }
        Request::None
    }

    /// Opens a chip's picker; the advanced chip toggles the section.
    fn open_chip(&mut self, chip: Chip) -> Request {
        if chip == Chip::Advanced {
            self.toggle_advanced();
            return Request::None;
        }
        if self.locked(chip) {
            return Request::None;
        }
        self.open_picker(Picker::Chip(chip))
    }

    /// Opens a picker, first asking for the branches or tracks it lists
    /// when they are not loaded yet.
    fn open_picker(&mut self, picker: Picker) -> Request {
        let needs = match picker {
            Picker::Chip(Chip::Target) | Picker::Checkout if self.branches.is_none() => Request::LoadBranches,
            Picker::Chip(Chip::Track) if self.tracks.is_none() => Request::LoadTracks,
            _ => Request::None,
        };
        if needs != Request::None {
            self.pending = Some(picker);
            return needs;
        }
        let sel = self.picker(picker);
        self.popover = Some(Popover { picker, sel });
        Request::None
    }

    /// The branches arrived for the pending picker.
    pub(crate) fn branches_loaded(&mut self, result: Result<Vec<String>, String>) {
        self.branches = Some(result);
        if let Some(p) = self.pending.take() {
            let _opened = self.open_picker(p);
        }
    }

    /// The tracks arrived for the pending picker.
    pub(crate) fn tracks_loaded(&mut self, result: Result<Vec<(String, String)>, String>) {
        self.tracks = Some(result);
        if let Some(p) = self.pending.take() {
            let _opened = self.open_picker(p);
        }
    }

    /// The selector for a picker, its cursor on the current value.
    fn picker(&self, picker: Picker) -> Selector {
        let pick = |title: &str, rows: Vec<Row>| Selector::filterable(Kind::Pick, title, rows);
        match picker {
            Picker::Chip(Chip::Workflow) => {
                let rows = self.names.iter().map(|(n, d)| plain_row(n, d)).collect();
                pick("workflow", rows).select_label(&self.workflow)
            }
            Picker::Chip(Chip::Worktree) => {
                let allowed = self.worktree_allowed();
                let rows = WORKTREES
                    .iter()
                    .zip(allowed)
                    .map(|(l, ok)| Row {
                        label: (*l).to_owned(),
                        description: if ok { String::new() } else { "pinned by workflow".to_owned() },
                        style: if ok { style::fg() } else { style::subtle() },
                        disabled: !ok,
                    })
                    .collect();
                pick("worktree", rows).select_label(self.worktree_label())
            }
            Picker::Chip(Chip::Target) => self.branch_picker("target").select_label(self.effective_target()),
            Picker::Checkout => self.branch_picker("checkout").select_label(&self.checkout.value()),
            Picker::Chip(Chip::Priority) => {
                let rows = PRIORITIES
                    .iter()
                    .map(|p| Row {
                        label: (*p).to_owned(),
                        description: if *p == "default" { "the daemon's default".to_owned() } else { String::new() },
                        style: if *p == "default" { style::fg() } else { style::priority(p) },
                        disabled: false,
                    })
                    .collect();
                let current = if self.priority.is_empty() { "default" } else { &self.priority };
                pick("priority", rows).select_label(current)
            }
            Picker::Chip(Chip::Track) => {
                let mut rows = vec![plain_row("none", "")];
                let mut sel_note = None;
                match &self.tracks {
                    Some(Ok(tracks)) => rows.extend(tracks.iter().map(|(s, d)| plain_row(s, d))),
                    Some(Err(e)) => sel_note = Some(format!("failed to list tracks: {e}")),
                    None => {}
                }
                let current = if self.track.is_empty() { "none" } else { &self.track };
                let sel = pick("track", rows).select_label(current);
                match sel_note {
                    Some(n) => sel.with_note(n, style::danger()),
                    None => sel,
                }
            }
            Picker::Chip(Chip::Schedule) => {
                let (now, tz) = (Timestamp::now(), TimeZone::system());
                let mut rows = vec![plain_row("now", "")];
                for (label, text) in schedule::PRESETS {
                    let at = schedule::parse(text, now, &tz).map(|t| schedule::label(t, now, &tz)).unwrap_or_default();
                    rows.push(plain_row(label, &at));
                }
                pick("schedule", rows).with_typed(schedule_row, true)
            }
            Picker::Chip(Chip::Advanced) | Picker::Commands(..) => pick("", Vec::new()),
        }
    }

    /// A picker over the local branches, taking typed text as a branch.
    fn branch_picker(&self, title: &str) -> Selector {
        let (rows, note) = match &self.branches {
            Some(Ok(b)) => (b.iter().map(|b| plain_row(b, "")).collect(), None),
            Some(Err(e)) => (Vec::new(), Some(format!("failed to list branches: {e}"))),
            None => (Vec::new(), None),
        };
        let sel = Selector::filterable(Kind::Pick, title, rows).with_typed(use_row, false);
        match note {
            Some(n) => sel.with_note(n, style::danger()),
            None => sel,
        }
    }

    fn popover_key(&mut self, key: &str) -> Request {
        let Some(pop) = self.popover.as_mut() else { return Request::None };
        if let Picker::Commands(row, col) = pop.picker {
            return self.command_key(row, col, key);
        }
        if key == "esc" {
            self.popover = None;
            return Request::None;
        }
        match pop.sel.key(key) {
            Outcome::None => Request::None,
            Outcome::Cancelled => {
                self.popover = None;
                Request::None
            }
            Outcome::Chosen => {
                let value = if pop.sel.on_typed() {
                    pop.sel.filter_text().trim().to_owned()
                } else {
                    pop.sel.current_label().unwrap_or_default().to_owned()
                };
                let picker = pop.picker;
                self.popover = None;
                self.choose(picker, &value);
                Request::None
            }
        }
    }

    /// Applies a picker's choice.
    fn choose(&mut self, picker: Picker, value: &str) {
        self.error.clear();
        match picker {
            Picker::Chip(Chip::Workflow) => self.select_workflow(value),
            Picker::Chip(Chip::Worktree) => {
                self.worktree = value != "off";
                if self.worktree && !(self.pins.branch || self.pins.checkout) {
                    self.existing = value == "existing branch";
                }
            }
            Picker::Chip(Chip::Target) => {
                self.target = if value == self.base_branch { String::new() } else { value.to_owned() };
            }
            Picker::Checkout => self.checkout.set(value),
            Picker::Chip(Chip::Priority) => {
                self.priority = if value == "default" { String::new() } else { value.to_owned() };
            }
            Picker::Chip(Chip::Track) => {
                self.track = if value == "none" { String::new() } else { value.to_owned() };
            }
            Picker::Chip(Chip::Schedule) => {
                let (now, tz) = (Timestamp::now(), TimeZone::system());
                let text = schedule::PRESETS.iter().find(|(l, _)| *l == value).map_or(value, |(_, t)| t);
                self.schedule = schedule::parse(text, now, &tz).map(|t| (t, schedule::label(t, now, &tz)));
            }
            Picker::Chip(Chip::Advanced) | Picker::Commands(..) => {}
        }
        if self.branch_conflict() {
            self.advanced = true;
        }
        self.clamp_focus();
    }

    /// Keys while the `/` menu is open: navigation goes to the menu, enter
    /// runs the command, anything else edits the prompt and refilters.
    fn command_key(&mut self, row: usize, col: usize, key: &str) -> Request {
        if key == "esc" {
            self.popover = None;
            return Request::None;
        }
        if matches!(key, "up" | "down" | "ctrl+p" | "ctrl+n" | "ctrl+k" | "pgup" | "pgdown") {
            if let Some(pop) = self.popover.as_mut() {
                let _moved = pop.sel.key(key);
            }
            return Request::None;
        }
        if key == "enter" {
            let command = self.popover.as_ref().and_then(|p| p.sel.current_label().map(str::to_owned));
            self.popover = None;
            let Some(command) = command else { return Request::None };
            // The typed `/…` leaves the prompt.
            let (_, end) = self.input.cursor();
            self.input.area.move_cursor(jump(row, end));
            self.input.repeat(end.saturating_sub(col), TextArea::delete_char);
            return self.command(&command);
        }
        self.input.key(key);
        self.detect_images();
        let (crow, ccol) = self.input.cursor();
        let line = self.input.line(row);
        if crow != row || ccol <= col || line.get(col) != Some(&'/') {
            self.popover = None;
            return Request::None;
        }
        let filter: String = line.get(col + 1..ccol).unwrap_or_default().iter().collect();
        if let Some(pop) = self.popover.as_mut() {
            pop.sel.set_filter(&format!("/{filter}"));
            if !pop.sel.has_rows() {
                self.popover = None;
            }
        }
        Request::None
    }

    /// The `/` commands this mode has a chip or field for.
    fn commands(&self) -> Vec<(&'static str, &'static str)> {
        let chips = self.chips();
        let advanced = matches!(self.mode, Mode::New | Mode::Blocking { .. });
        COMMANDS
            .iter()
            .filter(|(c, _)| match command_chip(c) {
                Some(chip) => chips.contains(&chip),
                None => advanced,
            })
            .copied()
            .collect()
    }

    /// Runs a `/` command.
    fn command(&mut self, command: &str) -> Request {
        if let Some(chip) = command_chip(command) {
            if let Some(i) = self.chips().iter().position(|c| *c == chip) {
                self.chip = i;
                self.focus = Focus::Chips;
                return self.open_chip(chip);
            }
            return Request::None;
        }
        let field = match command {
            "/title" => Field::Title,
            "/slug" => Field::Slug,
            "/workdir" => Field::Workdir,
            "/branch" => Field::Branch,
            _ => Field::Checkout,
        };
        // A branch field needs the worktree mode that shows it.
        let mode_free = !(self.pins.worktree || self.pins.branch || self.pins.checkout);
        if field == Field::Branch && mode_free {
            (self.worktree, self.existing) = (true, false);
        }
        if field == Field::Checkout && mode_free {
            (self.worktree, self.existing) = (true, true);
        }
        self.advanced = true;
        if self.fields().contains(&field) {
            self.focus = Focus::Advanced(field);
        }
        Request::None
    }

    /// A line of the input that names an existing image file becomes an
    /// attachment.
    fn detect_images(&mut self) {
        let value = self.input.value();
        let mut remaining = Vec::new();
        let mut changed = false;
        for line in value.split('\n') {
            if let Some(path) = image_path(line.trim())
                && !self.images.contains(&path)
            {
                self.images.push(path);
                changed = true;
                continue;
            }
            remaining.push(line);
        }
        if changed {
            let joined = remaining.join("\n");
            self.input.set(joined.trim_end_matches('\n'));
        }
    }

    /// Text back from the external editor replaces the input; images in it
    /// are found on the next key.
    pub(crate) fn set_input(&mut self, text: &str) {
        if !self.pins.input {
            self.input.set(text);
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

    // --- rendering ---

    /// The header crumbs.
    pub(crate) fn crumbs(&self) -> Vec<String> {
        let title = |t: &str| if t.is_empty() { String::new() } else { format!(" {t}") };
        match &self.mode {
            Mode::New => vec!["new task".to_owned()],
            Mode::Blocking { id, title: t } => vec!["new task".to_owned(), format!("blocks #{id}{}", title(t))],
            Mode::Continue { id, title: t } if t.is_empty() => vec![format!("continue #{id}")],
            Mode::Continue { id, title: t } => vec![format!("continue #{id} · {t}")],
            Mode::Routine(name) => vec![format!("run routine · {name}")],
        }
    }

    fn hints(&self) -> &'static [Hint] {
        match self.mode {
            Mode::Routine(_) => ROUTINE_HINTS,
            Mode::Continue { .. } => CONTINUE_HINTS,
            Mode::New | Mode::Blocking { .. } => HINTS,
        }
    }

    /// The prompt box `width` columns wide, at most `max_rows` text rows,
    /// with a one-column margin on each side.
    fn prompt_box(&self, width: usize, max_rows: usize) -> Vec<Line<'static>> {
        let inner = width.saturating_sub(6).max(4);
        let text_w = inner.saturating_sub(Line::raw(PROMPT).width() + 1).max(1);
        let focused = self.focus == Focus::Prompt && self.popover.is_none();
        let glyph = |first: bool| Span::styled(if first { PROMPT } else { "  " }, style::accent());
        let mut content = Vec::new();
        if self.input.is_empty() {
            let (first, rest) = INPUT_PLACEHOLDER.split_at(1);
            let first_style = if focused { Style::new().add_modifier(Modifier::REVERSED) } else { style::subtle() };
            content.push(Line::from(vec![
                glyph(true),
                Span::styled(first, first_style),
                Span::styled(rest, style::subtle()),
            ]));
        } else {
            let (rows, cursor_row) = self.input.rows(text_w);
            let shown = rows.len().min(max_rows.max(1));
            let start = (cursor_row + 1).saturating_sub(shown);
            let (_, ccol) = self.input.cursor();
            let text_style = if self.pins.input { style::subtle() } else { style::fg() };
            for (i, &(line, from, to)) in rows.iter().enumerate().skip(start).take(shown) {
                let chars = self.input.line(line);
                let part = chars.get(from..to).unwrap_or_default();
                let mut spans = vec![glyph(from == 0)];
                if focused && !self.pins.input && i == cursor_row {
                    spans.extend(cursor_spans(part, ccol.saturating_sub(from), text_style));
                } else {
                    spans.push(Span::styled(part.iter().collect::<String>(), text_style));
                }
                content.push(Line::from(spans));
            }
        }
        let title = if self.pins.input { "input · pinned by workflow" } else { "" };
        let border = if focused { style::accent() } else { style::subtle() };
        let boxed = overlay::boxed(title, content, inner, border);
        boxed
            .into_iter()
            .map(|l| {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(l.spans);
                Line::from(spans)
            })
            .collect()
    }

    /// The chip row wrapped to `width`, and each chip's (line, column).
    fn chip_rows(&self, width: usize) -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
        let mut lines: Vec<Vec<Span<'static>>> = Vec::new();
        let mut at = Vec::new();
        let mut cur: Vec<Span<'static>> = vec![Span::raw(INDENT)];
        let mut cur_w = INDENT.len();
        for (i, chip) in self.chips().into_iter().enumerate() {
            let focused = self.focus == Focus::Chips && self.chip == i && self.popover.is_none();
            let value = self.chip_value(chip);
            let mut spans = if self.locked(chip) {
                vec![Span::styled(format!("{} {value} · pinned", chip.name()), style::subtle())]
            } else if chip == Chip::Advanced {
                vec![Span::styled(format!("{} {value}", chip.name()), style::subtle())]
            } else {
                vec![
                    Span::styled(chip.name(), style::subtle()),
                    Span::styled(" ▸ ", style::faint()),
                    Span::styled(value, style::fg()),
                ]
            };
            if focused {
                spans = spans.into_iter().map(|s| Span::styled(s.content, s.style.patch(style::selected()))).collect();
            }
            let w: usize = spans.iter().map(Span::width).sum();
            if cur_w > INDENT.len() && cur_w + CHIP_GAP.len() + w > width {
                lines.push(std::mem::replace(&mut cur, vec![Span::raw(INDENT)]));
                cur_w = INDENT.len();
            }
            if cur_w > INDENT.len() {
                cur.push(Span::raw(CHIP_GAP));
                cur_w += CHIP_GAP.len();
            }
            at.push((lines.len(), cur_w));
            cur.extend(spans);
            cur_w += w;
        }
        if cur_w > INDENT.len() {
            lines.push(cur);
        }
        (lines.into_iter().map(|s| chrome::fit(Line::from(s), width)).collect(), at)
    }

    /// The advanced section: a rule, then one row per shown field.
    fn advanced_rows(&self, width: usize) -> (Vec<Line<'static>>, Vec<Field>) {
        let rule = format!("{INDENT}── advanced ");
        let fill = width.saturating_sub(Line::raw(rule.as_str()).width() + 1);
        let mut lines = vec![Line::styled(format!("{rule}{}", "─".repeat(fill)), style::faint())];
        let mut order = Vec::new();
        for field in self.shown_fields() {
            let focused = self.focus == Focus::Advanced(field) && self.popover.is_none();
            let label_style = if focused { style::accent().add_modifier(Modifier::BOLD) } else { style::subtle() };
            let mut spans = vec![Span::raw(INDENT), Span::styled(format!("{:<10}", field.name()), label_style)];
            let room = width.saturating_sub(INDENT.len() + 10 + 1);
            let input = match field {
                Field::Title => &self.title,
                Field::Slug => &self.slug,
                Field::Workdir => &self.workdir,
                Field::Branch => &self.branch,
                Field::Checkout => &self.checkout,
            };
            if self.field_pinned(field) {
                spans.push(Span::styled(format!("{} · pinned", input.value()), style::subtle()));
            } else if field == Field::Checkout {
                let v = input.value();
                let shown = if v.is_empty() { UNSET.to_owned() } else { v };
                let style = if focused { style::selected() } else { style::fg() };
                spans.push(Span::styled(shown, style));
                spans.push(Span::styled("  enter to pick", style::faint()));
            } else {
                spans.extend(input.spans(room, focused));
            }
            lines.push(chrome::fit(Line::from(spans), width));
            order.push(field);
        }
        (lines, order)
    }

    /// The error lines under the chips, in `danger`.
    fn error_rows(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if self.branch_conflict() {
            out.push(chrome::fit(Line::styled(format!("{INDENT}✗ branch equals target"), style::danger()), width));
        }
        if !self.error.is_empty() {
            out.push(chrome::fit(Line::styled(format!("{INDENT}✗ {}", self.error), style::danger()), width));
        }
        out
    }

    fn image_rows(&self, width: usize) -> Vec<Line<'static>> {
        if self.images.is_empty() {
            return Vec::new();
        }
        let mut out = vec![Line::from(vec![Span::raw(INDENT), Span::styled("Attached images:", style::heading())])];
        for img in &self.images {
            let name =
                std::path::Path::new(img).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.push(chrome::fit(
                Line::from(vec![
                    Span::raw(INDENT),
                    Span::styled(format!("  ■ {name}"), style::muted()),
                    Span::styled(format!(" ({img})"), style::subtle()),
                ]),
                width,
            ));
        }
        out
    }

    /// The wide preview pane: the workflow, its graph and its pins.
    fn preview_pane(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut out = vec![chrome::fit(Line::styled(self.workflow.clone(), style::strong()), width)];
        let Some(w) = self.workflow_def() else { return out };
        for l in crate::wrap::wrap(&w.description, width) {
            if !l.is_empty() {
                out.push(chrome::fit(Line::styled(l, style::subtle()), width));
            }
        }
        out.push(Line::raw(""));
        let pins = pin_rows(&w.pins);
        let room = height.saturating_sub(out.len() + pins.len() + 2);
        let full = graph::render(w, None, width, graph::Mode::Full);
        let graph = if height == 0 || full.len() <= room { full } else { graph::render(w, None, width, graph::Mode::Compact) };
        out.extend(graph);
        if !pins.is_empty() {
            out.push(Line::raw(""));
            out.push(Line::styled("pins", style::subtle()));
            out.extend(pins.into_iter().map(|l| chrome::fit(l, width)));
        }
        out
    }

    /// The composer under `header`, `height` rows tall with the footer on
    /// the last row (0: unbounded).
    pub(crate) fn render(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let routine = matches!(self.mode, Mode::Routine(_));
        let wide = width >= TWO_PANE && !routine;
        let left_w = if wide { width * 60 / 100 } else { width };
        let (chips, chip_at) = self.chip_rows(left_w);
        let (advanced, fields) = if self.advanced { self.advanced_rows(left_w) } else { (Vec::new(), Vec::new()) };
        let errors = self.error_rows(left_w);
        let images = self.image_rows(left_w);
        let mini = match (wide, self.workflow_def()) {
            (false, Some(w)) if !routine => graph::render(w, None, left_w.saturating_sub(INDENT.len()), graph::Mode::Mini),
            _ => Vec::new(),
        };
        let fixed = 2 + 2 + images.len() + chips.len() + advanced.len() + errors.len() + 2 + mini.len() * 2;
        let max_rows = if height == 0 { usize::MAX } else { height.saturating_sub(fixed).max(1) };
        let mut body = self.prompt_box(left_w, max_rows);
        let prompt_end = body.len();
        body.extend(images);
        body.extend(chips);
        let chips_end = body.len();
        let advanced_start = body.len();
        body.extend(advanced);
        body.extend(errors);
        if !mini.is_empty() {
            body.push(Line::raw(""));
            body.extend(mini.into_iter().map(|l| {
                let mut spans = vec![Span::raw(INDENT)];
                spans.extend(l.spans);
                Line::from(spans)
            }));
        }
        if wide {
            let right_w = width - left_w - 2;
            let pane = self.preview_pane(right_w, height.saturating_sub(4));
            let n = body.len().max(pane.len());
            body.resize(n, Line::raw(""));
            for (line, right) in body.iter_mut().zip(pane) {
                let mut spans = overlay::pad(std::mem::take(line), left_w + 2).spans;
                spans.extend(right.spans);
                *line = chrome::clip(Line::from(spans), width);
            }
        }
        let mut lines = vec![header, Line::raw("")];
        let top = lines.len();
        lines.extend(body);
        let footer = chrome::footer(self.hints(), width);
        if height > 0 {
            lines.truncate(height.saturating_sub(1));
            lines.resize(height.saturating_sub(1), Line::raw(""));
        } else {
            lines.push(Line::raw(""));
        }
        lines.push(footer);
        let Some(pop) = &self.popover else { return lines };
        let (row, col, dim) = match pop.picker {
            Picker::Commands(..) => (top + prompt_end, INDENT.len(), false),
            Picker::Checkout => {
                let i = fields.iter().position(|f| *f == Field::Checkout).map_or(0, |i| i + 2);
                (top + advanced_start + i, INDENT.len() + 10, true)
            }
            Picker::Chip(_) => {
                let c = chip_at.get(self.chip).map_or(INDENT.len(), |&(_, c)| c);
                (top + chips_end, c, true)
            }
        };
        let screen_h = if height == 0 { lines.len() } else { height };
        let room = screen_h.saturating_sub(row).max(10.min(screen_h));
        let boxed = pop.sel.popover(width, room);
        let base = if dim { overlay::dim(lines) } else { lines };
        overlay::splice(base, &boxed, Anchor::At { row, col }, width, screen_h)
    }
}

/// The chip a `/` command opens; `None` for an advanced field's command.
fn command_chip(command: &str) -> Option<Chip> {
    match command {
        "/workflow" => Some(Chip::Workflow),
        "/worktree" => Some(Chip::Worktree),
        "/target" => Some(Chip::Target),
        "/priority" => Some(Chip::Priority),
        "/track" => Some(Chip::Track),
        "/schedule" => Some(Chip::Schedule),
        _ => None,
    }
}

/// A row with no colour of its own.
fn plain_row(label: &str, description: &str) -> Row {
    Row { label: label.to_owned(), description: description.to_owned(), style: style::fg(), disabled: false }
}

/// `use "<text>"` when the typed text names no listed branch exactly.
fn use_row(text: &str, rows: &[Row]) -> Option<Row> {
    let text = text.trim();
    if text.is_empty() || rows.iter().any(|r| r.label == text) {
        return None;
    }
    Some(plain_row(&format!("use \"{text}\""), ""))
}

/// The typed schedule resolved to local time, or `✗ invalid time`.
fn schedule_row(text: &str, _rows: &[Row]) -> Option<Row> {
    if text.trim().is_empty() {
        return None;
    }
    let (now, tz) = (Timestamp::now(), TimeZone::system());
    Some(match schedule::parse(text, now, &tz) {
        Some(t) => plain_row(text.trim(), &schedule::label(t, now, &tz)),
        None => Row { label: "✗ invalid time".to_owned(), description: String::new(), style: style::danger(), disabled: true },
    })
}

/// A workflow's pins as `name value` rows.
fn pin_rows(p: &config::Pins) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut push = |name: &str, value: String| {
        out.push(Line::from(vec![Span::styled(format!("  {name:<9}"), style::subtle()), Span::styled(value, style::fg())]));
    };
    if !p.input.is_empty() {
        push("input", p.input.lines().next().unwrap_or_default().to_owned());
    }
    if let Some(w) = p.worktree {
        push("worktree", if w { "on" } else { "off" }.to_owned());
    }
    for (name, value) in [("branch", &p.branch), ("checkout", &p.checkout), ("target", &p.target), ("workdir", &p.workdir)] {
        if !value.is_empty() {
            push(name, value.clone());
        }
    }
    out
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

const HINTS: &[Hint] = &[
    hint("enter", "create", 0),
    hint("ctrl+j", "newline", 1),
    hint("tab", "options", 0),
    hint("/", "commands", 2),
    hint("ctrl+g", "editor", 3),
    hint("ctrl+h", "help", 0),
];

const CONTINUE_HINTS: &[Hint] = &[
    hint("enter", "continue", 0),
    hint("ctrl+j", "newline", 1),
    hint("tab", "options", 0),
    hint("ctrl+g", "editor", 3),
    hint("ctrl+h", "help", 0),
];

const ROUTINE_HINTS: &[Hint] = &[hint("enter", "run", 0), hint("ctrl+j", "new line", 0), hint("esc", "cancel", 0)];

/// The absolute path of an existing image file named by `text`, which
/// must start with `/`, `~` or `.`.
fn image_path(text: &str) -> Option<String> {
    if !(text.starts_with('/') || text.starts_with('~') || text.starts_with('.')) {
        return None;
    }
    let ext = std::path::Path::new(text).extension()?.to_string_lossy().to_lowercase();
    if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    let path = match text.strip_prefix('~') {
        Some(rest) => {
            let home = std::env::var("HOME").ok().filter(|h| !h.is_empty())?;
            format!("{home}/{}", rest.trim_start_matches('/'))
        }
        None => text.to_owned(),
    };
    std::path::Path::new(&path).exists().then_some(path)
}
