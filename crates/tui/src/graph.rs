//! Workflow graph: a workflow, with optional run status, as a vertical
//! pipeline of styled lines.
//!
//! - **Rail** (width ≥ 40): one row per top-level step, a status glyph in the
//!   rail column and the name after it. Parallel groups and fan-outs open a
//!   split (`├─┬`), list one row per branch or child and close with a join
//!   (`├─┘`). Loops draw a back-edge in a left gutter of two columns per lane;
//!   past [`MAX_LOOP_LANES`] a loop collapses to a `→ goto` badge.
//! - **Width tiers:** at 100 and over, a right-aligned meta column with the
//!   full agent; at 60–99, the agent's variant is trimmed; at 40–59, no meta
//!   column, only a second line for the current step; below 40, an inline
//!   `glyph name · glyph name` form wrapped at item boundaries.
//! - **Modes:** [`Mode::Full`] separates top-level nodes with spacer rows,
//!   [`Mode::Compact`] does not, [`Mode::Mini`] is always one line.
//! - **Preview:** no run state; glyphs show the step kind instead of status.
//! - **Motion** (run state with a frame only): a running glyph pulses by
//!   style in every form. On the rail, a `•` travels down `┆` cells below a
//!   running step and down the trunk beside running branches (past a join
//!   only once the required branches are done), a dot climbs a laned loop's
//!   back-edge once per new pass, and a just-finished step's glyph shows in
//!   logo gold. Motion only restyles or swaps glyphs in existing cells.
//!
//! Line width depends only on nesting depth, never on the number of branches
//! or children, and no line is wider than the requested width.

use std::collections::{BTreeMap, BTreeSet};

use config::{Fanout, Parallel, Step, Workflow};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::style;

#[cfg(test)]
mod tests;

/// Layout mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Full,
    Compact,
    Mini,
}

/// A node's run status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    #[default]
    Pending,
    Running,
    Done,
    Failed,
    NeedsYou,
    Skipped,
}

/// One step's or branch's run record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NodeRun {
    pub(crate) status: Status,
    pub(crate) detail: String,
}

/// One fan-out child.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Child {
    pub(crate) slug: String,
    pub(crate) task_id: i64,
    pub(crate) status: Status,
    pub(crate) detail: String,
}

/// What the run has reached.
#[derive(Clone, Debug, Default)]
pub(crate) struct RunState {
    /// Keyed by top-level step name and by branch name; a missing entry is
    /// pending with no detail.
    pub(crate) nodes: BTreeMap<String, NodeRun>,
    /// The current top-level step's name.
    pub(crate) current: Option<String>,
    /// Keyed by fan-out step name; in the `nodes:` form a child's slug is
    /// its node's name.
    pub(crate) children: BTreeMap<String, Vec<Child>>,
    /// The pass of the loop whose range contains `current`; 0 when not
    /// looping.
    pub(crate) loop_iteration: u32,
    pub(crate) motion: Motion,
}

/// What an animation frame adds to the run state; the default draws none.
#[derive(Clone, Debug, Default)]
pub(crate) struct Motion {
    /// The frame counter; `None` while animation is off.
    pub(crate) frame: Option<usize>,
    /// Top-level steps whose completion flash is showing.
    pub(crate) flashing: BTreeSet<String>,
    /// Frames since the current loop pass began, while its back-edge dot runs.
    pub(crate) back_edge: Option<usize>,
}

/// Frames a completion flash lasts: about a second at 80 ms a frame.
pub(crate) const FLASH_FRAMES: usize = 12;
/// Frames the back-edge dot takes to climb its lane.
pub(crate) const BACK_EDGE_FRAMES: usize = 12;
/// Frames per half of a running glyph's pulse.
const PULSE_FRAMES: usize = 6;
const FLOW: &str = "┆";
const DOT: &str = "•";

