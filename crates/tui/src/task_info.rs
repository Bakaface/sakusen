//! The task info screen, in a bordered, scrollable viewport: a header block
//! of `#id title` and the workflow's mini pipeline, a label/value grid of the
//! task's metadata, the workflow graph (full at 100 content columns and
//! over, compact below), then the input and summary.

use std::collections::{BTreeMap, BTreeSet};

use crate::chrome::{self, Hint, hint};
use crate::graph::{self, BACK_EDGE_FRAMES, Child, FLASH_FRAMES, Mode, Motion, NodeRun, RunState, Status};
use crate::help::Group;
use crate::style;
use config::{Fanout, Workflow};
use proto::task::{BranchGraph, FanoutChildInfo, TaskInfo};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// The title bar, the blank line and the viewport's top border.
const HEADER: usize = 3;
/// The viewport's bottom border, the footer and the bottom margin.
const FOOTER: usize = 3;

/// Reloads after which the branch graph is fetched again although
/// nothing about the task changed.
pub(crate) const GRAPH_REFRESH_TICKS: u32 = 10;

/// Footer hints, in order.
pub(crate) const HINTS: &[Hint] = &[
    hint("k", "up", 2),
    hint("j", "down", 2),
    hint("gg", "top", 3),
    hint("G", "bottom", 3),
    hint("l", "logs", 1),
    hint("t", "tmux attach", 1),
    hint("gd/gc", "diff", 3),
    hint("oa", "open step output", 5),
    hint("ow", "open workflow YAML", 5),
    hint("ea", "edit step output", 5),
    hint("ed", "edit desc", 4),
    hint("et", "edit title", 4),
    hint("ec", "edit summary", 4),
    hint("yd", "copy desc", 6),
    hint("yc", "copy summary", 6),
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
    ("gd", "branch diff"),
    ("gc", "commit diff"),
    ("oa", "open step output"),
    ("ow", "open workflow YAML"),
    ("ea", "edit step output"),
    ("ed", "edit desc"),
    ("et", "edit title"),
    ("ec", "edit summary"),
    ("yd", "copy desc"),
    ("yc", "copy summary"),
    ("ctrl+c", "stop"),
];
const HELP_GENERAL: &[(&str, &str)] = &[("esc/q", "back"), ("ctrl+h", "help")];
pub(crate) const HELP_GROUPS: &[Group] =
    &[("Navigation", HELP_NAVIGATION), ("Actions", HELP_ACTIONS), ("General", HELP_GENERAL)];

pub(crate) struct TaskInfoView {
    pub(crate) task: TaskInfo,
    /// The task's workflow, resolved by name when the screen opened, or a
    /// dynamic task's definition once loaded; `None` hides the progress section.
    workflow: Option<Workflow>,
    /// Fanout children from `get_task`; kept across refreshes of the same
    /// task.
    children: Vec<FanoutChildInfo>,
    /// The branch graph; kept across refreshes of the same task.
    branch_graph: Option<BranchGraph>,
    /// Task ID, status and branch at the last branch graph fetch.
    graph_polled: Option<(i64, String, String)>,
    /// Reloads since the last branch graph fetch.
    graph_age: u32,
    /// First content line shown.
    top: usize,
    pub(crate) show_help: bool,
    /// The animation frame of the last draw; `None` while animation is off.
    frame: Option<usize>,
    /// Task ID, top-level steps done and loop pass at the last draw.
    seen: Option<(i64, BTreeSet<String>, u32)>,
    /// Steps whose completion flash is showing, by start frame.
    flashes: BTreeMap<String, usize>,
    /// The frame the current loop pass's back-edge dot started.
    back_edge_at: Option<usize>,
}

impl TaskInfoView {
    pub(crate) fn new(task: TaskInfo, workflow: Option<Workflow>) -> TaskInfoView {
        TaskInfoView {
            task,
            workflow,
            children: Vec::new(),
            branch_graph: None,
            graph_polled: None,
            graph_age: 0,
            top: 0,
            show_help: false,
            frame: None,
            seen: None,
            flashes: BTreeMap::new(),
            back_edge_at: None,
        }
    }

    /// Takes the frame of this draw and starts a flash for each step done
    /// since the last draw, and the back-edge dot when a loop pass began.
    pub(crate) fn animate(&mut self, frame: Option<usize>) {
        self.frame = frame;
        let Some(wf) = self.workflow.as_ref().filter(|w| !w.steps.is_empty()) else {
            self.seen = None;
            self.flashes.clear();
            self.back_edge_at = None;
            return;
        };
        let rs = self.run_state(wf);
        let done: BTreeSet<String> = wf
            .steps
            .iter()
            .filter(|st| rs.nodes.get(&st.name).is_some_and(|n| n.status == Status::Done))
            .map(|st| st.name.clone())
            .collect();
        let pass = rs.loop_iteration;
        let id = self.task.id;
        match (frame, self.seen.take()) {
            (Some(f), Some((was, before, was_pass))) if was == id => {
                for name in done.difference(&before) {
                    self.flashes.insert(name.clone(), f);
                }
                if pass > was_pass {
                    self.back_edge_at = Some(f);
                }
                self.flashes.retain(|_, start| f.wrapping_sub(*start) < FLASH_FRAMES);
                self.back_edge_at = self.back_edge_at.filter(|start| f.wrapping_sub(*start) < BACK_EDGE_FRAMES);
            }
            _ => {
                self.flashes.clear();
                self.back_edge_at = None;
            }
        }
        self.seen = Some((id, done, pass));
    }

    /// Whether the workflow graph moves: a step runs, or a flash or the
    /// back-edge dot is showing.
    pub(crate) fn animating(&self) -> bool {
        let Some(wf) = self.workflow.as_ref().filter(|w| !w.steps.is_empty()) else {
            return false;
        };
        if self.frame.is_none() || self.show_help {
            return false;
        }
        let motion = self.motion();
        let rs = self.run_state(wf);
        let running = wf.steps.iter().any(|st| rs.nodes.get(&st.name).is_some_and(|n| n.status == Status::Running));
        running || !motion.flashing.is_empty() || motion.back_edge.is_some()
    }

