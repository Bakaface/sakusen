//! The task list screen.

use crate::chrome::{self, str_width};
use crate::help;
use crate::style;
use crate::tree::{self, Mode, TreeEntry};
use proto::task::TaskInfo;
use ratatui::text::{Line, Span};
use std::collections::{BTreeMap, BTreeSet};


mod render;
#[cfg(test)]
mod tests;

/// Lines of the list screen around its rows: title, blank, header, header
/// border, blank, footer and the bottom margin.
const CHROME: usize = 7;

/// Braille spinner frames, shared by the loading indicator and running rows.
const SPINNER: [&str; 8] = ["⣾ ", "⣽ ", "⣻ ", "⢿ ", "⡿ ", "⣟ ", "⣯ ", "⣷ "];

/// Statuses that end a task (`task.Status.IsTerminal`).
pub(crate) fn is_terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "merge-failed")
}

/// The narrowest title the Step, Age and Activity columns leave.
const MIN_TITLE: usize = 15;

/// Cells of the Activity sparkline.
const ACTIVITY_CELLS: usize = 8;

/// Sparkline levels, lowest first.
const SPARK: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// A sparkline of exactly [`ACTIVITY_CELLS`] cells from samples given oldest first. Each cell sums
/// two samples, paired from the newest; cells fill from the right and the rest stay blank. Levels
/// scale to the largest cell, and any non-zero cell stands above a zero one.
pub(crate) fn sparkline(samples: &[u32]) -> String {
    let newest = samples.get(samples.len().saturating_sub(ACTIVITY_CELLS * 2)..).unwrap_or_default();
    let mut cells: Vec<u64> = newest.rchunks(2).map(|pair| pair.iter().copied().map(u64::from).sum()).collect();
    cells.reverse();
    let max = cells.iter().copied().max().unwrap_or(0);
    let mut out = " ".repeat(ACTIVITY_CELLS - cells.len());
    for v in cells {
        let level = if max == 0 { 0 } else { (v * 7).div_ceil(max) };
        out.push(SPARK.get(usize::try_from(level).unwrap_or(7)).copied().unwrap_or('█'));
    }
    out
}

/// Group heading labels, by `sort_group`.
const GROUP_LABELS: [&str; 3] = ["tmux", "active", "finished"];

pub(crate) struct ListView {
    /// Every loaded task, ID descending.
    pub(crate) all_tasks: Vec<TaskInfo>,
    /// The rows shown, in display order.
    pub(crate) tasks: Vec<TaskInfo>,
    tree: Vec<TreeEntry>,
    /// Each row's status group: its tree root's.
    groups: Vec<u8>,
    /// Explicit fold choices by task ID: `true` folded; others follow the
    /// default.
    fold_overrides: BTreeMap<i64, bool>,
    /// IDs with children in the current unfolded tree.
    parents: BTreeSet<i64>,
    /// Each child's parent ID in the current unfolded tree.
    parent_of: BTreeMap<i64, i64>,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) show_help: bool,
    pub(crate) show_line_numbers: bool,
    pub(crate) show_branch: bool,
    pub(crate) show_target: bool,
    pub(crate) show_activity: bool,
    pub(crate) show_priority: bool,
    pub(crate) show_project: bool,
    pub(crate) show_status: bool,
    pub(crate) show_step: bool,
    pub(crate) show_age: bool,
    pub(crate) show_finished: bool,
    pub(crate) branch_view: bool,
    pub(crate) global: bool,
    pub(crate) project_name: String,
    /// Tasks with a live tmux session.
    pub(crate) tmux_sessions: BTreeSet<i64>,
    /// The daemon's worker usage; `None` when it could not be read.
    pub(crate) workers: Option<proto::wire::WorkerUsage>,
    /// Activity samples of tasks with a live run, by task ID, oldest first.
    pub(crate) activity: BTreeMap<i64, Vec<u32>>,
    /// Row indices matching the active search.
    pub(crate) matched: Vec<usize>,
    pub(crate) current_match: usize,
    /// The active search: its query and direction. Set only while
    /// `matched` is non-empty.
    search: Option<(String, bool)>,
    /// Top-level step counts of the configured workflows, by name.
    pub(crate) step_counts: BTreeMap<String, usize>,
    pub(crate) cursor: usize,
    /// Visual mode's anchor task; `None` when visual mode is off. An ID,
    /// not a row, because a refresh reorders the rows.
    pub(crate) visual: Option<i64>,
    scroll_offset: usize,
    /// Lines shown below the list: confirmation and status.
    pub(crate) extra_lines: usize,
    /// Before the first successful load.
    pub(crate) loading: bool,
    /// A background reload is in flight.
    pub(crate) refreshing: bool,
    spinner: usize,
    /// The animation frame for running rows; `None` while animation is off.
    pub(crate) frame: Option<usize>,
    /// The time rows are drawn at; `None` reads the wall clock. Frames hold
    /// it to the last tick so a frame changes only the spinners, and every
    /// age still turns over together once a second.
    pub(crate) clock: Option<jiff::Timestamp>,
}

