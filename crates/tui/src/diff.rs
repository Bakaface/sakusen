//! The diff view's model: a task diff as a file tree and as styled diff
//! rows, both laid out to an exact pane width.
//!
//! - **Tree:** folders first, then files, each sorted by name; single-child
//!   folder chains compressed into one row; filtered by path substring.
//! - **Rows:** per file a header (chevron, path, counts, change bar), then
//!   its hunk rows and line rows with two line-number gutters. Long lines wrap
//!   under the text column.
//!
//! File text and paths are untrusted: tabs are expanded and control
//! characters made visible before anything is measured, so no row can emit
//! a terminal escape or overflow its width.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::chrome::{self, char_width};

mod rows;
mod tree;
pub(crate) mod view;

pub(crate) use rows::{Row, RowKind, diff_rows};
pub(crate) use tree::{TreeRow, TreeRowKind, render_tree, tree_rows};
#[cfg(test)]
pub(crate) use rows::{Block, change_bar};
#[cfg(test)]
pub(crate) use tree::NO_MATCHES;

#[cfg(test)]
mod tests;

const TAB: usize = 8;

/// `text` with control characters replaced by a visible stand-in: C0 and DEL
/// in caret notation (`^[`, `^M`, `^?`), C1 as `�`. A tab expands to the
/// next multiple of [`TAB`] cells counted from `col`, the cell the text
/// starts at; with `tabs` unset it is shown as `^I`.
pub(crate) fn sanitize(text: &str, col: usize, tabs: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = col;
    for c in text.chars() {
        if c == '\t' && tabs {
            let n = TAB - at % TAB;
            out.extend(std::iter::repeat_n(' ', n));
            at += n;
        } else if c.is_control() {
            match u8::try_from(u32::from(c)) {
                Ok(b) if b < 0x20 || b == 0x7F => {
                    out.push('^');
                    out.push(char::from(b ^ 0x40));
                    at += 2;
                }
                _ => {
                    out.push('\u{FFFD}');
                    at += 1;
                }
            }
        } else {
            out.push(c);
            at += char_width(c);
        }
    }
    out
}

/// A path made safe to show.
fn clean_path(path: &str) -> String {
    sanitize(path, 0, false)
}

/// `spans` as one line of exactly `width` cells: cut with `…` when wider,
/// padded with spaces in `fill` when narrower.
pub(crate) fn exact(spans: Vec<Span<'static>>, width: usize, fill: Style) -> Line<'static> {
    let line = chrome::fit(Line::from(spans), width);
    let short = width.saturating_sub(line.width());
    let mut spans = line.spans;
    if short > 0 {
        spans.push(Span::styled(" ".repeat(short), fill));
    }
    Line::from(spans)
}