    /// The motion of the current frame.
    fn motion(&self) -> Motion {
        let Some(f) = self.frame else {
            return Motion::default();
        };
        Motion {
            frame: Some(f),
            flashing: self
                .flashes
                .iter()
                .filter(|(_, start)| f.wrapping_sub(**start) < FLASH_FRAMES)
                .map(|(name, _)| name.clone())
                .collect(),
            back_edge: self.back_edge_at.map(|start| f.wrapping_sub(start)).filter(|k| *k < BACK_EDGE_FRAMES),
        }
    }

    pub(crate) fn set_workflow(&mut self, workflow: Workflow) {
        self.workflow = Some(workflow);
        self.seen = None;
    }

    /// Whether the running task's step lies past the loaded workflow, as
    /// after its dynamic definition gained steps; the graph would
    /// otherwise show every step done.
    pub(crate) fn outran_workflow(&self) -> bool {
        let running = matches!(self.task.status.as_str(), "running" | "summarizing_step" | "awaiting-children");
        running && self.workflow.as_ref().is_some_and(|w| self.cursor() >= w.steps.len())
    }

    /// A refreshed record of the shown task.
    pub(crate) fn set_task(&mut self, task: TaskInfo) {
        if task.id != self.task.id {
            self.children.clear();
            self.branch_graph = None;
            self.graph_polled = None;
            self.graph_age = 0;
        }
        self.task = task;
        self.graph_age = self.graph_age.saturating_add(1);
    }

    /// Whether the branch graph should be fetched: never fetched for this
    /// task, the status or branch changed, or the last fetch is old.
    pub(crate) fn branch_graph_due(&self) -> bool {
        let t = &self.task;
        match &self.graph_polled {
            None => true,
            Some((id, status, branch)) => {
                *id != t.id || *status != t.status || *branch != t.branch || self.graph_age >= GRAPH_REFRESH_TICKS
            }
        }
    }

    /// Records a branch graph fetch; a failed one counts too, so a
    /// failing daemon is not asked every tick.
    pub(crate) fn mark_graph_polled(&mut self) {
        let t = &self.task;
        self.graph_polled = Some((t.id, t.status.clone(), t.branch.clone()));
        self.graph_age = 0;
    }

