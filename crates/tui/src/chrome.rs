//! The chrome every screen shares: the header line, the width-fitting
//! footer of key hints, the confirmation line and bottom pinning. Widths
//! are display widths.

use crate::style;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// One footer hint; tier 0 is kept longest when the footer must shrink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hint {
    pub(crate) key: &'static str,
    pub(crate) desc: &'static str,
    pub(crate) tier: u8,
}

pub(crate) const fn hint(key: &'static str, desc: &'static str, tier: u8) -> Hint {
    Hint { key, desc, tier }
}

const SEP: &str = " · ";

fn span_width(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum()
}

pub(crate) fn char_width(c: char) -> usize {
    Span::raw(c.to_string()).width()
}

/// Display columns of `s`.
pub(crate) fn str_width(s: &str) -> usize {
    Span::raw(s).width()
}

/// `spans` cut to at most `width` columns, ending in `…` when cut and
/// `ellipsis` is set.
fn truncate_spans(spans: Vec<Span<'static>>, width: usize, ellipsis: bool) -> Vec<Span<'static>> {
    if span_width(&spans) <= width {
        return spans;
    }
    let budget = if ellipsis { width.saturating_sub(1) } else { width };
    let mut left = budget;
    let mut out = Vec::new();
    let mut last_style = None;
    for span in spans {
        let mut cut = String::new();
        let mut full = true;
        for c in span.content.chars() {
            let w = char_width(c);
            if w > left {
                full = false;
                break;
            }
            left -= w;
            cut.push(c);
        }
        last_style = Some(span.style);
        if !cut.is_empty() {
            out.push(Span::styled(cut, span.style));
        }
        if !full {
            break;
        }
    }
    if ellipsis && width > 0 {
        out.push(Span::styled("…", last_style.unwrap_or_default()));
    }
    out
}

/// `line` cut to `width` columns with a trailing `…`; width 0 leaves it
/// as is.
pub(crate) fn fit(line: Line<'static>, width: usize) -> Line<'static> {
    if width == 0 || line.width() <= width {
        return line;
    }
    let style = line.style;
    Line::from(truncate_spans(line.spans, width, true)).style(style)
}

/// `line` cut to `width` columns, as the terminal would clip it; width 0
/// leaves it as is.
pub(crate) fn clip(line: Line<'static>, width: usize) -> Line<'static> {
    if width == 0 || line.width() <= width {
        return line;
    }
    let style = line.style;
    Line::from(truncate_spans(line.spans, width, false)).style(style)
}

/// Columns of the box-drawing corners and sides in `line`.
#[cfg(test)]
pub(crate) fn edges(line: &Line) -> Vec<usize> {
    let mut col = 0;
    let mut out = Vec::new();
    for c in line.spans.iter().flat_map(|s| s.content.chars()) {
        if matches!(c, '│' | '╭' | '╮' | '╰' | '╯') {
            out.push(col);
        }
        col += char_width(c);
    }
    out
}

/// Every bordered row's edges within its box line up with the top border
/// before it, and every box drawn anywhere on a line (a popover) keeps both
/// sides in the columns of its corners down to its bottom.
#[cfg(test)]
pub(crate) fn assert_borders_align(lines: &[Line], what: &str) {
    let mut corners: Vec<usize> = Vec::new();
    for line in lines {
        let t: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        let edge = t.trim_start();
        if edge.starts_with('╭') {
            corners = edges(line);
        } else if corners.is_empty() {
            continue;
        } else if edge.starts_with('│') || edge.starts_with('╰') {
            let (lo, hi) = (corners.iter().min().copied().unwrap_or(0), corners.iter().max().copied().unwrap_or(0));
            for col in edges(line).into_iter().filter(|c| (lo..=hi).contains(c)) {
                assert!(corners.contains(&col), "{what}: edge at {col} not under {corners:?}: {t:?}");
            }
            if edge.starts_with('╰') {
                corners.clear();
            }
        }
    }
    assert_boxes_closed(lines, what);
}

/// The cell at each display column of `line`; a wide glyph's second column
/// is `None`.
#[cfg(test)]
fn cells(line: &Line) -> Vec<Option<char>> {
    let mut out = Vec::new();
    for c in line.spans.iter().flat_map(|s| s.content.chars()) {
        out.push(Some(c));
        for _ in 1..char_width(c) {
            out.push(None);
        }
    }
    out
}

/// Each `╭…╮` pair opens a box whose rows below hold `│` (or `╰`/`╯` on the
/// last row) at both corner columns until the box closes or the screen ends.
#[cfg(test)]
fn assert_boxes_closed(lines: &[Line], what: &str) {
    let grid: Vec<Vec<Option<char>>> = lines.iter().map(cells).collect();
    for (r, row) in grid.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            if *cell != Some('╭') {
                continue;
            }
            let Some(d) = (c + 1..row.len()).find(|&i| row.get(i) == Some(&Some('╮'))) else { continue };
            if row.get(c + 1..d).is_some_and(|mid| mid.iter().any(|x| matches!(x, Some('╭' | '╮')))) {
                continue;
            }
            for below in grid.iter().skip(r + 1) {
                let (left, right) = (below.get(c).copied().flatten(), below.get(d).copied().flatten());
                if left == Some('╰') {
                    assert_eq!(right, Some('╯'), "{what}: box at {c}..{d} closes unaligned");
                    break;
                }
                let t: String = below.iter().flatten().collect();
                assert!(
                    left == Some('│') && right == Some('│'),
                    "{what}: box at {c}..{d} has {left:?}/{right:?}: {t:?}"
                );
            }
        }
    }
}

/// The header: `作戦`, the breadcrumb (`scope › crumb › …`), a rule to the
/// right edge, then `right`. With a width it is exactly that wide: the
/// rule shrinks first, then `right` is dropped whole, then the breadcrumb
/// is cut.
pub(crate) fn header(scope: &str, crumbs: &[&str], right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let title = vec![Span::raw("  "), Span::styled(style::APP_TITLE, style::accent().add_modifier(Modifier::BOLD)), Span::raw("  ")];
    let crumb: String = std::iter::once(scope)
        .chain(crumbs.iter().copied())
        .filter(|c| !c.is_empty())
        .collect::<Vec<_>>()
        .join(" › ");
    let mut right_spans = Vec::new();
    if !right.is_empty() {
        right_spans.push(Span::raw(" "));
        right_spans.extend(right);
    }
    if width == 0 {
        let mut spans = title;
        spans.push(Span::styled(crumb, style::subtle()));
        spans.extend(right_spans);
        return Line::from(spans);
    }
    let title_w = span_width(&title);
    if title_w + span_width(&right_spans) > width {
        right_spans.clear();
    }
    if title_w >= width {
        return Line::from(truncate_spans(title, width, false));
    }
    let mut avail = width - title_w - span_width(&right_spans);
    let crumb_w = Span::raw(crumb.as_str()).width();
    if !right_spans.is_empty() && crumb_w >= avail {
        right_spans.clear();
        avail = width - title_w;
    }
    let mut spans = title;
    if crumb_w < avail {
        spans.push(Span::styled(crumb, style::subtle()));
        spans.push(Span::raw(" "));
        let fill = avail - crumb_w - 1;
        if fill > 0 {
            spans.push(Span::styled("─".repeat(fill), style::faint()));
        }
    } else {
        spans.extend(truncate_spans(vec![Span::styled(crumb, style::subtle())], avail, true));
        let short = avail - span_width(spans.get(3..).unwrap_or_default());
        if short > 0 {
            spans.push(Span::raw(" ".repeat(short)));
        }
    }
    spans.extend(right_spans);
    Line::from(spans)
}

/// `key desc · key desc` spans.
pub(crate) fn key_hints(pairs: &[(&str, &str)]) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (i, (key, desc)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(SEP, style::faint()));
        }
        spans.push(Span::styled(key.to_string(), style::fg()));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(desc.to_string(), style::subtle()));
    }
    spans
}