impl ListView {
    pub(crate) fn new(global: bool, project_name: String, options: &config::DisplayOptions) -> ListView {
        ListView {
            all_tasks: Vec::new(),
            tasks: Vec::new(),
            tree: Vec::new(),
            groups: Vec::new(),
            fold_overrides: BTreeMap::new(),
            parents: BTreeSet::new(),
            parent_of: BTreeMap::new(),
            width: 0,
            height: 0,
            show_help: false,
            show_line_numbers: options.number,
            show_branch: options.branch,
            show_target: options.target,
            show_activity: options.activity,
            show_priority: options.priority,
            show_project: options.project,
            show_status: options.status,
            show_step: options.step,
            show_age: options.age,
            show_finished: true,
            // The configured `branchview` has no effect; the
            // tree view starts off.
            branch_view: false,
            global,
            project_name,
            tmux_sessions: BTreeSet::new(),
            workers: None,
            activity: BTreeMap::new(),
            matched: Vec::new(),
            current_match: 0,
            search: None,
            step_counts: BTreeMap::new(),
            cursor: 0,
            visual: None,
            scroll_offset: 0,
            extra_lines: 0,
            loading: true,
            refreshing: false,
            spinner: 0,
            frame: None,
            clock: None,
        }
    }

    fn now(&self) -> jiff::Timestamp {
        self.clock.unwrap_or_else(jiff::Timestamp::now)
    }

    /// Any shown row is running.
    pub(crate) fn has_running(&self) -> bool {
        self.tasks.iter().any(|t| effective_status(t) == "running")
    }

    pub(crate) fn tick_spinner(&mut self) {
        self.spinner = (self.spinner + 1) % SPINNER.len();
    }

    /// A fresh listing. The cursor keeps its row position.
    pub(crate) fn set_tasks(&mut self, mut tasks: Vec<TaskInfo>) {
        tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
        self.all_tasks = tasks;
        self.apply_filter();
        self.loading = false;
        self.refreshing = false;
    }

    /// Re-derives the rows from every loaded task.
    pub(crate) fn apply_filter(&mut self) {
        let anchor = self.matched.get(self.current_match).and_then(|&i| self.tasks.get(i)).map(|t| t.id);
        let mut rows: Vec<TaskInfo> = self
            .all_tasks
            .iter()
            .filter(|t| self.show_finished || !is_terminal(&t.status))
            .cloned()
            .collect();
        rows.sort_by_key(|t| sort_group(&t.status));
        let mode = if self.branch_view { Mode::Merged } else { Mode::Relation };
        let (ordered, entries) = tree::build(rows, mode);
        self.parents = ordered
            .iter()
            .zip(&entries)
            .zip(entries.iter().skip(1))
            .filter(|((_, e), next)| next.depth > e.depth)
            .map(|((t, _), _)| t.id)
            .collect();
        self.parent_of.clear();
        let mut stack: Vec<(usize, i64)> = Vec::new();
        for (t, e) in ordered.iter().zip(&entries) {
            while stack.last().is_some_and(|(depth, _)| *depth >= e.depth) {
                stack.pop();
            }
            if let Some((_, parent)) = stack.last() {
                self.parent_of.insert(t.id, *parent);
            }
            stack.push((e.depth, t.id));
        }
        // By default a parent folds once every descendant has finished.
        let overrides = &self.fold_overrides;
        let (ordered, entries) = tree::fold(ordered, entries, |t, desc| {
            overrides.get(&t.id).copied().unwrap_or_else(|| desc.iter().all(|d| is_terminal(&d.status)))
        });
        // A subtree sits in its root's group.
        let mut group = 0;
        self.groups = ordered
            .iter()
            .zip(&entries)
            .map(|(t, e)| {
                if e.depth == 0 {
                    group = sort_group(&t.status);
                }
                group
            })
            .collect();
        self.tasks = ordered;
        self.tree = entries;
        if self.visual.is_some_and(|id| !self.tasks.iter().any(|t| t.id == id)) {
            self.visual = None;
        }
        if self.cursor >= self.tasks.len() {
            self.cursor = self.tasks.len().saturating_sub(1);
        }
        self.refresh_matches(anchor);
        self.ensure_visible();
    }