    pub(crate) fn set_branch_graph(&mut self, task_id: i64, graph: Option<BranchGraph>) {
        if task_id == self.task.id {
            self.branch_graph = graph;
        }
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
            let used: usize = line.spans.iter().map(Span::width).sum();
            let mut spans = vec![Span::styled("│ ", border)];
            spans.extend(line.spans);
            spans.push(Span::raw(" ".repeat(inner.saturating_sub(used))));
            spans.push(Span::styled(" │", border));
            out.push(Line::from(spans));
        }
        out.push(Line::styled(format!("╰{}╯", "─".repeat(width.saturating_sub(2))), border));
        out
    }

    /// The content, wrapped to the terminal width less four columns.
    fn content(&self, width: usize) -> Vec<Line<'static>> {
        let inner = width.saturating_sub(4).max(1);
        let t = &self.task;
        let heading = style::heading();
        let title = if t.title.is_empty() { &t.input } else { &t.title };
        let mut out = wrap_styled(vec![Span::styled(format!("#{} {title}", t.id), style::strong())], inner);
        let graph = self.workflow.as_ref().filter(|w| !w.steps.is_empty()).map(|w| {
            let mut rs = self.run_state(w);
            rs.motion = self.motion();
            (w, rs)
        });
        if let Some((wf, rs)) = &graph {
            out.extend(graph::render(wf, Some(rs), inner, Mode::Mini));
        }
        out.push(Line::default());
        out.extend(grid(self.fields(), inner));
        if let Some((wf, rs)) = &graph {
            let mode = if inner >= 100 { Mode::Full } else { Mode::Compact };
            out.push(Line::default());
            out.extend(wrap_styled(vec![Span::styled("Workflow Progress", heading)], inner));
            out.extend(graph::render(wf, Some(rs), inner, mode));
        }
        for (name, text) in [("Input", &t.input), ("Summary", &t.summary)] {
            if !text.is_empty() {
                out.push(Line::default());
                out.extend(wrap_styled(vec![Span::styled(name, heading)], inner));
                for l in text.split('\n') {
                    out.extend(wrap_styled(vec![Span::styled(l.to_owned(), style::fg())], inner));
                }
            }
        }
        out
    }

    /// The metadata grid's labels and value spans, in display order.
    fn fields(&self) -> Vec<(&'static str, Vec<Span<'static>>)> {
        let t = &self.task;
        let value = |text: String| Span::styled(text, style::fg());
        let note = |text: String| Span::styled(text, style::muted());
        let mut out: Vec<(&'static str, Vec<Span<'static>>)> = Vec::new();
        out.push(("Status:", vec![Span::styled(t.status.clone(), style::state(&t.status))]));
        if let Some(at) = t.hibernated_at {
            out.push(("Hibernated:", vec![value(local_time(at))]));
        }
        if !t.priority.is_empty() {
            out.push(("Priority:", vec![Span::styled(t.priority.clone(), style::priority(&t.priority))]));
        }
        if !t.branch.is_empty() {
            let mut parts = vec![value(t.branch.clone())];
            if !t.branch_name.is_empty() && t.branch_name != t.branch {
                parts.push(note(format!(" (template: {})", t.branch_name)));
            }
            parts.extend(self.branch_graph.as_ref().and_then(branch_counts));
            out.push(("Branch:", parts));
        } else if !t.branch_name.is_empty() {
            out.push(("Branch:", vec![note(format!("(template: {})", t.branch_name))]));
        }
        let plain = [
            ("Target:", &t.target_branch),
            ("Checkout:", &t.checkout_branch),
            ("Workflow:", &t.workflow),
            ("Track:", &t.track),
        ];
        for (name, v) in plain {
            if !v.is_empty() {
                out.push((name, vec![value(v.clone())]));
            }
        }
        if !t.current_step.is_empty() {
            let mut text = format!("{} ({})", t.current_step, t.step_index + 1);
            if t.loop_iteration > 0 {
                text.push_str(&format!(" — loop iteration {}", t.loop_iteration));
            }
            out.push(("Step:", vec![value(text)]));
        }
        if !t.error_message.is_empty() {
            out.push(("Error:", vec![Span::styled(t.error_message.clone(), style::state("failed"))]));
        }
        if !t.blocked_by.is_empty() {
            out.push(("Blocked by:", vec![value(id_list(&t.blocked_by))]));
        }
        if t.workdir_held_by != 0 {
            out.push(("Workdir held by:", vec![value(format!("#{}", t.workdir_held_by))]));
        }
        if let Some(at) = t.not_before {
            out.push(("Not before:", vec![value(local_time(at))]));
        }
        if t.step_attempts > 0 || !t.last_failure_class.is_empty() {
            let mut text = t.step_attempts.to_string();
            if !t.last_failure_class.is_empty() {
                text.push_str(&format!(" (last: {})", t.last_failure_class));
            }
            out.push(("Attempts:", vec![value(text)]));
        }
        if !t.waits_on.is_empty() {
            out.push(("Waiting on:", vec![value(id_list(&t.waits_on))]));
        }
        out.push(("Created:", vec![value(local_time(t.created_at))]));
        if let Some(at) = t.started_at {
            out.push(("Started:", vec![value(local_time(at))]));
        }
        if let Some(at) = t.completed_at {
            out.push(("Completed:", vec![value(local_time(at))]));
        }
        if !t.worktree {
            out.push((
                "Worktree:",
                vec![Span::styled("off", style::accent()), note(" (runs in current directory)".to_owned())],
            ));
        } else if !t.worktree_path.is_empty() {
            let mut parts = vec![value(t.worktree_path.clone())];
            if t.worktree_detached {
                parts.push(Span::raw("  "));
                parts.push(Span::styled("[detached]", style::accent()));
            }
            out.push(("Worktree:", parts));
        }
        if !t.workdir.is_empty() {
            out.push(("Workdir:", vec![value(t.workdir.clone())]));
        }
        out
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

    /// The task's progress through `wf` as the graph's run state.
    fn run_state(&self, wf: &Workflow) -> RunState {
        let t = &self.task;
        let cursor = self.cursor();
        let finished = matches!(
            t.status.as_str(),
            "completed" | "finalizing" | "summarizing" | "merge-blocked" | "resolving-conflicts" | "merge-failed"
        );
        let mut rs = RunState { loop_iteration: u32::try_from(t.loop_iteration).unwrap_or(0), ..RunState::default() };
        for (i, step) in wf.steps.iter().enumerate() {
            let status = if finished || i < cursor {
                Status::Done
            } else if i > cursor {
                Status::Pending
            } else {
                match t.status.as_str() {
                    "running" | "summarizing_step" | "tmux" | "awaiting-children" => Status::Running,
                    "awaiting-approval" => Status::NeedsYou,
                    "failed" => Status::Failed,
                    _ => Status::Pending,
                }
            };
            if i == cursor && status != Status::Pending && status != Status::Done {
                rs.current = Some(step.name.clone());
            }
            let isolated = step.parallel.as_ref().is_some_and(config::Parallel::is_isolated);
            let detail = [
                step.human.then_some("human"),
                (step.advance == "explicit").then_some("advance explicit"),
                isolated.then_some("isolated"),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(graph::SEP);
            rs.nodes.insert(step.name.clone(), NodeRun { status, detail });
            for br in step.effective_branches() {
                let status = match t.branch_status.get(&br.name).map(String::as_str) {
                    Some("completed") => Status::Done,
                    Some("failed") => Status::Failed,
                    Some("running") => Status::Running,
                    _ => Status::Pending,
                };
                let detail = match t.branch_worktrees.get(&br.name).filter(|_| isolated) {
                    Some(wt) => {
                        let base = std::path::Path::new(&wt.path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| ".".to_owned());
                        if wt.state == "provisioned" { format!("⎇ {base}") } else { format!("⎇ {base}{}{}", graph::SEP, wt.state) }
                    }
                    None => String::new(),
                };
                rs.nodes.insert(br.name, NodeRun { status, detail });
            }
            if let Some(f) = &step.fanout {
                let kids = self.children.iter().filter(|c| c.step == step.name).map(|c| Child {
                    slug: c.slug.clone(),
                    task_id: c.task_id,
                    status: child_status(f, c),
                    detail: c.status.clone(),
                });
                rs.children.insert(step.name.clone(), kids.collect());
            }
        }
        rs
    }
}

/// A fanout child's graph status. A failed `nodes:` child with retries left
/// stays pending, so its dependents are not shown skipped.
fn child_status(f: &Fanout, c: &FanoutChildInfo) -> Status {
    match c.status.as_str() {
        "completed" => Status::Done,
        "failed" if f.is_nodes() => {
            let retryable = f.nodes.iter().find(|n| n.name == c.slug).is_some_and(|n| c.attempts < f.node_retries(n));
            if retryable { Status::Pending } else { Status::Failed }
        }
        "failed" | "merge-failed" => Status::Failed,
        "pending" | "init" => Status::Pending,
        "awaiting-approval" => Status::NeedsYou,
        _ => Status::Running,
    }
}

/// Label/value rows: labels padded to one column, each value wrapped under
/// its own column, or the whole row wrapped when that column is too narrow.
fn grid(fields: Vec<(&'static str, Vec<Span<'static>>)>, inner: usize) -> Vec<Line<'static>> {
    let col = fields.iter().map(|(l, _)| Span::raw(*l).width()).max().unwrap_or(0) + 2;
    let room = inner.saturating_sub(col);
    let mut out = Vec::new();
    for (label, value) in fields {
        let pad = Span::raw(" ".repeat(col - Span::raw(label).width()));
        let head = vec![Span::styled(label, style::subtle()), pad];
        if room < 10 {
            out.extend(wrap_styled([head, value].concat(), inner));
            continue;
        }
        let mut rows = wrap_styled(value, room).into_iter();
        out.push(Line::from([head, rows.next().map(|l| l.spans).unwrap_or_default()].concat()));
        for row in rows {
            out.push(Line::from([vec![Span::raw(" ".repeat(col))], row.spans].concat()));
        }
    }
    out
}