/// The footer's left margin, its first span.
const MARGIN: &str = "  ";

/// The footer of `hints`, fitted to `width`.
pub(crate) fn footer(hints: &[Hint], width: usize) -> Line<'static> {
    footer_with(Vec::new(), hints, Vec::new(), width)
}

/// `lead`, then `hints`, then `trail`. While the line is wider than
/// `width`, the highest-tier hint, rightmost among ties, is dropped; the
/// order never changes. Without hints left the line is cut. Width 0 keeps
/// every hint.
pub(crate) fn footer_with(
    lead: Vec<Span<'static>>,
    hints: &[Hint],
    trail: Vec<Span<'static>>,
    width: usize,
) -> Line<'static> {
    if width == 0 {
        return footer_line(&lead, hints, &trail);
    }
    let mut kept: Vec<Hint> = hints.to_vec();
    loop {
        let line = footer_line(&lead, &kept, &trail);
        if line.width() <= width {
            return line;
        }
        let Some(drop) = kept
            .iter()
            .enumerate()
            .max_by_key(|(i, h)| (h.tier, *i))
            .map(|(i, _)| i)
        else {
            return Line::from(truncate_spans(line.spans, width, false));
        };
        kept.remove(drop);
    }
}

/// `hints` alone, without the footer's margin, trimmed by tier to `width`
/// as [`footer_with`] trims; width 0 keeps every hint.
pub(crate) fn hints_line(hints: &[Hint], width: usize) -> Line<'static> {
    let line = footer(hints, if width == 0 { 0 } else { width + MARGIN.len() });
    Line::from(line.spans.into_iter().skip(1).collect::<Vec<_>>())
}

