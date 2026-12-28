//! Help overlays and the list's footer hints.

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

/// The hints while a search is active, on the list's footer and a help
/// overlay's close line.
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
    ("W", "workflows"),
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
    ("oa", "open step output"),
    ("ow", "open workflow YAML"),
    ("ea", "edit step output"),
    ("ed", "edit desc"),
    ("et", "edit title"),
    ("ec", "edit summary"),
    ("ctrl+r", "refresh"),
];

const VISUAL: &[(&str, &str)] = &[
    ("V", "visual mode"),
    ("esc", "leave visual mode"),
    ("d/dd", "delete selected"),
    ("s", "stop selected"),
    ("r", "retry selected"),
    ("M", "retry merge selected"),
    ("R", "revert selected"),
    ("p", "set priority of selected"),
];

/// The footer hints in visual mode.
pub(crate) const VISUAL_HINTS: &[Hint] = &[
    hint("d", "delete", 1),
    hint("s", "stop", 1),
    hint("r", "retry", 2),
    hint("M", "retry merge", 2),
    hint("R", "revert", 2),
    hint("p", "priority", 1),
    hint("esc", "cancel", 0),
];

const GENERAL: &[(&str, &str)] = &[("esc", "back"), ("q", "quit"), ("ctrl+h", "help")];

/// The list's help groups.
pub(crate) const LIST_GROUPS: &[Group] =
    &[("Navigation", NAVIGATION), ("Actions", ACTIONS), ("Visual mode", VISUAL), ("General", GENERAL)];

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

/// Indices of the body lines of `groups` whose text contains `query`,
/// ignoring case.
pub(crate) fn matches(groups: &[Group], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return Vec::new();
    }
    let query = query.to_lowercase();
    body(groups)
        .iter()
        .enumerate()
        .filter(|(_, l)| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().to_lowercase().contains(&query))
        .map(|(i, _)| i)
        .collect()
}

/// A search with at least one match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) query: String,
    pub(crate) forward: bool,
    pub(crate) matches: Vec<usize>,
    pub(crate) current: usize,
}

impl Found {
    /// Searches `groups` for `query` from body line `top`: forward to the
    /// first match at or after it, backward to the last at or before it,
    /// wrapping round. `None` when nothing matches.
    pub(crate) fn new(groups: &[Group], query: String, forward: bool, top: usize) -> Option<Self> {
        let matches = matches(groups, &query);
        let last = matches.len().checked_sub(1)?;
        let current = if forward {
            matches.iter().position(|&m| m >= top).unwrap_or(0)
        } else {
            matches.iter().rposition(|&m| m <= top).unwrap_or(last)
        };
        Some(Self { query, forward, matches, current })
    }

    /// Moves to the next match in the search's direction, or the previous
    /// one when `next` is false, wrapping round.
    pub(crate) fn step(&mut self, next: bool) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        self.current = if next == self.forward { (self.current + 1) % n } else { (self.current + n - 1) % n };
    }

    /// The first body line that puts the current match on the top body
    /// row, clamped to the last scroll position.
    pub(crate) fn top(&self, total: usize, rows: usize) -> usize {
        self.matches.get(self.current).copied().unwrap_or(0).min(total.saturating_sub(rows))
    }
}

/// An overlay's search: the open prompt's text and direction, and the
/// active search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Search {
    pub(crate) prompt: Option<(String, bool)>,
    pub(crate) found: Option<Found>,
}