/// The Branch row's suffix: `merged ✓`, or the commits ahead of and behind
/// the target that are known.
fn branch_counts(g: &BranchGraph) -> Option<Span<'static>> {
    if g.merged {
        return Some(Span::styled("  merged ✓", style::success()));
    }
    let counts = [g.ahead.map(|n| format!("↑{n}")), g.behind.map(|n| format!("↓{n}"))];
    let counts: Vec<String> = counts.into_iter().flatten().collect();
    (!counts.is_empty()).then(|| Span::styled(format!("  {}", counts.join(" ")), style::muted()))
}

/// `YYYY-MM-DD HH:MM:SS` in the terminal UI's own zone.
fn local_time(t: jiff::Timestamp) -> String {
    t.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(", ")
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
    use config::{FanoutNode, LoopSpec, Parallel, Step, StepKind};
    use proto::task::BranchWorktreeInfo;

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn line_text(l: &Line) -> String {
        text(std::slice::from_ref(l))
    }

    /// A viewport row without its two border columns on each side.
    fn cell(l: &Line) -> String {
        let t: Vec<char> = line_text(l).chars().collect();
        t.get(2..t.len().saturating_sub(2)).map(|c| c.iter().collect()).unwrap_or_default()
    }

    fn task(status: &str, index: i64) -> TaskInfo {
        TaskInfo {
            id: 3,
            title: "t".into(),
            input: "in".into(),
            status: status.into(),
            step_index: index,
            worktree: true,
            ..TaskInfo::default()
        }
    }

    fn view(status: &str, index: i64) -> TaskInfoView {
        let wf = Workflow::from_snapshot(
            r#"{"name":"w","steps":[{"name":"a","kind":"agent"},{"name":"b","kind":"agent","human":true,"agent":"x"}]}"#,
        )
        .ok();
        TaskInfoView::new(task(status, index), wf)
    }

    fn render(v: &TaskInfoView, width: usize, height: usize) -> Vec<Line<'static>> {
        v.render(chrome::header("p", &["Task Info"], Vec::new(), width), None, width, height)
    }

    fn span_style(lines: &[Line], content: &str) -> Option<Style> {
        lines.iter().flat_map(|l| &l.spans).find(|s| s.content.trim() == content).map(|s| s.style)
    }

    /// Every viewport row has its sides under the top border's corners. The
    /// graph draws `│` of its own, so only the outer edges are checked.
    fn assert_box_aligns(lines: &[Line], what: &str) {
        let mut corners = Vec::new();
        for l in lines {
            let edges = chrome::edges(l);
            let t = line_text(l);
            if t.starts_with('╭') {
                corners = edges;
            } else if t.starts_with('│') || t.starts_with('╰') {
                let outer = [edges.first().copied(), edges.last().copied()];
                assert_eq!(outer, [corners.first().copied(), corners.last().copied()], "{what}: {t:?}");
            }
        }
        assert!(!corners.is_empty(), "{what}: no box");
    }

    fn row<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Line<'static> {
        lines
            .iter()
            .find(|l| line_text(l).contains(needle))
            .unwrap_or_else(|| panic!("no row with {needle:?}:\n{}", text(lines)))
    }

    fn wf(steps: Vec<Step>) -> Workflow {
        Workflow { steps, ..Workflow::builtin() }
    }

    fn step(name: &str, agent: &str) -> Step {
        Step { agent: agent.into(), ..Step::pseudo(name) }
    }

    fn looping(name: &str, goto: &str, max: i64) -> Step {
        Step {
            loop_spec: Some(LoopSpec {
                goto: goto.into(),
                max_iterations: max,
                on_max_iterations: String::new(),
                exit_condition: None,
            }),
            ..Step::pseudo(name)
        }
    }

    fn group(name: &str, branches: &[&str]) -> Step {
        Step {
            kind: StepKind::Parallel,
            parallel: Some(Parallel {
                require: "1".into(),
                isolation: "worktree".into(),
                branches: branches.iter().map(|n| step(n, "other")).collect(),
            }),
            ..Step::pseudo(name)
        }
    }

    fn fanout_from(name: &str) -> Step {
        Step {
            kind: StepKind::Fanout,
            fanout: Some(Fanout { from: "discover".into(), workflow: "child".into(), ..Default::default() }),
            ..Step::pseudo(name)
        }
    }

    fn fanout_nodes(name: &str, nodes: &[(&str, &[&str], Option<i64>)]) -> Step {
        Step {
            kind: StepKind::Fanout,
            fanout: Some(Fanout {
                nodes: nodes
                    .iter()
                    .map(|(n, needs, retries)| FanoutNode {
                        name: (*n).into(),
                        needs: needs.iter().map(|s| (*s).into()).collect(),
                        retries: *retries,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }),
            ..Step::pseudo(name)
        }
    }

    fn child(step: &str, slug: &str, id: i64, status: &str, attempts: i64) -> FanoutChildInfo {
        FanoutChildInfo { step: step.into(), slug: slug.into(), task_id: id, status: status.into(), attempts }
    }

    type Fixture = fn(&str, i64) -> TaskInfoView;

    fn linear(status: &str, index: i64) -> TaskInfoView {
        let w = wf(vec![step("a", "alpha"), Step { human: true, ..step("b", "x") }, step("c", "zed")]);
        TaskInfoView::new(task(status, index), Some(w))
    }

    fn parallel(status: &str, index: i64) -> TaskInfoView {
        let w = wf(vec![step("plan", ""), group("grp", &["done", "hold", "bad"]), step("finish", "")]);
        let mut t = task(status, index);
        for (b, st) in [("done", "completed"), ("hold", "running"), ("bad", "failed")] {
            t.branch_status.insert(b.into(), st.into());
        }
        for (b, state) in [("done", "provisioned"), ("hold", "missing")] {
            t.branch_worktrees.insert(
                b.into(),
                BranchWorktreeInfo { path: format!("/wt/task-3-{b}"), git_branch: b.into(), state: state.into() },
            );
        }
        TaskInfoView::new(t, Some(w))
    }

    fn fanout(status: &str, index: i64) -> TaskInfoView {
        let w = wf(vec![step("discover", ""), fanout_from("spread"), step("end", "")]);
        let mut v = TaskInfoView::new(task(status, index), Some(w));
        let states = ["completed", "running", "failed", "pending", "awaiting-approval"];
        let kids = (0..25)
            .map(|i| child("spread", &format!("item-{i}"), 100 + i, states[usize::try_from(i).unwrap_or(0) % 5], 0))
            .collect();
        v.set_children(3, kids);
        v
    }

    fn nodes(status: &str, index: i64) -> TaskInfoView {
        let w = wf(vec![
            step("plan", ""),
            fanout_nodes("spread", &[("one", &[], None), ("two", &["one"], None), ("three", &["two"], None)]),
        ]);
        let mut v = TaskInfoView::new(task(status, index), Some(w));
        v.set_children(3, vec![child("spread", "one", 7, "failed", 1)]);
        v
    }

    fn looped(status: &str, index: i64) -> TaskInfoView {
        let w = wf(vec![
            step("first", ""),
            step("mid", ""),
            looping("back", "first", 3),
            looping("self", "self", 2),
            step("last", ""),
        ]);
        let mut t = task(status, index);
        t.loop_iteration = 1;
        TaskInfoView::new(t, Some(w))
    }

    #[test]
    fn colours_use_tokens() {
        let mut v = view("running", 0);
        v.task.worktree_detached = true;
        v.task.worktree_path = "/w".into();
        v.task.branch = "b1".into();
        v.task.branch_name = "tpl".into();
        v.task.priority = "high".into();
        v.task.error_message = "boom".into();
        let lines = render(&v, 100, 40);
        assert_eq!(span_style(&lines, "#3 t"), Some(style::strong()));
        assert_eq!(span_style(&lines, "running"), Some(style::state("running")));
        assert_eq!(span_style(&lines, "high"), Some(style::priority("high")));
        assert_eq!(span_style(&lines, "boom"), Some(style::state("failed")));
        assert_eq!(span_style(&lines, "Workflow Progress"), Some(style::heading()));
        assert_eq!(span_style(&lines, "Input"), Some(style::heading()));
        assert_eq!(span_style(&lines, "Status:"), Some(style::subtle()));
        assert_eq!(span_style(&lines, "Created:"), Some(style::subtle()));
        assert_eq!(span_style(&lines, &local_time(v.task.created_at)), Some(style::fg()));
        assert_eq!(span_style(&lines, "/w"), Some(style::fg()));
        assert_eq!(span_style(&lines, "(template: tpl)"), Some(style::muted()));
        assert_eq!(span_style(&lines, "[detached]"), Some(style::accent()));
        assert_eq!(lines.iter().find(|l| line_text(l).starts_with('╭')).map(|l| l.style), Some(style::faint()));
        v.task.worktree = false;
        let lines = render(&v, 100, 40);
        assert_eq!(span_style(&lines, "off"), Some(style::accent()));
        assert_eq!(span_style(&lines, "(runs in current directory)"), Some(style::muted()));
    }

    #[test]
    fn progress_icons_and_suffixes() {
        let lines = render(&view("running", 1), 100, 40);
        let s = text(&lines);
        assert!(s.contains("✓  a"), "{s}");
        let b = line_text(row(&lines, "●  b"));
        assert!(b.contains('x') && b.contains("human"), "{b}");
        let s = text(&render(&view("merge-failed", 0), 100, 40));
        assert!(s.contains("✓  a") && s.contains("✓  b"), "{s}");
    }

    #[test]
    fn current_step_is_live_in_tmux_and_awaiting_children() {
        let s = text(&render(&view("tmux", 1), 100, 40));
        assert!(s.contains("●  a") && s.contains("○  b"), "{s}");
        let s = text(&render(&view("tmux", 2), 100, 40));
        assert!(s.contains("✓  a") && s.contains("●  b"), "{s}");
        let mut continued = view("tmux", 1);
        continued.task.current_step = "b".into();
        let s = text(&render(&continued, 100, 40));
        assert!(s.contains("✓  a") && s.contains("●  b"), "{s}");
        let s = text(&render(&view("awaiting-children", 0), 100, 40));
        assert!(s.contains("●  a"), "{s}");
        let s = text(&render(&view("pending", 0), 100, 40));
        assert!(s.contains("○  a"), "{s}");
    }

    fn graph(ahead: Option<u32>, behind: Option<u32>, merged: bool) -> BranchGraph {
        BranchGraph { branch: "task/42".into(), target: "main".into(), ahead, behind, merged }
    }

    fn branch_view(g: Option<BranchGraph>) -> TaskInfoView {
        let mut v = view("running", 1);
        v.task.branch = "task/42".into();
        v.task.target_branch = "main".into();
        v.set_branch_graph(3, g);
        v
    }

    fn branch_row(lines: &[Line<'static>]) -> String {
        cell(row(lines, "Branch:")).trim_end().to_owned()
    }

    #[test]
    fn branch_row_shows_ahead_and_behind() {
        let lines = render(&branch_view(Some(graph(Some(3), Some(2), false))), 120, 60);
        assert_eq!(branch_row(&lines), "Branch:   task/42  ↑3 ↓2");
        assert_eq!(span_style(&lines, "task/42"), Some(style::fg()));
        assert_eq!(span_style(&lines, "↑3 ↓2"), Some(style::muted()));
        let lines = render(&branch_view(Some(graph(Some(0), Some(0), false))), 120, 60);
        assert_eq!(branch_row(&lines), "Branch:   task/42  ↑0 ↓0");
        for (g, want) in [
            (graph(Some(5), None, false), "Branch:   task/42  ↑5"),
            (graph(None, Some(4), false), "Branch:   task/42  ↓4"),
            (graph(None, None, false), "Branch:   task/42"),
        ] {
            assert_eq!(branch_row(&render(&branch_view(Some(g.clone())), 120, 60)), want, "{g:?}");
        }
    }

    #[test]
    fn branch_row_shows_merged_instead_of_counts() {
        for g in [graph(None, None, true), graph(Some(2), Some(4), true)] {
            let lines = render(&branch_view(Some(g.clone())), 120, 60);
            assert_eq!(branch_row(&lines), "Branch:   task/42  merged ✓", "{g:?}");
            assert_eq!(span_style(&lines, "merged ✓"), Some(style::success()));
            let all = text(&lines);
            assert!(!all.contains('↑') && !all.contains('↓'), "{g:?}: {all}");
        }
    }

    #[test]
    fn branch_row_keeps_template_note_before_counts() {
        let mut v = branch_view(Some(graph(Some(1), Some(0), false)));
        v.task.branch_name = "tpl".into();
        let lines = render(&v, 120, 60);
        assert_eq!(branch_row(&lines), "Branch:   task/42 (template: tpl)  ↑1 ↓0");
    }

    #[test]
    fn no_suffix_before_the_graph_loads() {
        let lines = render(&branch_view(None), 120, 60);
        assert_eq!(branch_row(&lines), "Branch:   task/42");
    }

    #[test]
    fn loading_the_graph_shifts_no_line() {
        let plain = render(&branch_view(None), 120, 60);
        let loaded = render(&branch_view(Some(graph(Some(3), Some(2), false))), 120, 60);
        assert_eq!(plain.len(), loaded.len());
        for (a, b) in plain.iter().zip(&loaded) {
            if !line_text(a).contains("Branch:") {
                assert_eq!(line_text(a), line_text(b));
            }
        }
        let all = text(&loaded);
        for glyph in ['╲', '╱', '◉', '→'] {
            assert!(!all.contains(glyph), "{glyph}: {all}");
        }
        assert!(!all.contains("ahead") && !all.contains("behind"), "{all}");
    }

    #[test]
    fn branch_row_fits_every_width() {
        for name in ["task/42", "作戦/タスク-🚀", &"作戦/タスク-🚀".repeat(6)] {
            for (ahead, behind, merged) in [(Some(123), Some(45), false), (None, None, true)] {
                let mut v = branch_view(Some(BranchGraph { branch: name.into(), ..graph(ahead, behind, merged) }));
                v.task.branch = name.into();
                for width in [120, 80, 40] {
                    let label = format!("{name} merged={merged} {width}");
                    let lines = render(&v, width, 60);
                    for l in &lines {
                        assert!(l.width() <= width, "{label}: {:?} is {} wide", line_text(l), l.width());
                    }
                    assert_box_aligns(&lines, &label);
                    let all = text(&lines);
                    let suffix = if merged { "merged ✓" } else { "↑123 ↓45" };
                    assert!(all.contains(suffix), "{label}: {all}");
                }
            }
        }
    }

    #[test]
    fn stale_branch_graph_is_dropped() {
        let mut v = branch_view(Some(graph(Some(3), Some(2), false)));
        v.set_branch_graph(4, Some(graph(Some(1), Some(1), false)));
        assert!(text(&render(&v, 120, 60)).contains("↑3 ↓2"));
        let mut other = v.task.clone();
        other.id = 4;
        v.set_task(other);
        assert!(!text(&render(&v, 120, 60)).contains('↑'));
    }

    #[test]
    fn every_shape_fits_every_size_while_scrolling() {
        let shapes: [(&str, Fixture); 5] =
            [("linear", linear), ("parallel", parallel), ("fanout", fanout), ("nodes", nodes), ("loop", looped)];
        for (name, make) in shapes {
            for (status, index) in [("running", 1), ("completed", 9)] {
                let mut v = make(status, index);
                v.task.error_message = "a long error message that wraps ".repeat(4);
                for (width, height) in [(60, 20), (80, 24), (120, 40)] {
                    let label = format!("{name} {status} {width}x{height}");
                    v.scroll("top", width, height);
                    let mut frame = render(&v, width, height);
                    let max = v.max_top(width, height);
                    for _ in 0..200 {
                        for l in &frame {
                            assert!(l.width() <= width, "{label}: {:?} is {} wide", line_text(l), l.width());
                        }
                        assert_box_aligns(&frame, &label);
                        v.scroll("j", width, height);
                        let next = render(&v, width, height);
                        if next == frame {
                            break;
                        }
                        frame = next;
                    }
                    assert_eq!(v.top, max, "{label}: scrolling stopped short of the bottom");
                }
            }
        }
    }

    #[test]
    fn shapes_show_their_run_detail() {
        let lines = render(&parallel("running", 1), 120, 60);
        let grp = line_text(row(&lines, "⑃  grp"));
        assert!(grp.contains("1/3") && grp.contains("require 1") && grp.contains("isolated"), "{grp}");
        let done = line_text(row(&lines, "✓ done"));
        assert!(done.contains("other") && done.contains("⎇ task-3-done") && !done.contains("provisioned"), "{done}");
        assert!(line_text(row(&lines, "● hold")).contains("⎇ task-3-hold · missing"));
        assert!(line_text(row(&lines, "✗ bad")).contains("tolerated"));

        let lines = render(&fanout("running", 1), 120, 60);
        assert!(line_text(row(&lines, "⑂  spread → child")).contains("5/25"));
        assert!(text(&lines).contains("+5 more"));
        assert!(line_text(row(&lines, " item-2 ")).contains("#102") && line_text(row(&lines, " item-2 ")).contains("failed"));
        let s = text(&lines);
        for glyph in ["● item-1", "✗ item-2", "○ item-3", "◆ item-4"] {
            assert!(s.contains(glyph), "{glyph}:\n{s}");
        }
        let mut v = fanout("running", 1);
        v.set_children(3, vec![child("spread", "mf", 1, "merge-failed", 0), child("spread", "ini", 2, "init", 0)]);
        let s = text(&render(&v, 120, 60));
        assert!(s.contains("✗ mf") && s.contains("○ ini"), "{s}");

        let lines = render(&looped("running", 1), 120, 60);
        assert!(line_text(row(&lines, "  back")).contains("↺ 1/3"));
        assert!(line_text(row(&lines, "  self")).contains("↺ ×2"));
    }

    #[test]
    fn graph_mode_follows_width() {
        let spacers = |width: usize| {
            render(&linear("running", 1), width, 60).iter().filter(|l| cell(l).trim() == "│").count()
        };
        assert_eq!(spacers(120), 2);
        assert_eq!(spacers(80), 0);
        assert_eq!(spacers(60), 0);
        assert_eq!(spacers(104), 2);
        assert_eq!(spacers(103), 0);

        let lines = render(&linear("running", 1), 80, 40);
        assert!(line_text(row(&lines, "○  c")).contains("zed"));
        let lines = render(&linear("running", 1), 60, 40);
        assert!(!line_text(row(&lines, "○  c")).contains("zed"));
        assert!(!line_text(row(&lines, "✓  a")).contains("alpha"));
        let at = lines.iter().position(|l| line_text(l).contains("●  b")).unwrap_or(0);
        let second = lines.get(at + 1).map(line_text).unwrap_or_default();
        assert!(second.contains("x  human") && !second.contains('●'), "{second}");
    }

    #[test]
    fn mini_pipeline_under_the_title() {
        let lines = render(&linear("running", 1), 80, 24);
        let at = lines.iter().position(|l| cell(l).starts_with("#3 t")).unwrap_or(0);
        let mini = lines.get(at + 1).map(cell).unwrap_or_default();
        assert!(mini.starts_with("✓─●─○") && mini.contains("1/3 b"), "{mini}");
        for (status, index, count) in [("pending", 0, "0/3"), ("completed", 9, "3/3")] {
            let lines = render(&linear(status, index), 80, 24);
            let at = lines.iter().position(|l| cell(l).starts_with("#3 t")).unwrap_or(0);
            let mini = lines.get(at + 1).map(cell).unwrap_or_default();
            assert!(mini.trim_end().ends_with(count), "{status}: {mini:?}");
        }

        let unresolved = TaskInfoView::new(task("running", 0), None);
        let empty = TaskInfoView::new(task("running", 0), Some(wf(Vec::new())));
        for v in [unresolved, empty] {
            let lines = render(&v, 80, 24);
            let at = lines.iter().position(|l| cell(l).starts_with("#3 t")).unwrap_or(0);
            assert_eq!(lines.get(at + 1).map(cell).unwrap_or_default().trim(), "");
            assert!(!text(&lines).contains("Workflow Progress"));
        }
    }

    #[test]
    fn grid_aligns_values_and_hangs_wrapped_ones() {
        let mut v = view("failed", 0);
        v.task.workdir_held_by = 9;
        v.task.worktree = false;
        v.task.error_message = "boom ".repeat(30);
        let lines = render(&v, 80, 60);
        let col = "Workdir held by:".len() + 2;
        for label in ["Status:", "Error:", "Workdir held by:", "Created:", "Worktree:"] {
            let Some(r) = lines.iter().map(cell).find(|c| c.starts_with(label)) else {
                panic!("no {label} row");
            };
            let chars: Vec<char> = r.chars().collect();
            assert!(chars.get(col - 1) == Some(&' ') && chars.get(col).is_some_and(|c| *c != ' '), "{r:?}");
        }
        let at = lines.iter().position(|l| cell(l).starts_with("Error:")).unwrap_or(0);
        let next = lines.get(at + 1).map(cell).unwrap_or_default();
        assert!(next.starts_with(&format!("{}boom", " ".repeat(col))), "{next:?}");
    }

    #[test]
    fn run_state_maps_statuses() {
        let s = text(&render(&view("awaiting-approval", 1), 100, 40));
        assert!(s.contains("✓  a") && s.contains("◆  b"), "{s}");
        let s = text(&render(&view("failed", 0), 100, 40));
        assert!(s.contains("✗  a") && s.contains("○  b"), "{s}");
        for status in ["completed", "finalizing", "summarizing", "merge-blocked", "resolving-conflicts", "merge-failed"] {
            let s = text(&render(&view(status, 0), 100, 40));
            assert!(s.contains("✓  a") && s.contains("✓  b"), "{status}:\n{s}");
        }
        let s = text(&render(&view("summarizing_step", 1), 100, 40));
        assert!(s.contains("✓  a") && s.contains("●  b"), "{s}");

        let w = wf(vec![fanout_nodes("spread", &[("one", &[], Some(2)), ("two", &["one"], None)])]);
        let mut v = TaskInfoView::new(task("awaiting-children", 0), Some(w));
        v.set_children(3, vec![child("spread", "one", 7, "failed", 1)]);
        let lines = render(&v, 100, 40);
        assert!(line_text(row(&lines, "○ one")).contains("failed"));
        assert!(line_text(row(&lines, "○ two")).contains("needs one"));
        v.set_children(3, vec![child("spread", "one", 7, "failed", 2)]);
        let lines = render(&v, 100, 40);
        assert!(text(&lines).contains("✗ one") && text(&lines).contains("⊘ two"));

        let mut v = parallel("running", 1);
        v.task.branch_status.insert("hold".into(), "weird".into());
        assert!(text(&render(&v, 100, 40)).contains("○ hold"));
    }

    #[test]
    fn rows_pad_by_display_width() {
        let mut v = view("running", 1);
        v.task.title = "作戦 テスト".into();
        let lines = render(&v, 80, 24);
        let title = row(&lines, "作戦");
        assert_eq!(title.width(), 80, "{:?}", line_text(title));
        assert_box_aligns(&lines, "wide title");
    }

    #[test]
    fn tiny_width_wraps_label_with_value() {
        let mut v = view("failed", 0);
        v.task.error_message = "a long error message that wraps ".repeat(3);
        for height in [30, 60] {
            let mut lines = render(&v, 20, height);
            v.scroll("G", 20, height);
            lines.extend(render(&v, 20, height));
            for l in &lines {
                assert!(l.width() <= 20, "{:?} is {} wide", line_text(l), l.width());
            }
            assert_box_aligns(&lines, "20 wide");
            v.scroll("top", 20, height);
        }
        let lines = render(&v, 20, 60);
        assert!(lines.iter().map(cell).any(|c| c.starts_with("Status:") && c.contains("failed")), "{}", text(&lines));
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
            assert_box_aligns(&lines, &format!("{width}x{height}"));
            let footer = text(&lines[lines.len() - 1..]);
            assert!(footer.contains("ctrl+h help") && footer.contains("esc/q back"), "{footer}");
        }
    }

    /// The style of the rail glyph of the row containing `needle`.
    fn rail_glyph(v: &TaskInfoView, needle: &str) -> Option<Style> {
        let lines = render(v, 124, 60);
        let l = row(&lines, needle);
        l.spans.iter().find(|s| s.content == "✓").map(|s| s.style)
    }

    #[test]
    fn a_step_done_between_draws_flashes_then_settles() {
        let mut v = linear("running", 0);
        v.animate(Some(10));
        assert!(v.animating());
        let mut t = v.task.clone();
        t.step_index = 1;
        t.status = "awaiting-approval".into();
        v.set_task(t);
        v.animate(Some(11));
        assert!(v.animating());
        assert_eq!(rail_glyph(&v, "✓  a"), Some(style::logo()));
        v.show_help = true;
        assert!(!v.animating());
        v.show_help = false;

        v.animate(Some(10 + FLASH_FRAMES));
        assert!(v.animating());
        assert_eq!(rail_glyph(&v, "✓  a"), Some(style::logo()));

        v.animate(Some(11 + FLASH_FRAMES));
        assert!(!v.animating());
        assert_eq!(rail_glyph(&v, "✓  a"), Some(style::state("completed")));
    }

    #[test]
    fn no_flash_on_first_sight_or_another_task() {
        let mut v = linear("awaiting-approval", 1);
        v.animate(Some(0));
        assert!(!v.animating());
        assert_eq!(rail_glyph(&v, "✓  a"), Some(style::state("completed")));

        let mut other = task("awaiting-approval", 2);
        other.id = 9;
        v.set_task(other);
        v.animate(Some(1));
        assert!(!v.animating());
        assert_eq!(rail_glyph(&v, "✓  b"), Some(style::state("completed")));
    }

    #[test]
    fn animation_off_reports_nothing() {
        let mut v = linear("running", 0);
        v.animate(None);
        assert!(!v.animating());
        let mut t = v.task.clone();
        t.step_index = 1;
        v.set_task(t);
        v.animate(None);
        assert!(!v.animating());
        v.animate(Some(5));
        assert_eq!(rail_glyph(&v, "✓  a"), Some(style::state("completed")));
    }

    #[test]
    fn a_new_loop_pass_runs_the_back_edge_dot() {
        let w = wf(vec![step("a", ""), step("b", ""), looping("c", "b", 3), step("d", "")]);
        let mut v = TaskInfoView::new(task("running", 2), Some(w));
        let dot = |v: &TaskInfoView| render(v, 124, 60).iter().any(|l| cell(l).starts_with('•'));
        v.animate(Some(0));
        assert!(!dot(&v));
        let mut t = v.task.clone();
        t.loop_iteration = 1;
        v.set_task(t);
        v.animate(Some(1));
        assert!(dot(&v));
        v.animate(Some(BACK_EDGE_FRAMES));
        assert!(dot(&v));
        v.animate(Some(1 + BACK_EDGE_FRAMES));
        assert!(!dot(&v));
    }

    #[test]
    fn a_newly_loaded_workflow_flashes_nothing() {
        let mut v = TaskInfoView::new(task("running", 2), Some(wf(Vec::new())));
        v.animate(Some(0));
        let mut t = v.task.clone();
        t.loop_iteration = 1;
        v.set_task(t);
        v.set_workflow(wf(vec![step("a", ""), step("b", ""), looping("c", "a", 3)]));
        v.animate(Some(1));
        assert_eq!(rail_glyph(&v, "✓  a"), Some(style::state("completed")));
        assert!(!render(&v, 124, 60).iter().any(|l| cell(l).starts_with('•')));

        let mut t = v.task.clone();
        t.step_index = 3;
        v.set_task(t);
        v.set_workflow(wf(vec![step("a", ""), step("b", ""), step("c", ""), step("d", "")]));
        v.animate(Some(2));
        assert_eq!(rail_glyph(&v, "✓  c"), Some(style::state("completed")));
    }
}
