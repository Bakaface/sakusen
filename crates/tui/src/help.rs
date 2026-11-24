//! The list's help bar and help overlay.

use crate::style;
use ratatui::text::{Line, Span};

/// Key and description pairs of the help bar.
const SHORT: &[(&str, &str)] = &[
    ("↑/k", "up"),
    ("↓/j", "down"),
    ("enter", "task info"),
    ("l", "logs"),
    ("n", "new task"),
    ("c", "continue"),
    ("s", "stop"),
    ("q", "quit"),
    ("ctrl+h", "help"),
];

const NAVIGATION: &[(&str, &str)] = &[
    ("↑/k", "up"),
    ("↓/j", "down"),
    ("ctrl+u", "page up"),
    ("ctrl+d", "page down"),
    ("gg", "top"),
    ("G", "bottom"),
    (":n", "go to line"),
    ("/", "search forward"),
    ("?", "search backward"),
    ("n", "next match"),
    ("N", "prev match"),
    ("enter", "task info"),
    ("l", "logs"),
];

const ACTIONS: &[(&str, &str)] = &[
    ("n", "new task"),
    ("N", "new blocking task"),
    ("b", "branch task"),
    ("alt+b", "branch view"),
    ("P", "routines"),
    ("s", "stop"),
    ("r", "retry"),
    ("M", "retry merge"),
    ("R", "revert"),
    ("c", "continue"),
    ("p", "set priority"),
    ("dd", "delete"),
    ("t", "tmux attach"),
    ("D", "detach branch"),
    ("A", "attach branch"),
    ("oa", "open step context"),
    ("ow", "open workflow YAML"),
    ("ea", "edit step ctx"),
    ("ed", "edit desc"),
    ("et", "edit title"),
    ("ec", "edit context"),
    ("ctrl+r", "refresh"),
];

const GENERAL: &[(&str, &str)] = &[("esc", "back"), ("q", "quit"), ("ctrl+h", "help")];

/// The help bar's spans, without the scroll position.
pub(crate) fn short_bar() -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled("  ", style::dim())];
    for (i, (key, desc)) in SHORT.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" | ", style::dim()));
        }
        spans.push(Span::styled(*key, style::dim()));
        spans.push(Span::styled(format!(" {desc}"), style::dim()));
    }
    spans
}

/// A full-screen help overlay: the title, then each named group of keys.
pub(crate) fn overlay(title: &str, groups: &[(&str, &[(&str, &str)])]) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled(format!("  {title}  "), style::title()), Line::raw("")];
    for (name, keys) in groups {
        lines.push(Line::from(vec![Span::raw("  "), Span::styled(name.to_string(), style::heading())]));
        for (key, desc) in keys.iter() {
            lines.push(Line::from(vec![
                Span::raw("    "),
                Span::styled(key.to_string(), style::dim()),
                Span::raw(" "),
                Span::styled(desc.to_string(), style::dim()),
            ]));
        }
        lines.push(Line::raw(""));
    }
    lines.push(Line::styled("  Press ctrl+h or esc to close", style::dim()));
    lines
}

/// The list's help overlay.
pub(crate) fn list_overlay() -> Vec<Line<'static>> {
    overlay("Help", &[("Navigation", NAVIGATION), ("Actions", ACTIONS), ("General", GENERAL)])
}