impl Search {
    /// The close line while the prompt is open or a search is active.
    fn close_line(&self, width: usize) -> Option<Line<'static>> {
        let slash = |forward: bool| if forward { '/' } else { '?' };
        if let Some((input, forward)) = &self.prompt {
            return Some(Line::from(vec![
                Span::raw("  "),
                Span::styled(format!("{}{input}█", slash(*forward)), style::fg()),
            ]));
        }
        let f = self.found.as_ref()?;
        let lead = vec![
            Span::styled(format!("{}{}", slash(f.forward), f.query), style::fg()),
            Span::styled(format!(" [{}/{}]", f.current + 1, f.matches.len()), style::subtle()),
            Span::raw("  "),
        ];
        Some(chrome::footer_with(lead, SEARCH_HINTS, Vec::new(), width))
    }

    /// `body` with matching lines underlined and the current one selected.
    fn highlight(&self, body: &mut [Line<'static>]) {
        let Some(f) = &self.found else { return };
        for (i, &m) in f.matches.iter().enumerate() {
            let patch = if i == f.current { style::selected() } else { style::search_match() };
            if let Some(line) = body.get_mut(m) {
                for span in &mut line.spans {
                    span.style = span.style.patch(patch);
                }
            }
        }
    }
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
/// row. While `search` has an open prompt or an active search, the close
/// line shows it instead.
pub(crate) fn overlay(
    header: Line<'static>,
    groups: &[Group],
    top: usize,
    search: &Search,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let mut body = body(groups);
    search.highlight(&mut body);
    let total = body.len();
    let searching = search.close_line(width);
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
        lines.push(searching.unwrap_or_else(|| Line::from(close)));
    } else if rows(height) == 0 {
        lines.extend(std::iter::repeat_n(Line::raw(""), height.saturating_sub(2).min(2)));
        if height >= 2 {
            lines.push(searching.unwrap_or_else(|| Line::from(close)));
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
        lines.push(searching.unwrap_or_else(|| Line::from(close)));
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
            let lines = overlay(header(), LIST_GROUPS, 0, &Search::default(), 80, height);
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
        let lines = text(&overlay(header(), LIST_GROUPS, 0, &Search::default(), 80, 24));
        assert_eq!(lines.len(), 24);
        assert!(lines[0].contains("Help"));
        assert!(lines.iter().any(|l| l.contains("Navigation")));
        let total = body_len(LIST_GROUPS);
        assert_eq!(lines[23], format!("  Press ctrl+h or esc to close · j/k scroll · 1-20/{total}"));
        let max = total - rows(24);
        let end = text(&overlay(header(), LIST_GROUPS, usize::MAX, &Search::default(), 80, 24));
        assert!(end[0].contains("Help"));
        assert!(end.iter().any(|l| l.contains("General")));
        assert!(end[23].ends_with(&format!("{}-{total}/{total}", max + 1)));
        let fits = text(&overlay(header(), LIST_GROUPS, 0, &Search::default(), 80, 80));
        assert_eq!(fits.last().map(String::as_str), Some("  Press ctrl+h or esc to close"));
        assert_eq!(fits.len(), total + 4);
    }

    fn found(query: &str, forward: bool, top: usize) -> Found {
        Found::new(LIST_GROUPS, query.to_owned(), forward, top).unwrap_or_else(|| panic!("no match for {query}"))
    }

    #[test]
    fn matches_ignore_case_in_headings_keys_and_descriptions() {
        let lines = text(&body(LIST_GROUPS));
        let at = |q: &str| matches(LIST_GROUPS, q).iter().map(|&i| lines[i].clone()).collect::<Vec<_>>();
        assert_eq!(at("navigation"), ["  Navigation"]);
        assert_eq!(at("UNFOLD"), ["    space fold/unfold", "    zR unfold all"]);
        assert_eq!(at("ctrl+r"), ["    ctrl+r refresh"]);
        assert!(matches(LIST_GROUPS, "").is_empty());
        assert!(matches(LIST_GROUPS, "no such text").is_empty());
        assert!(Found::new(LIST_GROUPS, "no such text".into(), true, 0).is_none());
    }

    #[test]
    fn found_starts_from_top_and_wraps() {
        let all = matches(LIST_GROUPS, "fold");
        let (first, last) = (all[0], all[all.len() - 1]);
        assert_eq!(found("fold", true, 0).current, 0);
        assert_eq!(found("fold", true, first + 1).current, 1);
        assert_eq!(found("fold", true, last + 1).current, 0, "forward wraps to the first");
        assert_eq!(found("fold", false, 0).current, all.len() - 1, "backward wraps to the last");
        assert_eq!(found("fold", false, first).current, 0);
        let mut f = found("fold", true, 0);
        f.step(false);
        assert_eq!(f.current, all.len() - 1);
        f.step(true);
        assert_eq!(f.current, 0);
        let mut b = found("fold", false, 0);
        b.step(true);
        assert_eq!(b.current, all.len() - 2, "n follows a backward search's direction");
        let total = body_len(LIST_GROUPS);
        assert_eq!(found("fold", true, 0).top(total, 20), first);
        assert_eq!(found("refresh", true, 0).top(total, 20), total - 20, "clamped to the last scroll position");
        assert_eq!(found("refresh", true, 0).top(total, total + 5), 0, "nothing scrolls when it fits");
    }

    #[test]
    fn overlay_shows_the_search() {
        let f = found("unfold", true, 0);
        let active = Search { prompt: None, found: Some(f.clone()) };
        let lines = overlay(header(), LIST_GROUPS, f.top(body_len(LIST_GROUPS), rows(24)), &active, 80, 24);
        let t = text(&lines);
        assert_eq!(t[23], "  /unfold [1/2]  n next match · N prev match · esc clear");
        assert_eq!(t[2], "    space fold/unfold", "the first match is on the top body row");
        assert!(lines[2].spans.iter().skip(1).all(|s| s.style == s.style.patch(style::selected())));
        let other = lines.iter().find(|l| text(std::slice::from_ref(*l))[0] == "    zR unfold all");
        assert!(other.is_some_and(|l| l.spans.iter().all(|s| s.style == s.style.patch(style::search_match()))));
        let plain = overlay(header(), LIST_GROUPS, f.top(body_len(LIST_GROUPS), rows(24)), &Search::default(), 80, 24);
        let unmatched = |ls: &[Line<'static>]| ls.iter().find(|l| text(std::slice::from_ref(*l))[0] == "    za toggle fold").cloned();
        assert!(unmatched(&lines).is_some());
        assert_eq!(unmatched(&lines), unmatched(&plain), "a line that does not match keeps its style");
        let prompt = Search { prompt: Some(("unf".into(), false)), found: Some(f) };
        assert_eq!(text(&overlay(header(), LIST_GROUPS, 0, &prompt, 80, 24))[23], "  ?unf█");
        let fits = text(&overlay(header(), LIST_GROUPS, 0, &active, 80, 80));
        assert_eq!(fits.last().map(String::as_str), Some("  /unfold [1/2]  n next match · N prev match · esc clear"));
    }

    #[test]
    fn overlay_with_search_fits_every_height() {
        let wide = "日本語🚀".repeat(30);
        let searches = [
            Search { prompt: Some((wide.clone(), true)), found: None },
            Search { prompt: None, found: Some(Found { query: wide, forward: false, matches: vec![0, 3], current: 1 }) },
            Search { prompt: None, found: Some(found("fold", true, 0)) },
        ];
        for search in &searches {
            for height in 1..=60 {
                let lines = overlay(header(), LIST_GROUPS, 5, search, 80, height);
                assert!(lines.len() <= height, "{height}: {}", lines.len());
                assert!(lines.iter().all(|l| l.width() <= 80), "{height}");
            }
        }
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
}