fn footer_line(lead: &[Span<'static>], hints: &[Hint], trail: &[Span<'static>]) -> Line<'static> {
    let mut spans = vec![Span::raw(MARGIN)];
    spans.extend(lead.iter().cloned());
    let pairs: Vec<(&str, &str)> = hints.iter().map(|h| (h.key, h.desc)).collect();
    spans.extend(key_hints(&pairs));
    if !trail.is_empty() {
        if !hints.is_empty() {
            spans.push(Span::styled(SEP, style::faint()));
        }
        spans.extend(trail.iter().cloned());
    }
    Line::from(spans)
}

/// A prompt's verb: danger for the destructive actions.
fn verb_style(action: &str) -> Style {
    if matches!(action, "delete" | "revert" | "stop") { style::danger() } else { style::strong() }
}

/// `  Delete #4 "fix auth"?  y yes · n no`. Destructive verbs are in
/// `danger`; a long title is cut to fit `width`.
pub(crate) fn confirm(action: &str, id: i64, title: &str, width: usize) -> Line<'static> {
    let lead = vec![
        Span::raw("  "),
        Span::styled(capitalize(action), verb_style(action)),
        Span::styled(format!(" #{id}"), style::fg()),
    ];
    prompt(lead, title, Vec::new(), &[("y", "yes"), ("n", "no")], width)
}

/// `  Stop 3 tasks?  y yes · n no`, the prompt of a visual mode batch.
pub(crate) fn confirm_bulk(action: &str, count: usize, width: usize) -> Line<'static> {
    let noun = if count == 1 { "task" } else { "tasks" };
    let lead = vec![
        Span::raw("  "),
        Span::styled(capitalize(action), verb_style(action)),
        Span::styled(format!(" {count} {noun}"), style::fg()),
    ];
    prompt(lead, "", Vec::new(), &[("y", "yes"), ("n", "no")], width)
}

/// `  Create task from "pinned" (all fields pinned)?  y yes · n no · e edit`;
/// a long workflow name is cut to fit `width`.
pub(crate) fn confirm_pinned(workflow: &str, width: usize) -> Line<'static> {
    let lead = vec![Span::raw("  "), Span::styled("Create task", style::strong()), Span::styled(" from", style::fg())];
    let after = vec![Span::styled(" (all fields pinned)", style::fg())];
    prompt(lead, workflow, after, &[("y", "yes"), ("n", "no"), ("e", "edit")], width)
}

