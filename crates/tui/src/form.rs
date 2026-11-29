//! The New Task form, also used to continue a
//! task and to create a blocking task. Keys are
//! the key names of [`crate::keys`]; the form only edits its own state, and the caller
//! turns a submit into a request.

use crate::chrome::{self, Hint, hint};
use crate::help::Group;
use crate::style;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// Single-line fields take at most this many characters.
const LIMIT: usize = 200;
/// Below this width the Git and Workflow frames stack.
const SIDE_BY_SIDE: usize = 60;
const PROMPT: &str = "✈ ";
const INPUT_PLACEHOLDER: &str = "Input for the agent...";
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Title,
    Slug,
    Workdir,
    Input,
    Branch,
    Checkout,
    Target,
}

impl Field {
    fn is_git(self) -> bool {
        matches!(self, Field::Branch | Field::Checkout | Field::Target)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    Task,
    Workflow,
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

/// Edits one line of text at a cursor; the keys both input kinds share.
/// `None` when the key is not an editing key.
fn edit_line(chars: &mut Vec<char>, col: &mut usize, key: &str, limit: usize) -> Option<()> {
    match key {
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
            if limit == 0 || chars.len() < limit {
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

    fn key(&mut self, key: &str) {
        if key == "backspace" || key == "ctrl+h" {
            if self.cursor > 0 {
                self.cursor -= 1;
                self.chars.remove(self.cursor);
            }
            return;
        }
        let _edited = edit_line(&mut self.chars, &mut self.cursor, key, LIMIT);
    }

    /// The `> ` prompt, then the value scrolled to keep the cursor in
    /// `width` columns, or the placeholder.
    fn spans(&self, width: usize, focused: bool) -> Vec<Span<'static>> {
        let width = width.max(1);
        let mut spans = vec![Span::raw("> ")];
        if self.chars.is_empty() {
            let shown: Vec<char> = self.placeholder.chars().take(width).collect();
            let (first, rest) = match shown.split_first() {
                Some((f, r)) => (f.to_string(), r.iter().collect::<String>()),
                None => (" ".to_owned(), String::new()),
            };
            if focused {
                spans.push(Span::styled(first, Style::new().add_modifier(Modifier::REVERSED)));
            } else {
                spans.push(Span::styled(first, style::dim()));
            }
            spans.push(Span::styled(rest, style::dim()));
            return spans;
        }
        let start = (self.cursor + 1).saturating_sub(width);
        let end = (start + width).min(self.chars.len());
        let text: String = self.chars.get(start..end).unwrap_or_default().iter().collect();
        if !focused {
            spans.push(Span::raw(text));
            return spans;
        }
        cursor_spans(&mut spans, self.chars.get(start..end).unwrap_or_default(), self.cursor - start, Style::new());
        spans
    }
}

/// Spans of `chars` with the cell at `at` drawn as the cursor; a cursor
/// past the end is a reversed space.
fn cursor_spans(spans: &mut Vec<Span<'static>>, chars: &[char], at: usize, base: Style) {
    let before: String = chars.iter().take(at).collect();
    let cell = chars.get(at).map_or(" ".to_owned(), char::to_string);
    let after: String = chars.iter().skip(at + 1).collect();
    spans.push(Span::styled(before, base));
    spans.push(Span::styled(cell, base.add_modifier(Modifier::REVERSED)));
    spans.push(Span::styled(after, base));
}

/// The multi-line input box.
#[derive(Debug, Clone)]
pub(crate) struct TextArea {
    lines: Vec<Vec<char>>,
    row: usize,
    col: usize,
}

impl Default for TextArea {
    fn default() -> TextArea {
        TextArea { lines: vec![Vec::new()], row: 0, col: 0 }
    }
}

impl TextArea {
    pub(crate) fn value(&self) -> String {
        self.lines.iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    fn set(&mut self, value: &str) {
        self.lines = value.split('\n').map(|l| l.chars().collect()).collect();
        if self.lines.is_empty() {
            self.lines.push(Vec::new());
        }
        self.row = self.lines.len() - 1;
        self.col = self.lines.get(self.row).map_or(0, Vec::len);
    }

    fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines.first().is_some_and(Vec::is_empty)
    }

    fn key(&mut self, key: &str) {
        let (row, col) = (self.row, self.col);
        match key {
            "ctrl+j" => {
                let Some(line) = self.lines.get_mut(row) else { return };
                let rest = line.split_off(col);
                self.lines.insert(row + 1, rest);
                self.row += 1;
                self.col = 0;
            }
            "backspace" | "ctrl+h" => {
                if col > 0 {
                    if let Some(line) = self.lines.get_mut(row) {
                        line.remove(col - 1);
                    }
                    self.col -= 1;
                } else if row > 0 {
                    let line = self.lines.remove(row);
                    if let Some(prev) = self.lines.get_mut(row - 1) {
                        self.col = prev.len();
                        prev.extend(line);
                    }
                    self.row -= 1;
                }
            }
            "left" | "ctrl+b" if col == 0 && row > 0 => {
                self.row -= 1;
                self.col = self.lines.get(self.row).map_or(0, Vec::len);
            }
            "right" | "ctrl+f" if col == self.lines.get(row).map_or(0, Vec::len) && row + 1 < self.lines.len() => {
                self.row += 1;
                self.col = 0;
            }
            "up" if row > 0 => {
                self.row -= 1;
                self.col = col.min(self.lines.get(self.row).map_or(0, Vec::len));
            }
            "down" if row + 1 < self.lines.len() => {
                self.row += 1;
                self.col = col.min(self.lines.get(self.row).map_or(0, Vec::len));
            }
            _ => {
                if let Some(line) = self.lines.get_mut(row) {
                    let _edited = edit_line(line, &mut self.col, key, 0);
                }
            }
        }
    }

    /// Visual rows at `width` columns: (line, first column, length), and
    /// the row holding the cursor.
    fn rows(&self, width: usize) -> (Vec<(usize, usize, usize)>, usize) {
        let width = width.max(1);
        let mut rows = Vec::new();
        let mut cursor_row = 0;
        for (i, line) in self.lines.iter().enumerate() {
            let first = rows.len();
            let mut start = 0;
            loop {
                let len = (line.len() - start).min(width);
                rows.push((i, start, len));
                start += len;
                if start >= line.len() {
                    break;
                }
            }
            if i == self.row {
                let chunk = (self.col / width).min(rows.len() - first - 1);
                cursor_row = first + chunk;
            }
        }
        (rows, cursor_row)
    }
}

/// The form's state, kept for the whole session so the worktree toggle and
/// branch mode carry over.
pub(crate) struct Form {
    pub(crate) title: LineInput,
    pub(crate) slug: LineInput,
    pub(crate) workdir: LineInput,
    pub(crate) branch: LineInput,
    pub(crate) checkout: LineInput,
    pub(crate) target: LineInput,
    pub(crate) input: TextArea,
    pub(crate) focus: Field,
    pub(crate) pane: Pane,
    pub(crate) worktree: bool,
    /// Branch mode: check out an existing branch rather than create one.
    pub(crate) existing: bool,
    /// The saved default workflow; the cursor returns to it on open.
    pub(crate) default_workflow: String,
    pub(crate) images: Vec<String>,
    /// Non-hidden workflow names.
    pub(crate) workflows: Vec<String>,
    pub(crate) cursor: usize,
    /// The task the new task blocks, with its title.
    pub(crate) blocking: Option<(i64, String)>,
    pub(crate) show_help: bool,
    pub(crate) error: String,
    /// Routine input mode: the routine whose input the form asks for.
    pub(crate) routine: Option<String>,
    pins: Pins,
    saved: Saved,
}

impl Form {
    pub(crate) fn new(defaults: &FormDefaults, base_branch: &str, branch_template: &str) -> Form {
        let or = |v: &str, d: &str| if v.is_empty() { d.to_owned() } else { v.to_owned() };
        Form {
            title: LineInput::new("auto-generated if left blank"),
            slug: LineInput::new("auto-generated if left blank"),
            workdir: LineInput::new("checkout root if left blank"),
            branch: LineInput::new(&or(branch_template, "sakusen/{{task_id}}-{{task_slug}}")),
            checkout: LineInput::new("existing branch name"),
            target: LineInput::new(&or(base_branch, "main")),
            input: TextArea::default(),
            focus: Field::Input,
            pane: Pane::Task,
            worktree: defaults.worktree,
            existing: defaults.branch_mode == 1,
            default_workflow: defaults.workflow.clone(),
            images: Vec::new(),
            workflows: Vec::new(),
            cursor: 0,
            blocking: None,
            show_help: false,
            error: String::new(),
            routine: None,
            pins: Pins::default(),
            saved: Saved::default(),
        }
    }

    /// Clears the form for a new opening. Values a pin
    /// displaced come back first, so a pin never outlives its workflow.
    pub(crate) fn reset(&mut self, workflows: Vec<String>) {
        self.restore_pins();
        for f in [&mut self.title, &mut self.slug, &mut self.workdir, &mut self.branch, &mut self.checkout, &mut self.target]
        {
            f.set("");
        }
        self.input = TextArea::default();
        self.images.clear();
        self.blocking = None;
        self.error.clear();
        self.show_help = false;
        self.routine = None;
        self.workflows = workflows;
        self.cursor = self.workflows.iter().position(|w| *w == self.default_workflow).unwrap_or(0);
        self.focus_on(Field::Input);
    }

    /// The workflow under the cursor.
    pub(crate) fn selected_workflow(&self) -> String {
        self.workflows.get(self.cursor).cloned().unwrap_or_default()
    }

    pub(crate) fn worktree_pinned(&self) -> bool {
        self.pins.worktree
    }

    /// The branch mode to save as a default: the user's own choice, never
    /// one a pin implied.
    pub(crate) fn chosen_branch_mode(&self) -> i64 {
        let existing = if self.pins.branch || self.pins.checkout { self.saved.existing } else { self.existing };
        i64::from(existing)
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
            self.target.set(&s.target);
        }
        if p.workdir {
            self.workdir.set(&s.workdir);
        }
        self.pins = Pins::default();
    }

    /// Applies the selected workflow's pins, saving what they displace;
    /// focus stays put while its field is visible.
    pub(crate) fn apply_pins(&mut self, pins: Option<&config::Pins>) {
        self.restore_pins();
        if let Some(w) = pins {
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
                self.saved.target = self.target.value();
                self.target.set(&w.target);
                self.pins.target = true;
            }
            if !w.workdir.is_empty() {
                self.saved.workdir = self.workdir.value();
                self.workdir.set(&w.workdir);
                self.pins.workdir = true;
            }
        }
        let fields = self.visible_fields();
        if fields.contains(&self.focus) {
            self.focus_on(self.focus);
        } else if let Some(&first) = fields.first() {
            self.focus_on(first);
        }
    }

    /// Fields in cycle order, without pinned or hidden ones.
    fn visible_fields(&self) -> Vec<Field> {
        let mut fields = vec![Field::Title, Field::Slug];
        if !self.pins.workdir {
            fields.push(Field::Workdir);
        }
        if !self.pins.input {
            fields.push(Field::Input);
        }
        if self.worktree {
            if !self.existing && !self.pins.branch {
                fields.push(Field::Branch);
            }
            if self.existing && !self.pins.checkout {
                fields.push(Field::Checkout);
            }
            if !self.pins.target {
                fields.push(Field::Target);
            }
        }
        fields
    }

    pub(crate) fn focus_on(&mut self, field: Field) {
        self.pane = Pane::Task;
        self.focus = field;
    }

    fn has_workflow_pane(&self) -> bool {
        self.workflows.len() > 1
    }

    /// `tab` and `shift+tab`.
    pub(crate) fn switch_focus(&mut self, forward: bool) {
        let fields = self.visible_fields();
        let (Some(&first), Some(&last)) = (fields.first(), fields.last()) else { return };
        if self.pane == Pane::Workflow {
            self.focus_on(if forward { first } else { last });
            return;
        }
        let Some(i) = fields.iter().position(|f| *f == self.focus) else {
            self.focus_on(first);
            return;
        };
        let next = if forward { fields.get(i + 1).copied() } else { i.checked_sub(1).and_then(|j| fields.get(j).copied()) };
        match next {
            Some(f) => self.focus_on(f),
            None if self.has_workflow_pane() => self.pane = Pane::Workflow,
            None => self.focus_on(if forward { first } else { last }),
        }
    }

    fn first_git_field(&self) -> Option<Field> {
        if !self.worktree {
            return None;
        }
        self.visible_fields().into_iter().find(|f| f.is_git())
    }

    /// `alt+g`.
    pub(crate) fn focus_git(&mut self) {
        if let Some(f) = self.first_git_field() {
            self.focus_on(f);
        }
    }

    /// `alt+w`.
    pub(crate) fn focus_workflow(&mut self) {
        if self.has_workflow_pane() {
            self.pane = Pane::Workflow;
        }
    }

    /// `alt+]` and `alt+[`.
    pub(crate) fn cycle_pane(&mut self, forward: bool) {
        let has_git = self.first_git_field().is_some();
        let has_wf = self.has_workflow_pane();
        if self.pane == Pane::Workflow {
            if !forward && has_git {
                self.focus_git();
            } else {
                self.focus_on(Field::Input);
            }
        } else if self.focus.is_git() {
            if forward && has_wf {
                self.focus_workflow();
            } else {
                self.focus_on(Field::Input);
            }
        } else if forward {
            if has_git {
                self.focus_git();
            } else {
                self.focus_workflow();
            }
        } else if has_wf {
            self.focus_workflow();
        } else {
            self.focus_git();
        }
    }

    fn focus_first_visible(&mut self) {
        if !self.pins.input {
            self.focus_on(Field::Input);
        } else if let Some(&f) = self.visible_fields().first() {
            self.focus_on(f);
        }
    }

    /// `alt+W`.
    pub(crate) fn toggle_worktree(&mut self) {
        if self.pins.worktree {
            return;
        }
        self.worktree = !self.worktree;
        if !self.worktree && self.focus.is_git() {
            self.focus_first_visible();
        }
    }

    /// `alt+M`.
    pub(crate) fn toggle_branch_mode(&mut self) {
        if !self.worktree || self.pins.branch || self.pins.checkout {
            return;
        }
        self.existing = !self.existing;
        self.focus_first_visible();
    }

    /// A key typed into the focused field of the task pane. A pinned input
    /// takes no keys, because the workflow supplies it.
    pub(crate) fn edit(&mut self, key: &str) {
        self.error.clear();
        match self.focus {
            Field::Title => self.title.key(key),
            Field::Slug => self.slug.key(key),
            Field::Workdir => self.workdir.key(key),
            Field::Branch => self.branch.key(key),
            Field::Checkout => self.checkout.key(key),
            Field::Target => self.target.key(key),
            Field::Input => {
                if !self.pins.input {
                    self.input.key(key);
                    self.detect_images();
                }
            }
        }
    }

    /// A line of the input that names an existing image file becomes an
    /// attachment.
    fn detect_images(&mut self) {
        let value = self.input.value();
        let mut remaining = Vec::new();
        let mut changed = false;
        for line in value.split('\n') {
            let trimmed = line.trim();
            if let Some(path) = image_path(trimmed)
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
        self.input.set(text);
    }

    /// `ctrl+x`: drops the latest image.
    pub(crate) fn remove_last_image(&mut self) {
        self.images.pop();
    }

    /// Workflow pane navigation; the new cursor when it moved.
    pub(crate) fn workflow_key(&self, key: &str) -> Option<usize> {
        let n = self.workflows.len();
        let idx = match key {
            "j" | "down" if self.cursor + 1 < n => self.cursor + 1,
            "k" | "up" if self.cursor > 0 => self.cursor - 1,
            "G" => n.saturating_sub(1),
            _ => match typed(key).and_then(|c| c.to_digit(10)) {
                Some(d @ 1..=9) if (d as usize) <= n => d as usize - 1,
                _ => self.cursor,
            },
        };
        (idx != self.cursor && idx < n).then_some(idx)
    }

    // --- rendering ---

    /// Rows the input box may use.
    fn max_input_rows(&self, width: usize, height: usize) -> usize {
        let mut reserved = 18usize;
        if self.pins.workdir {
            reserved -= 2;
        }
        if !self.worktree {
            reserved -= 4;
        }
        if self.has_workflow_pane() && width > 0 && width < SIDE_BY_SIDE {
            reserved += self.workflows.len() + 2;
        }
        height.saturating_sub(reserved).max(1)
    }

    fn label(&self, text: &str, field: Field, mnemonic: bool) -> Vec<Span<'static>> {
        let focused = self.focus == field;
        let base = if focused { style::accent().add_modifier(Modifier::BOLD) } else { style::dim() };
        let marker = if focused { "▸ " } else { "  " };
        if !mnemonic {
            return vec![Span::styled(format!("{marker}{text}"), base)];
        }
        let mut chars = text.chars();
        let first = chars.next().map(String::from).unwrap_or_default();
        vec![
            Span::styled(marker, base),
            Span::styled(first, base.add_modifier(Modifier::UNDERLINED)),
            Span::styled(chars.collect::<String>(), base),
        ]
    }

    fn field_row(&self, text: &str, field: Field, mnemonic: bool, input: &LineInput, width: usize) -> Line<'static> {
        let label_w = text.chars().count();
        let mut spans = self.label(text, field, mnemonic);
        let focused = self.pane == Pane::Task && self.focus == field;
        spans.extend(input.spans(width.saturating_sub(label_w + 2 + 2 + 1), focused));
        Line::from(spans)
    }

