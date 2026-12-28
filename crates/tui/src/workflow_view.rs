//! The workflow screen: the step graph beside the selected node's prompt. Below
//! [`TWO_PANES`] columns one pane shows at a time. Edits are asked of the app as
//! an [`Action`].
//!
//! Prompt and configuration text is untrusted: it goes through
//! [`crate::diff::sanitize`] before anything is measured.

use std::collections::BTreeMap;

use config::edit::{self, Target};
use config::prompts::{Passage, Piece, split};
use config::{Config, Step, StepOrigin, Tier, Workflow};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::chrome::{self, Hint, hint};
use crate::diff::view::scrolled;
use crate::diff::{exact, sanitize};
use crate::graph::{self, Mode, Node};
use crate::help::Group;
use crate::{style, wrap};

mod prompt;

/// The width from which both panes show.
const TWO_PANES: usize = 100;
/// The graph's left margin, which holds the selected row's marker.
const MARGIN: usize = 2;

const HINTS: &[Hint] = &[
    hint("j/k", "step", 1),
    hint("e", "edit", 1),
    hint("enter", "fields", 1),
    hint("o/O", "add step", 2),
    hint("dd", "remove", 3),
    hint("J/K", "move", 3),
    hint("a", "new workflow", 3),
    hint("ctrl+d/u", "scroll", 3),
    hint("x", "includes", 2),
    hint("w", "switch", 2),
    hint("n", "new task", 2),
    hint("esc/q", "back", 0),
    hint("ctrl+h", "help", 0),
];
const NARROW_HINTS: &[Hint] = &[
    hint("tab", "switch pane", 1),
    hint("j/k", "step", 1),
    hint("e", "edit", 1),
    hint("enter", "fields", 1),
    hint("o/O", "add step", 2),
    hint("dd", "remove", 3),
    hint("J/K", "move", 3),
    hint("a", "new workflow", 3),
    hint("ctrl+d/u", "scroll", 3),
    hint("x", "includes", 2),
    hint("w", "switch", 2),
    hint("n", "new task", 2),
    hint("esc/q", "back", 0),
    hint("ctrl+h", "help", 0),
];
/// The footer while the configuration does not load.
const PROBLEM_HINTS: &[Hint] =
    &[hint("E", "open YAML", 0), hint("w", "switch", 0), hint("esc/q", "back", 0), hint("ctrl+h", "help", 0)];
/// The footer while no configuration that loaded has the workflow.
const GONE_HINTS: &[Hint] = &[hint("w", "switch", 0), hint("esc/q", "back", 0), hint("ctrl+h", "help", 0)];

const HELP_NAVIGATION: &[(&str, &str)] = &[
    ("↑/k", "previous step"),
    ("↓/j", "next step"),
    ("gg", "first step"),
    ("G", "last step"),
    ("ctrl+u", "prompt half up"),
    ("ctrl+d", "prompt half down"),
    ("tab", "switch pane (narrow terminal)"),
];
const HELP_ACTIONS: &[(&str, &str)] = &[
    ("x", "includes expanded / as written"),
    ("e", "edit prompt (asks where to save an inherited one)"),
    ("enter", "edit the step's fields"),
    ("o", "add a step after this one"),
    ("O", "add a step before this one"),
    ("dd", "remove the step"),
    ("J", "move the step down"),
    ("K", "move the step up"),
    ("a", "new workflow"),
    ("gf", "open an included prompt file"),
    ("E", "open the YAML file"),
    ("u", "undo the last edit"),
    ("w", "switch workflow"),
    ("n", "new task on this workflow"),
];
const HELP_GENERAL: &[(&str, &str)] = &[("esc/q", "back"), ("ctrl+h", "help")];
pub(crate) const HELP_GROUPS: &[Group] =
    &[("Navigation", HELP_NAVIGATION), ("Actions", HELP_ACTIONS), ("General", HELP_GENERAL)];

/// What a key asks of the app.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    Back,
    /// Open the workflow picker.
    Pick,
    /// Create a task on the shown workflow.
    NewTask,
    /// Edit the selected node's prompt.
    Edit(Target),
    /// Open one of the prompt files the selected node includes, by name.
    OpenInclude(Vec<String>),
    /// Open the YAML that defines the selected node.
    OpenYaml(Target),
    /// Change the selected node's fields, or the steps around it.
    Change(edit::Action, Target),
    /// Create a workflow.
    Create,
    /// Take the last edit back.
    Undo,
}

