//! Help overlays, the list's footer hints and the which-key line.

use crate::chrome::{self, Hint, hint};
use crate::style;
use ratatui::text::{Line, Span};

/// A named group of `key description` pairs.
pub(crate) type Group = (&'static str, &'static [(&'static str, &'static str)]);

/// The list's footer hints.
pub(crate) const LIST_HINTS: &[Hint] = &[
    hint("↑/k", "up", 3),
    hint("↓/j", "down", 3),
    hint("enter", "task info", 1),
    hint("l", "logs", 2),
    hint("n", "new task", 1),
    hint("c", "continue", 2),
    hint("s", "stop", 2),
    hint("q", "quit", 0),
    hint("ctrl+h", "help", 0),
];

/// The list's footer hints while a search is active.
pub(crate) const SEARCH_HINTS: &[Hint] =
    &[hint("n", "next match", 0), hint("N", "prev match", 1), hint("esc", "clear", 0)];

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
    ("space", "fold/unfold"),
    ("za", "toggle fold"),
    ("zo/zc", "open/close fold"),
    ("zO/zC", "open/close subtree"),
    ("zA", "toggle subtree"),
    ("zM", "fold all"),
    ("zR", "unfold all"),
    ("zx", "reset folds"),
    ("zj/zk", "next/prev parent"),
    ("[z", "parent"),
    ("]z", "subtree end"),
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

/// The list's help groups.
pub(crate) const LIST_GROUPS: &[Group] = &[("Navigation", NAVIGATION), ("Actions", ACTIONS), ("General", GENERAL)];

/// The overlay body: each group's heading and keys, a blank line between
/// groups.
fn body(groups: &[Group]) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (i, (name, keys)) in groups.iter().enumerate() {
        if i > 0 {
            lines.push(Line::raw(""));
        }
        lines.push(Line::from(vec![Span::raw("  "), Span::styled(*name, style::heading())]));
        for (key, desc) in keys.iter() {
            lines.push(Line::from(vec![
                Span::raw("    "),
                Span::styled(*key, style::fg()),
                Span::raw(" "),
                Span::styled(*desc, style::subtle()),
            ]));
        }
    }
    lines
}

/// Body lines of an overlay of `groups`.
pub(crate) fn body_len(groups: &[Group]) -> usize {
    body(groups).len()
}

/// Body rows a `height`-line overlay shows when it has to scroll.
pub(crate) fn rows(height: usize) -> usize {
    height.saturating_sub(4)
}

/// A full-screen help overlay never taller than `height`: the header, a
/// blank line, the groups, then the close line. A body that does not fit
/// shows `rows(height)` lines from `top`, with the close line on the last
/// row.
pub(crate) fn overlay(
    header: Line<'static>,
    groups: &[Group],
    top: usize,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let body = body(groups);
    let total = body.len();
    let mut close = vec![
        Span::raw("  "),
        Span::styled("Press ", style::subtle()),
        Span::styled("ctrl+h", style::fg()),
        Span::styled(" or ", style::subtle()),
        Span::styled("esc", style::fg()),
        Span::styled(" to close", style::subtle()),
    ];
    let mut lines = vec![header];
    if height == 0 || total + 4 <= height {
        lines.push(Line::raw(""));
        lines.extend(body);
        lines.push(Line::raw(""));
        lines.push(Line::from(close));
    } else if rows(height) == 0 {
        lines.extend(std::iter::repeat_n(Line::raw(""), height.saturating_sub(2).min(2)));
        if height >= 2 {
            lines.push(Line::from(close));
        }
    } else {
        let rows = rows(height);
        let top = top.min(total.saturating_sub(rows));
        let shown: Vec<Line<'static>> = body.into_iter().skip(top).take(rows).collect();
        let last = top + shown.len();
        close.extend([
            Span::styled(" · ", style::faint()),
            Span::styled("j/k", style::fg()),
            Span::styled(" scroll", style::subtle()),
            Span::styled(" · ", style::faint()),
            Span::styled(format!("{}-{last}/{total}", top + 1), style::subtle()),
        ]);
        lines.push(Line::raw(""));
        lines.extend(shown);
        lines.push(Line::raw(""));
        lines.push(Line::from(close));
    }
    lines.into_iter().map(|l| chrome::fit(l, width)).collect()
}

/// The new first line after a scroll key, or `None` for any other key.
pub(crate) fn scroll(top: usize, key: &str, total: usize, rows: usize) -> Option<usize> {
    let max = total.saturating_sub(rows);
    let half = (rows / 2).max(1);
    let top = top.min(max);
    let next = match key {
        "j" | "down" => top + 1,
        "k" | "up" => top.saturating_sub(1),
        "ctrl+d" | "pgdown" => top + half,
        "ctrl+u" | "pgup" => top.saturating_sub(half),
        _ => return None,
    };
    Some(next.min(max))
}

