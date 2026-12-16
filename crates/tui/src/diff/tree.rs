//! The file tree beside the diff.

use std::collections::{BTreeMap, BTreeSet};

use proto::task::{DiffFile, FileStatus};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{clean_path, exact};
use crate::style;

/// Shown in place of the tree when the filter matches no file.
pub(crate) const NO_MATCHES: &str = "no matching files";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TreeRowKind {
    /// `path` is the folder's full path, the key of its collapse state.
    Folder { path: String, collapsed: bool },
    /// `index` is the file's position in the diff.
    File { index: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeRow {
    pub(crate) depth: usize,
    /// The row's name; a compressed folder chain joined with `/`.
    pub(crate) label: String,
    pub(crate) kind: TreeRowKind,
}

#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<&'a str, Folder<'a>>,
    files: Vec<(&'a str, usize)>,
}

/// The visible tree rows of `files` whose path contains `filter`, ignoring
/// case. Folders in `collapsed` (by full path) hide their descendants.
pub(crate) fn tree_rows(files: &[DiffFile], filter: &str, collapsed: &BTreeSet<String>) -> Vec<TreeRow> {
    let needle = filter.to_lowercase();
    let mut root = Folder::default();
    for (index, f) in files.iter().enumerate() {
        if !f.path.to_lowercase().contains(&needle) {
            continue;
        }
        let mut parts: Vec<&str> = f.path.split('/').collect();
        let name = parts.pop().unwrap_or_default();
        let mut node = &mut root;
        for part in parts {
            node = node.folders.entry(part).or_default();
        }
        node.files.push((name, index));
    }
    let mut out = Vec::new();
    flatten(&root, "", 0, collapsed, &mut out);
    out
}

fn flatten(node: &Folder, prefix: &str, depth: usize, collapsed: &BTreeSet<String>, out: &mut Vec<TreeRow>) {
    for (name, mut child) in &node.folders {
        let mut label = (*name).to_owned();
        // A folder whose only child is a folder shares its row.
        while child.files.is_empty() && child.folders.len() == 1 {
            let Some((next, grandchild)) = child.folders.iter().next() else { break };
            label.push('/');
            label.push_str(next);
            child = grandchild;
        }
        let path = if prefix.is_empty() { label.clone() } else { format!("{prefix}/{label}") };
        let folded = collapsed.contains(&path);
        out.push(TreeRow { depth, label, kind: TreeRowKind::Folder { path: path.clone(), collapsed: folded } });
        if !folded {
            flatten(child, &path, depth + 1, collapsed, out);
        }
    }
    let mut files = node.files.clone();
    files.sort_by(|a, b| a.0.cmp(b.0).then(a.1.cmp(&b.1)));
    for (name, index) in files {
        out.push(TreeRow { depth, label: name.to_owned(), kind: TreeRowKind::File { index } });
    }
}

/// A file's status glyph and its style.
pub(super) fn glyph(status: FileStatus) -> (&'static str, Style) {
    match status {
        FileStatus::Added => ("+", style::success()),
        FileStatus::Modified => ("~", style::accent()),
        FileStatus::Deleted => ("-", style::danger()),
        FileStatus::Renamed => ("→", style::accent()),
    }
}

/// `rows` as lines of exactly `width` cells. `selected` is the tree cursor's
/// row; `current` is the diff index of the file under the diff cursor,
/// marked with a bar in the first column. An empty tree shows [`NO_MATCHES`].
pub(crate) fn render_tree(
    rows: &[TreeRow],
    files: &[DiffFile],
    viewed: &BTreeSet<usize>,
    selected: Option<usize>,
    current: Option<usize>,
    width: usize,
) -> Vec<Line<'static>> {
    if rows.is_empty() {
        return vec![exact(vec![Span::styled(format!(" {NO_MATCHES}"), style::muted())], width, Style::new())];
    }
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let indent = "  ".repeat(row.depth);
            let mut spans = Vec::new();
            let mut fill = Style::new();
            match &row.kind {
                TreeRowKind::Folder { collapsed, .. } => {
                    spans.push(Span::raw(format!(" {indent}")));
                    spans.push(Span::styled(if *collapsed { "▸ " } else { "▾ " }, style::subtle()));
                    spans.push(Span::styled(format!("{}/", clean_path(&row.label)), style::muted()));
                }
                TreeRowKind::File { index } => {
                    let is_current = current == Some(*index);
                    spans.push(if is_current { Span::styled("▌", style::accent()) } else { Span::raw(" ") });
                    spans.push(Span::raw(indent));
                    let status = files.get(*index).map_or(FileStatus::Modified, |f| f.status);
                    let (g, gs) = glyph(status);
                    spans.push(Span::styled(format!("{g} "), gs));
                    let name_style = if is_current { style::strong() } else { style::normal() };
                    spans.push(Span::styled(clean_path(&row.label), name_style));
                    if viewed.contains(index) {
                        spans.push(Span::styled(" ✓", style::success()));
                    }
                    if is_current {
                        fill = style::select();
                        spans = spans.into_iter().map(|s| s.patch_style(fill)).collect();
                    }
                }
            }
            if selected == Some(i) {
                fill = style::selected();
                spans = spans.into_iter().map(|s| s.patch_style(fill)).collect();
            }
            exact(spans, width, fill)
        })
        .collect()
}