/// The configuration as last loaded.
pub(crate) struct Source<'a> {
    pub(crate) config: Option<&'a Config>,
    pub(crate) passages: &'a BTreeMap<String, Passage>,
    /// Why the files on disk do not load.
    pub(crate) error: Option<&'a str>,
}

/// A selected node by name, so it survives a reload that moves it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Step(String),
    Child(String, String),
    OnComplete,
}

pub(crate) struct WorkflowView {
    pub(crate) name: String,
    /// `None` until a node is selected, which is the first one.
    selected: Option<Key>,
    /// The selected node's position, for when its name is gone.
    at: usize,
    graph_top: usize,
    scroll: usize,
    as_written: bool,
    /// Below [`TWO_PANES`], whether the prompt shows rather than the graph.
    on_prompt: bool,
    pending_g: bool,
    pending_d: bool,
    pub(crate) show_help: bool,
}

impl From<Key> for Target {
    fn from(key: Key) -> Target {
        match key {
            Key::Step(step) => Target::Step(step),
            Key::Child(step, child) => Target::Child { step, child },
            Key::OnComplete => Target::OnComplete,
        }
    }
}

impl From<Target> for Key {
    fn from(target: Target) -> Key {
        match target {
            Target::Step(step) => Key::Step(step),
            Target::Child { step, child } => Key::Child(step, child),
            Target::OnComplete => Key::OnComplete,
        }
    }
}

/// The names `node`'s prompts include, in order and without repeats.
fn includes(w: &Workflow, node: Node) -> Vec<String> {
    let step = |s: &Step| vec![s.prompt.clone(), s.summarization_prompt.clone()];
    let texts = match node {
        Node::Step(i) => w.steps.get(i).map(step),
        Node::Branch { step: i, index } => {
            w.steps.get(i).and_then(|s| s.parallel.as_ref()?.branches.get(index)).map(step)
        }
        // A fanout input's includes are never expanded.
        Node::FanoutChild { .. } => None,
        Node::OnComplete => Some(vec![w.summarizer_prompt.clone()]),
    };
    let mut out: Vec<String> = Vec::new();
    for piece in texts.iter().flatten().flat_map(|t| split(t)) {
        if let Piece::Include(name) = piece
            && !out.iter().any(|n| n == name)
        {
            out.push(name.to_owned());
        }
    }
    out
}

/// `text` wrapped to `width` in one style and made safe to draw.
pub(crate) fn wrapped(text: &str, style: Style, width: usize) -> Vec<Line<'static>> {
    prompt::plain(text, style, width.max(1))
}

/// One line of configuration text made safe to draw.
pub(crate) fn clean(text: &str) -> String {
    sanitize(text, 0, false)
}

/// Every workflow to pick from; the built-in one when none is configured.
pub(crate) fn listed(config: Option<&Config>) -> Vec<Workflow> {
    match config {
        Some(c) if !c.workflows.is_empty() => c.workflows.clone(),
        _ => vec![Workflow::builtin()],
    }
}

fn find(config: Option<&Config>, name: &str) -> Option<Workflow> {
    match config {
        Some(c) if !c.workflows.is_empty() => c.workflows.iter().find(|w| w.name == name).cloned(),
        _ => Some(Workflow::builtin()).filter(|w| w.name == name),
    }
}

