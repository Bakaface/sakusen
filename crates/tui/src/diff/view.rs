//! The diff screen: a file tree with its filter box beside the diff rows,
//! and the keys that move, fold and mark them.

use std::collections::BTreeSet;

use proto::task::TaskDiff;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{Row, RowKind, TreeRow, TreeRowKind, diff_rows, exact, render_tree, tree_rows};
use crate::chrome::{self, Hint, hint};
use crate::help::Group;
use crate::style;

/// Below this width the tree is hidden.
const MIN_TREE_WIDTH: usize = 60;

pub(crate) const HINTS: &[Hint] = &[
    hint("tab", "switch pane", 1),
    hint("j/k", "move", 2),
    hint("]f/[f", "next/prev file", 2),
    hint("]c/[c", "next/prev hunk", 3),
    hint("za", "fold", 3),
    hint("v", "viewed", 2),
    hint("/", "filter", 3),
    hint("esc/q", "back", 0),
    hint("ctrl+h", "help", 0),
];

const HELP_NAVIGATION: &[(&str, &str)] = &[
    ("tab", "switch pane"),
    ("k", "up"),
    ("j", "down"),
    ("ctrl+u", "half up"),
    ("ctrl+d", "half down"),
    ("gg", "top"),
    ("G", "bottom"),
    ("]f", "next file"),
    ("[f", "previous file"),
    ("]c", "next hunk"),
    ("[c", "previous hunk"),
];
const HELP_TREE: &[(&str, &str)] = &[
    ("enter", "show file / fold folder"),
    ("l", "unfold folder"),
    ("h", "fold folder"),
    ("za", "toggle folder"),
    ("/", "filter files"),
];
const HELP_DIFF: &[(&str, &str)] = &[("za", "toggle file"), ("v", "mark viewed")];
const HELP_GENERAL: &[(&str, &str)] = &[("esc/q", "back"), ("ctrl+h", "help")];
pub(crate) const HELP_GROUPS: &[Group] = &[
    ("Navigation", HELP_NAVIGATION),
    ("Tree", HELP_TREE),
    ("Diff", HELP_DIFF),
    ("General", HELP_GENERAL),
];

/// What the diff shows, for the title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Branch,
    Commit(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Tree,
    Diff,
    Filter,
}

/// What a key asks of the app.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    Back,
}

/// The panes' sizes at a terminal size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    /// `None` when the tree is hidden.
    pub(crate) tree: Option<usize>,
    pub(crate) diff: usize,
    /// Rows of the panes, between the title and the footer.
    pub(crate) rows: usize,
}

impl Layout {
    pub(crate) fn new(width: usize, height: usize) -> Layout {
        let tree = (width >= MIN_TREE_WIDTH).then(|| (width / 4).clamp(20, 40));
        let diff = tree.map_or(width, |t| width.saturating_sub(t + 1)).max(1);
        Layout { tree, diff, rows: height.saturating_sub(2).max(1) }
    }

    /// Tree rows under the filter box.
    fn tree_rows(self) -> usize {
        self.rows.saturating_sub(1).max(1)
    }
}

pub(crate) struct DiffView {
    /// The task's slug, or `#<id>` without one.
    pub(crate) name: String,
    pub(crate) diff: TaskDiff,
    pub(crate) source: Source,
    pub(crate) focus: Focus,
    pub(crate) filter: String,
    /// Folded tree folders, by full path.
    pub(crate) folders: BTreeSet<String>,
    /// Collapsed files, by diff index.
    pub(crate) collapsed: BTreeSet<usize>,
    pub(crate) viewed: BTreeSet<usize>,
    pub(crate) tree_cursor: usize,
    tree_top: usize,
    /// The diff pane's cursor row.
    pub(crate) cursor: usize,
    top: usize,
    pending: Option<String>,
    pub(crate) show_help: bool,
}

/// `top` moved just enough to show `cursor` in `rows` rows.
pub(crate) fn scrolled(top: usize, cursor: usize, rows: usize) -> usize {
    if cursor < top {
        cursor
    } else if cursor >= top + rows {
        cursor + 1 - rows
    } else {
        top
    }
}

impl DiffView {
    pub(crate) fn new(name: String, diff: TaskDiff, source: Source) -> DiffView {
        DiffView {
            name,
            diff,
            source,
            focus: Focus::Tree,
            filter: String::new(),
            folders: BTreeSet::new(),
            collapsed: BTreeSet::new(),
            viewed: BTreeSet::new(),
            tree_cursor: 0,
            tree_top: 0,
            cursor: 0,
            top: 0,
            pending: None,
            show_help: false,
        }
    }

    /// `<name> branch diff`, `+ uncommitted` when it holds worktree
    /// changes, or `<name> commit <short>`.
    pub(crate) fn title(&self) -> String {
        match &self.source {
            Source::Branch if self.diff.uncommitted => format!("{} branch diff + uncommitted", self.name),
            Source::Branch => format!("{} branch diff", self.name),
            Source::Commit(short) => format!("{} commit {short}", self.name),
        }
    }

