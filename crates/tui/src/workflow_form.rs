//! The workflow screen's text dialogs: the form over a step's fields and the
//! one-line name dialog. Both edit only their own state and are drawn as
//! popovers.
//!
//! Configuration text goes through [`workflow_view::clean`] before it is
//! measured.

use crate::chrome::{self, Hint, hint};
use crate::form::LineInput;
use crate::workflow_view::{self, clean};
use crate::{overlay, style};
use config::Tier;
use config::edit::{Dest, Field, Lock, Row};
use ratatui::text::{Line, Span};

/// The widest a dialog's content gets.
const MAX_INNER: usize = 84;
/// Before the row with the cursor.
const CURSOR: &str = "❯ ";

const TEXT_HINTS: &[Hint] = &[
    hint("↑/↓", "field", 1),
    hint("enter", "save", 0),
    hint("esc", "cancel", 0),
];
const CHOICE_HINTS: &[Hint] = &[
    hint("↑/↓", "field", 1),
    hint("enter", "pick", 0),
    hint("backspace", "clear", 2),
    hint("ctrl+s", "save", 0),
    hint("esc", "cancel", 0),
];
const NAME_HINTS: &[Hint] = &[hint("enter", "next", 0), hint("esc", "cancel", 0)];

/// What a key asks of the app.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FormAction {
    None,
    Cancel,
    /// Open the picker of the field at the cursor.
    Pick,
    /// Save the changed fields; an unset one is `None`.
    Save(Vec<(Field, Option<String>)>),
}

struct Entry {
    row: Row,
    input: LineInput,
    locked: bool,
}

impl Entry {
    fn new(row: Row) -> Entry {
        let written = row.written.clone().unwrap_or_default();
        let mut input = LineInput::new(&unset_text(&row));
        input.set(&written);
        // One line of the form must hold exactly what is written.
        let locked = row.locked.is_some() || input.value() != written || written.contains(char::is_control);
        Entry { row, input, locked }
    }

    fn picks(&self) -> bool {
        matches!(self.row.field, Field::Agent | Field::Human | Field::Strategy | Field::OnComplete)
    }

    /// The changed value, `None` inside when cleared. Only free text keeps the
    /// spaces around it.
    fn change(&self) -> Option<(Field, Option<String>)> {
        let value = self.input.value();
        let was = self.row.written.clone().unwrap_or_default();
        if self.locked || value == was {
            return None;
        }
        let free = matches!(self.row.field, Field::Description | Field::ExitMarker | Field::ExitCommand);
        let now = if free { value.as_str() } else { value.trim() };
        (now != was).then(|| (self.row.field, Some(now.to_owned()).filter(|v| !v.trim().is_empty())))
    }

    fn value_spans(&self, width: usize, focused: bool) -> Vec<Span<'static>> {
        if self.locked {
            let why = match self.row.locked {
                Some(Lock::Inherited) => config::messages::EDIT_NAME_IN_PATCH,
                Some(Lock::NotOneLine) | None => "edit with E",
            };
            let why = format!("({why})");
            // A long value is cut before its reason is.
            let room = width.saturating_sub(chrome::str_width(&why) + 1);
            let mut spans = match &self.row.written {
                Some(v) if !v.is_empty() && room > 0 => {
                    let value = chrome::fit(Line::styled(clean(v), style::subtle()), room);
                    value.spans.into_iter().chain([Span::raw(" ")]).map(|s| Span::styled(s.content, style::subtle())).collect()
                }
                _ => Vec::new(),
            };
            spans.push(Span::styled(why, style::subtle()));
            return spans;
        }
        if self.picks() {
            let value = self.input.value();
            return vec![match value.is_empty() {
                true => Span::styled(unset_text(&self.row), style::subtle()),
                false => Span::styled(clean(&value), if focused { style::strong() } else { style::fg() }),
            }];
        }
        self.input.spans(width, focused)
    }
}

/// What an unset field shows.
pub(crate) fn unset_text(row: &Row) -> String {
    if row.fallback.is_empty() {
        return "not set".to_owned();
    }
    format!("{} ({})", clean(&row.fallback), if row.inherited { "inherited" } else { "default" })
}

/// The form over one step, branch or `on_complete`.
pub(crate) struct WorkflowForm {
    pub(crate) dest: Box<Dest>,
    /// The destination as shown.
    place: String,
    entries: Vec<Entry>,
    cursor: usize,
    error: Option<String>,
}

impl WorkflowForm {
    /// The form on `dest`, whose file is shown as `path`.
    pub(crate) fn new(dest: Box<Dest>, path: &str) -> WorkflowForm {
        let entries: Vec<Entry> = dest.rows().iter().cloned().map(Entry::new).collect();
        let note = if dest.tier() == Tier::Global { "global, affects every project" } else { "project" };
        let cursor = entries.iter().position(|e| !e.locked).unwrap_or(0);
        WorkflowForm { place: format!("{path} ({note})"), entries, cursor, error: None, dest }
    }

    pub(crate) fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    /// The field at the cursor.
    pub(crate) fn current(&self) -> Option<&Row> {
        self.entries.get(self.cursor).map(|e| &e.row)
    }

    /// The current value of the field at the cursor.
    pub(crate) fn current_value(&self) -> String {
        self.entries.get(self.cursor).map(|e| e.input.value()).unwrap_or_default()
    }

    /// Takes a picked value; an empty one unsets the field.
    pub(crate) fn choose(&mut self, value: &str) {
        if let Some(e) = self.entries.get_mut(self.cursor) {
            e.input.set(value);
        }
    }

