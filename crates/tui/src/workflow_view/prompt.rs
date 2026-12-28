//! The prompt pane: a node's facts and its text.

use std::collections::BTreeMap;

use config::prompts::{Passage, Piece, split};
use config::{Config, Fanout, Parallel, Step, StepOrigin, Workflow};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::clean;
use crate::chrome::str_width;
use crate::diff::sanitize;
use crate::graph::Node;
use crate::{style, wrap};

type Lines = Vec<Line<'static>>;

/// One node's page at a width; no line is wider, unless a glyph is.
pub(super) struct Page<'a> {
    pub(super) config: &'a Config,
    pub(super) workflow: &'a Workflow,
    pub(super) passages: &'a BTreeMap<String, Passage>,
    pub(super) as_written: bool,
    pub(super) width: usize,
}

/// `text` wrapped to `width` in one style.
pub(super) fn plain(text: &str, style: Style, width: usize) -> Lines {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.split('\n').flat_map(|l| wrap::wrap_styled(&Line::from(Span::styled(safe(l), style)), width)).collect()
}

/// One line of prompt text made safe to draw, its indentation kept.
fn safe(line: &str) -> String {
    sanitize(line.trim_end_matches('\r'), 0, true)
}

/// `line` with every `{{…}}` in accent; an include in subtle.
fn highlighted(line: &str, base: Style) -> Line<'static> {
    let mut spans = Vec::new();
    for piece in split(line) {
        let mut rest = match piece {
            Piece::Include(name) => {
                spans.push(Span::styled(format!("{{{{prompt.{name}}}}}"), style::subtle()));
                continue;
            }
            Piece::Text(text) => text,
        };
        while let Some((before, placeholder, after)) = next_placeholder(rest) {
            spans.push(Span::styled(before.to_owned(), base));
            spans.push(Span::styled(placeholder.to_owned(), style::accent()));
            rest = after;
        }
        spans.push(Span::styled(rest.to_owned(), base));
    }
    spans.retain(|s| !s.content.is_empty());
    Line::from(spans)
}

/// The text before the first `{{…}}`, the placeholder, and the text after it.
fn next_placeholder(text: &str) -> Option<(&str, &str, &str)> {
    let mut from = 0;
    while let Some(start) = text.get(from..)?.find("{{").map(|i| from + i) {
        let inner = text.get(start + 2..)?;
        let end = inner.find(['{', '}'])?;
        if end > 0 && inner.get(end..)?.starts_with("}}") {
            let after = start + 2 + end + 2;
            return Some((text.get(..start)?, text.get(start..after)?, text.get(after..)?));
        }
        from = start + 1;
    }
    None
}

/// `value`, or `default` marked as such when empty.
fn or_default(value: &str, default: &str) -> String {
    if value.is_empty() { format!("{default} (default)") } else { clean(value) }
}

