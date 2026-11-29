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
//!
//! Line width depends only on nesting depth, never on the number of branches
//! or children, and no line is wider than the requested width.

use std::collections::BTreeMap;

use config::{Fanout, Parallel, Step, Workflow};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::style;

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
}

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

    fn step_glyph(&self, step: &Step) -> Span<'static> {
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
            Some((status, _)) => Span::styled(kind.unwrap_or(status.glyph()), status.style()),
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
                        label: b.name,
                        label_style: style::fg(),
                        meta: agent,
                    },
                    Some((Status::Failed, _)) if tolerant => ChildRow {
                        glyph: Some(Span::styled(Status::Failed.glyph(), style::muted())),
                        label: b.name,
                        label_style: style::muted(),
                        meta: join(&[agent, format!("failed{SEP}tolerated")]),
                    },
                    Some((status, detail)) => ChildRow {
                        glyph: Some(Span::styled(status.glyph(), status.style())),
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
                glyph: Some(Span::styled(c.status.glyph(), c.status.style())),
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
                glyph: Some(Span::styled(status.glyph(), status.style())),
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
        let faint = |s: &'static str| Span::styled(s, style::faint());
        for (s, step) in self.steps.iter().enumerate() {
            let last = s + 1 == self.steps.len();
            let meta = self.step_meta(step);
            out.push(self.row(
                vec![self.gutter(s, true), self.step_glyph(step), Span::raw("  ")],
                Self::label(step),
                self.step_name_style(step),
                self.badge(s),
                &meta,
            ));
            let children = self.child_rows(step);
            if self.tier == Tier::Narrow && self.is_current(&step.name) && !meta.is_empty() {
                let rail = if last && children.is_empty() {
                    " "
                } else {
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
            }
            let n = children.len();
            for (j, c) in children.into_iter().enumerate() {
                let connector = match j {
                    0 => "├─┬ ",
                    j if j + 1 == n => "│ └ ",
                    _ => "│ ├ ",
                };
                let mut prefix = vec![self.gutter(s, false), faint(connector)];
                if let Some(g) = c.glyph {
                    prefix.extend([g, Span::raw(" ")]);
                }
                out.push(self.row(prefix, c.label, c.label_style, None, &c.meta));
            }
            if n > 0 {
                let join = if last { "└─┘" } else { "├─┘" };
                out.push(clip(vec![self.gutter(s, false), faint(join)], self.width));
            }
            if self.mode == Mode::Full && !last {
                out.push(clip(vec![self.gutter(s, false), faint("│")], self.width));
            }
        }
        out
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
                self.step_glyph(step),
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
        let glyphs: Vec<Span<'static>> = self.steps.iter().map(|s| self.step_glyph(s)).collect();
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

#[cfg(test)]
mod tests {
    use super::*;
    use config::{FanoutNode, LoopSpec, StepKind};

    fn wf(steps: Vec<Step>) -> Workflow {
        Workflow {
            steps,
            ..Workflow::builtin()
        }
    }

    fn step(name: &str, agent: &str) -> Step {
        Step {
            agent: agent.into(),
            ..Step::pseudo(name)
        }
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

    fn group(name: &str, require: &str, branches: &[(&str, &str)]) -> Step {
        Step {
            kind: StepKind::Parallel,
            parallel: Some(Parallel {
                require: require.into(),
                branches: branches.iter().map(|(n, a)| step(n, a)).collect(),
                ..Default::default()
            }),
            ..Step::pseudo(name)
        }
    }

    fn fanout_from(name: &str) -> Step {
        Step {
            kind: StepKind::Fanout,
            fanout: Some(Fanout {
                from: "discover".into(),
                workflow: "port-module".into(),
                ..Default::default()
            }),
            ..Step::pseudo(name)
        }
    }

    fn fanout_nodes(name: &str, nodes: &[(&str, &[&str])]) -> Step {
        Step {
            kind: StepKind::Fanout,
            fanout: Some(Fanout {
                nodes: nodes
                    .iter()
                    .map(|(n, needs)| FanoutNode {
                        name: (*n).into(),
                        needs: needs.iter().map(|s| (*s).into()).collect(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }),
            ..Step::pseudo(name)
        }
    }

    fn state(nodes: &[(&str, Status, &str)], current: &str) -> RunState {
        RunState {
            nodes: nodes
                .iter()
                .map(|(n, s, d)| {
                    (
                        (*n).into(),
                        NodeRun {
                            status: *s,
                            detail: (*d).into(),
                        },
                    )
                })
                .collect(),
            current: Some(current.into()),
            ..Default::default()
        }
    }

    fn kids(statuses: &[Status]) -> Vec<Child> {
        statuses
            .iter()
            .enumerate()
            .map(|(i, s)| Child {
                slug: format!("item-{i}"),
                task_id: 40 + i64::try_from(i).unwrap(),
                status: *s,
                detail: String::new(),
            })
            .collect()
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn col_of(line: &Line, ch: char) -> Option<usize> {
        let t = text(line);
        let i = t.find(ch)?;
        Some(Span::raw(t.get(..i)?.to_owned()).width())
    }

    fn char_at(line: &Line, col: usize) -> Option<char> {
        let mut at = 0;
        for c in text(line).chars() {
            if at == col {
                return Some(c);
            }
            at += Span::raw(c.to_string()).width();
        }
        None
    }

    /// The text after the first `col` display columns.
    fn rest(line: &Line, col: usize) -> String {
        let mut at = 0;
        text(line)
            .chars()
            .skip_while(|c| {
                let skip = at < col;
                at += Span::raw(c.to_string()).width();
                skip
            })
            .collect()
    }

    fn assert_fits(lines: &[Line], width: usize) {
        for l in lines {
            assert!(
                l.width() <= width,
                "{:?} is {} wide, over {width}",
                text(l),
                l.width()
            );
        }
    }

    fn find<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Line<'static> {
        lines
            .iter()
            .find(|l| text(l).contains(needle))
            .unwrap_or_else(|| panic!("no line with {needle:?}"))
    }

    fn linear() -> (Workflow, RunState) {
        let w = wf(vec![
            step("plan", "claude:opus"),
            step("implement", "claude"),
            Step {
                human: true,
                ..Step::pseudo("approve")
            },
            step("finalize", ""),
        ]);
        let s = state(
            &[
                ("plan", Status::Done, "2m ago"),
                ("implement", Status::Running, "running 4m"),
                ("approve", Status::NeedsYou, ""),
            ],
            "implement",
        );
        (w, s)
    }

    fn parallel() -> (Workflow, RunState) {
        let w = wf(vec![
            step("plan", ""),
            group(
                "review",
                "2",
                &[
                    ("lint", "claude:haiku"),
                    ("security", "claude:opus"),
                    ("docs", "claude"),
                ],
            ),
            step("finalize", ""),
        ]);
        let s = state(
            &[
                ("plan", Status::Done, ""),
                ("review", Status::Running, ""),
                ("lint", Status::Done, "1m12s"),
                ("security", Status::Running, "4m"),
            ],
            "review",
        );
        (w, s)
    }

    fn fanout(n: usize) -> (Workflow, RunState) {
        let w = wf(vec![
            step("discover", ""),
            fanout_from("migrate"),
            step("summarize", ""),
        ]);
        let mut s = state(
            &[
                ("discover", Status::Done, "published items"),
                ("migrate", Status::Running, ""),
            ],
            "migrate",
        );
        let cycle = [
            Status::Done,
            Status::Running,
            Status::Failed,
            Status::Pending,
            Status::Done,
            Status::NeedsYou,
        ];
        let statuses: Vec<Status> = cycle.iter().copied().cycle().take(n).collect();
        s.children.insert("migrate".into(), kids(&statuses));
        (w, s)
    }

    fn nodes() -> (Workflow, RunState) {
        let w = wf(vec![fanout_nodes(
            "build",
            &[
                ("e2e", &["ui"]),
                ("ui", &["api"]),
                ("api", &["schema"]),
                ("schema", &[]),
            ],
        )]);
        let mut s = state(&[("build", Status::Running, "")], "build");
        let child = |slug: &str, status| Child {
            slug: slug.into(),
            task_id: 1,
            status,
            detail: String::new(),
        };
        s.children.insert(
            "build".into(),
            vec![child("schema", Status::Done), child("api", Status::Failed)],
        );
        (w, s)
    }

    fn looped() -> (Workflow, RunState) {
        let w = wf(vec![
            step("plan", ""),
            step("implement", ""),
            step("test", ""),
            looping("review", "implement", 5),
            step("finalize", ""),
        ]);
        let mut s = state(
            &[
                ("plan", Status::Done, ""),
                ("implement", Status::Done, ""),
                ("test", Status::Running, "pass 2 of 5"),
            ],
            "test",
        );
        s.loop_iteration = 2;
        (w, s)
    }

    fn mixed() -> (Workflow, RunState) {
        let (p, ps) = parallel();
        let (f, fs) = fanout(12);
        let mut steps = vec![step("intro", "claude:opus")];
        steps.extend(p.steps.into_iter().filter(|s| s.name == "review"));
        steps.extend(f.steps.into_iter().filter(|s| s.name == "migrate"));
        steps.extend([
            step("implement", "claude"),
            looping("test", "implement", 3),
            step("ship", ""),
        ]);
        let mut s = ps;
        s.nodes.extend(fs.nodes);
        s.children = fs.children;
        s.current = Some("test".into());
        s.loop_iteration = 1;
        (wf(steps), s)
    }

    fn shapes() -> Vec<(&'static str, Workflow, RunState)> {
        let (l, ls) = linear();
        let (p, ps) = parallel();
        let (f, fs) = fanout(12);
        let (f25, fs25) = fanout(25);
        let (n, ns) = nodes();
        let (lp, lps) = looped();
        let (m, ms) = mixed();
        vec![
            ("linear", l, ls),
            ("parallel", p, ps),
            ("fanout", f, fs),
            ("fanout25", f25, fs25),
            ("nodes", n, ns),
            ("loop", lp, lps),
            ("mixed", m, ms),
        ]
    }

    const NODE_GLYPHS: &str = "✓●✗◆○⊘⑃⑂";

    #[test]
    fn every_shape_fits_every_width_and_mode() {
        for (name, w, s) in shapes() {
            for width in [36, 50, 60, 80, 120] {
                for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
                    for st in [Some(&s), None] {
                        let lines = render(&w, st, width, mode);
                        assert!(!lines.is_empty(), "{name} {width} {mode:?}");
                        assert_fits(&lines, width);
                        if mode == Mode::Mini {
                            assert_eq!(lines.len(), 1, "{name} {width}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn glyphs_per_status() {
        let all = [
            Status::Done,
            Status::Running,
            Status::Failed,
            Status::NeedsYou,
            Status::Pending,
            Status::Skipped,
        ];
        let w = wf((0..6).map(|i| step(&format!("s{i}"), "")).collect());
        let nodes: Vec<(String, Status)> = all
            .iter()
            .enumerate()
            .map(|(i, s)| (format!("s{i}"), *s))
            .collect();
        let refs: Vec<(&str, Status, &str)> =
            nodes.iter().map(|(n, s)| (n.as_str(), *s, "")).collect();
        let s = state(&refs, "s1");
        let lines = render(&w, Some(&s), 80, Mode::Compact);
        assert_eq!(lines.len(), 6);
        let want = [
            style::success(),
            style::active(),
            style::danger(),
            style::accent().add_modifier(ratatui::style::Modifier::BOLD),
            style::subtle(),
            style::subtle(),
        ];
        for (i, line) in lines.iter().enumerate() {
            let glyph = all[i].glyph();
            assert_eq!(char_at(line, 2).map(String::from).as_deref(), Some(glyph));
            let span = line.spans.iter().find(|sp| sp.content == glyph).unwrap();
            assert_eq!(span.style, want[i], "{glyph}");
        }
        let name = lines[1].spans.iter().find(|sp| sp.content == "s1").unwrap();
        assert_eq!(name.style, style::strong());
        let done = lines[0].spans.iter().find(|sp| sp.content == "s0").unwrap();
        assert_eq!(done.style, style::muted());
    }

    #[test]
    fn connectors_line_up() {
        for (name, w, s) in shapes() {
            for width in [60, 80, 120] {
                let full = render(&w, Some(&s), width, Mode::Full);
                for l in &full {
                    let c = char_at(l, 2).unwrap_or(' ');
                    assert!(
                        NODE_GLYPHS.contains(c) || "│├└".contains(c),
                        "{name} {width}: {:?} has {c:?} at the rail",
                        text(l)
                    );
                }
                let spacer = |l: &Line| char_at(l, 2) == Some('│') && rest(l, 3).is_empty();
                let node = |l: &Line| char_at(l, 2).is_some_and(|c| NODE_GLYPHS.contains(c));
                assert_eq!(
                    full.iter().filter(|l| spacer(l)).count(),
                    w.steps.len() - 1,
                    "{name}"
                );
                assert_eq!(
                    full.iter().filter(|l| node(l)).count(),
                    w.steps.len(),
                    "{name}"
                );
                // Exactly one spacer between consecutive nodes: the line before
                // every node but the first is a spacer.
                for (i, l) in full.iter().enumerate().skip(1) {
                    if node(l) {
                        assert!(
                            spacer(&full[i - 1]),
                            "{name}: no spacer before {:?}",
                            text(l)
                        );
                    }
                }
                let compact = render(&w, Some(&s), width, Mode::Compact);
                assert!(
                    !compact.iter().any(|l| text(l).trim() == "│" || spacer(l)),
                    "{name}"
                );
            }
        }
        let (l, ls) = linear();
        let full = render(&l, Some(&ls), 80, Mode::Full);
        let kinds: Vec<bool> = full.iter().map(|l| char_at(l, 2) == Some('│')).collect();
        assert_eq!(kinds, [false, true, false, true, false, true, false]);
    }

    #[test]
    fn parallel_group() {
        let (w, s) = parallel();
        let lines = render(&w, Some(&s), 80, Mode::Full);
        let header = find(&lines, "review");
        assert!(text(header).contains("1/3") && text(header).contains("require 2"));
        assert!(rest(find(&lines, "lint"), 2).starts_with("├─┬ ✓ lint"));
        assert!(rest(find(&lines, "security"), 2).starts_with("│ ├ ● security"));
        assert!(rest(find(&lines, "docs"), 2).starts_with("│ └ ○ docs"));
        assert!(lines.iter().any(|l| rest(l, 2) == "├─┘"));

        let last = wf(w.steps.iter().take(2).cloned().collect());
        let lines = render(&last, Some(&s), 80, Mode::Full);
        assert_eq!(rest(lines.last().unwrap(), 2), "└─┘");

        let mut failed = s.clone();
        failed.nodes.insert(
            "docs".into(),
            NodeRun {
                status: Status::Failed,
                detail: "boom".into(),
            },
        );
        let lines = render(&w, Some(&failed), 80, Mode::Full);
        let docs = find(&lines, "docs");
        assert!(text(docs).contains("failed · tolerated"));
        let glyph = docs.spans.iter().find(|sp| sp.content == "✗").unwrap();
        assert_eq!(glyph.style, style::muted());

        let preview = render(&w, None, 80, Mode::Full);
        assert!(text(find(&preview, "review")).contains("3 branches"));
    }

    #[test]
    fn group_detail_follows_group_meta() {
        let (w, mut s) = parallel();
        if let Some(n) = s.nodes.get_mut("review") {
            n.detail = "isolated".into();
        }
        let lines = render(&w, Some(&s), 80, Mode::Compact);
        assert!(text(find(&lines, "review")).contains("1/3 · require 2  isolated"));
        assert!(!text(&render(&w, None, 80, Mode::Compact)[1]).contains("isolated"));

        let (w, mut s) = fanout(3);
        if let Some(n) = s.nodes.get_mut("migrate") {
            n.detail = "note".into();
        }
        let lines = render(&w, Some(&s), 120, Mode::Compact);
        assert!(text(find(&lines, "migrate")).ends_with("1/3 · all  note"));
    }

    fn bar_cells(line: &Line) -> usize {
        text(line)
            .chars()
            .filter(|c| *c == '▰' || *c == '▱')
            .count()
    }

    #[test]
    fn fanout_rows() {
        let (w, s) = fanout(12);
        assert_eq!(
            bar_cells(find(&render(&w, Some(&s), 120, Mode::Full), "migrate")),
            12
        );
        assert_eq!(
            bar_cells(find(&render(&w, Some(&s), 80, Mode::Full), "migrate")),
            8
        );
        for width in [36, 50] {
            let lines = render(&w, Some(&s), width, Mode::Full);
            assert!(lines.iter().all(|l| bar_cells(l) == 0), "{width}");
        }

        let lines = render(&w, Some(&s), 80, Mode::Full);
        let child_glyphs: Vec<char> = lines
            .iter()
            .filter(|l| text(l).contains('#'))
            .filter_map(|l| char_at(l, 6))
            .collect();
        assert_eq!(child_glyphs.len(), 12);
        let rank = |c: &char| match c {
            '✗' => 0,
            '✓' => 2,
            _ => 1,
        };
        assert!(
            child_glyphs.windows(2).all(|p| rank(&p[0]) <= rank(&p[1])),
            "{child_glyphs:?}"
        );
        assert_eq!(child_glyphs.first(), Some(&'✗'));
        assert_eq!(child_glyphs.last(), Some(&'✓'));

        let (w, s) = fanout(25);
        let lines = render(&w, Some(&s), 80, Mode::Full);
        let rows: Vec<usize> = (0..lines.len())
            .filter(|&i| text(&lines[i]).contains('#'))
            .collect();
        assert_eq!(rows.len(), 20);
        let summary = &lines[rows[19] + 1];
        assert!(text(summary).contains("+5 more"), "{:?}", text(summary));
        assert!(rest(summary, 2).starts_with("│ └ "));
    }

    #[test]
    fn fanout_nodes_form() {
        let (w, s) = nodes();
        let lines = render(&w, Some(&s), 80, Mode::Full);
        assert!(text(&lines[0]).contains("build (nodes)"));
        let order: Vec<String> = lines
            .iter()
            .skip(1)
            .filter_map(|l| rest(l, 8).split(' ').next().map(str::to_owned))
            .filter(|n| !n.is_empty())
            .collect();
        assert_eq!(order, ["schema", "api", "ui", "e2e"]);
        let e2e = find(&lines, "e2e");
        assert_eq!(char_at(e2e, 6), Some('⊘'));
        assert!(text(e2e).contains("skipped · ui failed"));
        assert!(text(find(&lines, " ui")).contains("skipped · api failed"));

        let preview = render(&w, None, 80, Mode::Full);
        assert!(text(find(&preview, " ui ")).contains("needs api"));
        assert!(text(&preview[0]).contains("4 nodes"));
    }

    #[test]
    fn loop_back_edge() {
        let (w, s) = looped();
        let lines = render(&w, Some(&s), 80, Mode::Full);
        let start = lines
            .iter()
            .position(|l| text(l).contains("implement"))
            .unwrap();
        let end = lines
            .iter()
            .position(|l| text(l).contains("review"))
            .unwrap();
        assert!(text(&lines[start]).starts_with("╭▶"));
        assert!(text(&lines[end]).starts_with("╰─"));
        for l in &lines[start + 1..end] {
            assert!(text(l).starts_with('│'), "{:?}", text(l));
        }
        assert_eq!(col_of(&lines[start], '╭'), Some(0));
        assert_eq!(col_of(&lines[end], '╰'), Some(0));
        assert_eq!(col_of(&lines[start], '▶'), Some(1));
        assert_eq!(char_at(&lines[start], 2), Some('✓'));
        assert!(text(&lines[end]).contains("↺ 2/5"));
        let preview = render(&w, None, 80, Mode::Full);
        assert!(text(find(&preview, "review")).contains("↺ ×5"));
    }

    #[test]
    fn loops_sharing_an_endpoint_take_two_lanes() {
        let w = wf(vec![
            step("a", ""),
            looping("b", "a", 2),
            looping("c", "b", 3),
        ]);
        for width in [36, 60, 80, 120] {
            assert_fits(&render(&w, None, width, Mode::Full), width);
        }
        let lines = render(&w, None, 80, Mode::Full);
        for name in ["a", "b", "c"] {
            let row = lines
                .iter()
                .find(|l| rest(l, 7).split(' ').next() == Some(name))
                .unwrap();
            assert_eq!(char_at(row, 4), Some('○'), "{:?}", text(row));
        }
        let b = lines.iter().find(|l| rest(l, 7).starts_with("b ")).unwrap();
        assert!(text(b).starts_with("╰─╭▶"), "{:?}", text(b));
    }

    #[test]
    fn loops_past_two_lanes_collapse() {
        let w = wf(vec![
            step("a", ""),
            step("b", ""),
            looping("c", "a", 2),
            looping("d", "b", 2),
            looping("e", "c", 2),
        ]);
        let lines = render(&w, None, 80, Mode::Full);
        assert!(text(find(&lines, " e ")).contains("↺ ×2 → c"));
        assert!(!text(find(&lines, " d ")).contains('→'));
        assert_fits(&lines, 80);
    }

    #[test]
    fn width_tiers() {
        let (w, s) = linear();
        for mode in [Mode::Full, Mode::Compact] {
            let lines = render(&w, Some(&s), 36, mode);
            assert!(text(&lines[0]).contains(" · "));
            assert!(lines.iter().all(|l| !text(l).contains(['│', '├'])));
        }

        let lines = render(&w, Some(&s), 50, Mode::Compact);
        assert_eq!(lines.len(), 5);
        let i = lines
            .iter()
            .position(|l| text(l).contains("implement"))
            .unwrap();
        let meta = lines[i + 1]
            .spans
            .iter()
            .find(|sp| sp.content.contains("running 4m"))
            .unwrap();
        assert_eq!(meta.style, style::subtle());
        assert!(!text(find(&lines, "plan")).contains("claude"));

        let at80 = text(find(&render(&w, Some(&s), 80, Mode::Full), "plan"));
        assert!(
            at80.contains("claude") && !at80.contains("claude:opus"),
            "{at80}"
        );
        assert!(text(find(&render(&w, Some(&s), 120, Mode::Full), "plan")).contains("claude:opus"));

        for width in [60, 80, 120] {
            let lines = render(&w, Some(&s), width, Mode::Full);
            for name in ["plan", "implement"] {
                assert_eq!(find(&lines, name).width(), width, "{name} at {width}");
            }
        }
    }

    #[test]
    fn display_width_not_char_count() {
        let long = "a-very-long-step-name-that-goes-on-and-on-and-on-past-any-width";
        let w = wf(vec![
            step("実装フェーズの長いステップ名", "claude"),
            step(long, "claude"),
            group("並列", "", &[("ブランチの名前が長い", "")]),
        ]);
        for width in [36, 60] {
            for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
                assert_fits(&render(&w, None, width, mode), width);
            }
        }
        let lines = render(&w, None, 60, Mode::Full);
        let cjk = find(&lines, "実装");
        assert!(text(cjk).chars().count() < cjk.width());
    }

    #[test]
    fn mini_pipeline() {
        let (w, s) = linear();
        let one = |width, st| {
            let lines = render(&w, st, width, Mode::Mini);
            assert_eq!(lines.len(), 1);
            text(&lines[0])
        };
        assert_eq!(one(120, Some(&s)), "✓─●─◆─○  1/4 implement");
        assert_eq!(one(20, Some(&s)), "✓●◆○  1/4 implement");
        assert_eq!(one(10, Some(&s)), "✓●◆○");
        let narrow = render(&w, Some(&s), 3, Mode::Mini);
        assert_fits(&narrow, 3);
        assert_eq!(text(&narrow[0]), "✓●…");
        assert_eq!(one(120, None), "○─○─◆─○  4 steps");
        let (p, ps) = parallel();
        assert!(text(&render(&p, Some(&ps), 120, Mode::Mini)[0]).starts_with("✓─⑃─○"));
    }

    #[test]
    fn edges() {
        let empty = wf(Vec::new());
        let (w, s) = mixed();
        for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
            assert!(render(&empty, None, 80, mode).is_empty());
            assert!(render(&empty, Some(&s), 80, mode).is_empty());
            assert!(render(&w, Some(&s), 0, mode).is_empty());
            for width in [1, 5] {
                for st in [Some(&s), None] {
                    assert_fits(&render(&w, st, width, mode), width);
                }
            }
        }
    }

    #[test]
    fn untolerated_failure_is_danger() {
        let (mut w, s) = parallel();
        if let Some(p) = w.steps.get_mut(1).and_then(|st| st.parallel.as_mut()) {
            p.require = String::new();
        }
        let mut failed = s;
        failed.nodes.insert(
            "docs".into(),
            NodeRun {
                status: Status::Failed,
                detail: "boom".into(),
            },
        );
        let lines = render(&w, Some(&failed), 80, Mode::Full);
        let docs = find(&lines, "docs");
        assert!(!text(docs).contains("tolerated"), "{:?}", text(docs));
        let glyph = docs.spans.iter().find(|sp| sp.content == "✗").unwrap();
        assert_eq!(glyph.style, style::danger());
        assert!(text(find(&lines, "review")).contains("require all"));
    }

    #[test]
    fn group_header_style_and_preview_styles() {
        let (w, mut s) = parallel();
        let header = |s: &RunState| {
            let lines = render(&w, Some(s), 80, Mode::Full);
            let line = find(&lines, "review").clone();
            line.spans
                .iter()
                .find(|sp| sp.content == "⑃")
                .unwrap()
                .style
        };
        assert_eq!(header(&s), style::active());
        s.nodes.insert(
            "review".into(),
            NodeRun {
                status: Status::Done,
                detail: String::new(),
            },
        );
        assert_eq!(header(&s), style::success());

        let (w, _) = linear();
        let preview = render(&w, None, 80, Mode::Compact);
        assert_eq!(preview.len(), 4);
        for (line, name) in preview
            .iter()
            .zip(["plan", "implement", "approve", "finalize"])
        {
            let glyph = line.spans.get(1).unwrap();
            assert!(NODE_GLYPHS.contains(glyph.content.as_ref()));
            assert_eq!(glyph.style, style::subtle(), "{name}");
            let label = line.spans.iter().find(|sp| sp.content == name).unwrap();
            assert_eq!(label.style, style::fg(), "{name}");
        }
        assert_eq!(char_at(&preview[2], 2), Some('◆'));
    }

    #[test]
    fn fanout_bar_and_counts() {
        let (w, mut s) = fanout(12);
        let header =
            |s: &RunState, width| text(find(&render(&w, Some(s), width, Mode::Full), "migrate"));
        assert!(
            header(&s, 120).contains("▰▰▰▰▱▱▱▱▱▱▱▱ 4/12 · all"),
            "{}",
            header(&s, 120)
        );
        assert!(
            header(&s, 80).contains("▰▰▱▱▱▱▱▱ 4/12 · all"),
            "{}",
            header(&s, 80)
        );
        assert!(header(&s, 80).contains("migrate → port-module"));

        s.children.clear();
        assert!(
            header(&s, 80).contains("▱▱▱▱▱▱▱▱ 0/0 · all"),
            "{}",
            header(&s, 80)
        );
        let lines = render(&w, Some(&s), 80, Mode::Full);
        assert!(!lines.iter().any(|l| text(l).contains(['┬', '┘'])));

        let preview = render(&w, None, 80, Mode::Full);
        assert!(text(find(&preview, "migrate")).contains("from discover · all"));
        assert!(!preview.iter().any(|l| text(l).contains(['┬', '┘'])));
    }

    #[test]
    fn hidden_children_summary() {
        let (w, s) = fanout(25);
        let lines = render(&w, Some(&s), 80, Mode::Full);
        let summary = find(&lines, "more");
        assert!(
            text(summary).ends_with("+5 more · 5 ✓"),
            "{:?}",
            text(summary)
        );
        let label = summary
            .spans
            .iter()
            .find(|sp| sp.content.contains("more"))
            .unwrap();
        assert_eq!(label.style, style::muted());

        let mut statuses = vec![Status::Failed; 19];
        statuses.extend([Status::Running, Status::Pending, Status::Done, Status::Done]);
        let mut s = s;
        s.children.insert("migrate".into(), kids(&statuses));
        let lines = render(&w, Some(&s), 80, Mode::Full);
        let summary = find(&lines, "more");
        assert!(
            text(summary).ends_with("+3 more · 2 ✓ 1 ○"),
            "{:?}",
            text(summary)
        );
    }

    #[test]
    fn nodes_with_open_needs_are_pending() {
        let w = wf(vec![fanout_nodes(
            "build",
            &[
                ("schema", &[]),
                ("api", &["schema"]),
                ("ui", &["api"]),
                ("both", &["schema", "api"]),
            ],
        )]);
        let mut s = state(&[("build", Status::Running, "")], "build");
        let child = |slug: &str, status| Child {
            slug: slug.into(),
            task_id: 1,
            status,
            detail: String::new(),
        };
        s.children.insert(
            "build".into(),
            vec![child("schema", Status::Done), child("api", Status::Running)],
        );
        let lines = render(&w, Some(&s), 80, Mode::Full);
        for name in [" ui ", " both "] {
            let row = find(&lines, name);
            assert_eq!(char_at(row, 6), Some('○'), "{:?}", text(row));
            assert!(text(row).ends_with("needs api"), "{:?}", text(row));
        }
        assert!(text(&lines[0]).contains("1/4"));
    }

    #[test]
    fn loop_gutter_stops_at_the_range() {
        let (w, s) = looped();
        for st in [Some(&s), None] {
            let lines = render(&w, st, 80, Mode::Full);
            let start = lines
                .iter()
                .position(|l| text(l).contains("implement"))
                .unwrap();
            let end = lines
                .iter()
                .position(|l| text(l).contains("review"))
                .unwrap();
            for l in lines.iter().take(start).chain(lines.iter().skip(end + 1)) {
                assert!(text(l).starts_with("  "), "{:?}", text(l));
            }
        }
    }

    #[test]
    fn loop_badge_counts_only_inside_its_range() {
        let (w, mut s) = looped();
        let review = |s: &RunState| text(find(&render(&w, Some(s), 80, Mode::Full), "review"));
        s.current = Some("finalize".into());
        assert!(review(&s).contains("↺ ×5"), "{}", review(&s));
        s.current = Some("test".into());
        s.loop_iteration = 0;
        assert!(review(&s).contains("↺ ×5"), "{}", review(&s));
        s.current = Some("implement".into());
        s.loop_iteration = 3;
        assert!(review(&s).contains("↺ 3/5"), "{}", review(&s));
    }

    #[test]
    fn self_loop() {
        let w = wf(vec![step("a", ""), looping("x", "x", 3), step("b", "")]);
        let lines = render(&w, None, 80, Mode::Full);
        let x = lines
            .iter()
            .position(|l| rest(l, 5).starts_with("x "))
            .unwrap();
        assert!(
            text(&lines[x]).starts_with("↺▶○  x ↺ ×3"),
            "{:?}",
            text(&lines[x])
        );
        for (i, l) in lines.iter().enumerate().filter(|(i, _)| *i != x) {
            assert!(text(l).starts_with("  "), "{i}: {:?}", text(l));
        }
    }

    #[test]
    fn inline_form() {
        let (w, s) = linear();
        for st in [Some(&s), None] {
            let lines = render(&w, st, 36, Mode::Full);
            assert!(lines.len() > 1);
            for l in &lines {
                let t = text(l);
                assert!(
                    !t.starts_with([' ', '·']) && !t.ends_with([' ', '·']),
                    "{t:?}"
                );
                assert!(t.starts_with(|c| NODE_GLYPHS.contains(c)), "{t:?}");
            }
        }
        let (p, ps) = parallel();
        let with = render(&p, Some(&ps), 36, Mode::Compact);
        assert!(with.iter().any(|l| text(l).contains("⑃ review 1/3")));
        let preview = render(&p, None, 36, Mode::Compact);
        assert!(preview.iter().any(|l| text(l).contains("⑃ review")));
        assert!(!preview.iter().any(|l| text(l).contains("/3")));

        let long = wf(vec![step(&"x".repeat(50), "")]);
        let lines = render(&long, None, 36, Mode::Full);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].width(), 36);
        assert!(text(&lines[0]).ends_with('…'));
    }

    #[test]
    fn meta_fills_the_width_on_every_row_kind() {
        let (p, ps) = parallel();
        let (f, fs) = fanout(12);
        for width in [60, 80, 120] {
            let lines = render(&p, Some(&ps), width, Mode::Full);
            for name in ["review", "lint", "security", "docs"] {
                assert_eq!(find(&lines, name).width(), width, "{name} at {width}");
            }
            let lines = render(&f, Some(&fs), width, Mode::Full);
            let kids: Vec<&Line> = lines.iter().filter(|l| text(l).contains('#')).collect();
            assert_eq!(kids.len(), 12);
            for l in kids {
                assert_eq!(l.width(), width, "{:?}", text(l));
            }
        }
    }

    #[test]
    fn meta_is_truncated_then_dropped() {
        let w = wf(vec![
            step("plan", "claude"),
            step(&"n".repeat(52), "claude"),
        ]);
        let mut s = state(&[("plan", Status::Running, &"d".repeat(100))], "plan");
        let lines = render(&w, Some(&s), 60, Mode::Compact);
        assert_eq!(lines[0].width(), 60);
        assert!(text(&lines[0]).ends_with('…'));
        assert!(text(&lines[0]).contains("claude  ddd"));
        assert!(!text(&lines[1]).contains("claude"), "{:?}", text(&lines[1]));
        s.current = None;
        assert_fits(&render(&w, Some(&s), 60, Mode::Full), 60);
    }

    #[test]
    fn narrow_tier_truncates_names_and_keeps_spacers() {
        let w = wf(vec![step("plan", ""), step(&"n".repeat(60), "")]);
        let lines = render(&w, None, 50, Mode::Full);
        assert_eq!(lines.len(), 3);
        assert_eq!(rest(&lines[1], 2), "│");
        assert_eq!(lines[2].width(), 50);
        assert!(text(&lines[2]).ends_with('…'));

        for (name, w, s) in shapes() {
            let full = render(&w, Some(&s), 50, Mode::Full);
            let spacers = full
                .iter()
                .filter(|l| char_at(l, 2) == Some('│') && rest(l, 3).is_empty())
                .count();
            assert_eq!(spacers, w.steps.len() - 1, "{name}");
        }
    }

    #[test]
    fn invalid_workflows_still_fit() {
        let missing = wf(vec![step("a", ""), looping("b", "nowhere", 2)]);
        let forward = wf(vec![looping("a", "b", 2), step("b", "")]);
        let mut branch_loop = group("g", "", &[("x", ""), ("y", "")]);
        if let Some(p) = branch_loop.parallel.as_mut() {
            p.branches = vec![looping("x", "x", 2), step("y", "")];
        }
        let group_loop = Step {
            loop_spec: looping("g", "g", 2).loop_spec,
            ..group("g", "any", &[("x", ""), ("y", "")])
        };
        let hollow = Step {
            kind: StepKind::Parallel,
            ..Step::pseudo("hollow")
        };
        let cycle = fanout_nodes("c", &[("p", &["q"]), ("q", &["p"]), ("r", &["ghost"])]);
        let cases = [
            missing.clone(),
            forward.clone(),
            wf(vec![step("a", ""), branch_loop]),
            wf(vec![step("a", ""), group_loop]),
            wf(vec![hollow]),
            wf(vec![cycle]),
        ];
        let s = state(&[("c", Status::Running, "")], "c");
        for w in &cases {
            for width in [1, 5, 36, 50, 60, 80, 120] {
                for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
                    for st in [Some(&s), None] {
                        assert_fits(&render(w, st, width, mode), width);
                    }
                }
            }
        }
        for w in [&missing, &forward] {
            let lines = render(w, None, 80, Mode::Full);
            assert!(!lines.iter().any(|l| text(l).contains('↺')));
            assert!(lines.iter().all(|l| text(l).starts_with("  ")));
        }
        let lines = render(&cases[5], Some(&s), 80, Mode::Full);
        for node in [" p ", " q ", " r "] {
            find(&lines, node);
        }
    }
}