    /// Re-runs the active search over fresh rows, keeping the current
    /// match on task `anchor` where it is still matched.
    fn refresh_matches(&mut self, anchor: Option<i64>) {
        let Some((query, _)) = &self.search else { return };
        let query = query.to_lowercase();
        self.matched = self.matching_rows(&query);
        if self.matched.is_empty() {
            self.clear_matches();
            return;
        }
        self.current_match = anchor
            .and_then(|id| self.matched.iter().position(|&i| self.tasks.get(i).is_some_and(|t| t.id == id)))
            .unwrap_or(self.current_match.min(self.matched.len() - 1));
    }

    /// Replaces a task in place, or adds it, after actions.
    pub(crate) fn update_task(&mut self, task: TaskInfo) {
        match self.all_tasks.iter_mut().find(|t| t.id == task.id) {
            Some(slot) => *slot = task,
            None => {
                self.all_tasks.push(task);
                self.all_tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
            }
        }
        self.apply_filter();
    }

    pub(crate) fn remove_task(&mut self, id: i64) {
        self.all_tasks.retain(|t| t.id != id);
        self.apply_filter();
    }

    /// `space`: folds or unfolds the selected row; on a childless child,
    /// folds its parent and selects it.
    pub(crate) fn toggle_fold(&mut self) {
        let Some(e) = self.tree.get(self.cursor) else { return };
        let has_children = self.tree.get(self.cursor + 1).is_some_and(|n| n.depth > e.depth);
        let chain = self.selected_chain();
        let target = if e.hidden > 0 {
            chain.first().map(|id| (*id, false))
        } else if has_children {
            chain.first().map(|id| (*id, true))
        } else {
            chain.get(1).map(|id| (*id, true))
        };
        let Some((id, fold)) = target else { return };
        self.fold_overrides.insert(id, fold);
        self.refold_keeping(&chain);
    }

    /// `zM` / `zR`: folds or unfolds every parent of the current tree.
    pub(crate) fn fold_all(&mut self, fold: bool) {
        let chain = self.selected_chain();
        for id in &self.parents {
            self.fold_overrides.insert(*id, fold);
        }
        self.refold_keeping(&chain);
    }

    /// Whether the selected row has children, folded or not.
    fn selected_is_parent(&self) -> bool {
        self.selected().is_some_and(|t| self.parents.contains(&t.id))
    }

    fn selected_is_folded(&self) -> bool {
        self.tree.get(self.cursor).is_some_and(|e| e.hidden > 0)
    }

    /// `V`: starts visual mode anchored on the selected row.
    pub(crate) fn start_visual(&mut self) {
        self.visual = self.selected().map(|t| t.id);
    }

    pub(crate) fn end_visual(&mut self) {
        self.visual = None;
    }

    /// The rows between the anchor and the cursor, inclusive.
    pub(crate) fn visual_range(&self) -> Option<(usize, usize)> {
        let id = self.visual?;
        let anchor = self.tasks.iter().position(|t| t.id == id)?;
        Some((anchor.min(self.cursor), anchor.max(self.cursor)))
    }

    pub(crate) fn in_visual(&self, row: usize) -> bool {
        self.visual_range().is_some_and(|(lo, hi)| (lo..=hi).contains(&row))
    }

    /// The selected tasks in display order: each row of the visual range,
    /// a folded row followed by its hidden subtree.
    pub(crate) fn visual_tasks(&self) -> Vec<&TaskInfo> {
        let Some((lo, hi)) = self.visual_range() else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (i, t) in self.tasks.iter().enumerate().take(hi + 1).skip(lo) {
            if seen.insert(t.id) {
                out.push(t);
            }
            if self.tree.get(i).is_some_and(|e| e.hidden > 0) {
                for d in self.all_tasks.iter().filter(|d| self.descends_from(d.id, t.id)) {
                    if seen.insert(d.id) {
                        out.push(d);
                    }
                }
            }
        }
        out
    }

