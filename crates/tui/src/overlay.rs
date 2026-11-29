//! Popovers drawn over a screen's lines: the backdrop is dimmed, then a
//! rounded box is spliced in at display-width columns, so wide glyphs under
//! the box edges are cut to spaces instead of shifting the borders.

use crate::chrome::char_width;
use crate::style;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// Where a popover sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Anchor {
    /// Centred in the screen.
    Centre,
    /// Its top-left corner at a row and column, moved up or left as far as
    /// it must to stay on screen.
    At { row: usize, col: usize },
}

/// Every span restyled to `faint`, so the popover stands out; in mono
/// `faint` is the DIM modifier and the text stays.
pub(crate) fn dim(lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .map(|l| Line::from(l.spans.into_iter().map(|s| Span::styled(s.content, style::faint())).collect::<Vec<_>>()))
        .collect()
}

/// `line` cut or padded with spaces to exactly `width` columns.
pub(crate) fn pad(line: Line<'static>, width: usize) -> Line<'static> {
    let (mut left, _) = split(line, width);
    let w = left.width();
    if w < width {
        left.spans.push(Span::raw(" ".repeat(width - w)));
    }
    left
}

/// The columns before `col` and the rest. A wide glyph across `col` becomes
/// spaces on both sides.
fn split(line: Line<'static>, col: usize) -> (Line<'static>, Line<'static>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut at = 0;
    for span in line.spans {
        let style = span.style.patch(line.style);
        let (mut l, mut r) = (String::new(), String::new());
        for c in span.content.chars() {
            let w = char_width(c);
            if at >= col {
                r.push(c);
            } else if at + w <= col {
                l.push(c);
            } else {
                l.push_str(&" ".repeat(col - at));
                r.push_str(&" ".repeat(at + w - col));
            }
            at += w;
        }
        if !l.is_empty() {
            left.push(Span::styled(l, style));
        }
        if !r.is_empty() {
            right.push(Span::styled(r, style));
        }
    }
    (Line::from(left), Line::from(right))
}

/// `line` without its first `col` columns.
fn skip(line: Line<'static>, col: usize) -> Line<'static> {
    split(line, col).1
}

/// A rounded box `inner + 4` columns wide around `content`, each line cut
/// or padded to `inner` columns, with `title` in the top border.
pub(crate) fn boxed(title: &str, content: Vec<Line<'static>>, inner: usize, border: Style) -> Vec<Line<'static>> {
    let total = inner + 2;
    let label = if title.is_empty() { String::new() } else { format!(" {title} ") };
    let label_w = Line::raw(label.as_str()).width().min(total.saturating_sub(1));
    let label = pad(Line::raw(label), label_w);
    let mut top = vec![Span::styled("╭─", border)];
    top.extend(label.spans.into_iter().map(|s| Span::styled(s.content, border.add_modifier(ratatui::style::Modifier::BOLD))));
    top.push(Span::styled(format!("{}╮", "─".repeat(total.saturating_sub(1 + label_w))), border));
    let mut out = vec![Line::from(top)];
    for line in content {
        let mut spans = vec![Span::styled("│", border), Span::raw(" ")];
        spans.extend(pad(line, inner).spans);
        spans.push(Span::raw(" "));
        spans.push(Span::styled("│", border));
        out.push(Line::from(spans));
    }
    out.push(Line::styled(format!("╰{}╯", "─".repeat(total)), border));
    out
}

/// `base` with `popover` drawn over it at `anchor` on a `width` x `height`
/// screen; a too-short base is padded with blank lines.
pub(crate) fn splice(
    mut base: Vec<Line<'static>>,
    popover: &[Line<'static>],
    anchor: Anchor,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let box_w = popover.iter().map(Line::width).max().unwrap_or(0);
    let box_h = popover.len();
    let (row, col) = match anchor {
        Anchor::Centre => (height.saturating_sub(box_h) / 2, width.saturating_sub(box_w) / 2),
        Anchor::At { row, col } => (row.min(height.saturating_sub(box_h)), col.min(width.saturating_sub(box_w))),
    };
    if base.len() < row + box_h {
        base.resize(row + box_h, Line::raw(""));
    }
    for (i, top) in popover.iter().enumerate() {
        let Some(line) = base.get_mut(row + i) else { continue };
        let old = std::mem::take(line);
        let mut spans = pad(old.clone(), col).spans;
        spans.extend(top.spans.iter().cloned());
        let rest = skip(old, col + box_w);
        spans.extend(rest.spans);
        *line = crate::chrome::clip(Line::from(spans), width);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn boxes_have_aligned_borders() {
        let b = boxed("Pick", vec![Line::raw("a"), Line::raw("x".repeat(30))], 10, Style::new());
        let widths: Vec<usize> = b.iter().map(Line::width).collect();
        assert_eq!(widths, vec![14; 4], "{:?}", b.iter().map(text).collect::<Vec<_>>());
        assert_eq!(text(&b[0]), "╭─ Pick ─────╮");
        assert_eq!(text(&b[3]), "╰────────────╯");
    }

    #[test]
    fn splice_cuts_wide_glyphs_at_both_edges() {
        let base = vec![Line::raw("作戦作戦作戦作戦"), Line::raw("ab")];
        let pop = boxed("", vec![Line::raw("zz")], 2, Style::new());
        // Columns 3..9 straddle the second and fifth glyphs.
        let out = splice(base, &pop, Anchor::At { row: 0, col: 3 }, 16, 3);
        assert_eq!(text(&out[0]), "作 ╭────╮ 戦作戦");
        assert_eq!(text(&out[1]), "ab │ zz │");
        assert_eq!(text(&out[2]), "   ╰────╯");
        for line in &out {
            let edges = crate::chrome::edges(line);
            assert!(edges.is_empty() || edges == vec![3, 8], "{:?} {edges:?}", text(line));
        }
    }

    #[test]
    fn splice_keeps_the_box_on_screen() {
        let pop = boxed("t", vec![Line::raw("row"); 3], 5, Style::new());
        let out = splice(vec![Line::raw("x"); 4], &pop, Anchor::At { row: 3, col: 70 }, 20, 6);
        assert_eq!(out.len(), 6);
        assert!(text(&out[1]).starts_with("x") && text(&out[1]).contains("╭─ t"));
        assert!(out.iter().all(|l| l.width() <= 20));
        let centred = splice(Vec::new(), &pop, Anchor::Centre, 20, 9);
        assert!(text(&centred[2]).starts_with("     ╭─ t"), "{:?}", text(&centred[2]));
    }

    #[test]
    fn dim_restyles_every_span() {
        let out = dim(vec![Line::from(vec![Span::styled("a", style::danger()), Span::raw("b")])]);
        assert!(out[0].spans.iter().all(|s| s.style == style::faint()));
        assert_eq!(text(&out[0]), "ab");
    }
}
