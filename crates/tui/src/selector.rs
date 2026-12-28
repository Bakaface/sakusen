//! The generic list picker shared by the selection dialogs and the
//! composer's chip pickers, drawn as a rounded popover. A dialog fills in its
//! rows and reacts to the [`Outcome`] of each key.

use crate::chrome::{self, Hint, hint};
use crate::overlay;
use crate::style;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// The cursor row's marker.
const CURSOR: &str = "❯ ";
/// A popover's content is never narrower than this.
const MIN_INNER: usize = 16;
/// The width the text above the rows asks for at most.
const MAX_ABOUT: usize = 84;

/// Builds the extra row a filterable selector shows for its filter text,
/// given the matching rows; `None` for no extra row.
pub(crate) type TypedRow = fn(&str, &[Row]) -> Option<Row>;

/// The footer of a numbered selector without its own hints.
const NUMBERED_HINTS: &[Hint] =
    &[hint("j/k", "navigate", 1), hint("enter", "select", 0), hint("1-9", "quick select", 1), hint("esc", "cancel", 0)];
/// The footer of a filterable selector.
const FILTER_HINTS: &[Hint] = &[
    hint("type", "to filter", 1),
    hint("↑/↓", "navigate", 1),
    hint("enter", "select", 0),
    hint("esc", "clear/cancel", 0),
];

/// Which dialog the selector is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `Step Output`: view or edit a step's output.
    StepOutput,
    /// `Retry From Step`: retry a task from the chosen step.
    RetryStep,
    /// `Select Priority`: set the task's priority.
    Priority,
    /// `Run Task`: start the chosen workflow.
    Workflow,
    /// `Workflows`: show the chosen workflow on the workflow screen.
    WorkflowView,
    /// `Run Routine`: run the chosen routine.
    Routine,
    /// `Select Branch`: create a task on the chosen local branch.
    Branch,
    /// `Commits`: show the chosen commit's diff.
    Commit,
    /// `Save To`: where an inherited prompt's edit goes.
    SaveTo,
    /// `Open Include`: edit an included prompt file.
    OpenInclude,
    /// `Open File`: edit one of the YAML files defining a step.
    OpenFile,
    /// A step of changing or creating a workflow; `Pending` knows which.
    Build,
    /// A composer picker; the composer knows which.
    Pick,
}

/// What a key did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Consumed, nothing to act on.
    None,
    Chosen,
    Cancelled,
}

/// One row: its label, its description, its colour when not highlighted,
/// and whether it can be chosen.
#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) label: String,
    pub(crate) description: String,
    /// Resolved when drawn, so an open popover follows a theme change.
    pub(crate) style: fn() -> Style,
    pub(crate) disabled: bool,
}

pub(crate) struct Selector {
    pub(crate) kind: Kind,
    title: String,
    rows: Vec<Row>,
    pub(crate) cursor: usize,
    pending_g: bool,
    hint: &'static [Hint],
    pub(crate) task_id: i64,
    /// The chosen action; `e` and `v` override it.
    pub(crate) action: String,
    /// The filter text of a filterable selector.
    filter: Option<String>,
    /// Every row of a filterable selector; `rows` holds the matching ones.
    all: Vec<Row>,
    /// Filter by characters in order rather than by substring.
    fuzzy: bool,
    /// The extra row for the filter text, and whether it goes first.
    typed: Option<(TypedRow, bool)>,
    /// Whether `rows` holds the typed row, at `typed_at`.
    typed_at: Option<usize>,
    /// Draw the filter line.
    show_filter: bool,
    /// A line above the rows, such as a load error, and its style.
    note: Option<(String, fn() -> Style)>,
    /// Paragraphs above the rows, wrapped to the box.
    about: Vec<(String, fn() -> Style)>,
    /// `esc` cancels even with filter text, rather than clearing it.
    esc_cancels: bool,
    /// Shown when no row matches the filter.
    empty: &'static str,
}

