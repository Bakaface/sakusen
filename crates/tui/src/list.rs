//! The task list screen.

use crate::chrome::{self, str_width};
use crate::help;
use crate::style;
use crate::tree::{self, Mode, TreeEntry};
use proto::task::TaskInfo;
use ratatui::text::{Line, Span};
use std::collections::{BTreeMap, BTreeSet};

/// Lines of the list screen around its rows: title, blank, header, header
/// border, blank, footer and the bottom margin.
const CHROME: usize = 7;

/// Frames of the loading spinner.
const SPINNER: [&str; 8] = ["⣾ ", "⣽ ", "⣻ ", "⢿ ", "⡿ ", "⣟ ", "⣯ ", "⣷ "];

/// Statuses that end a task (`task.Status.IsTerminal`).
pub(crate) fn is_terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "merge-failed")
}

/// The narrowest title the Step and Age columns leave.
const MIN_TITLE: usize = 15;

/// Group heading labels, by `sort_group`.
const GROUP_LABELS: [&str; 3] = ["tmux", "active", "finished"];

/// Computed column widths; `step` and `age` are 0 when dropped.
#[derive(Debug, Default, Clone, Copy)]
struct Widths {
    line_num: usize,
    id: usize,
    pri: usize,
    status: usize,
    step: usize,
    age: usize,
    project: usize,
    branch: usize,
    target: usize,
    title: usize,
}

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
    pub(crate) show_finished: bool,
    pub(crate) branch_view: bool,
    pub(crate) global: bool,
    pub(crate) project_name: String,
    /// Tasks with a live tmux session.
    pub(crate) tmux_sessions: BTreeSet<i64>,
    /// Row indices matching the active search.
    pub(crate) matched: Vec<usize>,
    pub(crate) current_match: usize,
    /// The active search: its query and direction. Set only while
    /// `matched` is non-empty.
    search: Option<(String, bool)>,
    /// Top-level step counts of the configured workflows, by name.
    pub(crate) step_counts: BTreeMap<String, usize>,
    pub(crate) cursor: usize,
    scroll_offset: usize,
    /// Lines shown below the list: confirmation and status.
    pub(crate) extra_lines: usize,
    /// Before the first successful load.
    pub(crate) loading: bool,
    /// A background reload is in flight.
    pub(crate) refreshing: bool,
    spinner: usize,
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
            show_finished: true,
            // The configured `branchview` has no effect; the
            // tree view starts off.
            branch_view: false,
            global,
            project_name,
            tmux_sessions: BTreeSet::new(),
            matched: Vec::new(),
            current_match: 0,
            search: None,
            step_counts: BTreeMap::new(),
            cursor: 0,
            scroll_offset: 0,
            extra_lines: 0,
            loading: true,
            refreshing: false,
            spinner: 0,
        }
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

    /// `root` and every parent below it in the unfolded tree, hidden ones
    /// included.
    fn subtree_parents(&self, root: i64) -> Vec<i64> {
        let mut out = vec![root];
        for &id in &self.parents {
            let mut up = self.parent_of.get(&id);
            while let Some(&p) = up {
                if p == root {
                    out.push(id);
                    break;
                }
                up = self.parent_of.get(&p);
            }
        }
        out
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

    // --- rendering ---

    /// The Step cell: `k/n` steps reached, or `-` for an unknown workflow.
    /// The global list shows `-` throughout, because each task's project
    /// may define a workflow of the same name with other steps.
    pub(crate) fn step_cell(&self, t: &TaskInfo) -> String {
        let n = if self.global { 0 } else { self.step_counts.get(&t.workflow).copied().unwrap_or(0) };
        if n == 0 {
            return "-".to_owned();
        }
        let k = if t.status == "completed" {
            n
        } else if matches!(t.status.as_str(), "pending" | "init") && t.started_at.is_none() {
            0
        } else {
            usize::try_from(t.step_index).unwrap_or(0).saturating_add(1).min(n)
        };
        format!("{k}/{n}")
    }

    fn compute_widths(&self, now: jiff::Timestamp) -> Widths {
        let mut w = Widths { pri: 2, ..Widths::default() };
        if self.show_line_numbers {
            w.line_num = digits(self.tasks.len()).max(2);
        }
        // `project` starts at the width of its `Project` header.
        let (mut id, mut status, mut project, mut branch, mut target) = (2, 10, 6, 8, 6);
        let (mut step, mut age) = (str_width("Step"), str_width("Age"));
        for (i, t) in self.tasks.iter().enumerate() {
            id = id.max(t.id.to_string().len());
            status = status.max(str_width(&self.status_text(t)));
            step = step.max(str_width(&self.step_cell(t)));
            age = age.max(str_width(&age_cell(t, now)));
            if self.global {
                project = project.max(str_width(&project_name_for(t)));
            }
            if self.show_branch {
                let mut bw = str_width(&t.branch);
                if self.branch_view
                    && let Some(e) = self.tree.get(i)
                {
                    bw += (e.depth + 1) * 2;
                }
                branch = branch.max(bw);
            }
            if self.show_target {
                target = target.max(str_width(&t.target_branch));
            }
        }
        w.id = (id + 1).min(8);
        w.status = (status + 1).min(30);
        w.project = (project + 1).min(20);
        w.branch = (branch + 1).min(35);
        w.target = (target + 1).min(20);
        let mut spacing = if self.global { 6 } else { 5 };
        let mut fixed = w.id + w.pri + w.status;
        if self.show_line_numbers {
            fixed += w.line_num;
        }
        if self.global {
            fixed += w.project;
        }
        if self.show_target {
            spacing += 1;
            fixed += w.target;
        }
        if self.show_branch {
            spacing += 1;
            // The Branch column gives way so the row fits with MIN_TITLE;
            // its cell clips a tree prefix wider than itself.
            w.branch = w.branch.min(self.width.saturating_sub(fixed + spacing + MIN_TITLE));
            fixed += w.branch;
        }
        // Step, then Age, only while the title keeps MIN_TITLE columns.
        let mut room = self.width.saturating_sub(fixed + spacing);
        for (slot, cell) in [(&mut w.step, step + 1), (&mut w.age, age + 1)] {
            if room < cell + 1 + MIN_TITLE {
                break;
            }
            *slot = cell;
            room -= cell + 1;
        }
        w.title = room.max(MIN_TITLE);
        w
    }

    /// The Status cell: glyph, word, then the step where it matters.
    pub(crate) fn status_text(&self, t: &TaskInfo) -> String {
        let effective = effective_status(t);
        let step = t.current_step.as_str();
        let with_step = |word: &str| if step.is_empty() { word.to_owned() } else { format!("{word} · {step}") };
        let mut label = match effective.as_str() {
            "completed" => "✓ done".to_owned(),
            "failed" => format!("✗ {}", with_step("failed")),
            "merge-failed" => "✗ merge failed".to_owned(),
            "running" => format!("● {}", if step.is_empty() { "running" } else { step }),
            "awaiting-approval" => format!("◆ {}", with_step("review")),
            "awaiting-children" => match t.waits_on.len() {
                0 => "⑂ waiting".to_owned(),
                1 => "⑂ waiting · 1 child".to_owned(),
                n => format!("⑂ waiting · {n} children"),
            },
            "finalizing" => "◔ finalizing".to_owned(),
            "summarizing" => "◔ summarizing".to_owned(),
            "summarizing_step" => {
                format!("◔ summarizing {}", if step.is_empty() { "step" } else { step })
            }
            "tmux" => if step.is_empty() { "▣ tmux".to_owned() } else { format!("▣ {step} · tmux") },
            "merge-blocked" => "◆ merge blocked".to_owned(),
            "resolving-conflicts" => "◆ resolving".to_owned(),
            "init" => "◌ starting".to_owned(),
            "pending" => {
                if !t.blocked_by.is_empty() {
                    if self.has_failed_blocker(t) { "✗ deadlocked" } else { "○ blocked" }.to_owned()
                } else if t.workdir_held_by != 0 {
                    format!("○ workdir busy #{}", t.workdir_held_by)
                } else if let Some(nb) = t.not_before
                    && nb > jiff::Timestamp::now()
                {
                    format!("○ until {}", local_minute(nb))
                } else {
                    "○ pending".to_owned()
                }
            }
            other => format!("○ {other}"),
        };
        if t.loop_iteration > 0 {
            label.push_str(&format!(" [L{}]", t.loop_iteration));
        }
        let live = self.tmux_sessions.contains(&t.id);
        if t.worktree_detached {
            label.push_str(" [detached]");
        } else if t.status == "resolving-conflicts" {
            // Conflict resolution runs outside tmux.
        } else if t.status == "tmux" || live {
            let marker = if t.hibernated_at.is_some() {
                " [zz]"
            } else {
                match t.tmux_activity.as_str() {
                    "wip" => " [wip]",
                    "idle" => " [T]",
                    _ if !t.step_human && live => " [wip]",
                    _ => " [T]",
                }
            };
            label.push_str(marker);
        }
        label
    }

    /// A pending task held by a blocker that failed for good.
    fn is_deadlocked(&self, t: &TaskInfo) -> bool {
        effective_status(t) == "pending" && !t.blocked_by.is_empty() && self.has_failed_blocker(t)
    }

    /// A blocker in the shown rows that failed for good.
    fn has_failed_blocker(&self, t: &TaskInfo) -> bool {
        t.blocked_by.iter().any(|b| {
            self.tasks.iter().any(|o| o.id == *b && matches!(o.status.as_str(), "failed" | "merge-failed"))
        })
    }

    /// The whole list screen under `header`, ending with the footer or
    /// `footer_override`.
    pub(crate) fn render(&mut self, header: Line<'static>, footer_override: Option<Line<'static>>) -> Vec<Line<'static>> {
        self.ensure_visible();
        let now = jiff::Timestamp::now();
        let mut lines = vec![header, Line::raw("")];
        let mut scroll: Option<(usize, usize)> = None;
        if self.tasks.is_empty() && self.loading {
            let spinner = SPINNER.get(self.spinner).copied().unwrap_or_default();
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(spinner, style::dim()),
                Span::styled(" Loading tasks…", style::dim()),
            ]));
        } else if self.tasks.is_empty() {
            lines.push(chrome::fit(self.empty_hint(), self.width));
        } else {
            let w = self.compute_widths(now);
            let header = self.header_text(&w);
            let border = "─".repeat(str_width(&header));
            lines.push(Line::styled(header, style::header()));
            lines.push(Line::styled(border, style::faint()));
            let items = self.items();
            let end = (self.scroll_offset + self.visible_rows()).min(items.len());
            let window = items.get(self.scroll_offset..end).unwrap_or_default();
            for item in window {
                lines.push(match *item {
                    Item::Heading(group) => {
                        let label = GROUP_LABELS.get(usize::from(group)).copied().unwrap_or_default();
                        Line::styled(format!("  {label}"), style::subtle())
                    }
                    Item::Row(i) => self.row_line(i, &w, now),
                });
            }
            let rows = window.iter().filter_map(|it| if let Item::Row(i) = it { Some(*i) } else { None });
            let (first, last) = (rows.clone().min(), rows.max());
            if let (Some(first), Some(last)) = (first, last)
                && (self.scroll_offset > 0 || end < items.len())
            {
                scroll = Some((first + 1, last + 1));
            }
        }
        lines.push(Line::raw(""));
        let footer = footer_override.unwrap_or_else(|| {
            let trail = scroll
                .map(|(first, last)| vec![Span::styled(format!("{first}-{last}/{}", self.tasks.len()), style::subtle())])
                .unwrap_or_default();
            self.search_footer(trail.clone())
                .unwrap_or_else(|| chrome::footer_with(Vec::new(), help::LIST_HINTS, trail, self.width))
        });
        lines.push(footer);
        lines
    }

    /// The empty list names how to create a task: in a project the keys,
    /// in global mode the command that opens a project's list.
    fn empty_hint(&self) -> Line<'static> {
        let (key, text) = (style::fg(), style::subtle());
        if self.global {
            let tui = format!("{} tui", domain::instance::binary_name());
            return Line::from(vec![
                Span::styled("  No tasks yet. Run ", text),
                Span::styled(tui, key),
                Span::styled(" inside a project to create one.", text),
            ]);
        }
        Line::from(vec![
            Span::styled("  No tasks yet. Press ", text),
            Span::styled("n", key),
            Span::styled(" to create one, or ", text),
            Span::styled(":RunTask", key),
            Span::styled(" <workflow>.", text),
        ])
    }

    fn header_text(&self, w: &Widths) -> String {
        let gutter = if self.show_line_numbers { " ".repeat(w.line_num + 1) } else { " ".to_owned() };
        let mut mid = String::new();
        if self.show_branch {
            mid.push_str(&format!(" {:<width$}", "Branch", width = w.branch));
        }
        if self.show_target {
            mid.push_str(&format!(" {:<width$}", "Target", width = w.target));
        }
        let project =
            if self.global { format!(" {:<width$}", "Project", width = w.project) } else { String::new() };
        let mut progress = String::new();
        if w.step > 0 {
            progress.push_str(&format!(" {:<width$}", "Step", width = w.step));
        }
        if w.age > 0 {
            progress.push_str(&format!(" {:<width$}", "Age", width = w.age));
        }
        format!(
            "{gutter} {:<id$} {:<pri$}{project} {:<status$}{progress}{mid} {:<title$}",
            "ID",
            "P",
            "Status",
            "Title",
            id = w.id,
            pri = w.pri,
            status = w.status,
            title = w.title,
        )
    }

    fn row_line(&self, index: usize, w: &Widths, now: jiff::Timestamp) -> Line<'static> {
        let Some(t) = self.tasks.get(index) else {
            return Line::raw("");
        };
        let selected = index == self.cursor;
        let matched = self.matched.contains(&index);
        let status = self.status_text(t);
        let id = truncate_or_pad(&format!("{:<2}", t.id), w.id);
        let pri = truncate_or_pad(style::priority_badge(&t.priority), 2);
        let status_cell = truncate_or_pad(&status, w.status);
        let step = (w.step > 0).then(|| truncate_or_pad(&self.step_cell(t), w.step));
        let age = (w.age > 0).then(|| truncate_or_pad(&age_cell(t, now), w.age));
        let entry = self.tree.get(index);
        let title = match (self.branch_view, entry) {
            (false, Some(e)) => e.title_cell(title_or_input(t), w.title),
            (true, Some(e)) => e.marked_cell(title_or_input(t), w.title),
            _ => vec![Span::raw(truncate_or_pad(title_or_input(t), w.title))],
        };
        let branch = self.show_branch.then(|| match (self.branch_view, entry) {
            (true, Some(e)) => e.branch_cell(&t.branch, w.branch),
            _ => vec![Span::styled(truncate_or_pad(&t.branch, w.branch), style::muted())],
        });
        let target = self.show_target.then(|| truncate_or_pad(&t.target_branch, w.target));
        let project = self.global.then(|| truncate_or_pad(&project_name_for(t), w.project));
        let lead = self.show_line_numbers.then(|| format!("{:>width$}", index + 1, width = w.line_num));

        if selected || matched {
            // Plain cells, so the row's background fills it unbroken.
            let mut line = match &lead {
                Some(n) => format!(" {n} {id} {pri}"),
                None => format!("  {id} {pri}"),
            };
            if let Some(p) = &project {
                line.push_str(&format!(" {p}"));
            }
            line.push_str(&format!(" {status_cell}"));
            for cell in [&step, &age].into_iter().flatten() {
                line.push_str(&format!(" {cell}"));
            }
            if let Some(b) = &branch {
                line.push_str(&format!(" {}", spans_text(b)));
            }
            if let Some(tg) = &target {
                line.push_str(&format!(" {tg}"));
            }
            line.push_str(&format!(" {}", spans_text(&title)));
            let width = Span::raw(line.as_str()).width();
            if width < self.width {
                line.push_str(&" ".repeat(self.width - width));
            }
            let st = if selected { style::selected() } else { style::search_match() };
            return Line::styled(line, st);
        }

        let status_style =
            if self.is_deadlocked(t) { style::state("failed") } else { style::state(&effective_status(t)) };
        let mut spans = vec![Span::raw(" ")];
        match lead {
            Some(n) => {
                spans.push(Span::styled(n, style::dim()));
                spans.push(Span::raw(format!(" {id} ")));
            }
            None => spans.push(Span::raw(format!(" {id} "))),
        }
        spans.push(Span::styled(pri, style::priority(&t.priority)));
        if let Some(p) = project {
            spans.push(Span::raw(format!(" {p}")));
        }
        spans.push(Span::raw(" "));
        spans.push(Span::styled(status_cell, status_style));
        for cell in [step, age].into_iter().flatten() {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(cell, style::subtle()));
        }
        if let Some(b) = branch {
            spans.push(Span::raw(" "));
            spans.extend(b);
        }
        if let Some(tg) = target {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(tg, style::muted()));
        }
        spans.push(Span::raw(" "));
        spans.extend(title);
        Line::from(spans)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: i64, status: &str) -> TaskInfo {
        TaskInfo { id, status: status.into(), title: format!("t{id}"), ..TaskInfo::default() }
    }

    fn view(tasks: Vec<TaskInfo>) -> ListView {
        let mut l = ListView::new(false, "p".into(), &config::DisplayOptions::default());
        l.width = 120;
        l.height = 40;
        l.set_tasks(tasks);
        l
    }

    fn render(l: &mut ListView) -> Vec<Line<'static>> {
        let header = chrome::header(&l.project_name, &[], Vec::new(), l.width);
        l.render(header, None)
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn sorts_tmux_first_and_finished_last() {
        let l = view(vec![task(1, "completed"), task(2, "pending"), task(3, "failed"), task(4, "tmux")]);
        let ids: Vec<i64> = l.tasks.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![4, 2, 3, 1]);
    }

    #[test]
    fn hides_finished_and_clamps_cursor() {
        let mut l = view(vec![task(1, "completed"), task(2, "pending")]);
        l.set_cursor(1);
        l.show_finished = false;
        l.apply_filter();
        assert_eq!(l.tasks.len(), 1);
        assert_eq!(l.cursor, 0);
    }

    #[test]
    fn status_labels() {
        let mut t = task(1, "running");
        t.current_step = "held".into();
        t.loop_iteration = 2;
        let l = view(vec![]);
        assert_eq!(l.status_text(&t), "● held [L2]");
        let mut tm = task(2, "tmux");
        tm.current_step = "pane".into();
        assert_eq!(l.status_text(&tm), "● pane [T]");
        let mut blocked = task(3, "pending");
        blocked.blocked_by = vec![9];
        assert_eq!(l.status_text(&blocked), "○ blocked");
    }

    #[test]
    fn status_words() {
        let l = view(vec![]);
        let cell = |status: &str, step: &str| {
            let mut t = task(1, status);
            t.current_step = step.into();
            l.status_text(&t)
        };
        assert_eq!(cell("completed", "x"), "✓ done");
        assert_eq!(cell("failed", "broken"), "✗ failed · broken");
        assert_eq!(cell("failed", ""), "✗ failed");
        assert_eq!(cell("merge-failed", "x"), "✗ merge failed");
        assert_eq!(cell("running", ""), "● running");
        assert_eq!(cell("awaiting-approval", "approve"), "◆ review · approve");
        assert_eq!(cell("awaiting-approval", ""), "◆ review");
        assert_eq!(cell("awaiting-children", ""), "⑂ waiting");
        assert_eq!(cell("finalizing", ""), "◔ finalizing");
        assert_eq!(cell("summarizing", ""), "◔ summarizing");
        assert_eq!(cell("summarizing_step", "s"), "◔ summarizing s");
        assert_eq!(cell("summarizing_step", ""), "◔ summarizing step");
        assert_eq!(cell("merge-blocked", ""), "◆ merge blocked");
        assert_eq!(cell("resolving-conflicts", ""), "◆ resolving");
        assert_eq!(cell("init", ""), "◌ starting");
        assert_eq!(cell("pending", ""), "○ pending");
        assert_eq!(cell("weird", ""), "○ weird");
        let mut tmux = task(1, "tmux");
        tmux.effective_status = "tmux".into();
        tmux.current_step = "pane".into();
        assert_eq!(l.status_text(&tmux), "▣ pane · tmux [T]");
        let mut kids = task(1, "awaiting-children");
        kids.waits_on = vec![2];
        assert_eq!(l.status_text(&kids), "⑂ waiting · 1 child");
        kids.waits_on = vec![2, 3];
        assert_eq!(l.status_text(&kids), "⑂ waiting · 2 children");
        let mut busy = task(1, "pending");
        busy.workdir_held_by = 4;
        assert_eq!(l.status_text(&busy), "○ workdir busy #4");
        let mut later = task(1, "pending");
        later.not_before = Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(48));
        assert!(l.status_text(&later).starts_with("○ until "));
        let mut detached = task(1, "running");
        detached.current_step = "s".into();
        detached.worktree_detached = true;
        assert_eq!(l.status_text(&detached), "● s [detached]");
    }

    #[test]
    fn deadlocked_pending_reads_and_styles_as_failed() {
        let mut blocked = task(2, "pending");
        blocked.blocked_by = vec![1];
        let l = view(vec![task(1, "failed"), blocked.clone()]);
        assert_eq!(l.status_text(&blocked), "✗ deadlocked");
        let mut l = l;
        let failed = l.tasks.iter().position(|t| t.id == 1).unwrap();
        l.set_cursor(failed);
        let lines = render(&mut l);
        let row = lines.iter().find(|line| text(line).contains("✗ deadlocked")).unwrap();
        let cell = row.spans.iter().find(|s| s.content.contains("deadlocked")).unwrap();
        assert_eq!(cell.style, style::state("failed"));
    }

    #[test]
    fn every_status_fits_the_width() {
        let statuses = [
            "pending", "init", "running", "awaiting-approval", "awaiting-children", "finalizing",
            "summarizing", "summarizing_step", "tmux", "merge-blocked", "resolving-conflicts",
            "completed", "failed", "merge-failed",
        ];
        let tasks: Vec<TaskInfo> = statuses
            .iter()
            .zip(1..)
            .map(|(s, id)| {
                let mut t = task(id, s);
                t.current_step = "a-rather-long-step-name".into();
                t.branch = "feature/some-branch".into();
                t.target_branch = "main".into();
                t.priority = ["low", "medium", "high", "urgent"][usize::try_from(id).unwrap() % 4].into();
                t.waits_on = vec![1, 2];
                t
            })
            .collect();
        for width in [60, 80, 120] {
            let mut l = view(tasks.clone());
            l.width = width;
            l.height = 40;
            let lines = render(&mut l);
            for line in &lines {
                assert!(line.width() <= width, "{width}: {:?}", text(line));
            }
            let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
            assert_eq!(selected.width(), width, "{:?}", text(selected));
        }
    }

    #[test]
    fn layout_lines() {
        let mut l = view(vec![task(7, "pending")]);
        let lines = render(&mut l);
        assert!(text(&lines[0]).starts_with("  作戦  p ─"));
        assert_eq!(text(&lines[1]), "");
        assert!(text(&lines[2]).contains("ID  P  Status"));
        let row = text(&lines[4]);
        assert!(row.starts_with("  7      ○ pending"), "{row:?}");
        assert_eq!(text(&lines[5]), "");
        assert!(text(&lines[6]).contains("q quit"));
    }

    #[test]
    fn scroll_indicator_when_rows_overflow() {
        let mut l = view((1..=12).map(|i| task(i, "pending")).collect());
        l.height = 15;
        let lines = render(&mut l);
        assert!(text(lines.last().unwrap()).ends_with(" · 1-8/12"));
        l.page_down();
        assert_eq!(l.cursor, 4);
    }

    #[test]
    fn footer_keeps_whole_hints_at_80() {
        let mut l = view(vec![task(1, "pending")]);
        l.width = 80;
        let footer = text(render(&mut l).last().unwrap());
        assert!(footer.contains("q quit") && footer.ends_with("ctrl+h help"), "{footer}");
        let full = ["↑/k up", "↓/j down", "enter task info", "l logs", "n new task", "c continue", "s stop", "q quit", "ctrl+h help"];
        for part in footer.trim_start().split(" · ") {
            assert!(full.contains(&part), "{part:?} in {footer:?}");
        }
    }

    #[test]
    fn empty_hints() {
        let mut l = view(vec![]);
        let hint = text(&render(&mut l)[2]);
        assert_eq!(hint, "  No tasks yet. Press n to create one, or :RunTask <workflow>.");
        let mut g = ListView::new(true, String::new(), &config::DisplayOptions::default());
        g.width = 120;
        g.set_tasks(vec![]);
        let hint = text(&render(&mut g)[2]);
        assert_eq!(hint, format!("  No tasks yet. Run {} tui inside a project to create one.", domain::instance::binary_name()));
    }

    #[test]
    fn truncation() {
        assert_eq!(truncate_or_pad("abcdefgh", 6), "abc...");
        assert_eq!(truncate_or_pad("abcd", 3), "abc");
        assert_eq!(truncate_or_pad("ab", 4), "ab  ");
        assert_eq!(truncate_or_pad("日本語のタイトル", 8), "日本 ...");
        assert_eq!(truncate_or_pad("日本語", 6), "日本語");
        assert_eq!(truncate_or_pad("日本語", 5), "日...");
        for width in 0..12 {
            for s in ["日本語のタイトル", "🚀 deploy 🚀", "abc"] {
                assert_eq!(str_width(&truncate_or_pad(s, width)), width, "{s:?} at {width}");
            }
        }
    }

    fn at(secs: i64) -> TaskInfo {
        let now = jiff::Timestamp::from_second(1_000_000_000).unwrap();
        TaskInfo { created_at: now - jiff::SignedDuration::from_secs(secs), ..TaskInfo::default() }
    }

    #[test]
    fn age_cells() {
        let now = jiff::Timestamp::from_second(1_000_000_000).unwrap();
        let cases = [(0, "0s"), (59, "59s"), (60, "1m"), (3599, "59m"), (3600, "1h"), (86_399, "23h"), (86_400, "1d"), (-30, "0s")];
        for (secs, want) in cases {
            assert_eq!(age_cell(&at(secs), now), want, "{secs}");
        }
    }

    #[test]
    fn step_cells() {
        let mut l = view(vec![]);
        l.step_counts = BTreeMap::from([("three".to_owned(), 3), ("none".to_owned(), 0)]);
        let cell = |status: &str, workflow: &str, index: i64, started: bool| {
            let mut t = task(1, status);
            t.workflow = workflow.into();
            t.step_index = index;
            t.started_at = started.then(jiff::Timestamp::now);
            l.step_cell(&t)
        };
        assert_eq!(cell("running", "unknown", 0, true), "-");
        assert_eq!(cell("running", "dynamic:4", 0, true), "-");
        assert_eq!(cell("running", "none", 0, true), "-");
        assert_eq!(cell("completed", "three", 0, true), "3/3");
        assert_eq!(cell("pending", "three", 0, false), "0/3");
        assert_eq!(cell("init", "three", 0, false), "0/3");
        assert_eq!(cell("running", "three", 1, true), "2/3");
        assert_eq!(cell("failed", "three", 2, true), "3/3");
        assert_eq!(cell("running", "three", 9, true), "3/3");
        let mut t = task(1, "running");
        t.workflow = "three".into();
        t.started_at = Some(jiff::Timestamp::now());
        l.global = true;
        assert_eq!(l.step_cell(&t), "-", "another project may define it otherwise");
    }

    fn header_cells(lines: &[Line]) -> Vec<String> {
        text(&lines[2]).split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn step_and_age_columns_drop_age_first() {
        let mut t = task(1, "running");
        t.workflow = "w".into();
        t.current_step = "a-rather-long-step-name".into();
        t.created_at = jiff::Timestamp::now();
        let mut l = view(vec![t]);
        l.step_counts = BTreeMap::from([("w".to_owned(), 2)]);
        let at_width = |l: &mut ListView, width| {
            l.width = width;
            let lines = render(l);
            for line in &lines {
                assert!(line.width() <= width, "{width}: {:?}", text(line));
            }
            header_cells(&lines)
        };
        assert_eq!(at_width(&mut l, 120), ["ID", "P", "Status", "Step", "Age", "Title"]);
        let row = text(&render(&mut l)[4]);
        assert!(row.contains(" 1/2 ") && row.contains(" 0s "), "{row:?}");
        // ID 3, P 2, Status 26, spacing 5: Step needs 6 more, Age 5 more.
        assert_eq!(at_width(&mut l, 36 + 6 + 5 + 15), ["ID", "P", "Status", "Step", "Age", "Title"]);
        assert_eq!(at_width(&mut l, 36 + 6 + 5 + 14), ["ID", "P", "Status", "Step", "Title"]);
        assert_eq!(at_width(&mut l, 36 + 6 + 14), ["ID", "P", "Status", "Title"]);
    }

    fn body(lines: &[Line]) -> Vec<String> {
        lines.iter().skip(4).take_while(|l| !text(l).is_empty()).map(text).collect()
    }

    #[test]
    fn group_headings() {
        let mut l = view(vec![task(1, "completed"), task(2, "pending"), task(3, "tmux")]);
        let rows = body(&render(&mut l));
        assert_eq!(rows.len(), 6, "{rows:?}");
        assert_eq!([&rows[0], &rows[2], &rows[4]], ["  tmux", "  active", "  finished"]);
        assert_eq!(l.selected().map(|t| t.id), Some(3), "the cursor sits on a row");
        let lines = render(&mut l);
        let heading = lines.iter().find(|line| text(line) == "  active").unwrap();
        assert_eq!(heading.style, style::subtle());

        let mut one = view(vec![task(1, "pending"), task(2, "pending")]);
        assert!(body(&render(&mut one)).iter().all(|r| r.contains("○ pending")));

        l.branch_view = true;
        l.apply_filter();
        assert!(!body(&render(&mut l)).iter().any(|r| r.trim() == "active"), "none in branch view");

        let mut hidden = view(vec![task(1, "completed"), task(2, "pending")]);
        hidden.show_finished = false;
        hidden.apply_filter();
        assert_eq!(body(&render(&mut hidden)).len(), 1);
    }

    #[test]
    fn scrolling_with_headings_keeps_cursor_and_height() {
        let mut tasks: Vec<TaskInfo> = (1..=10).map(|i| task(i, "completed")).collect();
        tasks.extend((11..=20).map(|i| task(i, "pending")));
        let mut l = view(tasks);
        l.height = 15;
        let visible = l.visible_rows();
        for step in 0..25 {
            let lines = render(&mut l);
            assert!(lines.len() <= l.height, "{step}");
            let shown = body(&lines);
            assert!(shown.len() <= visible);
            assert!(shown.iter().any(|r| r.contains(&format!(" {} ", l.tasks[l.cursor].id))), "{step}: {shown:?}");
            let footer = text(lines.last().unwrap());
            let task_rows = shown.iter().filter(|r| r.contains('○') || r.contains('✓')).count();
            let range = footer.rsplit(" · ").next().unwrap().to_owned();
            let (a, rest) = range.split_once('-').unwrap();
            let (b, total) = rest.split_once('/').unwrap();
            let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
            assert_eq!(b + 1 - a, task_rows, "{range}");
            assert_eq!(total, "20");
            l.move_down();
        }
        assert_eq!(l.cursor, 19);
        l.goto_top();
        assert_eq!(text(&render(&mut l)[4]), "  active", "the first heading shows at the top");
        l.goto_index(10);
        assert_eq!(l.selected().map(|t| t.id), Some(10));
        let shown = body(&render(&mut l));
        let at = shown.iter().position(|r| r.contains(" 10 ")).unwrap();
        assert_eq!(shown.get(at - 1).map(String::as_str), Some("  finished"), "{shown:?}");

        l.goto_bottom();
        let lines = render(&mut l);
        assert!(lines.len() <= l.height);
        assert_eq!(l.selected().map(|t| t.id), Some(1));
        assert!(body(&lines).iter().any(|r| r.contains(" 1 ")), "G shows the last row");
        assert!(text(lines.last().unwrap()).ends_with("-20/20"), "{:?}", text(lines.last().unwrap()));
        let half = l.half_page();
        l.page_up();
        assert_eq!(l.cursor, 19 - half);
        let lines = render(&mut l);
        assert!(body(&lines).len() <= visible && lines.len() <= l.height);
        assert!(body(&lines).iter().any(|r| r.contains(&format!(" {} ", l.tasks[l.cursor].id))));
        l.page_down();
        assert_eq!(l.cursor, 19);
    }

    #[test]
    fn search_state_recomputes_on_refresh() {
        let mut alpha = task(1, "pending");
        alpha.title = "alpha one".into();
        let mut beta = task(2, "pending");
        beta.title = "alpha two".into();
        let mut l = view(vec![alpha.clone(), beta.clone(), task(3, "pending")]);
        l.search_and_jump("ALPHA", true);
        assert!(l.has_active_search());
        assert_eq!(l.matched.len(), 2);
        l.next_match(false);
        let current = l.matched[l.current_match];
        assert_eq!(l.tasks[current].id, 1);
        let footer = text(render(&mut l).last().unwrap());
        assert!(footer.starts_with("  /ALPHA [2/2]  n next match"), "{footer}");
        l.set_tasks(vec![alpha.clone(), task(3, "pending")]);
        assert_eq!((l.matched.len(), l.current_match), (1, 0));
        assert_eq!(l.tasks[l.matched[0]].id, 1);
        alpha.title = "gone".into();
        l.set_tasks(vec![alpha, task(3, "pending")]);
        assert!(!l.has_active_search() && l.matched.is_empty());
        let footer = text(render(&mut l).last().unwrap());
        assert!(footer.contains("n new task"), "{footer}");
        l.search_and_jump("nothing", true);
        assert!(!l.has_active_search(), "a search without matches is not active");
    }

    #[test]
    fn refresh_keeps_the_current_match_on_its_task() {
        let titled = |id: i64, title: &str| TaskInfo { title: title.into(), ..task(id, "pending") };
        let mut l = view(vec![titled(3, "alpha"), titled(2, "beta"), titled(1, "alpha")]);
        l.search_and_jump("alpha", true);
        assert_eq!(l.tasks[l.matched[l.current_match]].id, 3);
        l.set_tasks(vec![titled(4, "alpha"), titled(3, "alpha"), titled(2, "beta"), titled(1, "alpha")]);
        assert_eq!(l.tasks[l.matched[l.current_match]].id, 3, "a new row above does not move the match");
        let footer = text(render(&mut l).last().unwrap());
        assert!(footer.starts_with("  /alpha [2/3]"), "{footer}");
    }

    /// The display column where the title starts on a plain row.
    fn title_column(line: &Line, title_start: &str) -> usize {
        let full = text(line);
        let byte = full.find(title_start).unwrap();
        str_width(full.get(..byte).unwrap_or_default())
    }

    #[test]
    fn wide_titles_keep_columns_aligned() {
        let titles = ["日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます、終わりはまだ見えません", "🚀 deploy 🚀", "plain title"];
        let tasks: Vec<TaskInfo> = titles
            .iter()
            .zip(1..)
            .map(|(title, id)| TaskInfo { id, status: "pending".into(), title: (*title).into(), ..TaskInfo::default() })
            .collect();
        for width in [80, 120] {
            let mut l = view(tasks.clone());
            l.width = width;
            l.set_cursor(2);
            let lines = render(&mut l);
            for line in &lines {
                assert!(line.width() <= width, "{width}: {:?}", text(line));
            }
            let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
            assert_eq!(selected.width(), width);
            let cols: Vec<usize> = titles
                .iter()
                .map(|t| {
                    let first: String = t.chars().take(2).collect();
                    let line = lines.iter().find(|l| text(l).contains(&first)).unwrap();
                    title_column(line, &first)
                })
                .collect();
            let header = title_column(&lines[2], "Title");
            assert!(cols.iter().all(|c| *c == header), "{width}: {cols:?} vs {header}");
            let long = lines.iter().find(|l| text(l).contains("日本")).unwrap();
            assert!(text(long).trim_end().ends_with("..."), "{:?}", text(long));
        }
    }

    fn child(id: i64, status: &str, fanout: Option<i64>, follow: Option<i64>) -> TaskInfo {
        TaskInfo {
            fanout_parent: fanout.map(|p| proto::task::FanoutParentInfo { task_id: p, step: "s".into(), item: format!("i{id}") }),
            follow_up_of: follow,
            ..task(id, status)
        }
    }

    #[test]
    fn subtrees_stay_in_their_root_group() {
        let tasks = vec![
            task(1, "completed"),
            child(2, "running", Some(1), None),
            child(3, "pending", None, Some(1)),
            child(4, "pending", None, Some(3)),
            task(5, "pending"),
        ];
        let mut l = view(tasks);
        let rows = body(&render(&mut l));
        let shown: Vec<String> = rows.iter().map(|r| r.trim_end().to_owned()).collect();
        assert_eq!(shown[0], "  active");
        assert!(shown[1].ends_with(" t5"), "{shown:?}");
        assert_eq!(shown[2], "  finished");
        assert!(shown[3].ends_with(" t1"), "{shown:?}");
        assert!(shown[4].ends_with(" ├═t2"), "{shown:?}");
        assert!(shown[5].ends_with(" └┄t3"), "{shown:?}");
        assert!(shown[6].ends_with("   └┄t4"), "{shown:?}");
        assert_eq!(shown.len(), 7);
        assert_eq!(l.tasks.iter().map(|t| t.id).collect::<Vec<_>>(), vec![5, 1, 2, 3, 4]);
        l.set_cursor(1);
        l.move_down();
        assert_eq!(l.selected().map(|t| t.id), Some(2), "down from the parent selects its first child");
        let lines = render(&mut l);
        let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
        assert!(text(selected).trim_end().ends_with("├═t2"), "{:?}", text(selected));

        l.show_finished = false;
        l.apply_filter();
        let shown: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
        assert_eq!(shown.len(), 4, "one group, no headings: {shown:?}");
        assert!(shown.iter().any(|r| r.ends_with(" t2")), "a hidden parent leaves a root: {shown:?}");
        assert!(shown.iter().any(|r| r.ends_with(" t3")) && shown.iter().any(|r| r.ends_with(" └┄t4")), "{shown:?}");
    }

    #[test]
    fn connectors_carry_their_edge_style() {
        let mut l = view(vec![task(1, "pending"), child(2, "pending", Some(1), None), child(3, "pending", None, Some(1))]);
        l.set_cursor(0);
        let lines = render(&mut l);
        let span = |glyph: &str| {
            lines.iter().flat_map(|l| l.spans.iter()).find(|s| s.content.contains(glyph)).map(|s| s.style).unwrap()
        };
        assert_eq!(span("├═"), style::accent());
        assert_eq!(span("└┄"), style::active());
    }

    #[test]
    fn branch_view_merges_relation_edges() {
        let mut parent = task(1, "pending");
        parent.branch = "p".into();
        let mut owned = child(3, "pending", Some(1), None);
        owned.branch = "c".into();
        owned.target_branch = "q".into();
        let mut other = task(2, "pending");
        other.branch = "q".into();
        let mut l = view(vec![parent, other, owned, child(4, "pending", None, Some(1))]);
        l.branch_view = true;
        l.show_branch = true;
        l.apply_filter();
        let shown: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
        assert_eq!(l.tasks.iter().map(|t| t.id).collect::<Vec<_>>(), vec![2, 3, 1, 4]);
        assert!(shown[1].contains("│ └─c "), "the branch edge wins: {shown:?}");
        assert!(shown[3].contains("  └┄ "), "{shown:?}");
        assert!(!shown.iter().any(|r| r.contains("t4") && r.contains("┄t4")), "no title connector: {shown:?}");
    }

    #[test]
    fn deep_wide_titles_keep_the_width() {
        let titles = ["日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます", "🚀 deploy 🚀 and some more words to make it long enough", "plain"];
        let mut tasks = vec![task(1, "pending")];
        for id in 2..=14 {
            let mut t = child(id, "pending", None, Some(id - 1));
            t.title = titles[usize::try_from(id).unwrap() % 3].into();
            tasks.push(t);
        }
        for width in [60, 80, 120] {
            let mut l = view(tasks.clone());
            l.width = width;
            for cursor in [0, 6, 13] {
                l.set_cursor(cursor);
                let lines = render(&mut l);
                let header = title_column(&lines[2], "Title");
                for line in &lines {
                    assert!(line.width() <= width, "{width}: {:?}", text(line));
                }
                for line in lines.iter().skip(4).take(14).filter(|l| l.style != style::selected()) {
                    let full = text(line);
                    assert_eq!(line.width(), lines[2].width(), "{width}: {full:?}");
                    if let Some(at) = full.find(['└', '│']) {
                        assert!(str_width(full.get(..at).unwrap()) >= header, "{width}: {full:?}");
                    }
                }
                let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
                assert_eq!(selected.width(), width);
            }
            // The indent takes no columns from the others.
            let flat: Vec<TaskInfo> = tasks.iter().cloned().map(|t| TaskInfo { follow_up_of: None, ..t }).collect();
            let mut f = view(flat);
            f.width = width;
            assert_eq!(text(&render(&mut f)[2]), text(&render(&mut l)[2]), "{width}");
            if width == 120 {
                continue;
            }
            let lines = render(&mut l);
            let cut = lines.iter().find(|l| text(l).contains("└┄日本")).unwrap();
            assert!(text(cut).trim_end().ends_with("..."), "{:?}", text(cut));
        }
    }

    #[test]
    fn deep_branch_view_rows_fit_the_screen() {
        let mut tasks = Vec::new();
        for id in 1..=8 {
            let mut t = child(id, "pending", None, (id > 1).then(|| id - 1));
            t.branch = format!("sakusen/{id}-a-rather-long-branch-name");
            t.title = "日本語のタイトル 🚀 and more".into();
            tasks.push(t);
        }
        for width in [60, 80, 120] {
            let mut l = view(tasks.clone());
            l.width = width;
            l.branch_view = true;
            l.show_branch = true;
            l.apply_filter();
            for cursor in [0, 7] {
                l.set_cursor(cursor);
                let lines = render(&mut l);
                for line in &lines {
                    assert!(line.width() <= width, "{width}: {:?}", text(line));
                }
                for line in lines.iter().skip(4).take(8) {
                    assert_eq!(line.width(), width, "{width}: {:?}", text(line));
                    if width < 120 {
                        assert!(text(line).trim_end().ends_with("..."), "{width}: {:?}", text(line));
                    }
                }
            }
        }
    }

    #[test]
    fn tree_rows_number_and_search_in_tree_order() {
        let tasks = vec![task(1, "pending"), child(2, "pending", Some(1), None), child(3, "pending", None, Some(1)), child(4, "pending", None, Some(3)), task(5, "pending")];
        let mut l = view(tasks);
        l.show_line_numbers = true;
        let rows = body(&render(&mut l));
        let leads: Vec<(String, String)> = rows
            .iter()
            .map(|r| {
                let mut words = r.split_whitespace();
                (words.next().unwrap_or("").to_owned(), r.trim_end().rsplit(' ').next().unwrap_or("").to_owned())
            })
            .collect();
        let want = [("1", "t5"), ("2", "t1"), ("3", "├═t2"), ("4", "└┄t3"), ("5", "└┄t4")];
        assert_eq!(leads, want.map(|(n, t)| (n.to_owned(), t.to_owned())), "{rows:?}");

        l.set_cursor(0);
        l.search_and_jump("t4", true);
        assert_eq!(l.selected().map(|t| t.id), Some(4));
        let lines = render(&mut l);
        let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
        assert_eq!(selected.width(), l.width);
        assert!(text(selected).trim_end().ends_with("  └┄t4"), "{:?}", text(selected));

        l.search_and_jump("t", true);
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push(l.selected().map_or(0, |t| t.id));
            l.next_match(false);
        }
        assert_eq!(seen, vec![4, 5, 1, 2, 3], "matches follow the tree order from the cursor");
    }

    fn ids(l: &ListView) -> Vec<i64> {
        l.tasks.iter().map(|t| t.id).collect()
    }

    /// Root 1 with fanout 2 (follow-up 3 under it) and fanout 4, all done,
    /// and a live root 5 with a running follow-up 6.
    fn finished_family() -> Vec<TaskInfo> {
        vec![
            task(1, "completed"),
            child(2, "completed", Some(1), None),
            child(3, "failed", None, Some(2)),
            child(4, "merge-failed", Some(1), None),
            task(5, "pending"),
            child(6, "running", None, Some(5)),
        ]
    }

    #[test]
    fn finished_subtrees_start_folded() {
        let l = view(finished_family());
        assert_eq!(ids(&l), vec![5, 6, 1]);

        let mut live = finished_family();
        live[2].status = "pending".into();
        assert_eq!(ids(&view(live)), vec![5, 6, 1, 4, 2, 3], "one live grandchild keeps it open");

        let review = vec![
            task(1, "awaiting-approval"),
            child(2, "completed", Some(1), None),
            child(3, "completed", Some(1), None),
        ];
        assert_eq!(ids(&view(review)), vec![1], "the parent's own status does not matter");

        let mut hidden = view(finished_family());
        hidden.show_finished = false;
        hidden.apply_filter();
        assert_eq!(ids(&hidden), vec![5, 6]);
    }

    #[test]
    fn fold_choices_survive_refreshes() {
        let mut l = view(finished_family());
        l.set_cursor(2);
        l.toggle_fold();
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2], "2's finished subtree stays folded by default");
        assert_eq!(l.selected().map(|t| t.id), Some(1));
        l.set_tasks(finished_family());
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2]);
        let mut more = finished_family();
        more.push(task(7, "completed"));
        more.push(child(8, "completed", None, Some(7)));
        l.set_tasks(more);
        assert_eq!(ids(&l), vec![5, 6, 7, 1, 4, 2], "a new parent gets the default");
        l.update_task(child(4, "completed", Some(1), None));
        assert_eq!(ids(&l), vec![5, 6, 7, 1, 4, 2]);
        l.branch_view = true;
        l.apply_filter();
        assert_eq!(ids(&l), vec![7, 5, 6, 1, 4, 2], "a choice holds in the branch view");
        l.branch_view = false;
        l.show_finished = false;
        l.apply_filter();
        l.show_finished = true;
        l.apply_filter();
        assert_eq!(ids(&l), vec![5, 6, 7, 1, 4, 2]);
    }

    #[test]
    fn space_folds_and_unfolds() {
        let mut l = view(finished_family());
        l.set_cursor(0);
        l.toggle_fold();
        assert_eq!(ids(&l), vec![5, 1]);
        assert_eq!(l.selected().map(|t| t.id), Some(5), "the parent stays selected");
        l.toggle_fold();
        assert_eq!(ids(&l), vec![5, 6, 1]);

        l.set_cursor(1);
        l.toggle_fold();
        assert_eq!(ids(&l), vec![5, 1], "a childless child folds its parent");
        assert_eq!(l.selected().map(|t| t.id), Some(5));

        let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
        flat.set_cursor(1);
        flat.toggle_fold();
        assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1), "a childless root changes nothing");
        view(vec![]).toggle_fold();
    }

    #[test]
    fn fold_all_keeps_the_selection_or_its_root() {
        let mut live = finished_family();
        live[2].status = "pending".into();
        let mut l = view(live);
        l.set_cursor(5);
        assert_eq!(l.selected().map(|t| t.id), Some(3));
        l.fold_all(true);
        assert_eq!(ids(&l), vec![5, 1]);
        assert_eq!(l.selected().map(|t| t.id), Some(1));
        l.set_cursor(0);
        l.fold_all(false);
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2, 3]);
        assert_eq!(l.selected().map(|t| t.id), Some(5));
        l.set_cursor(5);
        l.fold_all(false);
        assert_eq!(l.selected().map(|t| t.id), Some(3));

        let mut more = finished_family();
        more[2].status = "pending".into();
        more.push(task(7, "completed"));
        more.push(child(8, "completed", None, Some(7)));
        l.set_tasks(more);
        assert_eq!(ids(&l), vec![5, 6, 7, 1, 4, 2, 3], "a parent that appears later gets the default");

        let mut l = view(finished_family());
        l.show_finished = false;
        l.apply_filter();
        l.fold_all(false);
        l.show_finished = true;
        l.apply_filter();
        assert_eq!(ids(&l), vec![5, 6, 1], "a parent filtered out keeps the default");
    }

    #[test]
    fn the_default_follows_status_changes() {
        let mut live = finished_family();
        live[2].status = "pending".into();
        let mut l = view(live);
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2, 3]);
        l.update_task(child(3, "completed", None, Some(2)));
        assert_eq!(ids(&l), vec![5, 6, 1]);
        l.update_task(child(3, "running", None, Some(2)));
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2, 3]);
    }

    #[test]
    fn folding_from_the_bottom_keeps_the_window_full() {
        let mut tasks = Vec::new();
        for root in 0..10 {
            let id = root * 10 + 1;
            tasks.push(task(id, "pending"));
            for c in 1..=4 {
                tasks.push(child(id + c, "running", Some(id), None));
            }
        }
        let mut l = view(tasks);
        l.height = 24;
        l.goto_bottom();
        render(&mut l);
        l.fold_all(true);
        assert_eq!(l.tasks.len(), 10);
        assert_eq!(body(&render(&mut l)).len(), 10, "every root row shows");
        assert_eq!(l.selected().map(|t| t.id), Some(1));
    }

    #[test]
    fn folded_rows_keep_groups_and_mark_the_title() {
        let mut l = view(finished_family());
        let rows: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
        assert_eq!(rows.len(), 5, "{rows:?}");
        assert_eq!([rows[0].as_str(), rows[3].as_str()], ["  active", "  finished"]);
        assert!(rows[4].ends_with(" ▸3 t1"), "{rows:?}");
        let marker = render(&mut l)
            .iter()
            .flat_map(|line| line.spans.clone())
            .find(|s| s.content.starts_with('▸'))
            .map(|s| s.style);
        assert_eq!(marker, Some(style::subtle()));

        l.branch_view = true;
        l.show_branch = true;
        l.apply_filter();
        let rows: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
        let folded = rows.iter().find(|r| r.contains("t1")).unwrap();
        assert!(folded.contains("└─") && folded.ends_with(" ▸3 t1"), "{rows:?}");
        assert_eq!(folded.matches('▸').count(), 1, "no marker on the branch: {folded:?}");
    }

    #[test]
    fn folded_wide_titles_keep_the_width() {
        let titles = ["日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます", "🚀 deploy 🚀 and some more words to make it long enough", "plain"];
        let mut tasks = vec![task(1, "pending")];
        for id in 2..=14 {
            let mut t = child(id, if id > 8 { "completed" } else { "pending" }, None, Some(id - 1));
            t.title = titles[usize::try_from(id).unwrap() % 3].into();
            tasks.push(t);
        }
        for branch_view in [false, true] {
            for width in [60, 80, 120] {
                let mut l = view(tasks.clone());
                l.width = width;
                l.branch_view = branch_view;
                l.show_branch = branch_view;
                l.apply_filter();
                assert_eq!(l.tasks.len(), 8, "8 hides 9..=14");
                for cursor in [0, 7] {
                    l.set_cursor(cursor);
                    let lines = render(&mut l);
                    assert!(lines.iter().any(|line| text(line).contains("▸6 ")));
                    for line in lines.iter().skip(4).take(8) {
                        let want = if line.style == style::selected() { width } else { lines[2].width() };
                        assert_eq!(line.width(), want, "{width}: {:?}", text(line));
                    }
                }
            }
        }
    }

    #[test]
    fn search_and_goto_see_visible_rows_only() {
        let mut l = view(finished_family());
        l.search_and_jump("t3", true);
        assert!(!l.has_active_search(), "a folded child is not matched");
        l.goto_index(2);
        assert_eq!(l.selected().map(|t| t.id), Some(1));
        l.goto_index(3);
        assert_eq!(l.selected().map(|t| t.id), Some(1), "past the visible rows");
    }

    /// `finished_family` with 3 live: every parent open.
    fn live_family() -> Vec<TaskInfo> {
        let mut live = finished_family();
        live[2].status = "pending".into();
        live
    }

    fn sel(l: &ListView) -> Option<i64> {
        l.selected().map(|t| t.id)
    }

    fn select_id(l: &mut ListView, id: i64) {
        let row = l.row_of(id).unwrap();
        l.set_cursor(row);
    }

    #[test]
    fn zo_opens_one_level() {
        let mut l = view(finished_family());
        select_id(&mut l, 1);
        l.set_fold(false);
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2], "2 stays folded");
        assert_eq!(sel(&l), Some(1));

        let mut l = view(live_family());
        select_id(&mut l, 1);
        l.set_fold(false);
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2, 3], "already open");
        l.update_task(child(3, "completed", None, Some(2)));
        assert_eq!(ids(&l), vec![5, 6, 1], "no override was written");

        let mut l = view(live_family());
        for id in [6, 3] {
            select_id(&mut l, id);
            l.set_fold(false);
            assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 4, 2, 3], Some(id)), "childless {id}");
        }
        let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
        flat.set_cursor(1);
        flat.set_fold(false);
        assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1));
    }

    #[test]
    fn zc_closes_the_row_or_its_parent() {
        let mut l = view(live_family());
        select_id(&mut l, 2);
        l.set_fold(true);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 4, 2], Some(2)));
        select_id(&mut l, 6);
        l.set_fold(true);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 1, 4, 2], Some(5)), "a childless child closes its parent");

        let mut l = view(finished_family());
        select_id(&mut l, 1);
        l.set_fold(true);
        assert_eq!(ids(&l), vec![5, 6, 1], "already folded");
        l.update_task(child(3, "pending", None, Some(2)));
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2, 3], "no override was written");

        let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
        flat.set_cursor(1);
        flat.set_fold(true);
        assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1), "a childless root changes nothing");
        view(vec![]).set_fold(true);
    }

    #[test]
    fn subtree_folds_reach_hidden_descendants() {
        let mut l = view(finished_family());
        select_id(&mut l, 1);
        l.set_subtree_fold(false);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 4, 2, 3], Some(1)), "hidden 2 opened too");
        l.set_tasks(finished_family());
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2, 3], "the choices survive a refresh");

        let mut l = view(live_family());
        select_id(&mut l, 1);
        l.set_subtree_fold(true);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)));
        l.set_fold(false);
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2], "2 was closed too");
        l.set_tasks(live_family());
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2]);

        let mut l = view(live_family());
        select_id(&mut l, 2);
        l.set_fold(true);
        select_id(&mut l, 4);
        l.set_subtree_fold(false);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 4, 2], Some(4)), "zO on a childless row");

        let mut l = view(live_family());
        select_id(&mut l, 6);
        l.set_subtree_fold(true);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 1, 4, 2, 3], Some(5)), "zC from the parent");

        let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
        flat.set_cursor(1);
        flat.set_subtree_fold(true);
        flat.set_subtree_fold(false);
        assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1));
    }

    #[test]
    fn subtree_close_selects_the_nearest_visible_ancestor() {
        let mut l = view(live_family());
        select_id(&mut l, 3);
        l.set_subtree_fold(true);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 4, 2], Some(2)));
        select_id(&mut l, 4);
        l.goto_parent();
        assert_eq!(sel(&l), Some(1));
        l.set_subtree_fold(true);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)));
    }

    #[test]
    fn subtree_toggle_opens_or_closes() {
        let mut l = view(live_family());
        select_id(&mut l, 1);
        l.toggle_subtree_fold();
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)), "open: like zC");
        l.set_fold(false);
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2], "2 was closed too");
        l.set_fold(true);
        l.toggle_subtree_fold();
        assert_eq!(ids(&l), vec![5, 6, 1, 4, 2, 3], "folded: like zO");
        select_id(&mut l, 3);
        l.toggle_subtree_fold();
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 4, 2], Some(2)), "childless child: zC from the parent");

        let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
        flat.set_cursor(1);
        flat.toggle_subtree_fold();
        assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1));
    }

    #[test]
    fn zx_restores_the_defaults() {
        let mut l = view(finished_family());
        l.fold_all(false);
        select_id(&mut l, 3);
        l.reset_folds();
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)), "3 hidden: its nearest visible ancestor");

        select_id(&mut l, 5);
        l.toggle_fold();
        assert_eq!(ids(&l), vec![5, 1]);
        l.reset_folds();
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(5)));
    }

    #[test]
    fn zj_zk_visit_parents_only() {
        let mut l = view(live_family());
        select_id(&mut l, 5);
        let mut seen = vec![];
        for _ in 0..4 {
            l.next_parent(true);
            seen.push(sel(&l));
        }
        assert_eq!(seen, [Some(1), Some(2), Some(2), Some(2)], "skips 6 and 4, stops at the end");
        select_id(&mut l, 2);
        l.set_fold(true);
        select_id(&mut l, 5);
        l.next_parent(true);
        l.next_parent(true);
        assert_eq!(sel(&l), Some(2), "a folded parent counts");
        let mut seen = vec![];
        for _ in 0..3 {
            l.next_parent(false);
            seen.push(sel(&l));
        }
        assert_eq!(seen, [Some(1), Some(5), Some(5)]);

        let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
        flat.next_parent(true);
        assert_eq!(flat.cursor, 0);
        flat.set_cursor(1);
        flat.next_parent(false);
        assert_eq!(flat.cursor, 1);
    }

    #[test]
    fn bracket_z_moves_to_the_parent_and_subtree_end() {
        let mut l = view(live_family());
        select_id(&mut l, 3);
        l.goto_parent();
        assert_eq!(sel(&l), Some(2), "a grandchild goes to its direct parent");
        l.goto_parent();
        assert_eq!(sel(&l), Some(1));
        l.goto_parent();
        assert_eq!(sel(&l), Some(1), "a root stays");

        l.goto_subtree_end();
        assert_eq!(sel(&l), Some(3), "an open parent: its last visible row");
        select_id(&mut l, 4);
        l.goto_subtree_end();
        assert_eq!(sel(&l), Some(3), "a childless child: its parent's subtree end");
        select_id(&mut l, 2);
        l.set_fold(true);
        l.goto_subtree_end();
        assert_eq!(sel(&l), Some(2), "a folded parent stays");
        select_id(&mut l, 6);
        l.goto_subtree_end();
        assert_eq!(sel(&l), Some(6));

        let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
        flat.goto_subtree_end();
        assert_eq!(flat.cursor, 0, "a childless root stays");
        view(vec![]).goto_subtree_end();
    }

    #[test]
    fn recursive_folds_use_the_branch_view_tree() {
        let on_branch =
            |id, branch: &str, target: &str| TaskInfo { branch: branch.into(), target_branch: target.into(), ..task(id, "pending") };
        let mut l = view(vec![on_branch(1, "r", ""), on_branch(7, "x", "r"), child(8, "pending", Some(7), None)]);
        assert_eq!(ids(&l)[0..2], [7, 8], "7 is a root outside the branch view");
        l.branch_view = true;
        l.apply_filter();
        assert_eq!(ids(&l), vec![1, 7, 8]);
        select_id(&mut l, 1);
        l.set_subtree_fold(true);
        assert_eq!(ids(&l), vec![1]);
        l.set_fold(false);
        assert_eq!(ids(&l), vec![1, 7], "the branch child was closed too");
    }
}
