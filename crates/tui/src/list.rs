//! The task list screen.

use crate::chrome;
use crate::help;
use crate::style;
use crate::tree::{self, TreeEntry};
use proto::task::TaskInfo;
use ratatui::text::{Line, Span};
use std::collections::BTreeSet;

/// Lines of the list screen around its rows: title, blank, header, header
/// border, blank, footer and the bottom margin.
const CHROME: usize = 7;

/// Frames of the loading spinner.
const SPINNER: [&str; 8] = ["⣾ ", "⣽ ", "⣻ ", "⢿ ", "⡿ ", "⣟ ", "⣯ ", "⣷ "];

/// Statuses that end a task (`task.Status.IsTerminal`).
pub(crate) fn is_terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "merge-failed")
}

/// Computed column widths.
#[derive(Debug, Default, Clone, Copy)]
struct Widths {
    line_num: usize,
    id: usize,
    pri: usize,
    status: usize,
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
    /// Row indices matching the current search.
    pub(crate) matched: Vec<usize>,
    pub(crate) current_match: usize,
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
        let mut rows: Vec<TaskInfo> = self
            .all_tasks
            .iter()
            .filter(|t| self.show_finished || !is_terminal(&t.status))
            .cloned()
            .collect();
        rows.sort_by_key(|t| sort_group(&t.status));
        if self.branch_view {
            let (ordered, entries) = tree::build(rows);
            self.tasks = ordered;
            self.tree = entries;
        } else {
            self.tasks = rows;
            self.tree.clear();
        }
        if self.cursor >= self.tasks.len() {
            self.cursor = self.tasks.len().saturating_sub(1);
        }
        self.ensure_visible();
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

    /// Rows that fit.
    pub(crate) fn visible_rows(&self) -> usize {
        self.height.saturating_sub(CHROME + self.extra_lines).max(1)
    }

    fn ensure_visible(&mut self) {
        let visible = self.visible_rows();
        if self.cursor < self.scroll_offset {
            self.scroll_offset = self.cursor;
        }
        if self.cursor >= self.scroll_offset + visible {
            self.scroll_offset = self.cursor + 1 - visible;
        }
    }

    // --- search ---

    fn perform_search(&mut self, query: &str) {
        let query = query.to_lowercase();
        self.matched = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| title_or_input(t).to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect();
        self.current_match = 0;
    }

    pub(crate) fn search_and_jump(&mut self, query: &str, forward: bool) {
        self.perform_search(query);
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

    /// `n` while matches exist, or `N` with `forward` inverted.
    pub(crate) fn next_match(&mut self, forward: bool) {
        let n = self.matched.len();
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
    }

    // --- rendering ---

    fn compute_widths(&self) -> Widths {
        let mut w = Widths { pri: 2, ..Widths::default() };
        if self.show_line_numbers {
            w.line_num = digits(self.tasks.len()).max(2);
        }
        // `project` starts at the width of its `Project` header.
        let (mut id, mut status, mut project, mut branch, mut target) = (2, 10, 6, 8, 6);
        for (i, t) in self.tasks.iter().enumerate() {
            id = id.max(t.id.to_string().len());
            status = status.max(self.status_text(t).chars().count());
            if self.global {
                project = project.max(project_name_for(t).chars().count());
            }
            if self.show_branch {
                let mut bw = t.branch.chars().count();
                if self.branch_view
                    && let Some(e) = self.tree.get(i)
                {
                    bw += (e.depth + 1) * 2;
                }
                branch = branch.max(bw);
            }
            if self.show_target {
                target = target.max(t.target_branch.chars().count());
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
        if self.show_branch {
            spacing += 1;
            fixed += w.branch;
        }
        if self.show_target {
            spacing += 1;
            fixed += w.target;
        }
        w.title = self.width.saturating_sub(fixed + spacing).max(15);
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
            let w = self.compute_widths();
            let header = self.header_text(&w);
            let border = "─".repeat(header.chars().count());
            lines.push(Line::styled(header, style::header()));
            lines.push(Line::styled(border, style::faint()));
            let end = (self.scroll_offset + self.visible_rows()).min(self.tasks.len());
            for i in self.scroll_offset..end {
                lines.push(self.row_line(i, &w));
            }
            if self.scroll_offset > 0 || end < self.tasks.len() {
                scroll = Some((self.scroll_offset + 1, end));
            }
        }
        lines.push(Line::raw(""));
        let footer = footer_override.unwrap_or_else(|| {
            let trail = scroll
                .map(|(first, last)| vec![Span::styled(format!("{first}-{last}/{}", self.tasks.len()), style::subtle())])
                .unwrap_or_default();
            chrome::footer_with(Vec::new(), help::LIST_HINTS, trail, self.width)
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
        format!(
            "{gutter} {:<id$} {:<pri$}{project} {:<status$}{mid} {:<title$}",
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

    fn row_line(&self, index: usize, w: &Widths) -> Line<'static> {
        let Some(t) = self.tasks.get(index) else {
            return Line::raw("");
        };
        let selected = index == self.cursor;
        let matched = self.matched.contains(&index);
        let status = self.status_text(t);
        let id = truncate_or_pad(&format!("{:<2}", t.id), w.id);
        let pri = truncate_or_pad(style::priority_badge(&t.priority), 2);
        let status_cell = truncate_or_pad(&status, w.status);
        let title = truncate_or_pad(title_or_input(t), w.title);
        let branch = self.show_branch.then(|| match (self.branch_view, self.tree.get(index)) {
            (true, Some(e)) => e.branch_cell(&t.branch, w.branch),
            _ => truncate_or_pad(&t.branch, w.branch),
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
            if let Some(b) = &branch {
                line.push_str(&format!(" {b}"));
            }
            if let Some(tg) = &target {
                line.push_str(&format!(" {tg}"));
            }
            line.push_str(&format!(" {title}"));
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
        if let Some(b) = branch {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(truncate_or_pad(&b, w.branch), style::muted()));
        }
        if let Some(tg) = target {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(tg, style::muted()));
        }
        spans.push(Span::raw(format!(" {title}")));
        Line::from(spans)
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

/// Cuts `s` to `width` characters, ending in `...` when the column is wider
/// than 3, or pads it with spaces.
pub(crate) fn truncate_or_pad(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len > width {
        if width > 3 {
            let mut out: String = s.chars().take(width - 3).collect();
            out.push_str("...");
            return out;
        }
        return s.chars().take(width).collect();
    }
    let mut out = s.to_owned();
    out.push_str(&" ".repeat(width - len));
    out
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
        assert!(row.starts_with("  1 7      ○ pending"), "{row:?}");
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
    }
}