    fn input_rows(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let content = width.saturating_sub(4 + PROMPT.chars().count()).max(1);
        let focused = self.pane == Pane::Task && self.focus == Field::Input;
        let prompt = || vec![Span::raw("  "), Span::styled(PROMPT, style::normal())];
        if self.input.is_empty() {
            let mut spans = prompt();
            let (first, rest) = INPUT_PLACEHOLDER.split_at(1);
            if focused {
                // The underlined I hints at alt+i.
                spans.push(Span::styled(first, Style::new().add_modifier(Modifier::REVERSED | Modifier::UNDERLINED)));
            } else {
                spans.push(Span::styled(first, style::dim()));
            }
            spans.push(Span::styled(rest, style::dim()));
            return vec![Line::from(spans)];
        }
        let (rows, cursor_row) = self.input.rows(content);
        let shown = rows.len().min(self.max_input_rows(width, height));
        let start = (cursor_row + 1).saturating_sub(shown);
        rows.iter()
            .enumerate()
            .skip(start)
            .take(shown)
            .map(|(i, &(line, from, len))| {
                let chars = self.input.lines.get(line).and_then(|l| l.get(from..from + len)).unwrap_or_default();
                let mut spans = prompt();
                if focused && i == cursor_row {
                    cursor_spans(&mut spans, chars, self.input.col.saturating_sub(from), Style::new());
                } else {
                    spans.push(Span::raw(chars.iter().collect::<String>()));
                }
                Line::from(spans)
            })
            .collect()
    }

