//! Rendering of the task list: column widths, status cells and row lines.

use super::{
    ACTIVITY_CELLS, GROUP_LABELS, Item, ListView, MIN_TITLE, SPINNER, age_cell, digits, effective_status,
    local_minute, project_name_for, sparkline, spans_text, title_or_input, truncate_or_pad,
};
use crate::chrome::{self, str_width};
use crate::help;
use crate::style;
use proto::task::TaskInfo;
use ratatui::text::{Line, Span};

/// Computed column widths; `step`, `age` and `activity` are 0 when dropped,
/// and `pri`, `status` and `project` are 0 when hidden.
#[derive(Debug, Default, Clone, Copy)]
struct Widths {
    line_num: usize,
    id: usize,
    pri: usize,
    status: usize,
    step: usize,
    age: usize,
    activity: usize,
    project: usize,
    branch: usize,
    target: usize,
    title: usize,
}

impl ListView {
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

    /// The Project column shows only in the global view.
    fn project_shown(&self) -> bool {
        self.global && self.show_project
    }

    fn compute_widths(&self, now: jiff::Timestamp) -> Widths {
        let mut w = Widths { pri: if self.show_priority { 2 } else { 0 }, ..Widths::default() };
        if self.show_line_numbers {
            w.line_num = digits(self.tasks.len()).max(2);
        }
        // `project` starts at the width of its `Project` header.
        let (mut id, mut status, mut project, mut branch, mut target) = (2, 10, 6, 8, 6);
        let (mut step, mut age) = (str_width("Step"), str_width("Age"));
        for (i, t) in self.tasks.iter().enumerate() {
            id = id.max(t.id.to_string().len());
            if self.show_status {
                status = status.max(str_width(&self.status_text(t)));
            }
            step = step.max(str_width(&self.step_cell(t)));
            age = age.max(str_width(&age_cell(t, now)));
            if self.project_shown() {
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
        if self.show_status {
            w.status = (status + 1).min(30);
        }
        if self.project_shown() {
            w.project = (project + 1).min(20);
        }
        w.branch = (branch + 1).min(35);
        w.target = (target + 1).min(20);
        // The leading space and one separator before each shown column.
        let mut spacing = 3 + usize::from(self.show_priority) + usize::from(self.show_status);
        let mut fixed = w.id + w.pri + w.status;
        if self.show_line_numbers {
            fixed += w.line_num;
        }
        if self.project_shown() {
            spacing += 1;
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
        // Step, then Age, then Activity, only while the title keeps MIN_TITLE columns. Activity
        // shows only while a row is running, so an idle list keeps its width.
        let activity = if self.show_activity && self.has_running() { ACTIVITY_CELLS + 1 } else { 0 };
        let mut room = self.width.saturating_sub(fixed + spacing);
        let step = if self.show_step { step + 1 } else { 0 };
        let age = if self.show_age { age + 1 } else { 0 };
        for (slot, cell) in [(&mut w.step, step), (&mut w.age, age), (&mut w.activity, activity)] {
            if cell == 0 {
                continue;
            }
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
            "running" => {
                let glyph = self.frame.map_or("● ", |f| SPINNER.get(f % SPINNER.len()).copied().unwrap_or("● "));
                format!("{glyph}{}", if step.is_empty() { "running" } else { step })
            }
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
                    && nb > self.now()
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
        let now = self.now();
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
            if self.visual_range().is_some() {
                let lead = vec![
                    Span::styled("-- VISUAL --", style::accent()),
                    Span::styled(format!(" {} selected", self.visual_tasks().len()), style::fg()),
                    Span::raw("  "),
                ];
                return chrome::footer_with(lead, help::VISUAL_HINTS, trail, self.width);
            }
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
        let mut lead = format!("{gutter} {:<id$}", "ID", id = w.id);
        if self.show_priority {
            lead.push_str(&format!(" {:<pri$}", "P", pri = w.pri));
        }
        if self.project_shown() {
            lead.push_str(&format!(" {:<width$}", "Project", width = w.project));
        }
        if self.show_status {
            lead.push_str(&format!(" {:<status$}", "Status", status = w.status));
        }
        let mut progress = String::new();
        if w.step > 0 {
            progress.push_str(&format!(" {:<width$}", "Step", width = w.step));
        }
        if w.age > 0 {
            progress.push_str(&format!(" {:<width$}", "Age", width = w.age));
        }
        if w.activity > 0 {
            progress.push_str(&format!(" {:<width$}", "Activity", width = w.activity));
        }
        format!("{lead}{progress}{mid} {:<title$}", "Title", title = w.title)
    }

    fn row_line(&self, index: usize, w: &Widths, now: jiff::Timestamp) -> Line<'static> {
        let Some(t) = self.tasks.get(index) else {
            return Line::raw("");
        };
        let selected = index == self.cursor;
        let matched = self.matched.contains(&index);
        let in_visual = self.in_visual(index);
        let id = truncate_or_pad(&format!("{:<2}", t.id), w.id);
        let pri = self.show_priority.then(|| truncate_or_pad(style::priority_badge(&t.priority), 2));
        let status_cell = self.show_status.then(|| truncate_or_pad(&self.status_text(t), w.status));
        let step = (w.step > 0).then(|| truncate_or_pad(&self.step_cell(t), w.step));
        let age = (w.age > 0).then(|| truncate_or_pad(&age_cell(t, now), w.age));
        let activity = (w.activity > 0).then(|| {
            let samples = self.activity.get(&t.id).filter(|_| effective_status(t) == "running");
            truncate_or_pad(&samples.map(|s| sparkline(s)).unwrap_or_default(), w.activity)
        });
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
        let project = self.project_shown().then(|| truncate_or_pad(&project_name_for(t), w.project));
        let lead = self.show_line_numbers.then(|| format!("{:>width$}", index + 1, width = w.line_num));

        if selected || in_visual || matched {
            // Plain cells, so the row's background fills it unbroken.
            let mut line = match &lead {
                Some(n) => format!(" {n} {id}"),
                None => format!("  {id}"),
            };
            for cell in [&pri, &project, &status_cell].into_iter().flatten() {
                line.push_str(&format!(" {cell}"));
            }
            for cell in [&step, &age, &activity].into_iter().flatten() {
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
            let st = if selected {
                style::selected()
            } else if in_visual {
                style::visual()
            } else {
                style::search_match()
            };
            return Line::styled(line, st);
        }

        let status_style =
            if self.is_deadlocked(t) { style::state("failed") } else { style::state(&effective_status(t)) };
        let mut spans = vec![Span::raw(" ")];
        match lead {
            Some(n) => {
                spans.push(Span::styled(n, style::dim()));
                spans.push(Span::raw(format!(" {id}")));
            }
            None => spans.push(Span::raw(format!(" {id}"))),
        }
        if let Some(pri) = pri {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(pri, style::priority(&t.priority)));
        }
        if let Some(p) = project {
            spans.push(Span::raw(format!(" {p}")));
        }
        if let Some(cell) = status_cell {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(cell, status_style));
        }
        for cell in [step, age].into_iter().flatten() {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(cell, style::subtle()));
        }
        if let Some(cell) = activity {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(cell, style::state("running")));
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