    pub(crate) fn rows(&self, width: usize) -> Vec<Row> {
        diff_rows(&self.diff, width, &self.collapsed, &self.viewed)
    }

    pub(crate) fn tree(&self) -> Vec<TreeRow> {
        tree_rows(&self.diff.files, &self.filter, &self.folders)
    }

    /// The diff index of the file under the diff cursor.
    pub(crate) fn current_file(&self, rows: &[Row]) -> Option<usize> {
        rows.get(self.cursor).map(|r| r.file)
    }

    pub(crate) fn key(&mut self, key: &str, width: usize, height: usize) -> Action {
        let layout = Layout::new(width, height);
        if self.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                self.show_help = false;
            }
            return Action::None;
        }
        // Without the tree only the diff pane can hold focus.
        if layout.tree.is_none() {
            self.focus = Focus::Diff;
        }
        if self.focus == Focus::Filter {
            self.filter_key(key);
            self.settle(layout);
            return Action::None;
        }
        let action = self.pane_key(key, layout);
        self.settle(layout);
        action
    }

    fn filter_key(&mut self, key: &str) {
        match key {
            "enter" => self.focus = Focus::Tree,
            "esc" => {
                self.filter.clear();
                self.focus = Focus::Tree;
            }
            "backspace" => {
                self.filter.pop();
            }
            _ => {
                if let Some(c) = crate::keys::printable(key) {
                    self.filter.push(c);
                }
            }
        }
        self.tree_cursor = 0;
    }

    fn pane_key(&mut self, key: &str, layout: Layout) -> Action {
        if let Some(first) = self.pending.take() {
            match (first.as_str(), key) {
                ("g", "g") => self.move_to(0),
                ("z", "a") => self.toggle(layout),
                ("]", "f") => self.jump(layout, true, RowKind::Header),
                ("[", "f") => self.jump(layout, false, RowKind::Header),
                ("]", "c") => self.jump(layout, true, RowKind::Hunk),
                ("[", "c") => self.jump(layout, false, RowKind::Hunk),
                _ => {}
            }
            return Action::None;
        }
        let half = (layout.rows / 2).max(1);
        match key {
            "g" | "z" | "]" | "[" => self.pending = Some(key.to_owned()),
            "q" | "esc" => return Action::Back,
            "ctrl+h" => self.show_help = true,
            "tab" if layout.tree.is_some() => {
                self.focus = if self.focus == Focus::Tree { Focus::Diff } else { Focus::Tree };
            }
            "/" if layout.tree.is_some() => self.focus = Focus::Filter,
            "j" | "down" => self.move_by(1, true),
            "k" | "up" => self.move_by(1, false),
            "ctrl+d" | "pgdown" => self.move_by(half, true),
            "ctrl+u" | "pgup" => self.move_by(half, false),
            "G" => self.move_to(usize::MAX),
            "enter" | "l" | "h" if self.focus == Focus::Tree => self.tree_key(key, layout),
            "v" if self.focus == Focus::Diff => self.toggle_viewed(layout),
            _ => {}
        }
        Action::None
    }

    fn move_by(&mut self, n: usize, down: bool) {
        let at = if self.focus == Focus::Tree { self.tree_cursor } else { self.cursor };
        self.move_to(if down { at.saturating_add(n) } else { at.saturating_sub(n) });
    }

    /// Moves the focused pane's cursor; [`Self::settle`] clamps it.
    fn move_to(&mut self, to: usize) {
        if self.focus == Focus::Tree {
            self.tree_cursor = to;
        } else {
            self.cursor = to;
        }
    }

    fn tree_key(&mut self, key: &str, layout: Layout) {
        let tree = self.tree();
        let Some(row) = tree.get(self.tree_cursor) else {
            return;
        };
        match (&row.kind, key) {
            (TreeRowKind::File { index }, "enter") => {
                let rows = self.rows(layout.diff);
                if let Some(at) = rows.iter().position(|r| r.file == *index && r.kind == RowKind::Header) {
                    self.cursor = at;
                    self.top = at.min(rows.len().saturating_sub(layout.rows));
                }
            }
            (TreeRowKind::Folder { path, collapsed }, "enter") => self.fold(path.clone(), !collapsed),
            (TreeRowKind::Folder { path, .. }, "l") => self.fold(path.clone(), false),
            (TreeRowKind::Folder { path, .. }, "h") => self.fold(path.clone(), true),
            _ => {}
        }
    }

    fn fold(&mut self, path: String, fold: bool) {
        if fold {
            self.folders.insert(path);
        } else {
            self.folders.remove(&path);
        }
    }

    /// `za`: a tree folder folds or unfolds; in the diff the file under
    /// the cursor collapses or expands.
    fn toggle(&mut self, layout: Layout) {
        if self.focus == Focus::Tree {
            if let Some(TreeRowKind::Folder { path, collapsed }) = self.tree().get(self.tree_cursor).map(|r| r.kind.clone()) {
                self.fold(path, !collapsed);
            }
            return;
        }
        let Some(file) = self.current_file(&self.rows(layout.diff)) else {
            return;
        };
        if !self.collapsed.remove(&file) {
            self.collapsed.insert(file);
        }
        self.cursor_to_header(file, layout);
    }

    /// `v`: marks the file viewed and collapses it, or undoes both.
    fn toggle_viewed(&mut self, layout: Layout) {
        let Some(file) = self.current_file(&self.rows(layout.diff)) else {
            return;
        };
        if self.viewed.remove(&file) {
            self.collapsed.remove(&file);
        } else {
            self.viewed.insert(file);
            self.collapsed.insert(file);
        }
        self.cursor_to_header(file, layout);
    }

    fn cursor_to_header(&mut self, file: usize, layout: Layout) {
        if let Some(at) = self.rows(layout.diff).iter().position(|r| r.file == file && r.kind == RowKind::Header) {
            self.cursor = at;
        }
    }

    /// `]f`/`[f`/`]c`/`[c`: the next or previous row of `kind` in the diff;
    /// the cursor stays put past the last one. From the tree, focus moves to
    /// the diff first.
    fn jump(&mut self, layout: Layout, down: bool, kind: RowKind) {
        self.focus = Focus::Diff;
        let rows = self.rows(layout.diff);
        let is = |i: &usize| rows.get(*i).is_some_and(|r| r.kind == kind);
        let found = if down { (self.cursor + 1..rows.len()).find(is) } else { (0..self.cursor).rev().find(is) };
        if let Some(at) = found {
            self.cursor = at;
        }
    }

    /// Clamps both cursors to their rows and scrolls them into view.
    fn settle(&mut self, layout: Layout) {
        let tree_len = self.tree().len();
        self.tree_cursor = self.tree_cursor.min(tree_len.saturating_sub(1));
        self.tree_top = scrolled(self.tree_top, self.tree_cursor, layout.tree_rows());
        let rows = self.rows(layout.diff).len();
        self.cursor = self.cursor.min(rows.saturating_sub(1));
        self.top = scrolled(self.top.min(rows.saturating_sub(layout.rows)), self.cursor, layout.rows);
    }

    /// The panes' lines: exactly `layout.rows` lines of `width` cells.
    pub(crate) fn render_panes(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let layout = Layout::new(width, height);
        let rows = self.rows(layout.diff);
        let current = self.current_file(&rows);
        let cursor = self.cursor.min(rows.len().saturating_sub(1));
        let top = scrolled(self.top.min(rows.len().saturating_sub(layout.rows)), cursor, layout.rows);
        let diff_focus = self.focus == Focus::Diff || layout.tree.is_none();
        let blank = |w: usize| Line::from(Span::raw(" ".repeat(w)));
        let mut diff: Vec<Line<'static>> = rows
            .into_iter()
            .enumerate()
            .skip(top)
            .take(layout.rows)
            .map(|(i, r)| {
                if diff_focus && i == cursor {
                    Line::from(r.line.spans.into_iter().map(|s| s.patch_style(style::selected())).collect::<Vec<_>>())
                } else {
                    r.line
                }
            })
            .collect();
        if self.diff.files.is_empty() && diff.is_empty() {
            diff.push(exact(vec![Span::styled("  no changes", style::muted())], layout.diff, Style::new()));
        }
        diff.resize_with(layout.rows, || blank(layout.diff));
        let Some(tree_w) = layout.tree else {
            return diff;
        };
        let mut tree = vec![self.filter_box(tree_w)];
        let tree_rows = self.tree();
        let tree_cursor = self.tree_cursor.min(tree_rows.len().saturating_sub(1));
        let tree_top = scrolled(self.tree_top, tree_cursor, layout.tree_rows());
        let selected = (self.focus == Focus::Tree).then_some(tree_cursor);
        let lines = render_tree(&tree_rows, &self.diff.files, &self.viewed, selected, current, tree_w);
        let skip = if tree_rows.is_empty() { 0 } else { tree_top };
        tree.extend(lines.into_iter().skip(skip).take(layout.tree_rows()));
        tree.resize_with(layout.rows, || blank(tree_w));
        tree.into_iter()
            .zip(diff)
            .map(|(t, d)| {
                let mut spans = t.spans;
                spans.push(Span::styled("│", style::faint()));
                spans.extend(d.spans);
                Line::from(spans)
            })
            .collect()
    }

    fn filter_box(&self, width: usize) -> Line<'static> {
        let spans = match (self.focus, self.filter.is_empty()) {
            (Focus::Filter, _) => vec![Span::styled(format!(" /{}█", super::clean_path(&self.filter)), style::fg())],
            (_, true) => vec![Span::styled(" / filter files", style::subtle())],
            (_, false) => vec![Span::styled(format!(" /{}", super::clean_path(&self.filter)), style::accent())],
        };
        exact(spans, width, Style::new())
    }

    /// The whole screen under `header`: title, panes, footer.
    pub(crate) fn render(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut out = vec![exact(header.spans, width, Style::new())];
        out.extend(self.render_panes(width, height));
        out.push(exact(chrome::footer(HINTS, width).spans, width, Style::new()));
        out
    }
}