    fn git_rows(&self, frame_width: usize) -> Vec<Line<'static>> {
        let content = frame_width.saturating_sub(3);
        let mut rows = Vec::new();
        if !self.pins.worktree {
            let mut spans = vec![Span::styled("Worktree: ", style::heading())];
            if self.worktree {
                spans.push(Span::styled("on", style::normal()));
            } else {
                spans.push(Span::styled("off", style::accent()));
                spans.push(Span::styled(" (runs in current directory)", style::dim()));
            }
            spans.push(Span::styled(" (alt+W)", style::dim()));
            rows.push(Line::from(spans));
        }
        if self.worktree {
            if !self.pins.branch && !self.pins.checkout {
                let mode = if self.existing { "existing branch" } else { "new branch" };
                rows.push(Line::from(vec![
                    Span::styled("Mode: ", style::heading()),
                    Span::styled(mode, style::normal()),
                    Span::styled(" (alt+M)", style::dim()),
                ]));
                rows.push(Line::raw(""));
            }
            if !self.existing && !self.pins.branch {
                rows.push(self.field_row("Branch: ", Field::Branch, false, &self.branch, content));
            }
            if self.existing && !self.pins.checkout {
                rows.push(self.field_row("Checkout: ", Field::Checkout, false, &self.checkout, content));
            }
            if !self.pins.target {
                rows.push(self.field_row("Target: ", Field::Target, false, &self.target, content));
            }
        }
        rows
    }

    fn workflow_rows(&self) -> Vec<Line<'static>> {
        self.workflows
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let label = format!("{}. {name}", i + 1);
                match (i == self.cursor, self.pane == Pane::Workflow) {
                    (true, true) => Line::styled(format!("> {label}"), style::selected()),
                    (true, false) => Line::styled(format!("  {label}"), style::select()),
                    _ => Line::raw(format!("  {label}")),
                }
            })
            .collect()
    }

    /// The header crumb.
    pub(crate) fn crumb(&self) -> String {
        match (&self.routine, &self.blocking) {
            (Some(name), _) => format!("Run Routine: {name}"),
            (None, Some((id, t))) if !t.is_empty() => format!("New Task (blocks #{id} {t})"),
            (None, Some((id, _))) => format!("New Task (blocks #{id})"),
            (None, None) => "New Task".to_owned(),
        }
    }

    /// The form under `header`.
    pub(crate) fn render(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut lines = vec![header, Line::raw("")];
        lines.push(self.field_row("Title: ", Field::Title, true, &self.title, width.saturating_sub(4)));
        lines.push(Line::raw(""));
        lines.push(self.field_row("Slug: ", Field::Slug, true, &self.slug, width.saturating_sub(4)));
        lines.push(Line::raw(""));
        if !self.pins.workdir {
            lines.push(self.field_row("Workdir: ", Field::Workdir, false, &self.workdir, width.saturating_sub(4)));
            lines.push(Line::raw(""));
        }
        if !self.pins.input {
            lines.extend(self.input_rows(width, height));
        }
        if !self.error.is_empty() {
            let error = Line::from(vec![Span::raw("  "), Span::styled(self.error.clone(), style::danger())]);
            lines.push(chrome::fit(error, width));
        }
        lines.push(Line::raw(""));
        lines.extend(self.frames(width));
        if !self.images.is_empty() {
            lines.push(Line::from(vec![Span::raw("  "), Span::styled("Attached images:", style::heading())]));
            for img in &self.images {
                let name = std::path::Path::new(img)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(format!("  ■ {name}"), style::muted()),
                    Span::styled(format!(" ({img})"), style::dim()),
                ]));
            }
        }
        lines.push(Line::raw(""));
        lines.push(chrome::footer(HINTS, width));
        lines
    }

    /// Routine input mode: only the input box.
    pub(crate) fn render_routine(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut lines = vec![header, Line::raw("")];
        lines.extend(self.input_rows(width, height));
        if !self.error.is_empty() {
            let error = Line::from(vec![Span::raw("  "), Span::styled(self.error.clone(), style::danger())]);
            lines.push(chrome::fit(error, width));
        }
        lines.push(Line::raw(""));
        lines.push(chrome::footer(ROUTINE_HINTS, width));
        lines
    }

    /// The Git and Workflow frames, side by side from width 60, else
    /// stacked.
    fn frames(&self, width: usize) -> Vec<Line<'static>> {
        let inner = width.saturating_sub(1).max(10);
        let git_active = self.pane == Pane::Task && self.focus.is_git();
        let wf_active = self.pane == Pane::Workflow;
        let side = self.has_workflow_pane() && width >= SIDE_BY_SIDE;
        let git_width = if side { inner * 2 / 3 } else { inner };
        let git = self.git_rows(git_width);
        let mut out: Vec<Line<'static>> = Vec::new();
        if git.is_empty() {
            if self.has_workflow_pane() {
                out = frame("Workflow", wf_active, self.workflow_rows(), inner);
            }
        } else if side {
            let left = frame("Git", git_active, git, git_width);
            let right = frame("Workflow", wf_active, self.workflow_rows(), inner - git_width);
            let n = left.len().max(right.len());
            for i in 0..n {
                let mut spans = fit(left.get(i).cloned().unwrap_or_default(), git_width).spans;
                if let Some(r) = right.get(i) {
                    spans.extend(r.spans.clone());
                }
                out.push(Line::from(spans));
            }
        } else {
            out = frame("Git", git_active, git, inner);
            if self.has_workflow_pane() {
                out.extend(frame("Workflow", wf_active, self.workflow_rows(), inner));
            }
        }
        out.into_iter()
            .map(|l| {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(l.spans);
                Line::from(spans)
            })
            .collect()
    }

}

