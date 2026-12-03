//! Key handling: the prompt, chips, advanced fields, popover pickers and the `/` command menu.

use super::line::jump;
use super::{COMMANDS, Chip, Field, Focus, Form, IMAGE_EXTENSIONS, Mode, PRIORITIES, Picker, Popover, Request, WORKTREES};
use crate::schedule;
use crate::selector::{Kind, Outcome, Row, Selector};
use crate::style;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use ratatui_textarea::TextArea;

impl Form {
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
