//! Word wrap for viewer bodies: lines break at spaces, and a word wider
//! than the width is cut. Leading indentation is kept. Width is counted in
//! display columns.

use crate::chrome::{char_width, str_width};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        wrap_line(line.trim_end_matches('\r'), width, &mut out);
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut Vec<String>) {
    let mut cur = String::new();
    let mut len = 0usize;
    let mut first = true;
    for word in line.split(' ') {
        let wlen = str_width(word);
        let need = if first { wlen } else { len + 1 + wlen };
        if need <= width {
            if !first {
                cur.push(' ');
            }
            cur.push_str(word);
            len = need;
            first = false;
            continue;
        }
        if !first {
            out.push(std::mem::take(&mut cur));
        }
        len = 0;
        for c in word.chars() {
            let w = char_width(c);
            // A glyph wider than the whole width still takes its own row.
            if len > 0 && len + w > width {
                out.push(std::mem::take(&mut cur));
                len = 0;
            }
            cur.push(c);
            len += w;
        }
        first = false;
    }
    out.push(cur);
}

/// One grapheme of styled text. Glyphs joined or widened by a following
/// character count once, as the terminal draws them.
#[derive(Clone)]
struct Cell {
    text: String,
    style: Style,
    width: usize,
}

fn cells(spans: &[Span<'_>]) -> Vec<Cell> {
    spans
        .iter()
        .flat_map(|s| s.styled_graphemes(Style::new()))
        .map(|g| Cell { text: g.symbol.to_owned(), style: g.style, width: str_width(g.symbol) })
        .collect()
}

/// `cells` as spans, one per run of equal style.
fn spans(cells: Vec<Cell>) -> Vec<Span<'static>> {
    let mut out: Vec<Span<'static>> = Vec::new();
    for c in cells {
        match out.last_mut() {
            Some(last) if last.style == c.style => last.content.to_mut().push_str(&c.text),
            _ => out.push(Span::styled(c.text, c.style)),
        }
    }
    out
}

/// One line wrapped by the rules of [`wrap`], each piece keeping its style.
pub(crate) fn wrap_styled(line: &Line<'_>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let all = cells(&line.spans);
    let mut out = Vec::new();
    let mut cur: Vec<Cell> = Vec::new();
    let mut len = 0usize;
    let mut space: Option<Cell> = None;
    let mut words = all.split_inclusive(|c| c.text == " ").map(<[Cell]>::to_vec).collect::<Vec<_>>();
    // A trailing space ends a word and starts an empty last one.
    if words.last().and_then(|w| w.last()).is_none_or(|c| c.text == " ") {
        words.push(Vec::new());
    }
    for (i, mut word) in words.into_iter().enumerate() {
        let next = word.pop_if(|c| c.text == " ");
        let wlen: usize = word.iter().map(|c| c.width).sum();
        let need = if i == 0 { wlen } else { len + 1 + wlen };
        if need <= width {
            cur.extend(space.take());
            cur.extend(word);
            len = need;
        } else {
            if i > 0 {
                out.push(Line::from(spans(std::mem::take(&mut cur))));
            }
            len = 0;
            for c in word {
                if len > 0 && len + c.width > width {
                    out.push(Line::from(spans(std::mem::take(&mut cur))));
                    len = 0;
                }
                len += c.width;
                cur.push(c);
            }
        }
        space = next;
    }
    out.push(Line::from(spans(cur)));
    out
}

/// `line` cut to `width` columns, ending in `…` when cut. Unlike
/// [`crate::chrome::fit`] it measures graphemes, so text holding joined or
/// widened emoji still fits, and width 0 leaves nothing.
pub(crate) fn cut(line: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    if line.iter().map(Span::width).sum::<usize>() <= width {
        return line;
    }
    let mut left = width.saturating_sub(1);
    let mut kept = Vec::new();
    let mut style = Style::new();
    for c in cells(&line) {
        style = c.style;
        if c.width > left {
            break;
        }
        left -= c.width;
        kept.push(c);
    }
    if width > 0 {
        kept.push(Cell { text: "…".to_owned(), style, width: 1 });
    }
    spans(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn styled_wrapping_matches_plain_wrapping() {
        for text in ["", " ", "a ", "  - name: a", "aaa bbb  ccc", "abcdefgh ij", "🚀 deploy 🚀🚀🚀 日本語 abcdefghijk", "x 日本語のタイトル"] {
            for width in 1..14 {
                let styled: Vec<String> = wrap_styled(&Line::raw(text), width).iter().map(plain).collect();
                assert_eq!(styled, wrap(text, width), "{text:?} at {width}");
            }
        }
    }

    #[test]
    fn styled_wrapping_keeps_a_split_span_styled() {
        let mark = crate::style::accent();
        let line = Line::from(vec![Span::raw("go "), Span::styled("{{task.input}}", mark), Span::raw(" now")]);
        let rows = wrap_styled(&line, 6);
        let marked: String = rows.iter().flat_map(|l| &l.spans).filter(|s| s.style == mark).map(|s| s.content.as_ref()).collect();
        assert_eq!(marked, "{{task.input}}");
        assert!(rows.iter().all(|l| l.width() <= 6));
    }

    #[test]
    fn cutting_measures_joined_glyphs_as_drawn() {
        for text in ["⚠️⚠️⚠️⚠️⚠️", "👩‍💻👩‍💻👩‍💻", "日本語のタイトル", "plain text"] {
            for width in 0..12 {
                let got = Line::from(cut(vec![Span::raw(text)], width));
                assert!(got.width() <= width, "{text} at {width}: {got:?}");
            }
        }
    }

    #[test]
    fn keeps_indentation_and_blank_lines() {
        assert_eq!(wrap("steps:\n\n  - name: a", 40), vec!["steps:", "", "  - name: a"]);
    }

    #[test]
    fn breaks_at_spaces_and_cuts_long_words() {
        assert_eq!(wrap("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
    }

    #[test]
    fn cuts_wide_glyphs_by_display_width() {
        let rows = wrap("日本語のタイトル", 5);
        assert_eq!(rows, vec!["日本", "語の", "タイ", "トル"]);
        for width in [3, 7, 10] {
            for row in wrap("🚀 deploy 🚀🚀🚀 日本語 abcdefghijk", width) {
                assert!(str_width(&row) <= width, "{width}: {row:?}");
            }
        }
        assert_eq!(wrap("日", 1), vec!["日"]);
    }
}