const MAX_CHILD_ROWS: usize = 20;
const MAX_LOOP_LANES: usize = 2;
pub(crate) const SEP: &str = " · ";
const PARALLEL: &str = "⑃";
const FANOUT: &str = "⑂";

/// Renders `workflow` at `width`; `state == None` is the preview.
pub(crate) fn render(
    workflow: &Workflow,
    state: Option<&RunState>,
    width: usize,
    mode: Mode,
) -> Vec<Line<'static>> {
    if width == 0 || workflow.steps.is_empty() {
        return Vec::new();
    }
    let graph = Graph::new(&workflow.steps, state, width, mode);
    match (mode, graph.tier) {
        (Mode::Mini, _) => vec![graph.mini()],
        (_, Tier::Inline) => graph.inline(),
        _ => graph.rail(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tier {
    Inline,
    Narrow,
    Medium,
    Wide,
}

impl Tier {
    fn of(width: usize) -> Tier {
        match width {
            0..40 => Tier::Inline,
            40..60 => Tier::Narrow,
            60..100 => Tier::Medium,
            _ => Tier::Wide,
        }
    }

    fn has_meta_column(self) -> bool {
        matches!(self, Tier::Medium | Tier::Wide)
    }

    fn bar_cells(self) -> usize {
        match self {
            Tier::Medium => 8,
            Tier::Wide => 12,
            _ => 0,
        }
    }

    fn agent(self, agent: &str) -> String {
        let shown = if self == Tier::Wide {
            agent
        } else {
            agent.split(':').next().unwrap_or(agent)
        };
        shown.to_owned()
    }
}

impl Status {
    fn glyph(self) -> &'static str {
        match self {
            Status::Done => "✓",
            Status::Running => "●",
            Status::Failed => "✗",
            Status::NeedsYou => "◆",
            Status::Pending => "○",
            Status::Skipped => "⊘",
        }
    }

    fn style(self) -> Style {
        match self {
            Status::Done => style::state("completed"),
            Status::Running => style::state("running"),
            Status::Failed => style::state("failed"),
            Status::NeedsYou => style::state("awaiting-approval"),
            Status::Pending => style::state("pending"),
            Status::Skipped => style::subtle(),
        }
    }

    fn name_style(self) -> Style {
        match self {
            Status::Done | Status::Skipped => style::muted(),
            _ => style::fg(),
        }
    }
}

/// A loop's back-edge over the top-level range `start..=owner`.
struct Loop {
    owner: usize,
    start: usize,
    /// `None` when every lane was taken: the loop is collapsed.
    lane: Option<usize>,
    goto: String,
    max: i64,
}

/// A row under a group header.
struct ChildRow {
    glyph: Option<Span<'static>>,
    /// `None` in the preview and for the hidden-children summary.
    status: Option<Status>,
    label: String,
    label_style: Style,
    meta: String,
}

struct Graph<'a> {
    steps: &'a [Step],
    state: Option<&'a RunState>,
    width: usize,
    mode: Mode,
    tier: Tier,
    loops: Vec<Loop>,
    gutter_w: usize,
}

impl<'a> Graph<'a> {
    fn new(steps: &'a [Step], state: Option<&'a RunState>, width: usize, mode: Mode) -> Self {
        let (loops, lanes) = loops(steps);
        Graph {
            steps,
            state,
            width,
            mode,
            tier: Tier::of(width),
            loops,
            gutter_w: 2 * lanes.max(1),
        }
    }

    fn run(&self, name: &str) -> Option<(Status, &'a str)> {
        let state = self.state?;
        Some(
            state
                .nodes
                .get(name)
                .map_or((Status::Pending, ""), |n| (n.status, n.detail.as_str())),
        )
    }

    fn is_current(&self, name: &str) -> bool {
        self.state.and_then(|s| s.current.as_deref()) == Some(name)
    }

    fn current_index(&self) -> Option<usize> {
        let current = self.state?.current.as_deref()?;
        self.steps.iter().position(|s| s.name == current)
    }