/// `  Edit "rules.md" (global, affects every project)?  y yes · n no`.
pub(crate) fn confirm_global_file(name: &str, width: usize) -> Line<'static> {
    let lead = vec![Span::raw("  "), Span::styled("Edit", style::strong())];
    let after = vec![Span::styled(" (global, affects every project)", style::fg())];
    prompt(lead, name, after, &[("y", "yes"), ("n", "no")], width)
}

/// `lead "title"after?  hints`, the title cut so the line fits `width`;
/// an empty title is left out.
fn prompt(
    mut spans: Vec<Span<'static>>,
    title: &str,
    after: Vec<Span<'static>>,
    hints: &[(&str, &str)],
    width: usize,
) -> Line<'static> {
    let mut tail = after;
    tail.extend([Span::styled("?", style::fg()), Span::raw("  ")]);
    tail.extend(key_hints(hints));
    if !title.is_empty() {
        let fixed = span_width(&spans) + span_width(&tail) + 3;
        let room = if width == 0 { usize::MAX } else { width.saturating_sub(fixed) };
        if room > 0 {
            let cut = truncate_spans(vec![Span::raw(title.to_owned())], room, true);
            let text: String = cut.iter().map(|s| s.content.as_ref()).collect();
            spans.push(Span::styled(format!(" \"{text}\""), style::fg()));
        }
    }
    spans.extend(tail);
    let line = Line::from(spans);
    if width == 0 { line } else { Line::from(truncate_spans(line.spans, width, false)) }
}

