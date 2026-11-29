//! The task info screen: a
//! task's metadata, workflow progress, input and context in a bordered,
//! scrollable viewport.

use crate::chrome::{self, Hint, hint};
use crate::help::Group;
use crate::style;
use config::{Fanout, Step, Workflow};
use proto::task::{FanoutChildInfo, TaskInfo};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// Child rows shown under one fanout step.
const MAX_FANOUT_ROWS: usize = 20;
/// The title bar, the blank line and the viewport's top border.
const HEADER: usize = 3;
/// The viewport's bottom border, the footer and the bottom margin.
const FOOTER: usize = 3;

/// Footer hints, in order.
const HINTS: &[Hint] = &[
    hint("k", "up", 2),
    hint("j", "down", 2),
    hint("gg", "top", 3),
    hint("G", "bottom", 3),
    hint("l", "logs", 1),
    hint("t", "tmux attach", 1),
    hint("oa", "open step context", 5),
    hint("ow", "open workflow YAML", 5),
    hint("ea", "edit step ctx", 5),
    hint("ed", "edit desc", 4),
    hint("et", "edit title", 4),
    hint("ec", "edit context", 4),
    hint("yd", "copy desc", 6),
    hint("yc", "copy context", 6),
    hint("esc/q", "back", 0),
    hint("ctrl+h", "help", 0),
];

/// The help overlay's groups.
const HELP_NAVIGATION: &[(&str, &str)] = &[
    ("k", "up"),
    ("j", "down"),
    ("ctrl+u", "half up"),
    ("ctrl+d", "half down"),
    ("gg", "top"),
    ("G", "bottom"),
];
const HELP_ACTIONS: &[(&str, &str)] = &[
    ("l", "logs"),
    ("t", "tmux attach"),
    ("oa", "open step context"),
    ("ow", "open workflow YAML"),
    ("ea", "edit step ctx"),
    ("ed", "edit desc"),
    ("et", "edit title"),
    ("ec", "edit context"),
    ("yd", "copy desc"),
    ("yc", "copy context"),
    ("ctrl+c", "stop"),
];
const HELP_GENERAL: &[(&str, &str)] = &[("esc/q", "back"), ("ctrl+h", "help")];
pub(crate) const HELP_GROUPS: &[Group] =
    &[("Navigation", HELP_NAVIGATION), ("Actions", HELP_ACTIONS), ("General", HELP_GENERAL)];

pub(crate) struct TaskInfoView {
    pub(crate) task: TaskInfo,
    /// The task's workflow, resolved by name when the screen opened; `None`
    /// hides the progress section.
    workflow: Option<Workflow>,
    /// Fanout children from `get_task`; kept across refreshes of the same
    /// task.
    children: Vec<FanoutChildInfo>,
    /// First content line shown.
    top: usize,
    pub(crate) show_help: bool,
}

impl TaskInfoView {
    pub(crate) fn new(task: TaskInfo, workflow: Option<Workflow>) -> TaskInfoView {
        TaskInfoView { task, workflow, children: Vec::new(), top: 0, show_help: false }
    }

    /// A refreshed record of the shown task.
    pub(crate) fn set_task(&mut self, task: TaskInfo) {
        if task.id != self.task.id {
            self.children.clear();
        }
        self.task = task;
    }

    pub(crate) fn set_children(&mut self, task_id: i64, children: Vec<FanoutChildInfo>) {
        if task_id == self.task.id {
            self.children = children;
        }
    }

    /// Whether the workflow has a fanout step, so children are fetched.
    pub(crate) fn has_fanout(&self) -> bool {
        self.workflow.as_ref().is_some_and(|w| w.steps.iter().any(|s| s.fanout.is_some()))
    }

    /// Viewport rows for a terminal `height` lines tall.
    pub(crate) fn rows(height: usize) -> usize {
        height.saturating_sub(HEADER + FOOTER).max(1)
    }

    fn max_top(&self, width: usize, height: usize) -> usize {
        self.content(width).len().saturating_sub(Self::rows(height))
    }