/// The keys completing a pending chord `prefix`; task info adds `y` and
/// has no `d`.
fn continuations(prefix: &str, task_info: bool) -> Option<&'static [Hint]> {
    const D: &[Hint] = &[hint("d", "delete", 0)];
    const G: &[Hint] = &[hint("g", "top", 0)];
    const O: &[Hint] = &[hint("a", "open step context", 0), hint("w", "open workflow YAML", 0)];
    const E: &[Hint] = &[
        hint("a", "edit step ctx", 0),
        hint("d", "edit desc", 0),
        hint("t", "edit title", 0),
        hint("c", "edit context", 0),
    ];
    const Z: &[Hint] = &[
        hint("a", "toggle", 0),
        hint("o", "open", 0),
        hint("c", "close", 0),
        hint("M", "fold all", 0),
        hint("R", "unfold all", 0),
        hint("x", "reset", 0),
    ];
    const LB: &[Hint] = &[hint("z", "parent", 0)];
    const RB: &[Hint] = &[hint("z", "subtree end", 0)];
    const Y: &[Hint] = &[hint("d", "copy desc", 0), hint("c", "copy context", 0)];
    match (prefix, task_info) {
        ("d", false) => Some(D),
        ("g", _) => Some(G),
        ("o", _) => Some(O),
        ("e", _) => Some(E),
        ("y", true) => Some(Y),
        ("z", false) => Some(Z),
        ("[", false) => Some(LB),
        ("]", false) => Some(RB),
        _ => None,
    }
}

/// The which-key line for a pending chord, such as `d → d delete`.
pub(crate) fn which_key(prefix: &str, task_info: bool, width: usize) -> Option<Line<'static>> {
    let hints = continuations(prefix, task_info)?;
    let lead = vec![Span::styled(prefix.to_owned(), style::accent()), Span::styled(" → ", style::subtle())];
    Some(chrome::footer_with(lead, hints, Vec::new(), width))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    fn header() -> Line<'static> {
        chrome::header("p", &["Help"], Vec::new(), 80)
    }

    #[test]
    fn overlay_fits_every_height() {
        for height in 1..=60 {
            let lines = overlay(header(), LIST_GROUPS, 0, 80, height);
            assert!(lines.len() <= height, "{height}: {}", lines.len());
            assert!(text(&lines)[0].contains("作戦"), "{height}");
            assert!(lines.iter().all(|l| l.width() <= 80));
            if height <= 4 {
                assert!(!text(&lines).iter().any(|l| l.contains("scroll")), "{height}: no rows to scroll");
            }
        }
    }

    #[test]
    fn overlay_scrolls_keeping_header_and_close_line() {
        let lines = text(&overlay(header(), LIST_GROUPS, 0, 80, 24));
        assert_eq!(lines.len(), 24);
        assert!(lines[0].contains("Help"));
        assert!(lines.iter().any(|l| l.contains("Navigation")));
        let total = body_len(LIST_GROUPS);
        assert_eq!(lines[23], format!("  Press ctrl+h or esc to close · j/k scroll · 1-20/{total}"));
        let max = total - rows(24);
        let end = text(&overlay(header(), LIST_GROUPS, usize::MAX, 80, 24));
        assert!(end[0].contains("Help"));
        assert!(end.iter().any(|l| l.contains("General")));
        assert!(end[23].ends_with(&format!("{}-{total}/{total}", max + 1)));
        let fits = text(&overlay(header(), LIST_GROUPS, 0, 80, 80));
        assert_eq!(fits.last().map(String::as_str), Some("  Press ctrl+h or esc to close"));
        assert_eq!(fits.len(), total + 4);
    }

    #[test]
    fn scroll_clamps() {
        assert_eq!(scroll(0, "k", 50, 20), Some(0));
        assert_eq!(scroll(29, "j", 50, 20), Some(30));
        assert_eq!(scroll(30, "j", 50, 20), Some(30));
        assert_eq!(scroll(0, "ctrl+d", 50, 20), Some(10));
        assert_eq!(scroll(0, "x", 50, 20), None);
        assert_eq!(scroll(0, "j", 10, 20), Some(0));
    }

    #[test]
    fn which_key_lines_fit_at_80() {
        for (p, ti) in [("d", false), ("g", false), ("o", true), ("e", true), ("y", true), ("z", false), ("[", false), ("]", false)]
        {
            let line = which_key(p, ti, 200).unwrap_or_default();
            assert!(line.width() <= 80, "{p}");
            assert_eq!(which_key(p, ti, 80), Some(line));
        }
        assert_eq!(which_key("y", false, 80), None);
        assert_eq!(which_key("d", true, 80), None);
        assert_eq!(which_key("z", true, 80), None);
        assert_eq!(which_key("[", true, 80), None);
        assert_eq!(which_key("]", true, 80), None);
        assert_eq!(
            text(&[which_key("z", false, 80).unwrap_or_default()]),
            ["  z → a toggle · o open · c close · M fold all · R unfold all · x reset"]
        );
        assert_eq!(text(&[which_key("d", false, 80).unwrap_or_default()]), ["  d → d delete"]);
    }
}
