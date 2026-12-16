//! The diff pane's rows.

use std::collections::BTreeSet;

use proto::task::{DiffFile, FileStatus, Hunk, LineKind, TaskDiff};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{clean_path, exact, sanitize};
use crate::chrome::char_width;
use crate::style;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowKind {
    Header,
    /// Stands in for a file's lines: binary, too large, or nothing to show.
    Note,
    Hunk,
    /// A diff line or one of its continuation rows.
    Line,
}

#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub(crate) kind: RowKind,
    /// The file's index in the diff.
    pub(crate) file: usize,
    pub(crate) line: Line<'static>,
}

/// One cell of the change bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Block {
    Added,
    Removed,
    Neutral,
}

/// GitHub's five-block change bar. Under five changes each change is one
/// block; otherwise each side gets its rounded share, a non-zero side at
/// least one block, and an overfull bar gives up blocks from its larger side.
pub(crate) fn change_bar(added: u32, removed: u32) -> [Block; 5] {
    let total = u64::from(added) + u64::from(removed);
    let (mut green, mut red) = if total < 5 {
        (u64::from(added), u64::from(removed))
    } else {
        // round(5·n/t), halves rounding up.
        let share = |n: u32| (10 * u64::from(n) + total) / (2 * total);
        let floor = |n: u32| u64::from(n > 0);
        (share(added).max(floor(added)), share(removed).max(floor(removed)))
    };
    while green + red > 5 {
        if green >= red {
            green -= 1;
        } else {
            red -= 1;
        }
    }
    std::array::from_fn(|i| match u64::try_from(i).unwrap_or(u64::MAX) {
        i if i < green => Block::Added,
        i if i < green + red => Block::Removed,
        _ => Block::Neutral,
    })
}

fn bar_spans(added: u32, removed: u32) -> Vec<Span<'static>> {
    change_bar(added, removed)
        .into_iter()
        .map(|b| match b {
            Block::Added => Span::styled("■", style::success()),
            Block::Removed => Span::styled("■", style::danger()),
            Block::Neutral => Span::styled("■", style::faint()),
        })
        .collect()
}

/// Every row of `diff` at `width` cells. A file in `collapsed` shows only
/// its header; a file in `viewed` carries a viewed mark.
pub(crate) fn diff_rows(
    diff: &TaskDiff,
    width: usize,
    collapsed: &BTreeSet<usize>,
    viewed: &BTreeSet<usize>,
) -> Vec<Row> {
    let mut out = Vec::new();
    for (index, file) in diff.files.iter().enumerate() {
        let folded = collapsed.contains(&index);
        let row = |kind, line| Row { kind, file: index, line };
        out.push(row(RowKind::Header, header(file, folded, viewed.contains(&index), width)));
        if folded {
            continue;
        }
        if let Some(text) = note(file) {
            out.push(row(RowKind::Note, exact(vec![Span::styled(format!("  {text}"), style::muted())], width, Style::new())));
            continue;
        }
        let gutter = gutter_width(file);
        for hunk in &file.hunks {
            out.push(row(RowKind::Hunk, hunk_row(hunk, width)));
            for l in &hunk.lines {
                for line in line_rows(l, gutter, width) {
                    out.push(row(RowKind::Line, line));
                }
            }
        }
    }
    let last = diff.files.len().saturating_sub(1);
    for text in omitted_notes(diff) {
        out.push(Row { kind: RowKind::Note, file: last, line: exact(vec![Span::styled(text, style::muted())], width, Style::new()) });
    }
    out
}

/// What the daemon left out past its caps, said after the last file.
fn omitted_notes(diff: &TaskDiff) -> Vec<String> {
    let mut notes = Vec::new();
    if diff.files_omitted > 0 {
        notes.push(format!("… and {} more files", diff.files_omitted));
    }
    if diff.untracked_omitted > 0 {
        notes.push(format!("… and {} more untracked files", diff.untracked_omitted));
    }
    notes
}