/// `s` with its first character upper-cased.
pub(crate) fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `body` padded so `bottom` sits on the last rows of a `height`-line
/// screen. A body too tall loses its last lines, so the header stays.
pub(crate) fn pin_bottom(mut body: Vec<Line<'static>>, mut bottom: Vec<Line<'static>>, height: usize) -> Vec<Line<'static>> {
    if height == 0 {
        body.extend(bottom);
        return body;
    }
    if bottom.len() > height {
        bottom.drain(..bottom.len() - height);
    }
    let room = height - bottom.len();
    body.truncate(room);
    if !bottom.is_empty() {
        body.extend(std::iter::repeat_n(Line::raw(""), room - body.len()));
        body.extend(bottom);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    const HINTS: &[Hint] = &[
        hint("↑/k", "up", 3),
        hint("↓/j", "down", 3),
        hint("enter", "task info", 1),
        hint("l", "logs", 2),
        hint("q", "quit", 0),
        hint("ctrl+h", "help", 0),
    ];

    #[test]
    fn header_is_exactly_the_width() {
        let long = "a-very-long-project-name-that-goes-on-and-on-and-on-forever-and-ever-more-yes";
        for width in [20, 80, 120] {
            for crumbs in [&[][..], &["Task Info"][..], &["New Task (blocks #12 a long title here)"][..]] {
                let h = header(long, crumbs, vec![Span::raw("⟳")], width);
                assert_eq!(h.width(), width, "{width}: {:?}", text(&h));
                assert!(text(&h).contains(style::APP_TITLE));
                let h = header("p", crumbs, Vec::new(), width);
                assert_eq!(h.width(), width, "{width}: {:?}", text(&h));
            }
        }
        for width in 1..=40 {
            assert!(header(long, &["x"], vec![Span::raw("⟳")], width).width() <= width);
        }
        let h = header("myproj", &["Task Info"], Vec::new(), 40);
        assert!(text(&h).starts_with("  作戦  myproj › Task Info ─"), "{:?}", text(&h));
    }

    #[test]
    fn header_drops_right_before_cutting_the_scope() {
        let right = || vec![Span::raw("2/3 workers")];
        let wide = text(&header("myproj", &[], right(), 80));
        assert!(wide.ends_with("─ 2/3 workers"), "{wide:?}");
        assert_eq!(header("myproj", &[], right(), 80).width(), 80);
        for width in [15, 20, 26] {
            let h = header("myproj", &[], right(), width);
            assert_eq!(h.width(), width, "{width}: {:?}", text(&h));
            assert!(!text(&h).contains("workers"), "{width}: {:?}", text(&h));
            assert!(text(&h).contains("myproj"), "{width}: {:?}", text(&h));
        }
        let h = header("myproj", &[], right(), 27);
        assert!(text(&h).ends_with("myproj  2/3 workers"), "{:?}", text(&h));
        let h = header("myproj", &[], right(), 12);
        assert_eq!(h.width(), 12);
        assert!(text(&h).contains('…') && !text(&h).contains("workers"), "{:?}", text(&h));
    }

    #[test]
    fn header_title_is_bold_accent() {
        let h = header("p", &[], Vec::new(), 80);
        let title = h.spans.iter().find(|s| s.content == style::APP_TITLE).expect("title span");
        assert_eq!(title.style, style::accent().add_modifier(Modifier::BOLD));
    }

    #[test]
    fn header_has_no_background() {
        let h = header("p", &["Help"], vec![Span::styled("⟳", style::subtle())], 80);
        assert!(h.spans.iter().all(|s| s.style.bg.is_none()));
        assert!(h.style.bg.is_none());
    }

    #[test]
    fn footer_drops_highest_tier_rightmost_first() {
        let full = footer(HINTS, 200);
        assert_eq!(text(&full), "  ↑/k up · ↓/j down · enter task info · l logs · q quit · ctrl+h help");
        let w = full.width() - 1;
        assert_eq!(text(&footer(HINTS, w)), "  ↑/k up · enter task info · l logs · q quit · ctrl+h help");
        assert_eq!(text(&footer(HINTS, 30)), "  q quit · ctrl+h help");
        for width in 1..=200 {
            assert!(footer(HINTS, width).width() <= width, "{width}");
        }
        assert_eq!(footer(HINTS, 0), full, "width 0 is unbounded");
    }

    #[test]
    fn footer_styles_keys_and_descriptions() {
        let f = footer(&HINTS[4..5], 80);
        let style_of = |c: &str| f.spans.iter().find(|s| s.content == c).map(|s| s.style);
        assert_eq!(style_of("q"), Some(style::fg()));
        assert_eq!(style_of("quit"), Some(style::subtle()));
    }

    #[test]
    fn confirm_verbs_and_fitting() {
        let verb = |action: &str| confirm(action, 4, "t", 80).spans.get(1).map(|s| s.style);
        for action in ["delete", "revert", "stop"] {
            assert_eq!(verb(action), Some(style::danger()), "{action}");
        }
        for action in ["retry merge", "continue", "advance", "finalize"] {
            assert_eq!(verb(action), Some(style::strong()), "{action}");
        }
        assert_eq!(text(&confirm("delete", 4, "fix auth", 80)), "  Delete #4 \"fix auth\"?  y yes · n no");
        assert_eq!(text(&confirm("retry merge", 4, "", 80)), "  Retry merge #4?  y yes · n no");
        let long = confirm("delete", 4, &"x".repeat(200), 80);
        assert!(long.width() <= 80);
        assert!(text(&long).ends_with("…\"?  y yes · n no"), "{:?}", text(&long));
    }

    #[test]
    fn confirm_pinned_names_the_workflow_and_fits() {
        let line = confirm_pinned("pinned", 80);
        assert_eq!(text(&line), "  Create task from \"pinned\" (all fields pinned)?  y yes · n no · e edit");
        assert_eq!(line.spans.get(1).map(|s| s.style), Some(style::strong()));
        let long = confirm_pinned(&"w".repeat(200), 80);
        assert_eq!(long.width(), 80);
        assert!(text(&long).ends_with("…\" (all fields pinned)?  y yes · n no · e edit"), "{:?}", text(&long));
    }

    #[test]
    fn pin_bottom_keeps_the_header() {
        let body: Vec<Line> = (0..10).map(|i| Line::raw(i.to_string())).collect();
        let out = pin_bottom(body.clone(), vec![Line::raw("b")], 5);
        assert_eq!(out.iter().map(text).collect::<Vec<_>>(), ["0", "1", "2", "3", "b"]);
        let out = pin_bottom(body[..2].to_vec(), vec![Line::raw("b")], 5);
        assert_eq!(out.iter().map(text).collect::<Vec<_>>(), ["0", "1", "", "", "b"]);
    }
}
