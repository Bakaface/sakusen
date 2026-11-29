//! The generic list picker shared by the selection dialogs. A dialog fills
//! in its rows and reacts to the [`Outcome`] of each key.

use crate::chrome::{self, Hint, hint};
use crate::style;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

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
    /// `Step Context`: view or edit a step's context.
    StepContext,
    /// `Retry From Step`: retry a task from the chosen step.
    RetryStep,
    /// `Select Priority`: set the task's priority.
    Priority,
    /// `Run Task`: start the chosen workflow.
    Workflow,
    /// `Run Routine`: run the chosen routine.
    Routine,
}

/// What a key did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Consumed, nothing to act on.
    None,
    Chosen,
    Cancelled,
}

/// One row: its label, the description shown under it when highlighted,
/// its colour when not highlighted, and whether it can be chosen.
pub(crate) struct Row {
    pub(crate) label: String,
    pub(crate) description: String,
    pub(crate) style: Style,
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
        };
        s.cursor = s.first_actionable();
        s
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

    /// Keeps the rows whose label contains the filter, case-insensitively;
    /// the cursor stays while in range.
    fn apply_filter(&mut self) {
        let needle = self.filter.as_deref().unwrap_or_default().to_lowercase();
        self.rows = self
            .all
            .iter()
            .filter(|r| r.label.to_lowercase().contains(&needle))
            .map(|r| Row {
                label: r.label.clone(),
                description: r.description.clone(),
                style: r.style,
                disabled: r.disabled,
            })
            .collect();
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
            "esc" if filter.is_empty() => outcome = Outcome::Cancelled,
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
                if self.kind == Kind::StepContext && !self.disabled(self.cursor) {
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

    /// The dialog's header crumb.
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    /// The full-screen dialog under `header`, never taller than `height`:
    /// rows that do not fit scroll with the cursor.
    pub(crate) fn render(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut lines = vec![header, Line::raw("")];
        if let Some(filter) = &self.filter {
            let line = Line::from(vec![
                Span::raw("  "),
                Span::styled("filter: ", style::dim()),
                Span::raw(format!("{filter}█")),
            ]);
            lines.push(chrome::fit(line, width));
            lines.push(Line::raw(""));
            if self.rows.is_empty() {
                lines.push(Line::styled("  (no matches)", style::dim()));
            }
        }
        let mut rows = Vec::new();
        let mut cursor_rows = 0..0;
        for (i, row) in self.rows.iter().enumerate() {
            let label = if self.filter.is_some() {
                format!("  {}", row.label)
            } else {
                format!("  {}. {}", i + 1, row.label)
            };
            if i == self.cursor {
                let start = rows.len();
                rows.push(Line::styled(format!("> {label}"), style::selected()));
                if !row.description.is_empty() {
                    rows.push(Line::styled(format!("     {}", row.description), style::dim()));
                }
                cursor_rows = start..rows.len();
            } else {
                rows.push(Line::from(vec![Span::raw("    "), Span::styled(label, row.style)]));
            }
        }
        // The blank line and the footer follow the rows.
        let room = if height == 0 { rows.len() } else { height.saturating_sub(lines.len() + 2).max(1) };
        let start = cursor_rows.start.min(cursor_rows.end.saturating_sub(room));
        lines.extend(rows.into_iter().skip(start).take(room).map(|l| chrome::fit(l, width)));
        lines.push(Line::raw(""));
        let hints = if !self.hint.is_empty() {
            self.hint
        } else if self.filter.is_some() {
            FILTER_HINTS
        } else {
            NUMBERED_HINTS
        };
        lines.push(chrome::footer(hints, width));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(disabled: &[bool]) -> Selector {
        let rows = disabled
            .iter()
            .enumerate()
            .map(|(i, &d)| Row { label: format!("r{i}"), description: String::new(), style: Style::new(), disabled: d })
            .collect();
        Selector::new(Kind::StepContext, "T", rows, &[], 1, "view")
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
                style: Style::new(),
                disabled: false,
            })
            .collect()
    }

    #[test]
    fn overflowing_rows_scroll_with_the_cursor_and_keep_the_footer() {
        let mut s = Selector::filterable(Kind::Workflow, "Run Task", rows(40, &"d".repeat(200)));
        for _ in 0..30 {
            s.key("down");
        }
        let lines = s.render(Line::raw("h"), 80, 24);
        let out = text(&lines);
        assert_eq!(lines.len(), 24, "{out:?}");
        assert!(lines.iter().all(|l| l.width() <= 80), "{out:?}");
        assert!(out.iter().any(|l| l == ">   row-30"), "{out:?}");
        assert!(out.iter().any(|l| l.starts_with("     ddd") && l.ends_with('…')), "{out:?}");
        assert!(out.last().is_some_and(|l| l.contains("esc clear/cancel")), "{out:?}");
        for c in "x".repeat(200).chars() {
            s.key(&c.to_string());
        }
        assert!(s.render(Line::raw("h"), 80, 24).iter().all(|l| l.width() <= 80));
        let mut s = Selector::new(Kind::Priority, "P", rows(40, ""), &[], 1, "");
        s.key("G");
        let out = text(&s.render(Line::raw("h"), 80, 10));
        assert_eq!(out.len(), 10, "{out:?}");
        assert!(out.iter().any(|l| l == ">   40. row-39"), "{out:?}");
        assert!(out.last().is_some_and(|l| l.contains("esc cancel")), "{out:?}");
    }
}