/// `spans` as one line of exactly `width` cells.
fn row(spans: Vec<Span<'static>>, width: usize) -> Line<'static> {
    exact(wrap::cut(spans, width), width, Style::new())
}

/// The selectable nodes in drawn order.
fn nodes(w: &Workflow) -> Vec<Node> {
    graph::outline(w, TWO_PANES, Mode::Compact, &BTreeMap::new(), "").into_iter().filter_map(|(n, _)| n).collect()
}

fn key_of(w: &Workflow, node: Node) -> Option<Key> {
    let step = |i: usize| w.steps.get(i);
    Some(match node {
        Node::Step(i) => Key::Step(step(i)?.name.clone()),
        Node::Branch { step: i, index } => {
            let s = step(i)?;
            Key::Child(s.name.clone(), s.parallel.as_ref()?.branches.get(index)?.name.clone())
        }
        Node::FanoutChild { step: i, index } => {
            let s = step(i)?;
            Key::Child(s.name.clone(), s.fanout.as_ref()?.nodes.get(index)?.name.clone())
        }
        Node::OnComplete => Key::OnComplete,
    })
}

/// `w` with its names safe to draw; the graph draws nothing else.
fn drawable(w: &Workflow) -> Workflow {
    let fix = |s: &mut String| *s = clean(s);
    let mut w = w.clone();
    let clean_step = |s: &mut Step| {
        fix(&mut s.name);
        if let Some(l) = &mut s.loop_spec {
            fix(&mut l.goto);
        }
        for b in s.parallel.iter_mut().flat_map(|p| &mut p.branches) {
            fix(&mut b.name);
        }
        if let Some(f) = &mut s.fanout {
            fix(&mut f.workflow);
            for n in &mut f.nodes {
                fix(&mut n.name);
                n.needs.iter_mut().for_each(fix);
            }
        }
    };
    w.steps.iter_mut().for_each(clean_step);
    w
}

/// The marks of what a project overlay changed.
fn marks(w: &Workflow) -> BTreeMap<Node, &'static str> {
    let p = &w.provenance;
    let mut out: BTreeMap<Node, &'static str> = w
        .steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match p.steps.get(&s.name)? {
            StepOrigin::Inserted(_) => Some((Node::Step(i), "+ project")),
            StepOrigin::Patched { .. } => Some((Node::Step(i), "~ project")),
            StepOrigin::Defined(_) => None,
        })
        .collect();
    let ending = [&p.on_complete, &p.summarizer_prompt];
    if p.base.is_some() && ending.into_iter().flatten().any(|s| s.tier == Tier::Project) {
        out.insert(Node::OnComplete, "~ project");
    }
    out
}

fn source_label(w: &Workflow) -> &'static str {
    match (&w.provenance.site, &w.provenance.base) {
        (_, Some(_)) => "project overlay on global",
        (Some(site), None) => site.tier.name(),
        (None, None) => "built-in",
    }
}

impl WorkflowView {
    pub(crate) fn new(name: &str) -> WorkflowView {
        WorkflowView {
            name: name.to_owned(),
            selected: None,
            at: 0,
            graph_top: 0,
            scroll: 0,
            as_written: false,
            on_prompt: false,
            pending_g: false,
            pending_d: false,
            show_help: false,
        }
    }

    /// Shows another workflow from its first node; the include toggle and the
    /// pane stay.
    pub(crate) fn switch(&mut self, name: &str) {
        if self.name != name {
            let (as_written, on_prompt) = (self.as_written, self.on_prompt);
            *self = WorkflowView { as_written, on_prompt, ..WorkflowView::new(name) };
        }
    }

    /// Finds the selected node in a reloaded configuration, or takes the
    /// nearest one when it is gone. A missing workflow keeps the selection.
    pub(crate) fn reselect(&mut self, config: &Config) {
        if let Some(w) = find(Some(config), &self.name) {
            let (at, node) = self.locate(&w);
            self.select(&w, at, node);
        }
    }

    /// Selects `target` once a reload shows it.
    pub(crate) fn expect(&mut self, target: Target) {
        self.selected = Some(target.into());
        self.scroll = 0;
    }

    /// The selected node's position and node.
    fn locate(&self, w: &Workflow) -> (usize, Node) {
        let nodes = nodes(w);
        let named = self.selected.as_ref().and_then(|key| nodes.iter().position(|n| key_of(w, *n).as_ref() == Some(key)));
        let at = named.unwrap_or(self.at).min(nodes.len().saturating_sub(1));
        (at, nodes.get(at).copied().unwrap_or(Node::OnComplete))
    }

    fn select(&mut self, w: &Workflow, at: usize, node: Node) {
        let key = key_of(w, node);
        if self.selected.is_some() && self.selected != key {
            self.scroll = 0;
        }
        self.selected = key;
        self.at = at;
    }

    fn move_to(&mut self, w: &Workflow, at: usize) {
        let nodes = nodes(w);
        let at = at.min(nodes.len().saturating_sub(1));
        if let Some(node) = nodes.get(at) {
            // A first move leaves the implicit first node.
            self.selected = key_of(w, self.locate(w).1);
            self.select(w, at, *node);
        }
    }