    pub(crate) fn key(&mut self, key: &str) -> FormAction {
        let last = self.entries.len().saturating_sub(1);
        let save = |entries: &[Entry]| FormAction::Save(entries.iter().filter_map(Entry::change).collect());
        match key {
            "esc" => return FormAction::Cancel,
            "ctrl+s" => return save(&self.entries),
            "up" | "shift+tab" => self.cursor = self.cursor.saturating_sub(1),
            "down" | "tab" => self.cursor = (self.cursor + 1).min(last),
            _ => {
                let Some(e) = self.entries.get_mut(self.cursor) else { return FormAction::None };
                match key {
                    "enter" | " " if e.picks() && !e.locked => return FormAction::Pick,
                    "enter" => return save(&self.entries),
                    _ if e.locked => {}
                    "backspace" | "delete" if e.picks() => e.input.set(""),
                    _ if e.picks() => {}
                    _ => {
                        e.input.key(key);
                    }
                }
            }
        }
        FormAction::None
    }

    /// The box, at most `width` columns and `height` rows, scrolled to the
    /// cursor.
    pub(crate) fn popover(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let inner = width.saturating_sub(4).clamp(1, MAX_INNER);
        let widest = self.entries.iter().map(|e| chrome::str_width(e.row.field.label())).max().unwrap_or(0);
        let label_w = widest.min(inner.saturating_sub(4) / 2);
        let room = inner.saturating_sub(label_w + 4).max(1);
        let rows: Vec<Line<'static>> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let here = i == self.cursor;
                let style = if here { style::strong() } else { style::muted() };
                let label = chrome::fit(Line::styled(e.row.field.label(), style), label_w.max(1));
                let mut spans = vec![Span::raw(if here { CURSOR } else { "  " })];
                spans.extend(overlay::pad(label, label_w).spans.into_iter().map(|s| Span::styled(s.content, style)));
                spans.push(Span::raw("  "));
                spans.extend(chrome::fit(Line::from(e.value_spans(room, here)), room).spans);
                Line::from(spans)
            })
            .collect();
        let picks = self.entries.get(self.cursor).is_some_and(|e| e.picks() && !e.locked);
        let title = format!("Edit {}", clean(self.dest.name()));
        let head = vec![Line::styled(format!("to {}", self.place), style::subtle())];
        let note = Line::styled("other fields: E opens the YAML", style::subtle());
        let hints = if picks { CHOICE_HINTS } else { TEXT_HINTS };
        framed(&title, head, (rows, self.cursor), self.error.as_deref(), Some(note), hints, inner, height)
    }
}

/// The dialog that asks for a step's or a workflow's name.
pub(crate) struct NameDialog {
    title: String,
    about: String,
    input: LineInput,
    error: Option<String>,
}

impl NameDialog {
    pub(crate) fn new(title: &str, about: String) -> NameDialog {
        NameDialog { title: title.to_owned(), about, input: LineInput::new("name"), error: None }
    }

    pub(crate) fn value(&self) -> String {
        self.input.value().trim().to_owned()
    }

    pub(crate) fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    /// An editing key; the last error goes with the first change.
    pub(crate) fn key(&mut self, key: &str) {
        let before = self.input.value();
        self.input.key(key);
        if self.input.value() != before {
            self.error = None;
        }
    }

    pub(crate) fn popover(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let widest = [self.about.as_str(), self.error.as_deref().unwrap_or_default()].map(chrome::str_width);
        let natural = widest.into_iter().max().unwrap_or(0).clamp(48, MAX_INNER);
        let inner = width.saturating_sub(4).clamp(1, natural);
        let mut spans = vec![Span::raw(CURSOR)];
        spans.extend(self.input.spans(inner.saturating_sub(2), true));
        let head = vec![Line::styled(self.about.clone(), style::subtle())];
        let rows = (vec![Line::from(spans)], 0);
        framed(&self.title, head, rows, self.error.as_deref(), None, NAME_HINTS, inner, height)
    }
}

/// A box of `head`, the rows around the cursor, the error, a note and the
/// hints. When it is short, the note goes first, then the hints, the head and
/// the error's last lines; one row always shows.
#[expect(clippy::too_many_arguments, reason = "the parts of one box, in order")]
fn framed(
    title: &str,
    mut head: Vec<Line<'static>>,
    (rows, cursor): (Vec<Line<'static>>, usize),
    error: Option<&str>,
    note: Option<Line<'static>>,
    hints: &[Hint],
    inner: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let mut room = height.saturating_sub(2).max(1);
    let mut take = |want: usize, least: usize| {
        let got = want.min(room.saturating_sub(least));
        room -= got;
        got
    };
    let mut error = error.map(|e| workflow_view::wrapped(e, style::danger(), inner)).unwrap_or_default();
    // Each part leaves space for what matters more.
    let error_rows = take(error.len(), 1);
    error.truncate(error_rows);
    let head_rows = take(head.len(), 1);
    head.truncate(head_rows);
    let hint_rows = take(1, 2.min(rows.len()));
    let note_rows = take(usize::from(note.is_some()), rows.len());
    let shown = rows.len().min(room);
    let top = cursor.saturating_sub(shown.saturating_sub(1));
    let mut content = head;
    content.extend(rows.into_iter().skip(top).take(shown));
    content.extend(error);
    content.extend(note.filter(|_| note_rows == 1));
    if hint_rows == 1 {
        content.push(chrome::hints_line(hints, inner));
    }
    let content = content.into_iter().map(|l| chrome::fit(l, inner)).collect();
    overlay::boxed(title, content, inner, style::subtle())
}