/// `▾ path +N -M ■■■■■`, the path cut with `…` to keep the row in `width`.
fn header(file: &DiffFile, collapsed: bool, viewed: bool, width: usize) -> Line<'static> {
    let path = match (&file.old_path, file.status) {
        (Some(old), FileStatus::Renamed) => format!("{} → {}", clean_path(old), clean_path(&file.path)),
        _ => clean_path(&file.path),
    };
    let mut right = vec![
        Span::raw(" "),
        Span::styled(format!("+{}", file.added), style::success()),
        Span::raw(" "),
        Span::styled(format!("-{}", file.removed), style::danger()),
        Span::raw(" "),
    ];
    right.extend(bar_spans(file.added, file.removed));
    if viewed {
        right.push(Span::styled(" ✓ viewed", style::success()));
    }
    let chevron = Span::styled(if collapsed { "▸ " } else { "▾ " }, style::subtle());
    let right_width: usize = right.iter().map(Span::width).sum();
    let room = width.saturating_sub(chevron.width() + right_width);
    let path = crate::chrome::fit(Line::from(Span::styled(path, style::strong())), room.max(1));
    let mut spans = vec![chevron];
    spans.extend(path.spans);
    spans.extend(right);
    exact(spans, width, Style::new())
}

/// The note shown instead of a file's lines, if any.
fn note(file: &DiffFile) -> Option<String> {
    if file.binary {
        return Some("binary file".to_owned());
    }
    if file.too_large {
        return Some(format!("diff too large (+{} -{})", file.added, file.removed));
    }
    if !file.hunks.is_empty() {
        return None;
    }
    Some(
        match file.status {
            FileStatus::Added => "empty file added",
            FileStatus::Deleted => "empty file deleted",
            FileStatus::Renamed => "renamed without changes",
            FileStatus::Modified => "file mode changed",
        }
        .to_owned(),
    )
}

/// Digits of the file's largest line number.
fn gutter_width(file: &DiffFile) -> usize {
    let max = file
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .flat_map(|l| [l.old_no, l.new_no])
        .flatten()
        .max()
        .unwrap_or(0);
    max.to_string().len()
}

fn hunk_row(h: &Hunk, width: usize) -> Line<'static> {
    let mut text = format!("@@ -{},{} +{},{} @@", h.old_start, h.old_count, h.new_start, h.new_count);
    if !h.context.is_empty() {
        text.push(' ');
        text.push_str(&sanitize(&h.context, 0, false));
    }
    let bg = style::diff_hunk();
    exact(vec![Span::styled(text, style::muted().patch(bg))], width, bg)
}

/// A diff line as one row, or several when its text wraps. Each row is
/// `old new m text`: two right-aligned number gutters, the marker, the text.
fn line_rows(l: &proto::task::DiffLine, gutter: usize, width: usize) -> Vec<Line<'static>> {
    let (row_bg, gutter_bg, marker) = match l.kind {
        LineKind::Added => (style::diff_add(), style::diff_add_gutter(), "+"),
        LineKind::Removed => (style::diff_remove(), style::diff_remove_gutter(), "-"),
        LineKind::Context => (Style::new(), Style::new(), " "),
        LineKind::NoNewline => {
            let blank = " ".repeat(2 * (gutter + 1) + 2);
            let spans = vec![Span::raw(blank), Span::styled("\\ No newline at end of file", style::muted())];
            return vec![exact(spans, width, Style::new())];
        }
    };
    let number = |n: Option<u32>| {
        let n = n.map(|n| n.to_string()).unwrap_or_default();
        format!("{}{n} ", " ".repeat(gutter - n.len()))
    };
    let num_style = if l.kind == LineKind::Context { style::subtle() } else { style::muted().patch(gutter_bg) };
    let lead = 2 * (gutter + 1) + 2;
    let column = width.saturating_sub(lead).max(1);
    let text = sanitize(&l.text, 0, true);
    let mut out = Vec::new();
    for (i, chunk) in cut(&text, column).into_iter().enumerate() {
        let (old, new, m) = if i == 0 {
            (number(l.old_no), number(l.new_no), marker)
        } else {
            (" ".repeat(gutter + 1), " ".repeat(gutter + 1), " ")
        };
        let spans = vec![
            Span::styled(old, num_style),
            Span::styled(new, num_style),
            Span::styled(format!("{m} "), row_bg),
            Span::styled(chunk, row_bg),
        ];
        out.push(exact(spans, width, row_bg));
    }
    out
}

/// `text` cut into pieces of at most `width` cells; a glyph that does not
/// fit starts the next piece. Empty text is one empty piece.
fn cut(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = char_width(c);
        if used > 0 && used + w > width {
            out.push(std::mem::take(&mut cur));
            used = 0;
        }
        cur.push(c);
        used += w;
    }
    out.push(cur);
    out
}