    fn frame(&self) -> Option<usize> {
        self.state.and_then(|s| s.motion.frame)
    }

    /// `status`'s style, dimmed on alternate pulse windows while running.
    fn glyph_style(&self, status: Status) -> Style {
        match self.frame() {
            Some(f) if status == Status::Running && (f / PULSE_FRAMES) % 2 == 1 => {
                status.style().add_modifier(Modifier::DIM)
            }
            _ => status.style(),
        }
    }

    fn glyph(&self, status: Status) -> Span<'static> {
        Span::styled(status.glyph(), self.glyph_style(status))
    }

    /// The step's glyph; `rail` allows the completion flash.
    fn step_glyph(&self, step: &Step, rail: bool) -> Span<'static> {
        let kind = if step.parallel.is_some() {
            Some(PARALLEL)
        } else if step.fanout.is_some() {
            Some(FANOUT)
        } else {
            None
        };
        match self.run(&step.name) {
            None => {
                let g = kind.unwrap_or(if step.human {
                    Status::NeedsYou.glyph()
                } else {
                    Status::Pending.glyph()
                });
                Span::styled(g, style::subtle())
            }
            Some((status, _)) => {
                let flashing = rail
                    && status == Status::Done
                    && self.frame().is_some()
                    && self.state.is_some_and(|s| s.motion.flashing.contains(&step.name));
                let style = if flashing {
                    style::logo()
                } else {
                    self.glyph_style(status)
                };
                Span::styled(kind.unwrap_or(status.glyph()), style)
            }
        }
    }

    /// Whether a group has its required branches or children done.
    fn joined(&self, step: &Step) -> bool {
        let Some((done, total)) = self.counts(step) else {
            return false;
        };
        match (&step.parallel, &step.fanout) {
            (Some(p), _) => done >= p.required_count(),
            (None, Some(f)) => done >= f.required_count(total),
            (None, None) => false,
        }
    }

    fn step_name_style(&self, step: &Step) -> Style {
        match self.run(&step.name) {
            None => style::fg(),
            Some(_) if self.is_current(&step.name) => style::strong(),
            Some((status, _)) => status.name_style(),
        }
    }

    fn badge(&self, i: usize) -> Option<String> {
        let l = self.loops.iter().find(|l| l.owner == i)?;
        let pass = self
            .state
            .filter(|s| s.loop_iteration > 0)
            .filter(|_| {
                self.current_index()
                    .is_some_and(|c| l.start <= c && c <= l.owner)
            })
            .map(|s| s.loop_iteration);
        let badge = match pass {
            Some(p) => format!(" ↺ {p}/{}", l.max),
            None => format!(" ↺ ×{}", l.max),
        };
        Some(if l.lane.is_none() {
            format!("{badge} → {}", l.goto)
        } else {
            badge
        })
    }

    fn label(step: &Step) -> String {
        match &step.fanout {
            Some(f) => {
                let mut label = step.name.clone();
                if !f.workflow.is_empty() {
                    label = format!("{label} → {}", f.workflow);
                }
                if f.is_nodes() {
                    label.push_str(" (nodes)");
                }
                label
            }
            None => step.name.clone(),
        }
    }

    /// Done and total counts of a group; `None` for other steps.
    fn counts(&self, step: &Step) -> Option<(usize, usize)> {
        if let Some(p) = &step.parallel {
            let done = p
                .branches
                .iter()
                .filter(|b| self.run(&b.name).is_some_and(|(s, _)| s == Status::Done))
                .count();
            return Some((done, p.branches.len()));
        }
        let f = step.fanout.as_ref()?;
        let kids = self.children(&step.name);
        let done = |slug: &str| {
            kids.iter()
                .any(|c| c.slug == slug && c.status == Status::Done)
        };
        Some(if f.is_nodes() {
            (
                f.nodes.iter().filter(|n| done(&n.name)).count(),
                f.nodes.len(),
            )
        } else {
            (
                kids.iter().filter(|c| c.status == Status::Done).count(),
                kids.len(),
            )
        })
    }

    fn children(&self, name: &str) -> &'a [Child] {
        self.state
            .and_then(|s| s.children.get(name))
            .map_or(&[], Vec::as_slice)
    }

    fn step_meta(&self, step: &Step) -> String {
        let preview = self.state.is_none();
        let detail = self.run(&step.name).map_or("", |(_, d)| d);
        if let Some(p) = &step.parallel {
            let policy = p.effective_require();
            return match self.counts(step) {
                Some((done, n)) if !preview => {
                    join(&[format!("{done}/{n}{SEP}require {policy}"), detail.to_owned()])
                }
                _ => format!("{} branches{SEP}require {policy}", p.branches.len()),
            };
        }
        if let Some(f) = &step.fanout {
            let policy = f.effective_require();
            if preview {
                return if f.is_nodes() {
                    format!("{} nodes{SEP}{policy}", f.nodes.len())
                } else {
                    format!("from {}{SEP}{policy}", f.from)
                };
            }
            let (done, total) = self.counts(step).unwrap_or_default();
            return join(&[
                format!("{}{done}/{total}{SEP}{policy}", self.bar(done, total)),
                detail.to_owned(),
            ]);
        }
        join(&[self.tier.agent(&step.agent), detail.to_owned()])
    }

    fn bar(&self, done: usize, total: usize) -> String {
        let cells = self.tier.bar_cells();
        if cells == 0 {
            return String::new();
        }
        let filled = (done * cells).checked_div(total).unwrap_or(0).min(cells);
        format!("{}{} ", "▰".repeat(filled), "▱".repeat(cells - filled))
    }

    fn child_rows(&self, step: &Step) -> Vec<ChildRow> {
        if let Some(p) = &step.parallel {
            return self.branch_rows(step, p);
        }
        match &step.fanout {
            Some(f) if f.is_nodes() => self.node_rows(&step.name, f),
            Some(_) => self.fanout_rows(&step.name),
            None => Vec::new(),
        }
    }

    fn branch_rows(&self, step: &Step, p: &Parallel) -> Vec<ChildRow> {
        let tolerant = p.required_count() < p.branches.len();
        step.effective_branches()
            .into_iter()
            .map(|b| {
                let agent = self.tier.agent(&b.agent);
                match self.run(&b.name) {
                    None => ChildRow {
                        glyph: Some(Span::styled(Status::Pending.glyph(), style::subtle())),
                        status: None,
                        label: b.name,
                        label_style: style::fg(),
                        meta: agent,
                    },
                    Some((Status::Failed, _)) if tolerant => ChildRow {
                        glyph: Some(Span::styled(Status::Failed.glyph(), style::muted())),
                        status: Some(Status::Failed),
                        label: b.name,
                        label_style: style::muted(),
                        meta: join(&[agent, format!("failed{SEP}tolerated")]),
                    },
                    Some((status, detail)) => ChildRow {
                        glyph: Some(self.glyph(status)),
                        status: Some(status),
                        label: b.name,
                        label_style: status.name_style(),
                        meta: join(&[agent, detail.to_owned()]),
                    },
                }
            })
            .collect()
    }

    fn fanout_rows(&self, name: &str) -> Vec<ChildRow> {
        let mut kids: Vec<&Child> = self.children(name).iter().collect();
        kids.sort_by_key(|c| match c.status {
            Status::Failed => 0,
            Status::Done => 2,
            _ => 1,
        });
        let mut rows: Vec<ChildRow> = kids
            .iter()
            .take(MAX_CHILD_ROWS)
            .map(|c| ChildRow {
                glyph: Some(self.glyph(c.status)),
                status: Some(c.status),
                label: c.slug.clone(),
                label_style: c.status.name_style(),
                meta: join(&[format!("#{}", c.task_id), c.detail.clone()]),
            })
            .collect();
        let hidden: Vec<&&Child> = kids.iter().skip(MAX_CHILD_ROWS).collect();
        if !hidden.is_empty() {
            let counts: Vec<String> = [
                Status::Done,
                Status::Running,
                Status::NeedsYou,
                Status::Pending,
                Status::Failed,
                Status::Skipped,
            ]
            .into_iter()
            .filter_map(|s| {
                let n = hidden.iter().filter(|c| c.status == s).count();
                (n > 0).then(|| format!("{n} {}", s.glyph()))
            })
            .collect();
            rows.push(ChildRow {
                glyph: None,
                status: None,
                label: format!("+{} more{SEP}{}", hidden.len(), counts.join(" ")),
                label_style: style::muted(),
                meta: String::new(),
            });
        }
        rows
    }

    fn node_rows(&self, name: &str, f: &Fanout) -> Vec<ChildRow> {
        let kids = self.children(name);
        let mut resolved: BTreeMap<&str, Status> = BTreeMap::new();
        let mut rows = Vec::new();
        // Nodes caught in a cycle get no place in the order; they still get a
        // row, after the rest, so the rows match the header's count.
        let mut order = domain::fanout::topo_order(&f.node_items());
        let unplaced: Vec<usize> = (0..f.nodes.len()).filter(|i| !order.contains(i)).collect();
        order.extend(unplaced);
        for i in order {
            let Some(node) = f.nodes.get(i) else {
                continue;
            };
            let needs = |open: &dyn Fn(&str) -> bool| {
                let list: Vec<&str> = node
                    .needs
                    .iter()
                    .map(String::as_str)
                    .filter(|n| open(n))
                    .collect();
                if list.is_empty() {
                    String::new()
                } else {
                    format!("needs {}", list.join(", "))
                }
            };
            if self.state.is_none() {
                rows.push(ChildRow {
                    glyph: Some(Span::styled(Status::Pending.glyph(), style::subtle())),
                    status: None,
                    label: node.name.clone(),
                    label_style: style::fg(),
                    meta: needs(&|_| true),
                });
                continue;
            }
            let failed_need = node.needs.iter().find(|n| {
                matches!(
                    resolved.get(n.as_str()),
                    Some(Status::Failed | Status::Skipped)
                )
            });
            let (status, meta) = match (kids.iter().find(|c| c.slug == node.name), failed_need) {
                (Some(c), _) => (c.status, c.detail.clone()),
                (None, Some(bad)) => (Status::Skipped, format!("skipped{SEP}{bad} failed")),
                (None, None) => (
                    Status::Pending,
                    needs(&|n| resolved.get(n) != Some(&Status::Done)),
                ),
            };
            resolved.insert(node.name.as_str(), status);
            rows.push(ChildRow {
                glyph: Some(self.glyph(status)),
                status: Some(status),
                label: node.name.clone(),
                label_style: status.name_style(),
                meta,
            });
        }
        rows
    }

    fn gutter(&self, s: usize, node_row: bool) -> Span<'static> {
        let mut cells = vec![' '; self.gutter_w];
        let (mut start, mut end) = (false, false);
        let mut runs = Vec::new();
        for l in &self.loops {
            let Some(lane) = l.lane else {
                continue;
            };
            let (t, i) = (l.start, l.owner);
            let cell = if node_row {
                if t == i && s == i {
                    '↺'
                } else if s == t {
                    '╭'
                } else if s == i {
                    '╰'
                } else if t < s && s < i {
                    '│'
                } else {
                    continue;
                }
            } else if t <= s && s < i {
                '│'
            } else {
                continue;
            };
            let col = 2 * lane;
            if let Some(c) = cells.get_mut(col) {
                *c = cell;
            }
            match cell {
                '╭' | '↺' => {
                    start = true;
                    runs.push(col);
                }
                '╰' => {
                    end = true;
                    runs.push(col);
                }
                _ => {}
            }
        }
        for col in runs {
            for c in cells.iter_mut().skip(col + 1) {
                match *c {
                    ' ' => *c = '─',
                    '│' => *c = '┼',
                    _ => {}
                }
            }
        }
        if let Some(last) = cells.last_mut() {
            if start {
                *last = '▶';
            } else if end {
                *last = '─';
            }
        }
        Span::styled(cells.into_iter().collect::<String>(), style::faint())
    }

    fn rail(&self) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        // The step and whether it is the step's own row, for each line.
        let mut at: Vec<(usize, bool)> = Vec::new();
        let faint = |s: &'static str| Span::styled(s, style::faint());
        for (s, step) in self.steps.iter().enumerate() {
            let last = s + 1 == self.steps.len();
            let meta = self.step_meta(step);
            let flowing = self
                .frame()
                .filter(|_| self.run(&step.name).is_some_and(|(st, _)| st == Status::Running));
            // Lines whose rail cell carries this step's flow, top to bottom.
            let mut flow = Vec::new();
            out.push(self.row(
                vec![self.gutter(s, true), self.step_glyph(step, true), Span::raw("  ")],
                Self::label(step),
                self.step_name_style(step),
                self.badge(s),
                &meta,
            ));
            at.push((s, true));
            let children = self.child_rows(step);
            if self.tier == Tier::Narrow && self.is_current(&step.name) && !meta.is_empty() {
                let rail = if last && children.is_empty() {
                    " "
                } else {
                    flow.push(out.len());
                    "│"
                };
                out.push(clip(
                    vec![
                        self.gutter(s, false),
                        faint(rail),
                        Span::raw("  "),
                        Span::styled(meta.clone(), style::subtle()),
                    ],
                    self.width,
                ));
                at.push((s, false));
            }
            let n = children.len();
            for (j, c) in children.into_iter().enumerate() {
                let connector = match j {
                    0 => "├─┬ ",
                    j if j + 1 == n => "│ └ ",
                    _ => "│ ├ ",
                };
                if j > 0 && c.status == Some(Status::Running) {
                    flow.push(out.len());
                }
                let mut prefix = vec![self.gutter(s, false), faint(connector)];
                if let Some(g) = c.glyph {
                    prefix.extend([g, Span::raw(" ")]);
                }
                out.push(self.row(prefix, c.label, c.label_style, None, &c.meta));
                at.push((s, false));
            }
            if n > 0 {
                let join = if last { "└─┘" } else { "├─┘" };
                out.push(clip(vec![self.gutter(s, false), faint(join)], self.width));
                at.push((s, false));
            }
            if self.mode == Mode::Full && !last {
                if n == 0 || self.joined(step) {
                    flow.push(out.len());
                }
                out.push(clip(vec![self.gutter(s, false), faint("│")], self.width));
                at.push((s, false));
            }
            if let Some(f) = flowing {
                let dot = f % (flow.len() + 1);
                for (k, &i) in flow.iter().enumerate() {
                    if let Some(line) = out.get_mut(i) {
                        set_cell(line, 1, 0, if k == dot { DOT } else { FLOW });
                    }
                }
            }
        }
        self.back_edge(&mut out, &at);
        out
    }

    /// Draws the back-edge dot of each laned loop around the current step,
    /// climbing from the owner's row toward the loop's start.
    fn back_edge(&self, out: &mut [Line<'static>], at: &[(usize, bool)]) {
        let Some(k) = self
            .state
            .and_then(|s| s.motion.back_edge)
            .filter(|&k| k < BACK_EDGE_FRAMES && self.frame().is_some())
        else {
            return;
        };
        let Some(c) = self.current_index() else {
            return;
        };
        for l in &self.loops {
            let Some(lane) = l.lane.filter(|_| l.start <= c && c <= l.owner) else {
                continue;
            };
            let row = |s| at.iter().position(|&a| a == (s, true));
            let (Some(top), Some(bottom)) = (row(l.start), row(l.owner)) else {
                continue;
            };
            let col = 2 * lane;
            let cells: Vec<usize> = (top + 1..bottom)
                .rev()
                .filter(|&i| {
                    out.get(i)
                        .and_then(|line| line.spans.first())
                        .and_then(|g| g.content.chars().nth(col))
                        .is_some_and(|ch| matches!(ch, '│' | '┼'))
                })
                .collect();
            if let Some(line) = cells
                .get(k * cells.len() / BACK_EDGE_FRAMES)
                .and_then(|&i| out.get_mut(i))
            {
                set_cell(line, 0, col, DOT);
            }
        }
    }

    /// One rail row: `prefix`, the name and badge, then the meta right-aligned
    /// to the full width when the tier has a meta column and it fits.
    fn row(
        &self,
        mut spans: Vec<Span<'static>>,
        name: String,
        name_style: Style,
        badge: Option<String>,
        meta: &str,
    ) -> Line<'static> {
        let width = self.width;
        let prefix_w: usize = spans.iter().map(Span::width).sum();
        let badge_w = badge.as_deref().map_or(0, str_width);
        let name_w = str_width(&name) + badge_w;
        let room = width.saturating_sub(prefix_w + name_w + 2);
        let meta = (self.tier.has_meta_column() && !meta.is_empty() && room >= 4)
            .then(|| truncate(meta, room));
        let (name, badge) = if prefix_w + name_w <= width {
            (name, badge)
        } else {
            let avail = width.saturating_sub(prefix_w);
            match badge {
                Some(b) if avail >= badge_w + 2 => (truncate(&name, avail - badge_w), Some(b)),
                _ => (truncate(&name, avail), None),
            }
        };
        spans.push(Span::styled(name, name_style));
        if let Some(b) = badge {
            spans.push(Span::styled(b, style::muted()));
        }
        if let Some(m) = meta {
            let used: usize = spans.iter().map(Span::width).sum();
            let pad = width.saturating_sub(used + str_width(&m));
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(m, style::muted()));
        }
        clip(spans, width)
    }

    fn inline(&self) -> Vec<Line<'static>> {
        let items = self.steps.iter().enumerate().map(|(i, step)| {
            let mut item = vec![
                self.step_glyph(step, false),
                Span::raw(" "),
                Span::styled(step.name.clone(), self.step_name_style(step)),
            ];
            if let Some((done, n)) = self.counts(step).filter(|_| self.state.is_some()) {
                item.push(Span::styled(format!(" {done}/{n}"), style::muted()));
            }
            if let Some(b) = self.badge(i) {
                item.push(Span::styled(b, style::muted()));
            }
            item
        });
        let mut out = Vec::new();
        let mut line: Vec<Span<'static>> = Vec::new();
        for item in items {
            let item_w: usize = item.iter().map(Span::width).sum();
            let line_w: usize = line.iter().map(Span::width).sum();
            if line.is_empty() {
                line = clip(item, self.width).spans;
            } else if line_w + str_width(SEP) + item_w <= self.width {
                line.push(Span::styled(SEP, style::faint()));
                line.extend(item);
            } else {
                out.push(Line::from(std::mem::take(&mut line)));
                line = clip(item, self.width).spans;
            }
        }
        if !line.is_empty() {
            out.push(Line::from(line));
        }
        out
    }

    fn mini(&self) -> Line<'static> {
        let glyphs: Vec<Span<'static>> = self.steps.iter().map(|s| self.step_glyph(s, false)).collect();
        let mut normal = Vec::new();
        for (i, g) in glyphs.iter().enumerate() {
            if i > 0 {
                normal.push(Span::styled("─", style::faint()));
            }
            normal.push(g.clone());
        }
        let suffix = match self.state {
            None => vec![Span::styled(
                format!("  {} steps", self.steps.len()),
                style::muted(),
            )],
            Some(_) => {
                let done = self
                    .steps
                    .iter()
                    .filter(|s| self.run(&s.name).is_some_and(|(st, _)| st == Status::Done))
                    .count();
                let mut spans = vec![Span::styled(
                    format!("  {done}/{}", self.steps.len()),
                    style::muted(),
                )];
                if let Some(c) = self.current_index().and_then(|i| self.steps.get(i)) {
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(c.name.clone(), style::strong()));
                }
                spans
            }
        };
        let candidates = [
            [normal, suffix.clone()].concat(),
            [glyphs.clone(), suffix].concat(),
            glyphs.clone(),
        ];
        candidates
            .into_iter()
            .find(|c| c.iter().map(Span::width).sum::<usize>() <= self.width)
            .map_or_else(|| clip(glyphs, self.width), Line::from)
    }
}