    /// Whether `id` sits below `root` in the unfolded tree.
    fn descends_from(&self, id: i64, root: i64) -> bool {
        let mut up = self.parent_of.get(&id);
        while let Some(&p) = up {
            if p == root {
                return true;
            }
            up = self.parent_of.get(&p);
        }
        false
    }

    /// `root` and every parent below it in the unfolded tree, hidden ones
    /// included.
    fn subtree_parents(&self, root: i64) -> Vec<i64> {
        std::iter::once(root).chain(self.parents.iter().copied().filter(|&id| self.descends_from(id, root))).collect()
    }

    /// `zo` / `zc`: opens or closes the selected row's fold; `zc` on a
    /// childless child closes its parent and selects it.
    pub(crate) fn set_fold(&mut self, fold: bool) {
        let chain = self.selected_chain();
        let target = if self.selected_is_parent() {
            if self.selected_is_folded() == fold {
                return;
            }
            chain.first()
        } else if fold {
            chain.get(1)
        } else {
            None
        };
        let Some(&id) = target else { return };
        self.fold_overrides.insert(id, fold);
        self.refold_keeping(&chain);
    }

    /// `zO` / `zC`: opens or closes the selected row and every parent under
    /// it; `zC` on a childless child does so from its parent and selects it.
    pub(crate) fn set_subtree_fold(&mut self, fold: bool) {
        let chain = self.selected_chain();
        let target = if self.selected_is_parent() {
            chain.first()
        } else if fold {
            chain.get(1)
        } else {
            None
        };
        let Some(&root) = target else { return };
        for id in self.subtree_parents(root) {
            self.fold_overrides.insert(id, fold);
        }
        self.refold_keeping(&chain);
    }

    /// `zA`: `zO` on a folded row, else `zC`.
    pub(crate) fn toggle_subtree_fold(&mut self) {
        let fold = !(self.selected_is_parent() && self.selected_is_folded());
        self.set_subtree_fold(fold);
    }

    /// `zx`: drops every fold choice, so each parent follows the default.
    pub(crate) fn reset_folds(&mut self) {
        let chain = self.selected_chain();
        self.fold_overrides.clear();
        self.refold_keeping(&chain);
    }

    /// `zj` / `zk`: moves to the next or previous row with children.
    pub(crate) fn next_parent(&mut self, forward: bool) {
        let is_parent = |i: &usize| self.tasks.get(*i).is_some_and(|t| self.parents.contains(&t.id));
        let row = if forward {
            (self.cursor + 1..self.tasks.len()).find(is_parent)
        } else {
            (0..self.cursor).rev().find(is_parent)
        };
        if let Some(row) = row {
            self.set_cursor(row);
        }
    }

    fn row_of(&self, id: i64) -> Option<usize> {
        self.tasks.iter().position(|t| t.id == id)
    }

    /// `[z`: moves to the selected task's parent.
    pub(crate) fn goto_parent(&mut self) {
        if let Some(row) = self.selected_chain().get(1).and_then(|id| self.row_of(*id)) {
            self.set_cursor(row);
        }
    }

    /// `]z`: moves to the last visible row of the selected row's subtree, or
    /// of its parent's on a childless child.
    pub(crate) fn goto_subtree_end(&mut self) {
        let chain = self.selected_chain();
        let root = if self.selected_is_parent() {
            Some(self.cursor)
        } else {
            chain.get(1).and_then(|id| self.row_of(*id))
        };
        let root = root.unwrap_or(self.cursor);
        let Some(depth) = self.tree.get(root).map(|e| e.depth) else { return };
        let end = self.tree.iter().skip(root + 1).take_while(|e| e.depth > depth).count();
        self.set_cursor(root + end);
    }

    /// The selected task's ID, then its ancestors' IDs, nearest first.
    fn selected_chain(&self) -> Vec<i64> {
        let mut chain = Vec::new();
        let mut depth = usize::MAX;
        for (t, e) in self.tasks.iter().zip(&self.tree).take(self.cursor + 1).rev() {
            if e.depth < depth {
                chain.push(t.id);
                depth = e.depth;
            }
            if depth == 0 {
                break;
            }
        }
        chain
    }