    pub(crate) fn scroll(&mut self, key: &str, width: usize, height: usize) {
        let max = self.max_top(width, height);
        let half = (Self::rows(height) / 2).max(1);
        self.top = match key {
            "top" => 0,
            "G" => max,
            "j" | "down" => self.top + 1,
            "k" | "up" => self.top.saturating_sub(1),
            "ctrl+d" | "pgdown" => self.top + half,
            "ctrl+u" | "pgup" => self.top.saturating_sub(half),
            _ => self.top,
        }
        .min(max);
    }

    /// The screen's lines under `header`, ending with the footer or
    /// `footer_override`.
    pub(crate) fn render(
        &self,
        header: Line<'static>,
        footer_override: Option<Line<'static>>,
        width: usize,
        height: usize,
    ) -> Vec<Line<'static>> {
        let mut out = vec![header, Line::raw("")];
        if width == 0 || height == 0 {
            out.push(Line::raw("  Loading..."));
        } else {
            out.extend(self.viewport(width, height));
        }
        out.push(footer_override.unwrap_or_else(|| chrome::footer(HINTS, width)));
        out
    }

    fn viewport(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let rows = Self::rows(height);
        let inner = width.saturating_sub(4);
        let border = style::faint();
        let content = self.content(width);
        let top = self.top.min(content.len().saturating_sub(rows));
        let mut out = vec![Line::styled(format!("╭{}╮", "─".repeat(width.saturating_sub(2))), border)];
        let mut shown = content.into_iter().skip(top);
        for _ in 0..rows {
            let line = shown.next().unwrap_or_default();
            let used: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
            let mut spans = vec![Span::styled("│ ", border)];
            spans.extend(line.spans);
            spans.push(Span::raw(" ".repeat(inner.saturating_sub(used))));
            spans.push(Span::styled(" │", border));
            out.push(Line::from(spans));
        }
        out.push(Line::styled(format!("╰{}╯", "─".repeat(width.saturating_sub(2))), border));
        out
    }

    /// The content wrapped to the terminal width less four columns.
    fn content(&self, width: usize) -> Vec<Line<'static>> {
        let inner = width.saturating_sub(4).max(1);
        self.metadata().into_iter().flat_map(|l| wrap_styled(l, inner)).collect()
    }

    /// The unwrapped content, one entry per line.
    fn metadata(&self) -> Vec<Vec<Span<'static>>> {
        let t = &self.task;
        let label = style::subtle();
        let heading = style::heading();
        let value = style::normal();
        let dim = style::dim();
        let mut out: Vec<Vec<Span<'static>>> = Vec::new();
        let mut field = |name: &str, parts: Vec<Span<'static>>| {
            let mut line = vec![Span::styled(name.to_owned(), label)];
            line.extend(parts);
            out.push(line);
        };
        let title = if t.title.is_empty() { &t.input } else { &t.title };
        let sub = style::strong();
        let mut lines = vec![vec![Span::styled(format!("#{} {title}", t.id), sub)], Vec::new()];

        field("Status:    ", vec![Span::styled(t.status.clone(), style::state(&t.status))]);
        if let Some(at) = t.hibernated_at {
            field("Hibernated: ", vec![Span::styled(local_time(at), dim)]);
        }
        if !t.priority.is_empty() {
            field("Priority:  ", vec![Span::styled(t.priority.clone(), style::priority(&t.priority))]);
        }
        if !t.branch.is_empty() {
            let mut parts = vec![Span::styled(t.branch.clone(), value)];
            if !t.branch_name.is_empty() && t.branch_name != t.branch {
                parts.push(Span::styled(format!(" (template: {})", t.branch_name), dim));
            }
            field("Branch:    ", parts);
        } else if !t.branch_name.is_empty() {
            field("Branch:    ", vec![Span::styled(format!("(template: {})", t.branch_name), dim)]);
        }
        let plain = [
            ("Target:    ", &t.target_branch),
            ("Checkout:  ", &t.checkout_branch),
            ("Workflow:  ", &t.workflow),
            ("Track:     ", &t.track),
        ];
        for (name, v) in plain {
            if !v.is_empty() {
                field(name, vec![Span::styled(v.clone(), value)]);
            }
        }
        if !t.current_step.is_empty() {
            let mut text = format!("{} ({})", t.current_step, t.step_index + 1);
            if t.loop_iteration > 0 {
                text.push_str(&format!(" — loop iteration {}", t.loop_iteration));
            }
            field("Step:      ", vec![Span::styled(text, value)]);
        }
        if !t.error_message.is_empty() {
            field("Error:     ", vec![Span::styled(t.error_message.clone(), style::state("failed"))]);
        }
        if !t.blocked_by.is_empty() {
            field("Blocked by: ", vec![Span::styled(id_list(&t.blocked_by), value)]);
        }
        if t.workdir_held_by != 0 {
            field("Workdir held by: ", vec![Span::styled(format!("#{}", t.workdir_held_by), value)]);
        }
        if let Some(at) = t.not_before {
            field("Not before: ", vec![Span::styled(local_time(at), value)]);
        }
        if t.step_attempts > 0 || !t.last_failure_class.is_empty() {
            let mut text = t.step_attempts.to_string();
            if !t.last_failure_class.is_empty() {
                text.push_str(&format!(" (last: {})", t.last_failure_class));
            }
            field("Attempts:  ", vec![Span::styled(text, value)]);
        }
        if !t.waits_on.is_empty() {
            field("Waiting on: ", vec![Span::styled(id_list(&t.waits_on), value)]);
        }
        field("Created:   ", vec![Span::styled(local_time(t.created_at), dim)]);
        if let Some(at) = t.started_at {
            field("Started:   ", vec![Span::styled(local_time(at), dim)]);
        }
        if let Some(at) = t.completed_at {
            field("Completed: ", vec![Span::styled(local_time(at), dim)]);
        }
        if !t.worktree {
            field(
                "Worktree:  ",
                vec![
                    Span::styled("off", style::accent()),
                    Span::styled(" (runs in current directory)", dim),
                ],
            );
        } else if !t.worktree_path.is_empty() {
            let mut parts = vec![Span::styled(t.worktree_path.clone(), dim)];
            if t.worktree_detached {
                parts.push(Span::raw("  "));
                parts.push(Span::styled("[detached]", style::accent()));
            }
            field("Worktree:  ", parts);
        }
        if !t.workdir.is_empty() {
            field("Workdir:   ", vec![Span::styled(t.workdir.clone(), dim)]);
        }
        lines.append(&mut out);

        if let Some(wf) = self.workflow.as_ref().filter(|w| !w.steps.is_empty()) {
            lines.push(Vec::new());
            lines.push(vec![Span::styled("Workflow Progress", heading)]);
            for (i, step) in wf.steps.iter().enumerate() {
                self.progress_rows(i, step, &mut lines);
            }
        }
        for (name, text) in [("Input", &t.input), ("Context", &t.context)] {
            if !text.is_empty() {
                lines.push(Vec::new());
                lines.push(vec![Span::styled(name, heading)]);
                for l in text.split('\n') {
                    lines.push(vec![Span::styled(l.to_owned(), value)]);
                }
            }
        }
        lines
    }

    /// The index of the task's current step. A tmux task is found by its
    /// step name: a paused step leaves the cursor one past it, while a
    /// continue session keeps the cursor of the last step that ran.
    fn cursor(&self) -> usize {
        let t = &self.task;
        let index = usize::try_from(t.step_index).unwrap_or(0);
        if t.status != "tmux" {
            return index;
        }
        self.workflow
            .as_ref()
            .and_then(|w| w.steps.iter().position(|s| !t.current_step.is_empty() && s.name == t.current_step))
            .unwrap_or_else(|| index.saturating_sub(1))
    }

    /// One step's row and its branch or child rows.
    fn progress_rows(&self, i: usize, step: &Step, out: &mut Vec<Vec<Span<'static>>>) {
        let t = &self.task;
        let status = t.status.as_str();
        let index = self.cursor();
        let (icon, row_style) = if i < index {
            ("✓", style::state("completed"))
        } else if i == index && matches!(
            status,
            "running" | "awaiting-approval" | "summarizing_step" | "tmux" | "awaiting-children"
        ) {
            ("●", style::state(status))
        } else if matches!(
            status,
            "completed" | "finalizing" | "summarizing" | "merge-blocked" | "resolving-conflicts" | "merge-failed"
        ) {
            ("✓", style::state("completed"))
        } else if status == "failed" && i == index {
            ("✗", style::state("failed"))
        } else {
            ("○", style::dim())
        };
        let mut suffix = String::new();
        if step.human {
            suffix.push_str(" [human]");
        }
        if step.advance == "explicit" {
            suffix.push_str(" [advance:explicit]");
        }
        if !step.agent.is_empty() {
            suffix.push_str(&format!(" [agent:{}]", step.agent));
        }
        if let Some(l) = &step.loop_spec {
            suffix.push_str(&format!(" [loop→{} ×{}]", l.goto, l.max_iterations));
        }
        if let Some(p) = &step.parallel {
            let done = p.branches.iter().filter(|b| t.branch_status.get(&b.name).is_some_and(|s| s == "completed")).count();
            let isolation = if p.is_isolated() { ", isolation:worktree" } else { "" };
            suffix.push_str(&format!(
                " [parallel {done}/{}, require:{}{isolation}]",
                p.branches.len(),
                p.effective_require()
            ));
        }
        if let Some(f) = &step.fanout {
            let mine = self.children.iter().filter(|c| c.step == step.name);
            let done = mine.clone().filter(|c| c.status == "completed").count();
            let total = if f.is_nodes() { f.nodes.len() } else { mine.count() };
            let target = if f.workflow.is_empty() { String::new() } else { format!(" →{}", f.workflow) };
            suffix.push_str(&format!(" [fanout {done}/{total}, require:{}{target}]", f.effective_require()));
        }
        out.push(vec![Span::styled(format!("  {icon} {}. {}{suffix}", i + 1, step.name), row_style)]);

        if let Some(f) = &step.fanout {
            let rows = if f.is_nodes() { self.node_rows(f, &step.name) } else { self.child_rows(&step.name) };
            out.extend(rows.into_iter().map(|(text, st)| vec![Span::styled(text, st)]));
            return;
        }
        let Some(p) = &step.parallel else {
            return;
        };
        for br in step.effective_branches() {
            let status = t.branch_status.get(&br.name).map(String::as_str).unwrap_or_default();
            let mut suffix = String::new();
            if !br.agent.is_empty() {
                suffix.push_str(&format!(" [agent:{}]", br.agent));
            }
            if p.is_isolated()
                && let Some(wt) = t.branch_worktrees.get(&br.name)
            {
                let base = std::path::Path::new(&wt.path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ".".to_owned());
                suffix.push_str(&format!(" [wt:{} {base}]", wt.state));
            }
            out.push(vec![Span::styled(
                format!("      {} {}{suffix}", branch_icon(status), br.name),
                branch_style(status),
            )]);
        }
    }

    /// Item fanout children: failed, then active, then completed, capped.
    fn child_rows(&self, step: &str) -> Vec<(String, Style)> {
        let mut mine: Vec<&FanoutChildInfo> = self.children.iter().filter(|c| c.step == step).collect();
        let rank = |c: &&FanoutChildInfo| match child_state(&c.status) {
            "failed" => 0,
            "completed" => 2,
            _ => 1,
        };
        mine.sort_by_key(rank);
        let mut rows: Vec<(String, Style)> = mine
            .iter()
            .take(MAX_FANOUT_ROWS)
            .map(|c| {
                let state = child_state(&c.status);
                (format!("      {} {} #{} {}", branch_icon(state), c.slug, c.task_id, c.status), branch_style(state))
            })
            .collect();
        if mine.len() > MAX_FANOUT_ROWS {
            rows.push((format!("      +{} more", mine.len() - MAX_FANOUT_ROWS), style::dim()));
        }
        rows
    }

    /// One row per declared node in dependency order.
    fn node_rows(&self, f: &Fanout, step: &str) -> Vec<(String, Style)> {
        let child = |name: &str| self.children.iter().find(|c| c.step == step && c.slug == name);
        let failed_for_good = |name: &str| {
            let Some(c) = child(name) else {
                return false;
            };
            match c.status.as_str() {
                "merge-failed" => true,
                "failed" => f.nodes.iter().find(|n| n.name == name).is_some_and(|n| c.attempts >= f.node_retries(n)),
                _ => false,
            }
        };
        let mut skipped: Vec<&str> = Vec::new();
        let mut rows = Vec::new();
        for i in domain::fanout::topo_order(&f.node_items()) {
            let Some(n) = f.nodes.get(i) else {
                continue;
            };
            if let Some(c) = child(&n.name) {
                let state = child_state(&c.status);
                rows.push((
                    format!("      {} {} #{} {}", branch_icon(state), n.name, c.task_id, c.status),
                    branch_style(state),
                ));
                continue;
            }
            let mut open: Vec<&str> = Vec::new();
            let mut skip = false;
            for need in &n.needs {
                if skipped.contains(&need.as_str()) || failed_for_good(need) {
                    skip = true;
                    break;
                }
                if child(need).is_none_or(|c| c.status != "completed") {
                    open.push(need);
                }
            }
            if skip {
                skipped.push(&n.name);
                rows.push((format!("      {} {} skipped", branch_icon("failed"), n.name), style::dim()));
            } else if n.needs.is_empty() {
                rows.push((format!("      {} {} pending", branch_icon(""), n.name), style::dim()));
            } else {
                let waiting = if open.is_empty() { n.needs.join(", ") } else { open.join(", ") };
                rows.push((format!("      {} {} waiting on {waiting}", branch_icon(""), n.name), style::dim()));
            }
        }
        rows
    }
}