/// Draws `glyph` in the running style over the char at `col` of span `span`,
/// which must be one cell wide; the rest of the span keeps its style.
fn set_cell(line: &mut Line<'static>, span: usize, col: usize, glyph: &'static str) {
    let Some(old) = line.spans.get(span).filter(|s| s.content.chars().count() > col) else {
        return;
    };
    let (before, after): (String, String) = (
        old.content.chars().take(col).collect(),
        old.content.chars().skip(col + 1).collect(),
    );
    let style = old.style;
    let mut cell = vec![Span::styled(glyph, Status::Running.style())];
    if !before.is_empty() {
        cell.insert(0, Span::styled(before, style));
    }
    if !after.is_empty() {
        cell.push(Span::styled(after, style));
    }
    line.spans.splice(span..=span, cell);
}

/// The loops with a resolvable range, and the number of lanes drawn.
fn loops(steps: &[Step]) -> (Vec<Loop>, usize) {
    let mut out: Vec<Loop> = steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let l = s.loop_spec.as_ref()?;
            let start = steps
                .iter()
                .position(|x| x.name == l.goto)
                .filter(|&t| t <= i)?;
            Some(Loop {
                owner: i,
                start,
                lane: None,
                goto: l.goto.clone(),
                max: l.max_iterations,
            })
        })
        .collect();
    out.sort_by_key(|l| (l.start, l.owner));
    // Ranges are inclusive, so a range starting where another ends needs a
    // different lane.
    let mut ends: [Option<usize>; MAX_LOOP_LANES] = [None; MAX_LOOP_LANES];
    for l in &mut out {
        if let Some(lane) = ends.iter().position(|e| e.is_none_or(|e| e < l.start)) {
            if let Some(e) = ends.get_mut(lane) {
                *e = Some(l.owner);
            }
            l.lane = Some(lane);
        }
    }
    (out, ends.iter().filter(|e| e.is_some()).count())
}

fn join(parts: &[String]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("  ")
}

fn str_width(s: &str) -> usize {
    Span::raw(s).width()
}

/// The leading chars of `s` that fit in `max` columns.
fn take_width(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let mut buf = [0; 4];
        let w = str_width(c.encode_utf8(&mut buf));
        if used + w > max {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

/// `s` cut to `max` columns, ending in `…` when cut.
fn truncate(s: &str, max: usize) -> String {
    if str_width(s) <= max {
        return s.to_owned();
    }
    match max.checked_sub(1) {
        Some(budget) => format!("{}…", take_width(s, budget)),
        None => String::new(),
    }
}

/// `spans` cut to `max` columns, ending in `…` when cut.
fn clip(spans: Vec<Span<'static>>, max: usize) -> Line<'static> {
    if spans.iter().map(Span::width).sum::<usize>() <= max {
        return Line::from(spans);
    }
    let mut out = Vec::new();
    let mut left = max;
    for s in spans {
        let w = s.width();
        if w < left {
            left -= w;
            out.push(s);
            continue;
        }
        if left > 0 {
            out.push(Span::styled(
                format!("{}…", take_width(&s.content, left - 1)),
                s.style,
            ));
        }
        break;
    }
    Line::from(out)
}