    /// Re-derives the rows, then selects the first task of `chain` still
    /// shown.
    fn refold_keeping(&mut self, chain: &[i64]) {
        self.apply_filter();
        if let Some(row) = chain.iter().find_map(|id| self.row_of(*id)) {
            self.set_cursor(row);
        }
    }

    pub(crate) fn selected(&self) -> Option<&TaskInfo> {
        self.tasks.get(self.cursor)
    }

    fn last(&self) -> usize {
        self.tasks.len().saturating_sub(1)
    }

    pub(crate) fn set_cursor(&mut self, row: usize) {
        self.cursor = row.min(self.last());
        self.ensure_visible();
    }

    pub(crate) fn move_up(&mut self) {
        self.set_cursor(self.cursor.saturating_sub(1));
    }

    pub(crate) fn move_down(&mut self) {
        self.set_cursor(self.cursor + 1);
    }

    pub(crate) fn goto_top(&mut self) {
        self.set_cursor(0);
    }

    pub(crate) fn goto_bottom(&mut self) {
        self.set_cursor(self.last());
    }

    /// `:<n>`: a row past the end leaves the cursor in place.
    pub(crate) fn goto_index(&mut self, index: usize) {
        if index < self.tasks.len() {
            self.cursor = index;
        }
        self.ensure_visible();
    }

    fn half_page(&self) -> usize {
        (self.visible_rows() / 2).max(1)
    }

    pub(crate) fn page_down(&mut self) {
        self.set_cursor(self.cursor + self.half_page());
    }

    pub(crate) fn page_up(&mut self) {
        self.set_cursor(self.cursor.saturating_sub(self.half_page()));
    }

    /// Display lines that fit: rows and group headings.
    pub(crate) fn visible_rows(&self) -> usize {
        self.height.saturating_sub(CHROME + self.extra_lines).max(1)
    }

    /// The display lines in order: outside the branch view, a heading before
    /// each sort group's first row when two or more groups show, each subtree
    /// counting in its root's group; then the rows.
    fn items(&self) -> Vec<Item> {
        let groups: BTreeSet<u8> = self.groups.iter().copied().collect();
        let headed = !self.branch_view && groups.len() > 1;
        let mut out = Vec::with_capacity(self.tasks.len() + 3);
        let mut last = None;
        for (i, &group) in self.groups.iter().enumerate() {
            if headed && last != Some(group) {
                out.push(Item::Heading(group));
                last = Some(group);
            }
            out.push(Item::Row(i));
        }
        out
    }

    /// Keeps the cursor's row in the window, and the heading just above it
    /// where both fit.
    fn ensure_visible(&mut self) {
        let visible = self.visible_rows();
        let items = self.items();
        let Some(pos) = items.iter().position(|it| *it == Item::Row(self.cursor)) else {
            self.scroll_offset = 0;
            return;
        };
        let heading_above = pos > 0 && matches!(items.get(pos - 1), Some(Item::Heading(_)));
        let lo = if heading_above && visible >= 2 { pos - 1 } else { pos };
        // After the list shrinks, e.g. on a fold, the window still fills.
        self.scroll_offset = self.scroll_offset.min(items.len().saturating_sub(visible));
        if lo < self.scroll_offset {
            self.scroll_offset = lo;
        }
        if pos >= self.scroll_offset + visible {
            self.scroll_offset = pos + 1 - visible;
        }
    }

    // --- search ---