impl Page<'_> {
    /// The node's facts, then its text.
    pub(super) fn show(&self, node: Node) -> (Lines, Lines) {
        let step = |i: usize| self.workflow.steps.get(i);
        let page = match node {
            Node::Step(i) => step(i).map(|s| match (&s.parallel, &s.fanout) {
                (Some(p), _) => self.group(s, p),
                (None, Some(f)) => self.fanout(s, f),
                (None, None) => self.agent(s, s),
            }),
            Node::Branch { step: i, index } => {
                step(i).and_then(|s| s.effective_branches().get(index).map(|b| self.agent(s, b)))
            }
            Node::FanoutChild { step: i, index } => {
                step(i).and_then(|s| self.fanout_node(s, s.fanout.as_ref()?, index))
            }
            Node::OnComplete => Some(self.on_complete()),
        };
        page.unwrap_or_default()
    }

    /// `owner` is the top-level step `step` is, or is a branch of.
    fn agent(&self, owner: &Step, step: &Step) -> (Lines, Lines) {
        let mut head = self.title(&step.name, &self.origin(owner));
        let mut facts = vec![
            clean(&self.config.step_agent_ref(self.workflow, step)),
            or_default(&step.timeout, &format!("{}m", config::DEFAULT_STEP_TIMEOUT.as_secs() / 60)),
            or_default(&step.summarization_strategy, step.effective_strategy()),
        ];
        if step.human {
            facts.push("human".to_owned());
        }
        head.extend(self.facts(&facts));
        head.extend(self.loop_facts(step));
        let appends = matches!(
            self.workflow.provenance.steps.get(&owner.name),
            Some(StepOrigin::Patched { appends: true, .. })
        );
        if appends && std::ptr::eq(owner, step) {
            head.extend(self.facts(&["e edits only the appended prompt_append text".to_owned()]));
        }
        let mut body = self.text_or(step.written_prompt(), "(no prompt)");
        if !step.summarization_prompt.is_empty() {
            body.push(Line::default());
            body.extend(self.heading("summarization_prompt"));
            body.extend(self.text(&step.summarization_prompt));
        }
        (head, body)
    }

    fn group(&self, step: &Step, p: &Parallel) -> (Lines, Lines) {
        let mut head = self.title(&step.name, &self.origin(step));
        head.extend(self.facts(&[
            format!("require: {}", clean(p.effective_require())),
            format!("isolation: {}", or_default(&p.isolation, p.effective_isolation())),
        ]));
        let mut body = self.heading("branches");
        for b in step.effective_branches() {
            let agent = clean(&self.config.step_agent_ref(self.workflow, &b));
            body.extend(self.entry(&b.name, &[agent]));
        }
        (head, body)
    }

    fn fanout(&self, step: &Step, f: &Fanout) -> (Lines, Lines) {
        let mut head = self.title(&step.name, &self.origin(step));
        let mut facts = vec![match f.nodes.len() {
            0 => format!("items from: {}", clean(&f.from)),
            1 => "1 node".to_owned(),
            n => format!("{n} nodes"),
        }];
        if !f.workflow.is_empty() {
            facts.push(format!("workflow: {}", clean(&f.workflow)));
        }
        facts.push(format!("merge: {}", clean(f.effective_merge())));
        facts.push(format!("require: {}", clean(f.effective_require())));
        head.extend(self.facts(&facts));
        if !f.is_nodes() {
            let mut body = self.heading("input");
            body.extend(self.written(f.effective_input()));
            return (head, body);
        }
        let mut body = self.heading("nodes");
        for n in &f.nodes {
            let mut facts = vec![clean(&f.node_workflow(n))];
            if !n.needs.is_empty() {
                facts.push(format!("needs {}", clean(&n.needs.join(", "))));
            }
            body.extend(self.entry(&n.name, &facts));
        }
        (head, body)
    }

    fn fanout_node(&self, step: &Step, f: &Fanout, index: usize) -> Option<(Lines, Lines)> {
        let node = f.nodes.get(index)?;
        let mut head = self.title(&node.name, &self.origin(step));
        let mut facts = vec![format!("workflow: {}", clean(&f.node_workflow(node)))];
        if !node.needs.is_empty() {
            facts.push(format!("needs: {}", clean(&node.needs.join(", "))));
        }
        facts.push(format!("retries: {}", f.node_retries(node)));
        head.extend(self.facts(&facts));
        Some((head, self.written(&node.input)))
    }

    fn on_complete(&self) -> (Lines, Lines) {
        let w = self.workflow;
        let from = |site: &Option<config::Site>| site.as_ref().map(|s| format!("from: {}", s.tier.name()));
        let origin = if w.on_complete.is_empty() { None } else { from(&w.provenance.on_complete) };
        let set_by = if w.on_complete.is_empty() { "config default" } else { "set by the workflow" };
        let mut head = self.title("on_complete", &origin.unwrap_or_default());
        head.extend(self.facts(&[clean(&super::on_complete(Some(self.config), w)), set_by.to_owned()]));
        if w.summarizer_prompt.is_empty() {
            return (head, plain("(no summarizer_prompt)", style::muted(), self.width));
        }
        let heading = match from(&w.provenance.summarizer_prompt) {
            Some(from) => format!("summarizer_prompt · {from}"),
            None => "summarizer_prompt".to_owned(),
        };
        let mut body = self.heading(&heading);
        body.extend(self.text(&w.summarizer_prompt));
        (head, body)
    }

    fn origin(&self, step: &Step) -> String {
        match self.workflow.provenance.steps.get(&step.name) {
            Some(StepOrigin::Defined(site)) => format!("from: {}", site.tier.name()),
            Some(StepOrigin::Inserted(site)) => format!("from: {} (inserted)", site.tier.name()),
            Some(StepOrigin::Patched { base, overlay, .. }) => {
                format!("from: {} + {} patch", base.tier.name(), overlay.tier.name())
            }
            None => "from: built-in".to_owned(),
        }
    }

    /// The name with `right` at the right edge, or under it without room.
    fn title(&self, name: &str, right: &str) -> Lines {
        let name = Span::styled(clean(name), style::strong());
        let used = name.width() + str_width(right);
        if !right.is_empty() && used + 2 <= self.width {
            let gap = Span::raw(" ".repeat(self.width - used));
            return vec![Line::from(vec![name, gap, Span::styled(right.to_owned(), style::subtle())])];
        }
        let mut out = wrap::wrap_styled(&Line::from(name), self.width);
        if !right.is_empty() {
            out.extend(plain(right, style::subtle(), self.width));
        }
        out
    }

    fn facts(&self, facts: &[String]) -> Lines {
        plain(&facts.join(" · "), style::muted(), self.width)
    }

    fn loop_facts(&self, step: &Step) -> Lines {
        let Some(l) = &step.loop_spec else {
            return Vec::new();
        };
        let mut out = self.facts(&[
            format!("loop to: {}", clean(&l.goto)),
            format!("max_iterations: {}", l.max_iterations),
            format!("on_max_iterations: {}", or_default(&l.on_max_iterations, l.effective_on_max_iterations())),
        ]);
        let Some(e) = &l.exit_condition else {
            return out;
        };
        for (field, value) in [
            ("step_output_empty", &e.step_output_empty),
            ("step_output_contains", &e.step_output_contains),
            ("marker", &e.marker),
            ("command", &e.command),
            ("stdin_from", &e.stdin_from),
            ("timeout", &e.timeout),
        ] {
            if !value.is_empty() {
                out.extend(plain(&format!("exit {field}: {value}"), style::muted(), self.width));
            }
        }
        out
    }

    fn heading(&self, text: &str) -> Lines {
        plain(text, style::subtle(), self.width)
    }

    /// A child's name and facts on one line.
    fn entry(&self, name: &str, facts: &[String]) -> Lines {
        let facts = Span::styled(format!(" · {}", facts.join(" · ")), style::muted());
        wrap::wrap_styled(&Line::from(vec![Span::styled(clean(name), style::fg()), facts]), self.width)
    }

    fn text_or(&self, text: &str, empty: &str) -> Lines {
        if text.is_empty() { plain(empty, style::muted(), self.width) } else { self.text(text) }
    }

    /// Prompt text, its includes expanded or as written.
    fn text(&self, text: &str) -> Lines {
        if self.as_written { self.written(text) } else { self.expanded(text) }
    }

    fn written(&self, text: &str) -> Lines {
        let text = text.strip_suffix('\n').unwrap_or(text);
        text.split('\n').flat_map(|l| self.prose(l)).collect()
    }

    fn prose(&self, line: &str) -> Lines {
        wrap::wrap_styled(&highlighted(&safe(line), style::fg()), self.width)
    }

    /// Each include on rows of its own. What shares its line starts or ends a
    /// row; the line breaks around it add no blank one.
    fn expanded(&self, text: &str) -> Lines {
        let pieces = split(text.strip_suffix('\n').unwrap_or(text));
        let mut out = Vec::new();
        let mut after_include = false;
        for (i, piece) in pieces.iter().enumerate() {
            match piece {
                Piece::Include(name) => out.extend(self.include(name)),
                Piece::Text(text) => {
                    let mut lines: Vec<&str> = text.split('\n').collect();
                    let blank = |l: Option<&&str>| l.is_some_and(|l| l.trim().is_empty());
                    if after_include && blank(lines.first()) {
                        lines.remove(0);
                    }
                    let before_include = matches!(pieces.get(i + 1), Some(Piece::Include(_)));
                    if before_include && blank(lines.last()) {
                        lines.pop();
                    }
                    out.extend(lines.into_iter().flat_map(|l| self.prose(l)));
                }
            }
            after_include = matches!(piece, Piece::Include(_));
        }
        out
    }

    fn include(&self, name: &str) -> Lines {
        let heading = format!("▾ {{{{prompt.{}}}}}", clean(name));
        let mut out = self.heading(&heading);
        let Some(passage) = self.passages.get(name) else {
            return out;
        };
        let room = self.width.saturating_sub(2).max(1);
        for line in passage.body.split('\n') {
            for row in wrap::wrap_styled(&highlighted(&safe(line), style::muted()), room) {
                let mut spans = vec![Span::styled("│ ", style::faint())];
                spans.extend(row.spans);
                out.push(Line::from(spans));
            }
        }
        out
    }
}