impl Selector {
    /// A non-filterable selector with its cursor on the first actionable
    /// row.
    pub(crate) fn new(kind: Kind, title: &str, rows: Vec<Row>, hint: &'static [Hint], task_id: i64, action: &str) -> Selector {
        let mut s = Selector {
            kind,
            title: title.to_owned(),
            rows,
            cursor: 0,
            pending_g: false,
            hint,
            task_id,
            action: action.to_owned(),
            filter: None,
            all: Vec::new(),
            fuzzy: false,
            typed: None,
            typed_at: None,
            show_filter: true,
            note: None,
            about: Vec::new(),
            esc_cancels: false,
            empty: "(no matches)",
        };
        s.cursor = s.first_actionable();
        s
    }

    /// Matches the filter's characters in order, as the branch picker does.
    pub(crate) fn fuzzy(mut self) -> Selector {
        self.fuzzy = true;
        self.apply_filter();
        self
    }

    /// Adds the row `typed` builds from the filter text, first or last.
    pub(crate) fn with_typed(mut self, typed: TypedRow, first: bool) -> Selector {
        self.typed = Some((typed, first));
        self.apply_filter();
        self.cursor = self.first_actionable();
        self
    }

    /// Replaces the footer's hints.
    pub(crate) fn with_hints(mut self, hints: &'static [Hint]) -> Selector {
        self.hint = hints;
        self
    }

    /// `esc` cancels at once, filter text or not.
    pub(crate) fn esc_cancels(mut self) -> Selector {
        self.esc_cancels = true;
        self
    }

    /// The text shown when no row matches the filter.
    pub(crate) fn with_empty(mut self, empty: &'static str) -> Selector {
        self.empty = empty;
        self
    }

    /// Hides the filter line, for a filter typed elsewhere.
    pub(crate) fn without_filter_line(mut self) -> Selector {
        self.show_filter = false;
        self
    }

    pub(crate) fn with_note(mut self, text: String, style: fn() -> Style) -> Selector {
        self.note = Some((text, style));
        self
    }

    /// Explains the choice above the rows; text too long for the box ends in
    /// how many lines are missing.
    pub(crate) fn with_about(mut self, about: Vec<(String, fn() -> Style)>) -> Selector {
        self.about = about;
        self
    }