    fn matching_rows(&self, lowered: &str) -> Vec<usize> {
        self.tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| title_or_input(t).to_lowercase().contains(lowered))
            .map(|(i, _)| i)
            .collect()
    }

    /// Runs `query`; it stays the active search while it has matches.
    fn perform_search(&mut self, query: &str, forward: bool) {
        self.matched = self.matching_rows(&query.to_lowercase());
        self.current_match = 0;
        self.search = (!self.matched.is_empty()).then(|| (query.to_owned(), forward));
    }

    pub(crate) fn search_and_jump(&mut self, query: &str, forward: bool) {
        self.perform_search(query, forward);
        let cursor = self.cursor;
        let found = if forward {
            self.matched.iter().position(|&i| i >= cursor).unwrap_or(0)
        } else {
            self.matched.iter().rposition(|&i| i <= cursor).unwrap_or(self.matched.len().saturating_sub(1))
        };
        if let Some(&row) = self.matched.get(found) {
            self.current_match = found;
            self.set_cursor(row);
        }
    }

    /// `n`, or `N` with `reverse`, in the active search's direction.
    pub(crate) fn next_match(&mut self, reverse: bool) {
        let n = self.matched.len();
        let Some((_, dir)) = &self.search else { return };
        let forward = *dir != reverse;
        if n == 0 {
            return;
        }
        self.current_match = if forward { (self.current_match + 1) % n } else { (self.current_match + n - 1) % n };
        if let Some(&row) = self.matched.get(self.current_match) {
            self.set_cursor(row);
        }
    }

    pub(crate) fn clear_matches(&mut self) {
        self.matched.clear();
        self.current_match = 0;
        self.search = None;
    }

    pub(crate) fn has_active_search(&self) -> bool {
        self.search.is_some()
    }

    /// The footer while a search is active: `/query [k/n]`, then its keys.
    fn search_footer(&self, trail: Vec<Span<'static>>) -> Option<Line<'static>> {
        let (query, forward) = self.search.as_ref()?;
        let c = if *forward { '/' } else { '?' };
        let lead = vec![
            Span::styled(format!("{c}{query}"), style::fg()),
            Span::styled(format!(" [{}/{}]", self.current_match + 1, self.matched.len()), style::subtle()),
            Span::raw("  "),
        ];
        Some(chrome::footer_with(lead, help::SEARCH_HINTS, trail, self.width))
    }
}

/// One display line of the list body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Heading(u8),
    Row(usize),
}

/// The Age cell: time since creation as `Ns`, `Nm`, `Nh` or `Nd`.
pub(crate) fn age_cell(t: &TaskInfo, now: jiff::Timestamp) -> String {
    let secs = now.duration_since(t.created_at).as_secs().max(0);
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// `tmux` first, then other unfinished statuses, then finished ones.
fn sort_group(status: &str) -> u8 {
    if status == "tmux" {
        0
    } else if is_terminal(status) {
        2
    } else {
        1
    }
}

fn digits(mut n: usize) -> usize {
    let mut d = 0;
    while n > 0 {
        d += 1;
        n /= 10;
    }
    d
}

fn title_or_input(t: &TaskInfo) -> &str {
    if t.title.is_empty() { &t.input } else { &t.title }
}

/// The project cell: the name or `-`, cut to 12 bytes.
fn project_name_for(t: &TaskInfo) -> String {
    let name = if t.project_name.is_empty() { "-" } else { t.project_name.as_str() };
    let mut end = name.len().min(12);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name.get(..end).unwrap_or(name).to_owned()
}

/// The status a row is drawn as: the daemon's effective status,
/// else a `tmux` task as running or, on a human step, awaiting approval.
pub(crate) fn effective_status(t: &TaskInfo) -> String {
    if !t.effective_status.is_empty() {
        return t.effective_status.clone();
    }
    match (t.status.as_str(), t.step_human) {
        ("tmux", true) => "awaiting-approval".to_owned(),
        ("tmux", false) => "running".to_owned(),
        (s, _) => s.to_owned(),
    }
}

/// `MM-DD HH:MM` in local time.
pub(crate) fn local_minute(t: jiff::Timestamp) -> String {
    t.to_zoned(jiff::tz::TimeZone::system()).strftime("%m-%d %H:%M").to_string()
}

/// `s` cut or padded to exactly `width` display columns. A cut ends in
/// `...` when the column is wider than 3; a wide glyph that would straddle
/// the cut becomes spaces.
pub(crate) fn truncate_or_pad(s: &str, width: usize) -> String {
    let len = str_width(s);
    if len <= width {
        return format!("{s}{}", " ".repeat(width - len));
    }
    let budget = if width > 3 { width - 3 } else { width };
    let mut out = if budget == 0 { String::new() } else { line_text(&chrome::clip(Line::raw(s.to_owned()), budget)) };
    out.push_str(&" ".repeat(budget.saturating_sub(str_width(&out))));
    if width > 3 {
        out.push_str("...");
    }
    out
}

/// The text of `spans`.
pub(crate) fn spans_text(spans: &[Span]) -> String {
    spans.iter().map(|s| s.content.as_ref()).collect()
}

/// The text of `line`'s spans.
pub(crate) fn line_text(line: &Line) -> String {
    spans_text(&line.spans)
}