/// The help overlay's groups.
pub(crate) const HELP_GROUPS: &[Group] = &[
    ("Input", &[("enter", "submit"), ("esc", "cancel"), ("tab/s-tab", "next/prev field"), ("ctrl+j", "newline")]),
    ("Focus", &[("alt+t", "title"), ("alt+s", "slug"), ("alt+i/⏎", "input"), ("alt+g", "git"), ("alt+w", "workflow")]),
    (
        "Toggles",
        &[
            ("alt+]/[", "next/prev pane"),
            ("alt+W", "worktree"),
            ("alt+M", "branch mode"),
            ("ctrl+g", "editor"),
            ("ctrl+x", "remove last image"),
            ("ctrl+h", "help"),
        ],
    ),
];

/// The hints under the form.
const HINTS: &[Hint] = &[
    hint("enter", "submit", 0),
    hint("esc", "cancel", 0),
    hint("tab/s-tab", "next/prev field", 1),
    hint("alt+]/[", "next/prev pane", 3),
    hint("ctrl+j", "newline", 2),
    hint("ctrl+h", "help", 0),
];

/// The hints under the routine input.
const ROUTINE_HINTS: &[Hint] = &[hint("enter", "run", 0), hint("ctrl+j", "new line", 0), hint("esc", "cancel", 0)];