    /// The wrapped `about` lines, at most `room`.
    fn about_lines(&self, inner: usize, room: usize) -> Vec<Line<'static>> {
        let wrap = |(text, style): &(String, fn() -> Style)| crate::workflow_view::wrapped(text, style(), inner);
        let mut lines: Vec<Line<'static>> = self.about.iter().flat_map(wrap).collect();
        if lines.len() > room {
            let left = lines.len() - room.saturating_sub(1);
            lines.truncate(room.saturating_sub(1));
            if room > 0 {
                lines.push(Line::styled(format!("… {left} more lines"), style::subtle()));
            }
        }
        lines
    }

    /// Moves the cursor to the row labelled `label`, when listed.
    pub(crate) fn select_label(mut self, label: &str) -> Selector {
        if let Some(i) = self.rows.iter().position(|r| r.label == label && !r.disabled) {
            self.cursor = i;
        }
        self
    }

    /// The filter text; empty for a non-filterable selector.
    pub(crate) fn filter_text(&self) -> &str {
        self.filter.as_deref().unwrap_or_default()
    }

    /// Replaces the filter text.
    pub(crate) fn set_filter(&mut self, text: &str) {
        if self.filter.as_deref() != Some(text) {
            self.filter = Some(text.to_owned());
            self.apply_filter();
            self.cursor = self.first_actionable();
        }
    }

    /// Whether the cursor is on the typed row.
    pub(crate) fn on_typed(&self) -> bool {
        self.typed_at == Some(self.cursor)
    }

    /// Whether any row matches the filter.
    pub(crate) fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// A filterable selector over `rows`, unnumbered.
    pub(crate) fn filterable(kind: Kind, title: &str, rows: Vec<Row>) -> Selector {
        let mut s = Selector::new(kind, title, Vec::new(), &[], 0, "");
        s.filter = Some(String::new());
        s.all = rows;
        s.apply_filter();
        s.cursor = 0;
        s
    }

    /// The label of the current row.
    pub(crate) fn current_label(&self) -> Option<&str> {
        self.rows.get(self.cursor).map(|r| r.label.as_str())
    }

    /// Keeps the rows whose label contains the filter, case-insensitively,
    /// plus the typed row; the cursor stays while in range.
    fn apply_filter(&mut self) {
        let needle = self.filter.as_deref().unwrap_or_default().to_lowercase();
        let pattern: Vec<char> = needle.chars().collect();
        let fuzzy = self.fuzzy;
        self.rows = self
            .all
            .iter()
            .filter(|r| {
                let label = r.label.to_lowercase();
                if fuzzy { fuzzy_match(&label, &pattern) } else { label.contains(&needle) }
            })
            .cloned()
            .collect();
        self.typed_at = None;
        if let Some((typed, first)) = self.typed
            && let Some(row) = typed(self.filter.as_deref().unwrap_or_default(), &self.rows)
        {
            if first {
                self.rows.insert(0, row);
                self.typed_at = Some(0);
            } else {
                self.rows.push(row);
                self.typed_at = Some(self.rows.len() - 1);
            }
        }
        if self.cursor >= self.rows.len() {
            self.cursor = 0;
        }
    }

    /// Keys of a filterable selector: printable characters
    /// go to the filter.
    fn filter_key(&mut self, key: &str) -> Outcome {
        let half = (self.rows.len() / 2).max(1);
        let mut filter = self.filter.take().unwrap_or_default();
        let before = filter.clone();
        let mut outcome = Outcome::None;
        match key {
            "up" | "ctrl+p" | "ctrl+k" => self.cursor = self.step(false),
            "down" | "ctrl+n" | "ctrl+j" => self.cursor = self.step(true),
            "ctrl+d" | "pgdown" => self.cursor = self.snap(self.cursor + half, true),
            "ctrl+u" | "pgup" => self.cursor = self.snap(self.cursor.saturating_sub(half), false),
            "enter" => {
                if !self.rows.is_empty() && !self.disabled(self.cursor) {
                    outcome = Outcome::Chosen;
                }
            }
            "esc" if filter.is_empty() || self.esc_cancels => outcome = Outcome::Cancelled,
            "esc" | "ctrl+w" => filter.clear(),
            "backspace" => {
                filter.pop();
            }
            _ => {
                if let Some(c) = crate::keys::printable(key) {
                    filter.push(c);
                }
            }
        }
        let changed = filter != before || key == "ctrl+w";
        self.filter = Some(filter);
        if changed {
            self.apply_filter();
            if self.typed.is_some() {
                self.cursor = self.first_actionable();
            }
        }
        outcome
    }

    fn disabled(&self, i: usize) -> bool {
        self.rows.get(i).is_some_and(|r| r.disabled)
    }

    fn last(&self) -> usize {
        self.rows.len().saturating_sub(1)
    }

    /// One step in `down` or up direction, skipping disabled rows and
    /// stopping at the ends.
    fn step(&self, down: bool) -> usize {
        let found = if down {
            (self.cursor + 1..self.rows.len()).find(|&i| !self.disabled(i))
        } else {
            (0..self.cursor).rev().find(|&i| !self.disabled(i))
        };
        found.unwrap_or(self.cursor)
    }

    /// The actionable row nearest `idx`, looking in `down` direction first.
    fn snap(&self, idx: usize, down: bool) -> usize {
        let idx = idx.min(self.last());
        let below = (idx..self.rows.len()).find(|&i| !self.disabled(i));
        let above = (0..=idx).rev().find(|&i| !self.disabled(i));
        let (first, second) = if down { (below, above) } else { (above, below) };
        first.or(second).unwrap_or(idx)
    }

    fn first_actionable(&self) -> usize {
        (0..self.rows.len()).find(|&i| !self.disabled(i)).unwrap_or(0)
    }

    fn last_actionable(&self) -> usize {
        (0..self.rows.len()).rev().find(|&i| !self.disabled(i)).unwrap_or(self.last())
    }

    /// Keys of a non-filterable selector.
    pub(crate) fn key(&mut self, key: &str) -> Outcome {
        if self.filter.is_some() {
            return self.filter_key(key);
        }
        if key == "g" {
            if std::mem::take(&mut self.pending_g) {
                self.cursor = self.first_actionable();
            } else {
                self.pending_g = true;
            }
            return Outcome::None;
        }
        self.pending_g = false;
        let half = (self.rows.len() / 2).max(1);
        match key {
            "up" | "k" => self.cursor = self.step(false),
            "down" | "j" => self.cursor = self.step(true),
            "G" => self.cursor = self.last_actionable(),
            "ctrl+d" | "pgdown" => self.cursor = self.snap(self.cursor + half, true),
            "ctrl+u" | "pgup" => self.cursor = self.snap(self.cursor.saturating_sub(half), false),
            "enter" => {
                if !self.disabled(self.cursor) {
                    return Outcome::Chosen;
                }
            }
            "e" | "v" => {
                if self.kind == Kind::StepOutput && !self.disabled(self.cursor) {
                    self.action = if key == "e" { "edit" } else { "view" }.to_owned();
                    return Outcome::Chosen;
                }
            }
            "esc" | "q" => return Outcome::Cancelled,
            _ => {
                let idx = key.parse::<usize>().ok().filter(|n| (1..=9).contains(n) && key.len() == 1);
                if let Some(n) = idx
                    && n <= self.rows.len()
                    && !self.disabled(n - 1)
                {
                    self.cursor = n - 1;
                    return Outcome::Chosen;
                }
            }
        }
        Outcome::None
    }

    fn hints(&self) -> &'static [Hint] {
        if !self.hint.is_empty() {
            self.hint
        } else if self.filter.is_some() {
            FILTER_HINTS
        } else {
            NUMBERED_HINTS
        }
    }

    /// The row labels as drawn, numbered when not filterable.
    fn labels(&self) -> Vec<String> {
        self.rows
            .iter()
            .enumerate()
            .map(|(i, r)| if self.filter.is_some() { r.label.clone() } else { format!("{}. {}", i + 1, r.label) })
            .collect()
    }

    /// The popover box, at most `width` columns and `height` rows: the
    /// filter line, an optional note, the rows scrolled to keep the cursor
    /// in view, then the hints. Descriptions sit beside their labels when
    /// they all fit, otherwise only the cursor row's shows under it, and the
    /// reason of a disabled `Save To` or workflow building row.
    pub(crate) fn popover(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let max_inner = width.saturating_sub(4).max(1);
        let labels = self.labels();
        let label_w = labels.iter().map(|l| Line::raw(l.as_str()).width()).max().unwrap_or(0) + Line::raw(CURSOR).width();
        let desc_w = self.rows.iter().map(|r| Line::raw(r.description.as_str()).width()).max().unwrap_or(0);
        let beside = desc_w == 0 || label_w + 3 + desc_w <= max_inner;
        let hint_line = chrome::hints_line(self.hints(), 0);
        let filter_line = self.filter.as_ref().filter(|_| self.show_filter).map(|f| {
            Line::from(vec![Span::styled("filter: ", style::subtle()), Span::raw(format!("{f}█"))])
        });
        let natural = [
            if beside && desc_w > 0 { label_w + 3 + desc_w } else { label_w },
            Line::raw(self.title.as_str()).width() + 4,
            hint_line.width(),
            filter_line.as_ref().map_or(0, Line::width),
            self.note.as_ref().map_or(0, |(n, _)| Line::raw(n.as_str()).width()),
            self.about.iter().map(|(t, _)| Line::raw(t.as_str()).width()).max().unwrap_or(0).min(MAX_ABOUT),
        ];
        let inner = natural.into_iter().max().unwrap_or(0).clamp(MIN_INNER.min(max_inner), max_inner);
        let mut head = Vec::new();
        if let Some(line) = filter_line {
            head.push(chrome::fit(line, inner));
        }
        if let Some((note, style)) = &self.note {
            head.push(chrome::fit(Line::styled(note.clone(), style()), inner));
        }
        // The borders, the hints and a few rows stay in view.
        let kept = 4 + head.len() + self.rows.len().min(4);
        head.extend(self.about_lines(inner, height.saturating_sub(kept)));
        let mut rows = Vec::new();
        let mut cursor_rows = 0..0;
        if self.rows.is_empty() && self.filter.is_some() {
            rows.push(Line::styled(self.empty, style::subtle()));
        }
        for (i, (row, label)) in self.rows.iter().zip(labels).enumerate() {
            let mut spans = Vec::new();
            let here = i == self.cursor;
            spans.push(Span::raw(if here { CURSOR } else { "  " }));
            let label_style = if here { style::strong() } else { (row.style)() };
            let shown = Line::raw(label.as_str()).width() + 2;
            spans.push(Span::styled(label, label_style));
            if beside && !row.description.is_empty() {
                spans.push(Span::raw(" ".repeat(label_w.saturating_sub(shown) + 3)));
                spans.push(Span::styled(row.description.clone(), style::subtle()));
            }
            let start = rows.len();
            if here {
                let line = overlay::pad(chrome::fit(Line::from(spans), inner), inner);
                rows.push(Line::from(line.spans.into_iter().map(|s| Span::styled(s.content, s.style.patch(style::select()))).collect::<Vec<_>>()));
                if !beside && !row.description.is_empty() {
                    rows.push(chrome::fit(Line::styled(format!("    {}", row.description), style::subtle()), inner));
                }
                cursor_rows = start..rows.len();
            } else {
                rows.push(chrome::fit(Line::from(spans), inner));
            }
            // The cursor never reaches a disabled row to show its reason.
            if matches!(self.kind, Kind::SaveTo | Kind::Build) && row.disabled && !beside {
                let reason = crate::wrap::wrap(&row.description, inner.saturating_sub(5).max(1));
                rows.extend(reason.into_iter().map(|l| chrome::fit(Line::styled(format!("     {l}"), style::subtle()), inner)));
            }
        }
        // Borders, the head, a blank line and the hints around the rows.
        let room = height.saturating_sub(2 + head.len() + 2).max(1);
        let start = cursor_rows.start.min(cursor_rows.end.saturating_sub(room));
        let mut content = head;
        content.extend(rows.into_iter().skip(start).take(room));
        if height >= content.len() + 4 {
            content.push(Line::raw(""));
            content.push(chrome::hints_line(self.hints(), inner));
        }
        overlay::boxed(&self.title, content, inner, style::subtle())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(disabled: &[bool]) -> Selector {
        let rows = disabled
            .iter()
            .enumerate()
            .map(|(i, &d)| Row { label: format!("r{i}"), description: String::new(), style: Style::new, disabled: d })
            .collect();
        Selector::new(Kind::StepOutput, "T", rows, &[], 1, "view")
    }

    #[test]
    fn navigation_skips_disabled_rows() {
        let mut s = sel(&[true, false, true, false, true]);
        assert_eq!(s.cursor, 1);
        s.key("j");
        assert_eq!(s.cursor, 3);
        s.key("j");
        assert_eq!(s.cursor, 3, "stops at the last actionable row");
        s.key("g");
        s.key("x");
        s.key("g");
        assert_eq!(s.cursor, 3, "a key between the g presses cancels gg");
        s.key("g");
        assert_eq!(s.cursor, 1);
        s.key("G");
        assert_eq!(s.cursor, 3);
        assert_eq!(s.key("1"), Outcome::None, "a disabled row is not quick-selected");
        assert_eq!(s.key("2"), Outcome::Chosen);
        assert_eq!(s.cursor, 1);
    }

    #[test]
    fn e_and_v_choose_with_their_action() {
        let mut s = sel(&[false, true]);
        assert_eq!(s.key("e"), Outcome::Chosen);
        assert_eq!(s.action, "edit");
        assert_eq!(s.key("v"), Outcome::Chosen);
        assert_eq!(s.action, "view");
        s.key("j");
        assert_eq!(s.cursor, 0);
        assert_eq!(s.key("q"), Outcome::Cancelled);
    }

    #[test]
    fn enter_on_disabled_row_does_nothing() {
        let mut s = sel(&[true]);
        assert_eq!(s.key("enter"), Outcome::None);
        assert_eq!(s.key("esc"), Outcome::Cancelled);
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    fn rows(n: usize, description: &str) -> Vec<Row> {
        (0..n)
            .map(|i| Row {
                label: format!("row-{i}"),
                description: description.to_owned(),
                style: Style::new,
                disabled: false,
            })
            .collect()
    }

    #[test]
    fn popover_rows_scroll_with_the_cursor_and_keep_the_hints() {
        let mut s = Selector::filterable(Kind::Workflow, "Run Task", rows(40, &"d".repeat(200)));
        for _ in 0..30 {
            s.key("down");
        }
        for (width, height) in [(60, 18), (80, 22), (120, 38)] {
            let lines = s.popover(width, height);
            let out = text(&lines);
            assert!(lines.len() <= height, "{out:?}");
            assert!(lines.iter().all(|l| l.width() <= width), "{out:?}");
            crate::chrome::assert_borders_align(&lines, &format!("{width}x{height}"));
            assert!(out[0].starts_with("╭─ Run Task "), "{out:?}");
            assert!(out.iter().any(|l| l.contains("❯ row-30")), "{out:?}");
            assert!(out.iter().any(|l| l.contains("    ddd") && l.contains('…')), "only the cursor's description, under it: {out:?}");
            assert!(out.iter().any(|l| l.contains("esc clear/cancel")), "{out:?}");
        }
        for c in "x".repeat(200).chars() {
            s.key(&c.to_string());
        }
        let out = text(&s.popover(80, 22));
        assert!(out.iter().any(|l| l.contains("(no matches)")) && out.iter().all(|l| Line::raw(l.as_str()).width() <= 80));
        let mut s = Selector::new(Kind::Priority, "P", rows(40, ""), &[], 1, "");
        s.key("G");
        let out = text(&s.popover(80, 10));
        assert_eq!(out.len(), 10, "{out:?}");
        assert!(out.iter().any(|l| l.contains("❯ 40. row-39")), "{out:?}");
        assert!(out.iter().any(|l| l.contains("esc cancel")), "{out:?}");
    }

    #[test]
    fn cursor_row_uses_the_select_background_and_short_descriptions_sit_beside() {
        let mut r = rows(3, "short");
        r[1].description = "other".into();
        let s = Selector::filterable(Kind::Workflow, "Run Task", r);
        let lines = s.popover(80, 20);
        let out = text(&lines);
        assert!(out.iter().any(|l| l.contains("❯ row-0") && l.contains("short")), "{out:?}");
        assert!(out.iter().any(|l| l.contains("  row-1") && l.contains("other")), "{out:?}");
        let cursor = lines.iter().find(|l| text(std::slice::from_ref(l))[0].contains("❯")).expect("cursor row");
        let select = style::select();
        // The box's border and padding spans frame the row on each side.
        let inside = cursor.spans.get(2..cursor.spans.len() - 2).unwrap_or_default();
        assert!(!inside.is_empty());
        assert!(inside.iter().all(|sp| sp.style.bg == select.bg && sp.style.add_modifier.contains(select.add_modifier)));
    }

    #[test]
    fn typed_row_follows_the_filter() {
        fn typed(text: &str, rows: &[Row]) -> Option<Row> {
            (!text.is_empty() && !rows.iter().any(|r| r.label == text)).then(|| Row {
                label: format!("use \"{text}\""),
                description: String::new(),
                style: Style::new,
                disabled: false,
            })
        }
        let mut s = Selector::filterable(Kind::Pick, "target", rows(3, "")).with_typed(typed, false);
        assert!(!s.on_typed());
        for c in "row-9".chars() {
            s.key(&c.to_string());
        }
        assert!(s.on_typed(), "the typed row is the only one left");
        assert_eq!(s.key("enter"), Outcome::Chosen);
        assert_eq!(s.filter_text(), "row-9");
        s.key("backspace");
        s.key("1");
        assert!(!s.on_typed(), "an exact match needs no typed row");
        assert_eq!(s.current_label(), Some("row-1"));
    }

    #[test]
    fn an_open_popover_follows_a_theme_change() {
        let mut r = rows(2, "");
        r[1].style = style::danger;
        let s = Selector::filterable(Kind::Pick, "target", r).with_note("no branches".to_owned(), style::accent);
        let colour = |needle: &str| {
            let lines = s.popover(60, 20);
            let line = lines.iter().find(|l| text(std::slice::from_ref(l))[0].contains(needle)).expect("line");
            let span = line.spans.iter().find(|sp| sp.content.contains(needle)).expect("span");
            line.style.patch(span.style).fg
        };
        let mut drawn = Vec::new();
        for background in [style::Background::Dark, style::Background::Light] {
            style::set_background(background);
            let got = (colour("row-1"), colour("no branches"));
            assert_eq!(got, (style::danger().fg, style::accent().fg), "{background:?}");
            drawn.push(got);
        }
        assert_ne!(drawn[0], drawn[1]);
    }
}