    pub(crate) fn key(&mut self, key: &str, source: &Source, width: usize, height: usize) -> Action {
        if self.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                self.show_help = false;
            }
            return Action::None;
        }
        if std::mem::take(&mut self.pending_g) {
            match (key, shown(source, &self.name)) {
                ("g", Some(w)) => self.move_to(&w, 0),
                ("f", Some(w)) => return Action::OpenInclude(includes(&w, self.locate(&w).1)),
                _ => {}
            }
            return Action::None;
        }
        if std::mem::take(&mut self.pending_d) {
            let target = if key == "d" { self.target(source) } else { None };
            return target.map_or(Action::None, |t| Action::Change(edit::Action::Remove, t));
        }
        match key {
            "esc" | "q" => return Action::Back,
            "w" => return Action::Pick,
            "ctrl+h" => {
                self.show_help = true;
                return Action::None;
            }
            // Also while the files do not load, so a broken one can be fixed.
            "E" => return self.target(source).map_or(Action::None, Action::OpenYaml),
            _ => {}
        }
        let Some(w) = shown(source, &self.name) else {
            return Action::None;
        };
        let at = self.locate(&w).0;
        let half = (pane_rows(height) / 2).max(1);
        match key {
            "n" => return Action::NewTask,
            "e" => return self.target(source).map_or(Action::None, Action::Edit),
            "enter" | "o" | "O" | "J" | "K" => {
                let action = match key {
                    "enter" => edit::Action::Fields,
                    "o" | "O" => edit::Action::Add { after: key == "o" },
                    _ => edit::Action::Move { down: key == "J" },
                };
                return self.target(source).map_or(Action::None, |t| Action::Change(action, t));
            }
            "d" => self.pending_d = true,
            "a" => return Action::Create,
            "u" => return Action::Undo,
            "g" => self.pending_g = true,
            "G" => self.move_to(&w, usize::MAX),
            "j" | "down" => self.move_to(&w, at.saturating_add(1)),
            "k" | "up" => self.move_to(&w, at.saturating_sub(1)),
            // Drawing clamps the scroll to the prompt's length.
            "ctrl+d" | "pgdown" => self.scroll = self.scroll.saturating_add(half),
            "ctrl+u" | "pgup" => self.scroll = self.scroll.saturating_sub(half),
            "x" => self.as_written = !self.as_written,
            "tab" if width < TWO_PANES => self.on_prompt = !self.on_prompt,
            _ => {}
        }
        Action::None
    }

    /// The selected node in the last configuration that loaded.
    fn target(&self, source: &Source) -> Option<Target> {
        let w = find(source.config, &self.name)?;
        key_of(&w, self.locate(&w).1).map(Target::from)
    }

    /// The header's right side: the workflow's source and whether the
    /// configuration loads.
    pub(crate) fn status(&self, source: &Source) -> Vec<Span<'static>> {
        let Some(w) = find(source.config, &self.name) else {
            return match source.error {
                Some(_) => vec![Span::styled("✗ invalid", style::danger())],
                None => Vec::new(),
            };
        };
        let state = match source.error {
            Some(_) => Span::styled("✗ invalid", style::danger()),
            None => Span::styled("✓ valid", style::success()),
        };
        vec![Span::styled(source_label(&w), style::subtle()), Span::raw(" "), state]
    }

    /// The whole screen under `header`, every line `width` cells.
    pub(crate) fn render(
        &mut self,
        header: Line<'static>,
        source: &Source,
        width: usize,
        height: usize,
    ) -> Vec<Line<'static>> {
        let rows = pane_rows(height);
        let workflow = shown(source, &self.name);
        if let Some(w) = &workflow {
            // Names the implicit first node, so a reload cannot move it.
            let (at, node) = self.locate(w);
            self.select(w, at, node);
        }
        let (mut body, hints) = match workflow {
            None => {
                let hints = if self.target(source).is_some() { PROBLEM_HINTS } else { GONE_HINTS };
                (self.problem(source, width), hints)
            }
            Some(w) if width >= TWO_PANES => {
                let left = (width * 2 / 5).clamp(36, 60);
                let right = width.saturating_sub(left + 1);
                let graph = self.graph_pane(source, &w, left, rows);
                let prompt = self.prompt_pane(source, &w, right, rows);
                let join = |(g, p): (Line<'static>, Line<'static>)| {
                    let mut spans = g.spans;
                    spans.push(Span::styled("│", style::faint()));
                    spans.extend(p.spans);
                    Line::from(spans)
                };
                (graph.into_iter().zip(prompt).map(join).collect(), HINTS)
            }
            Some(w) => {
                // Both are laid out, so the hidden prompt's scroll is clamped too.
                let prompt = self.prompt_pane(source, &w, width, rows);
                let graph = self.graph_pane(source, &w, width, rows);
                (if self.on_prompt { prompt } else { graph }, NARROW_HINTS)
            }
        };
        body.resize_with(rows, || row(Vec::new(), width));
        let mut out = vec![row(header.spans, width)];
        out.extend(body);
        out.push(row(chrome::footer(hints, width).spans, width));
        out
    }

    /// Stands in for the panes while there is nothing to review.
    fn problem(&self, source: &Source, width: usize) -> Vec<Line<'static>> {
        let (title, detail) = match source.error {
            Some(e) => ("the configuration does not load", e.to_owned()),
            None => ("", format!("workflow {} no longer exists", domain::text::quote(&self.name))),
        };
        let mut out = vec![row(Vec::new(), width)];
        let indented = |line: Line<'static>| {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(line.spans);
            row(spans, width)
        };
        let room = width.saturating_sub(MARGIN).max(1);
        if !title.is_empty() {
            out.push(indented(Line::from(Span::styled(title, style::strong()))));
        }
        out.extend(prompt::plain(&detail, style::danger(), room).into_iter().map(indented));
        out
    }

    /// Exactly `rows` lines of the graph, scrolled to the selected node.
    fn graph_pane(&mut self, source: &Source, w: &Workflow, width: usize, rows: usize) -> Vec<Line<'static>> {
        let selected = self.locate(w).1;
        let tags = marks(w);
        let on_complete = clean(&on_complete(source.config, w));
        let drawn = drawable(w);
        // A free cell keeps the tags off the divider.
        let inner = width.saturating_sub(MARGIN + 1).max(1);
        let outline = |mode| graph::outline(&drawn, inner, mode, &tags, &on_complete);
        let mut lines = outline(Mode::Full);
        if lines.len() > rows {
            lines = outline(Mode::Compact);
        }
        let at = lines.iter().position(|(n, _)| *n == Some(selected)).unwrap_or(0);
        self.graph_top = scrolled(self.graph_top.min(lines.len().saturating_sub(rows)), at, rows);
        let mut out: Vec<Line<'static>> = lines
            .into_iter()
            .enumerate()
            .skip(self.graph_top)
            .take(rows)
            .map(|(i, (_, line))| {
                let mut spans = vec![Span::raw(if i == at { "▸ " } else { "  " })];
                spans.extend(line.spans);
                let line = row(spans, width);
                if i == at {
                    Line::from(line.spans.into_iter().map(|s| s.patch_style(style::selected())).collect::<Vec<_>>())
                } else {
                    line
                }
            })
            .collect();
        out.resize_with(rows, || row(Vec::new(), width));
        out
    }

    /// Exactly `rows` lines of the selected node: its facts, a rule, and its
    /// text from the scroll position. The facts leave the text at least a row.
    fn prompt_pane(&mut self, source: &Source, w: &Workflow, width: usize, rows: usize) -> Vec<Line<'static>> {
        let node = self.locate(w).1;
        let fallback = Config::default();
        let inner = width.saturating_sub(1).max(1);
        let page = prompt::Page {
            config: source.config.unwrap_or(&fallback),
            workflow: w,
            passages: source.passages,
            as_written: self.as_written,
            width: inner,
        };
        let (mut head, body) = page.show(node);
        let room = rows.saturating_sub(1);
        // One row of facts is worth more than the rule under it.
        if room > 1 {
            head.truncate(room - 1);
            head.push(Line::styled("─".repeat(inner), style::faint()));
        }
        head.truncate(room);
        let shown = rows.saturating_sub(head.len());
        self.scroll = self.scroll.min(body.len().saturating_sub(shown));
        let mut out: Vec<Line<'static>> = head
            .into_iter()
            .chain(body.into_iter().skip(self.scroll).take(shown))
            .map(|line| {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(line.spans.into_iter().map(|s| Span::styled(s.content, line.style.patch(s.style))));
                row(spans, width)
            })
            .collect();
        out.resize_with(rows, || row(Vec::new(), width));
        out
    }
}

/// Rows between the header and the footer.
fn pane_rows(height: usize) -> usize {
    height.saturating_sub(2).max(1)
}

/// The workflow to draw; `None` when the configuration does not load or no
/// longer has it.
fn shown(source: &Source, name: &str) -> Option<Workflow> {
    if source.error.is_some() {
        return None;
    }
    find(source.config, name)
}

/// What finishing the workflow does.
fn on_complete(config: Option<&Config>, w: &Workflow) -> String {
    match config {
        Some(c) => c.effective_on_complete(&w.name).to_owned(),
        None => Config::default().on_complete,
    }
}