/// A rounded frame `width` columns wide with its label in the top border,
/// first letter underlined, and a blank row above the content.
fn frame(label: &str, active: bool, content: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    let border = if active { style::accent() } else { style::faint() };
    let label_style = border.add_modifier(Modifier::BOLD);
    let inner = width.saturating_sub(3).max(1);
    let mut chars = label.chars();
    let first = chars.next().map(String::from).unwrap_or_default();
    let rest: String = chars.collect();
    let label_w = label.chars().count() + 2;
    let fill = width.saturating_sub(2 + label_w + 1);
    let mut out = vec![Line::from(vec![
        Span::styled("╭─", border),
        Span::styled(" ", label_style),
        Span::styled(first, label_style.add_modifier(Modifier::UNDERLINED)),
        Span::styled(format!("{rest} "), label_style),
        Span::styled(format!("{}╮", "─".repeat(fill)), border),
    ])];
    let mut row = |line: Line<'static>| {
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        spans.extend(fit(line, inner).spans);
        spans.push(Span::styled("│", border));
        out.push(Line::from(spans));
    };
    row(Line::raw(""));
    for line in content {
        row(line);
    }
    out.push(Line::styled(format!("╰{}╯", "─".repeat(width.saturating_sub(2))), border));
    out
}

/// `line` cut or padded to exactly `width` characters.
fn fit(line: Line<'static>, width: usize) -> Line<'static> {
    let mut left = width;
    let mut spans = Vec::new();
    for span in line.spans {
        if left == 0 {
            break;
        }
        let n = span.content.chars().count();
        if n <= left {
            left -= n;
            spans.push(span);
        } else {
            let cut: String = span.content.chars().take(left).collect();
            spans.push(Span::styled(cut, span.style));
            left = 0;
        }
    }
    if left > 0 {
        spans.push(Span::raw(" ".repeat(left)));
    }
    Line::from(spans)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn form(workflows: &[&str]) -> Form {
        let mut f = Form::new(&FormDefaults::default(), "", "");
        f.reset(workflows.iter().map(|s| s.to_string()).collect());
        f
    }

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn render(f: &Form, width: usize, height: usize) -> Vec<Line<'static>> {
        f.render(chrome::header("p", &[&f.crumb()], Vec::new(), width), width, height)
    }

    #[test]
    fn frames_align_and_fit() {
        let mut f = form(&["first", "second"]);
        f.input.set(&"word ".repeat(60));
        for (width, height) in [(80, 24), (120, 40)] {
            let lines = render(&f, width, height);
            assert!(lines.iter().all(|l| l.width() <= width));
            chrome::assert_borders_align(&lines, &format!("{width}x{height}"));
            let footer: String = lines[lines.len() - 1].spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(footer.contains("enter submit") && footer.contains("ctrl+h help"), "{footer}");
        }
    }

    #[test]
    fn tab_cycle_with_workflow_pane() {
        let mut f = form(&["a", "b"]);
        f.switch_focus(true);
        assert_eq!(f.focus, Field::Branch);
        f.switch_focus(true);
        assert_eq!(f.focus, Field::Target);
        f.switch_focus(true);
        assert_eq!(f.pane, Pane::Workflow);
        f.switch_focus(true);
        assert_eq!((f.pane, f.focus), (Pane::Task, Field::Title));
        f.switch_focus(false);
        assert_eq!(f.pane, Pane::Workflow);
        f.switch_focus(false);
        assert_eq!(f.focus, Field::Target);
    }

    #[test]
    fn word_jumps() {
        let mut t = TextArea::default();
        t.set("alpha omega");
        t.key("alt+b");
        t.key("1");
        assert_eq!(t.value(), "alpha 1omega");
        t.key("ctrl+a");
        t.key("alt+f");
        t.key("4");
        assert_eq!(t.value(), "alpha4 1omega");
        t.key("ctrl+right");
        t.key("5");
        assert_eq!(t.value(), "alpha4 1omega5");
    }

    #[test]
    fn pinned_input_takes_no_keys() {
        let mut f = form(&["a"]);
        f.apply_pins(Some(&config::Pins { input: "pinned".into(), ..Default::default() }));
        assert_eq!(f.focus, Field::Title);
        f.focus_on(Field::Input);
        f.edit("z");
        assert_eq!(f.input.value(), "pinned");
        f.reset(vec!["a".into()]);
        assert_eq!(f.input.value(), "");
    }

    #[test]
    fn renders_fields_and_frames() {
        let f = form(&["first", "second"]);
        let out = text(&render(&f, 80, 30));
        for needle in ["New Task", "▸ ", "Title: > ", "Input for the agent...", "Worktree: on", "1. first", "Branch: "] {
            if needle == "▸ " {
                assert!(!out.contains(needle), "input focus has no marker:\n{out}");
                continue;
            }
            assert!(out.contains(needle), "missing {needle}:\n{out}");
        }
        assert!(out.lines().any(|l| l.contains("Git") && l.contains("Workflow")), "{out}");
        let narrow = text(&render(&f, 50, 40));
        assert!(!narrow.lines().any(|l| l.contains("Git") && l.contains("Workflow")), "{narrow}");
    }

    fn span_style(lines: &[Line], content: &str) -> Option<Style> {
        lines.iter().flat_map(|l| &l.spans).find(|s| s.content == content).map(|s| s.style)
    }

    #[test]
    fn colours_use_tokens() {
        let mut f = form(&["first", "second"]);
        f.error = "bad input".into();
        let lines = render(&f, 80, 30);
        assert_eq!(span_style(&lines, "on"), Some(style::normal()));
        assert_eq!(span_style(&lines, "bad input"), Some(style::danger()));
        assert_eq!(span_style(&lines, PROMPT), Some(style::normal()));
        let borders: Vec<Style> =
            lines.iter().flat_map(|l| &l.spans).filter(|s| s.content == "╭─").map(|s| s.style).collect();
        assert_eq!(borders, vec![style::faint(), style::faint()]);
        f.worktree = false;
        f.pane = Pane::Workflow;
        let lines = render(&f, 80, 30);
        assert_eq!(span_style(&lines, "off"), Some(style::accent()));
        let borders: Vec<Style> =
            lines.iter().flat_map(|l| &l.spans).filter(|s| s.content == "╭─").map(|s| s.style).collect();
        assert_eq!(borders, vec![style::faint(), style::accent()]);
        assert_eq!(f.workflow_rows()[0].style, style::selected());
        f.pane = Pane::Task;
        assert_eq!(f.workflow_rows()[0].style, style::select());
    }

    #[test]
    fn soft_wrap_grows_input() {
        let mut f = form(&["a"]);
        f.input.set(&"word ".repeat(60));
        let out = text(&render(&f, 80, 40));
        assert!(out.lines().filter(|l| l.contains('✈')).count() >= 3, "{out}");
    }

    #[test]
    fn worktree_toggle_moves_focus_from_git() {
        let mut f = form(&["a"]);
        f.focus_git();
        assert_eq!(f.focus, Field::Branch);
        f.toggle_worktree();
        assert_eq!(f.focus, Field::Input);
        f.toggle_worktree();
        f.toggle_branch_mode();
        assert!(f.existing);
        f.focus_git();
        assert_eq!(f.focus, Field::Checkout);
    }
}