/// `YYYY-MM-DD HH:MM:SS` in the terminal UI's own zone.
fn local_time(t: jiff::Timestamp) -> String {
    t.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(", ")
}

/// A child task status in the branch vocabulary.
fn child_state(status: &str) -> &'static str {
    match status {
        "completed" => "completed",
        "failed" | "merge-failed" => "failed",
        "pending" | "init" => "",
        _ => "running",
    }
}

fn branch_icon(status: &str) -> &'static str {
    match status {
        "running" => "●",
        "completed" => "✓",
        "failed" => "✗",
        _ => "○",
    }
}

fn branch_style(status: &str) -> Style {
    match status {
        "running" | "completed" | "failed" => style::state(status),
        _ => style::dim(),
    }
}

/// Wraps one styled line to `width` columns, keeping each character's
/// style.
fn wrap_styled(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    let chars: Vec<(char, Style)> =
        spans.iter().flat_map(|s| s.content.chars().map(move |c| (c, s.style))).collect();
    let text: String = chars.iter().map(|(c, _)| *c).collect();
    let mut src = chars.iter().peekable();
    let mut out = Vec::new();
    for row in crate::wrap::wrap(&text, width) {
        let mut line: Vec<Span<'static>> = Vec::new();
        let mut cur = String::new();
        let mut cur_style = Style::new();
        for c in row.chars() {
            // Spaces dropped at a break have no output character.
            while src.peek().is_some_and(|(s, _)| *s != c) {
                src.next();
            }
            let st = src.next().map_or(Style::new(), |(_, s)| *s);
            if st != cur_style && !cur.is_empty() {
                line.push(Span::styled(std::mem::take(&mut cur), cur_style));
            }
            cur_style = st;
            cur.push(c);
        }
        if !cur.is_empty() {
            line.push(Span::styled(cur, cur_style));
        }
        out.push(Line::from(line));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn view(status: &str, index: i64) -> TaskInfoView {
        let wf = Workflow::from_snapshot(
            r#"{"name":"w","steps":[{"name":"a","kind":"agent"},{"name":"b","kind":"agent","human":true,"agent":"x"}]}"#,
        )
        .ok();
        let task = TaskInfo {
            id: 3,
            title: "t".into(),
            input: "in".into(),
            status: status.into(),
            step_index: index,
            worktree: true,
            ..TaskInfo::default()
        };
        TaskInfoView::new(task, wf)
    }

    fn render(v: &TaskInfoView, width: usize, height: usize) -> Vec<Line<'static>> {
        v.render(chrome::header("p", &["Task Info"], Vec::new(), width), None, width, height)
    }

    fn span_style(lines: &[Line], content: &str) -> Option<Style> {
        lines.iter().flat_map(|l| &l.spans).find(|s| s.content == content).map(|s| s.style)
    }

    #[test]
    fn colours_use_tokens() {
        let mut v = view("running", 0);
        v.task.worktree_detached = true;
        v.task.worktree_path = "/w".into();
        let lines = render(&v, 100, 40);
        assert_eq!(span_style(&lines, "#3 t"), Some(style::strong()));
        assert_eq!(span_style(&lines, "Workflow Progress"), Some(style::heading()));
        assert_eq!(span_style(&lines, "Input"), Some(style::heading()));
        assert_eq!(span_style(&lines, "Status:    "), Some(style::subtle()));
        assert_eq!(span_style(&lines, "[detached]"), Some(style::accent()));
        assert_eq!(lines.iter().find(|l| text(std::slice::from_ref(l)).starts_with('╭')).map(|l| l.style), Some(style::faint()));
        v.task.worktree = false;
        assert_eq!(span_style(&render(&v, 100, 40), "off"), Some(style::accent()));
    }

    #[test]
    fn progress_icons_and_suffixes() {
        let v = view("running", 1);
        let s = text(&render(&v, 100, 40));
        assert!(s.contains("✓ 1. a"), "{s}");
        assert!(s.contains("● 2. b [human] [agent:x]"), "{s}");
        let s = text(&render(&view("merge-failed", 0), 100, 40));
        assert!(s.contains("✓ 1. a") && s.contains("✓ 2. b"), "{s}");
    }

    #[test]
    fn current_step_is_live_in_tmux_and_awaiting_children() {
        let s = text(&render(&view("tmux", 1), 100, 40));
        assert!(s.contains("● 1. a") && s.contains("○ 2. b"), "{s}");
        let s = text(&render(&view("tmux", 2), 100, 40));
        assert!(s.contains("✓ 1. a") && s.contains("● 2. b"), "{s}");
        let mut continued = view("tmux", 1);
        continued.task.current_step = "b".into();
        let s = text(&render(&continued, 100, 40));
        assert!(s.contains("✓ 1. a") && s.contains("● 2. b"), "{s}");
        let s = text(&render(&view("awaiting-children", 0), 100, 40));
        assert!(s.contains("● 1. a"), "{s}");
        let s = text(&render(&view("pending", 0), 100, 40));
        assert!(s.contains("○ 1. a"), "{s}");
    }

    #[test]
    fn wraps_keeping_text() {
        let lines = wrap_styled(vec![Span::raw("aaa "), Span::styled("bbb ccc", style::dim())], 7);
        assert_eq!(text(&lines), "aaa bbb\nccc");
        assert_eq!(lines.get(1).and_then(|l| l.spans.first()).map(|s| s.style), Some(style::dim()));
    }

    #[test]
    fn layout_fills_height_less_one() {
        let v = view("pending", 0);
        assert_eq!(render(&v, 80, 24).len(), 23);
    }

    #[test]
    fn footer_fits_and_bordered_rows_align() {
        let mut v = view("running", 1);
        v.task.input = "word ".repeat(80);
        for (width, height) in [(80, 24), (120, 40)] {
            let lines = render(&v, width, height);
            assert!(lines.iter().all(|l| l.width() <= width));
            chrome::assert_borders_align(&lines, &format!("{width}x{height}"));
            let footer = text(&lines[lines.len() - 1..]);
            assert!(footer.contains("ctrl+h help") && footer.contains("esc/q back"), "{footer}");
        }
    }
}
