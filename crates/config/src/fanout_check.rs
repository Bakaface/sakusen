//! Rules over fanout steps: the step's own shape, checked with the rest of its
//! workflow, and its child workflows, checked once every tier is merged.

use crate::Config;
use crate::check::Located;
use crate::workflow::{Fanout, FanoutNode, Step, StepKind, Workflow};
use domain::text::quote;
use std::collections::{BTreeMap, BTreeSet};

/// The node name rule, as a node name becomes its child's item slug.
const NODE_NAME_RULE: &str = "^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$";

/// The issues of the fanout step at index `i` of `w`.
pub(crate) fn step_issues(w: &Workflow, i: usize, step: &Step, f: &Fanout) -> Vec<String> {
    let name = quote(&step.name);
    let banned = [
        (!step.prompt.is_empty(), "prompt"),
        (!step.agent.is_empty(), "agent"),
        (step.loop_spec.is_some(), "loop"),
        (step.human, "human"),
        (!step.advance.is_empty(), "advance"),
        (step.parallel.is_some(), "parallel"),
        (!step.summarization_strategy.is_empty(), "summarization_strategy"),
        (!step.summarization_prompt.is_empty(), "summarization_prompt"),
        (step.require_output, "require_output"),
    ];
    let mut out: Vec<String> = banned
        .into_iter()
        .filter(|(set, _)| *set)
        .map(|(_, field)| format!("step {name}: fanout step cannot set {field} (a fanout runs no agent)"))
        .collect();
    if !f.from.is_empty() && f.is_nodes() {
        out.push(format!(
            "step {name}: fanout sets both `from:` ({}) and `nodes:`; use one item source",
            quote(&f.from)
        ));
    } else if f.is_nodes() {
        out.extend(node_issues(w, i, step, f));
        return out;
    } else if f.from.is_empty() {
        out.push(format!(
            "step {name}: fanout needs `from:` (the earlier step whose items it fans out) or `nodes:` (a declared child graph)"
        ));
    } else {
        out.extend(from_issues(w, i, step, f));
    }
    out.extend(common_issues(step, f));
    out
}

/// The names of every parallel branch in `w`.
fn branch_names(w: &Workflow) -> BTreeSet<&str> {
    w.steps
        .iter()
        .flat_map(|s| s.parallel.iter().flat_map(|p| &p.branches))
        .map(|b| b.name.as_str())
        .collect()
}

/// A `from:` fanout's item source and child workflow.
fn from_issues(w: &Workflow, i: usize, step: &Step, f: &Fanout) -> Vec<String> {
    let name = quote(&step.name);
    let from = quote(&f.from);
    let mut out = Vec::new();
    let source = w.steps.iter().position(|s| s.name == f.from);
    if branch_names(w).contains(f.from.as_str()) {
        out.push(format!(
            "step {name}: fanout from {from} names a parallel branch; name an ordinary top-level step"
        ));
    } else if let Some(at) = source {
        let src = w.steps.get(at);
        if at >= i {
            out.push(format!("step {name}: fanout from {from} must name an earlier step"));
        } else if src.is_some_and(|s| s.kind == StepKind::Fanout) {
            out.push(format!("step {name}: fanout from {from} names another fanout step"));
        } else if src.is_some_and(|s| s.kind == StepKind::Parallel) {
            out.push(format!(
                "step {name}: fanout from {from} names a parallel group; name an ordinary step"
            ));
        }
    } else {
        out.push(format!("step {name}: fanout from references unknown step {from}"));
    }
    if f.workflow.is_empty() {
        out.push(format!(
            "step {name}: fanout needs `workflow:` (the workflow each child runs)"
        ));
    }
    out
}

/// The join knobs both item sources share.
fn common_issues(step: &Step, f: &Fanout) -> Vec<String> {
    let name = quote(&step.name);
    let mut out = Vec::new();
    if !["", "all", "any"].contains(&f.require.as_str())
        && f.require.parse::<i64>().map_or(true, |n| n < 1)
    {
        out.push(format!(
            "step {name}: fanout require {} is invalid (must be \"all\", \"any\", or an integer >= 1)",
            quote(&f.require)
        ));
    }
    if f.retries < 0 {
        out.push(format!("step {name}: fanout retries must be >= 0 (got {})", f.retries));
    }
    if !["", "parent", "base"].contains(&f.merge.as_str()) {
        out.push(format!(
            "step {name}: fanout merge {} is invalid (must be \"parent\" or \"base\")",
            quote(&f.merge)
        ));
    }
    out
}

/// Whether `name` is a valid node name ([`NODE_NAME_RULE`]).
fn valid_node_name(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.len() <= 64
        && chars.all(ok)
}

/// The names a `{{steps.<name>}}` placeholder reads in `text`, as the
/// template engine matches them (`[a-zA-Z0-9_.-]+`).
pub(crate) fn step_refs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("{{steps.") {
        rest = rest.get(at.saturating_add(8)..).unwrap_or_default();
        let len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
            .unwrap_or(rest.len());
        if len > 0 && rest.get(len..).is_some_and(|r| r.starts_with("}}")) {
            out.push(rest.get(..len).unwrap_or_default());
        }
    }
    out
}

/// A `nodes:` fanout: unique well-formed names, an
/// acyclic needs graph, and inputs that read only outputs that exist when
/// the node starts.
fn node_issues(w: &Workflow, i: usize, step: &Step, f: &Fanout) -> Vec<String> {
    let name = quote(&step.name);
    let mut out = Vec::new();
    if !f.input.is_empty() {
        out.push(format!(
            "step {name}: fanout input {} cannot be set with `nodes:` (set input on each node)",
            quote(&f.input)
        ));
    }
    if f.allow_empty {
        out.push(format!(
            "step {name}: fanout allow_empty cannot be set with `nodes:` (declared nodes are never empty)"
        ));
    }
    let mut graph_valid = true;
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    for (j, n) in f.nodes.iter().enumerate() {
        if n.name.is_empty() {
            out.push(format!("step {name}: fanout node {j} is missing a name"));
            graph_valid = false;
            continue;
        }
        if !valid_node_name(&n.name) {
            out.push(format!(
                "step {name}: fanout node name {} is invalid (must match {NODE_NAME_RULE})",
                quote(&n.name)
            ));
            graph_valid = false;
        }
        if index.contains_key(n.name.as_str()) {
            out.push(format!("step {name}: duplicate fanout node {}", quote(&n.name)));
            graph_valid = false;
            continue;
        }
        index.insert(n.name.as_str(), j);
    }
    for n in &f.nodes {
        let node = quote(&n.name);
        if n.input.trim().is_empty() {
            out.push(format!("step {name}: fanout node {node} needs `input:`"));
        }
        if let Some(r) = n.retries.filter(|r| *r < 0) {
            out.push(format!("step {name}: fanout node {node} retries must be >= 0 (got {r})"));
        }
        for need in &n.needs {
            if !index.contains_key(need.as_str()) {
                out.push(format!(
                    "step {name}: fanout node {node} needs unknown node {} (needs may only name nodes of this fanout)",
                    quote(need)
                ));
                graph_valid = false;
            }
        }
    }
    if graph_valid && let Some(cycle) = needs_cycle(&f.nodes, &index) {
        out.push(format!(
            "step {name}: fanout node {} is on a needs cycle: {}",
            quote(cycle.first().map(String::as_str).unwrap_or_default()),
            cycle.join(" -> ")
        ));
        graph_valid = false;
    }
    out.extend(common_issues(step, f));
    if let Ok(n) = f.require.parse::<usize>()
        && n > f.nodes.len()
    {
        out.push(format!(
            "step {name}: fanout require {n} exceeds the node count ({})",
            f.nodes.len()
        ));
    }
    if !graph_valid {
        return out;
    }
    // Outputs that exist before the fanout starts: every name an earlier
    // step, group branch or fanout node claims.
    let mut earlier: BTreeSet<&str> = BTreeSet::new();
    for prev in w.steps.iter().take(i) {
        earlier.insert(prev.name.as_str());
        earlier.extend(prev.parallel.iter().flat_map(|p| &p.branches).map(|b| b.name.as_str()));
        earlier.extend(prev.fanout.iter().flat_map(|pf| &pf.nodes).map(|pn| pn.name.as_str()));
    }
    for (j, n) in f.nodes.iter().enumerate() {
        let ancestors = node_ancestors(&f.nodes, &index, j);
        for reference in step_refs(&n.input) {
            let target = reference.strip_suffix(".output").unwrap_or(reference);
            if ancestors.contains(target) || earlier.contains(target) {
                continue;
            }
            out.push(format!(
                "step {name}: fanout node {} input references {{{{steps.{reference}}}}}, which is neither a transitive need of the node nor an earlier step",
                quote(&n.name)
            ));
        }
    }
    out
}

/// The first needs cycle as a closed path of node names (`a, b, a`).
/// Every need resolves in `index`.
fn needs_cycle(nodes: &[FanoutNode], index: &BTreeMap<&str, usize>) -> Option<Vec<String>> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        Unvisited,
        Visiting,
        Visited,
    }
    fn visit(
        j: usize,
        nodes: &[FanoutNode],
        index: &BTreeMap<&str, usize>,
        state: &mut [Mark],
        stack: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        let node = nodes.get(j)?;
        if let Some(m) = state.get_mut(j) {
            *m = Mark::Visiting;
        }
        stack.push(node.name.clone());
        for need in &node.needs {
            let Some(&k) = index.get(need.as_str()) else { continue };
            match state.get(k).copied() {
                Some(Mark::Visiting) => {
                    if let Some(s) = stack.iter().position(|n| n == need) {
                        let mut cycle: Vec<String> = stack.get(s..).unwrap_or_default().to_vec();
                        cycle.push(need.clone());
                        return Some(cycle);
                    }
                }
                Some(Mark::Unvisited) => {
                    if let Some(c) = visit(k, nodes, index, state, stack) {
                        return Some(c);
                    }
                }
                _ => {}
            }
        }
        stack.pop();
        if let Some(m) = state.get_mut(j) {
            *m = Mark::Visited;
        }
        None
    }
    let mut state = vec![Mark::Unvisited; nodes.len()];
    let mut stack = Vec::new();
    for j in 0..nodes.len() {
        if state.get(j) == Some(&Mark::Unvisited)
            && let Some(c) = visit(j, nodes, index, &mut state, &mut stack)
        {
            return Some(c);
        }
    }
    None
}

/// The names node `j` transitively needs.
fn node_ancestors<'a>(nodes: &'a [FanoutNode], index: &BTreeMap<&str, usize>, j: usize) -> BTreeSet<&'a str> {
    let mut out = BTreeSet::new();
    let mut queue: Vec<&str> = nodes.get(j).map(|n| n.needs.iter().map(String::as_str).collect()).unwrap_or_default();
    while let Some(name) = queue.pop() {
        if !out.insert(name) {
            continue;
        }
        if let Some(n) = index.get(name).and_then(|&k| nodes.get(k)) {
            queue.extend(n.needs.iter().map(String::as_str));
        }
    }
    out
}

/// Every fanout step's child workflows, once all tiers are merged: each
/// exists and has no human gate, and a node another node needs merges on
/// completion.
pub(crate) fn check_targets(cfg: &Config) -> Result<(), String> {
    for w in &cfg.workflows {
        for step in &w.steps {
            if step.kind != StepKind::Fanout {
                continue;
            }
            let Some(f) = &step.fanout else { continue };
            if let Some(issue) = target_issues(cfg, w, step, f).into_iter().next() {
                return Err(issue.message);
            }
        }
    }
    Ok(())
}

/// Fanout `step`'s child workflows in the merged `cfg`; paths are relative to the step.
pub(crate) fn target_issues(cfg: &Config, w: &Workflow, step: &Step, f: &Fanout) -> Vec<Located> {
    let place = format!("workflow {} step {}", quote(&w.name), quote(&step.name));
    let find = |name: &str| cfg.workflows.iter().find(|c| c.name == name && !crate::submitted::is_dynamic_name(&c.name));
    let known = || {
        let mut names: Vec<String> = cfg
            .workflows
            .iter()
            .filter(|c| !crate::submitted::is_dynamic_name(&c.name))
            .map(|c| c.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    };
    let human = |child: &Workflow, what: &str, path: &str| -> Vec<Located> {
        child
            .steps
            .iter()
            .filter(|s| s.human)
            .map(|s| {
                Located::new(
                    "fanout_target",
                    path,
                    format!(
                        "{place}: {what} workflow {} step {} has human: true (fanout children cannot wait on a human gate)",
                        quote(&child.name),
                        quote(&s.name)
                    ),
                )
            })
            .collect()
    };
    if !f.is_nodes() {
        return match find(&f.workflow) {
            None => vec![
                Located::new(
                    "fanout_target",
                    "fanout.workflow",
                    format!("{place}: fanout workflow {} is not defined", quote(&f.workflow)),
                )
                .suggest(&f.workflow, known()),
            ],
            Some(child) => human(child, "fanout", "fanout.workflow"),
        };
    }
    let needed: BTreeSet<&str> = f.nodes.iter().flat_map(|n| &n.needs).map(String::as_str).collect();
    let mut out = Vec::new();
    for (j, n) in f.nodes.iter().enumerate() {
        let at = format!("fanout.nodes[{j}]");
        let node = format!("fanout node {}", quote(&n.name));
        let workflow = f.node_workflow(n);
        if workflow.is_empty() {
            out.push(Located::new(
                "fanout_target",
                at,
                format!("{place}: {node} has no workflow: set it on the node or the fanout step"),
            ));
            continue;
        }
        let Some(child) = find(&workflow) else {
            out.push(
                Located::new(
                    "fanout_target",
                    format!("{at}.workflow"),
                    format!("{place}: {node} workflow {} is not defined", quote(&workflow)),
                )
                .suggest(&workflow, known()),
            );
            continue;
        };
        out.extend(human(child, &node, &format!("{at}.workflow")));
        if needed.contains(n.name.as_str()) {
            let oc = cfg.effective_on_complete(&child.name);
            if !oc.is_empty() && oc != "merge" {
                out.push(Located::new(
                    "fanout_target",
                    format!("{at}.workflow"),
                    format!(
                        "{place}: {node} is needed by another node, so its workflow {} must have on_complete: merge (got {})",
                        quote(&child.name),
                        quote(oc)
                    ),
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_names() {
        assert!(valid_node_name("a.b-c_1"));
        assert!(!valid_node_name("-x"));
        assert!(!valid_node_name(""));
        assert!(!valid_node_name(&"a".repeat(65)));
    }

    fn workflows(steps: &str, extra: &str) -> Result<Vec<Workflow>, String> {
        let yaml = format!("workflows:\n  - name: w\n    steps:\n{steps}{extra}");
        let file: crate::file::ProjectFile = crate::yaml::decode_first(&yaml).unwrap().unwrap();
        crate::load::resolve_workflows(&file.workflows.unwrap(), Default::default(), &Default::default(), crate::Tier::Project, std::path::Path::new("")).map(|r| r.workflows)
    }

    fn check(steps: &str, extra: &str) -> Result<(), String> {
        let cfg = Config {
            workflows: workflows(steps, extra)?,
            ..Config::default()
        };
        check_targets(&cfg)
    }

    const CHILD: &str = "  - name: c\n    on_complete: merge\n    steps:\n      - {name: cs, prompt: x}\n";

    #[test]
    fn step_shapes() {
        let p = "      - {name: p, prompt: x}\n";
        let fan = |body: &str| check(&format!("{p}      - {{name: f, fanout: {{{body}}}}}\n"), CHILD);
        assert!(fan("from: p, workflow: c, merge: parent, require: any, retries: 1").is_ok());
        for (body, want) in [
            ("workflow: c", "fanout needs `from:`"),
            ("from: p", "fanout needs `workflow:`"),
            ("from: x, workflow: c", r#"fanout from references unknown step "x""#),
            ("from: p, workflow: c, require: 0", r#"fanout require "0" is invalid"#),
            ("from: p, workflow: c, retries: -1", "fanout retries must be >= 0 (got -1)"),
            ("from: p, workflow: c, merge: x", r#"fanout merge "x" is invalid (must be "parent" or "base")"#),
            ("from: p, workflow: nope", r#"workflow "w" step "f": fanout workflow "nope" is not defined"#),
            ("workflow: c, allow_empty: true, nodes: [{name: n, input: i}]", "fanout allow_empty cannot be set with `nodes:`"),
            ("workflow: c, nodes: [{name: a, input: x, needs: [b]}, {name: b, input: y, needs: [a]}]", "is on a needs cycle: a -> b -> a"),
            ("workflow: c, require: 3, nodes: [{name: a, input: x}]", "fanout require 3 exceeds the node count (1)"),
            (r#"workflow: c, nodes: [{name: a, input: "{{steps.b.output}}"}, {name: b, input: y}]"#, "input references {{steps.b.output}}, which is neither"),
            ("nodes: [{name: a, input: x}]", r#"fanout node "a" has no workflow"#),
        ] {
            let got = fan(body).unwrap_err();
            assert!(got.contains(want), "{body}: {got}");
        }
        let got = check(&format!("{p}      - {{name: f, parallel: {{branches: [{{name: b, prompt: x}}]}}, fanout: {{from: p, workflow: c}}}}\n"), CHILD).unwrap_err();
        assert!(got.contains(r#"step "f": fanout step cannot set parallel (a fanout runs no agent)"#), "{got}");
        let got = check(&format!("{p}      - {{name: f, fanout: {{workflow: c, nodes: [{{name: p, input: x}}]}}}}\n"), CHILD).unwrap_err();
        assert!(got.contains(r#"fanout node "p" duplicates another step name"#), "{got}");
        assert!(fan(r#"workflow: c, nodes: [{name: a, input: x}, {name: b, input: "{{steps.a.output}} {{steps.p}}", needs: [a]}]"#).is_ok());
    }

    #[test]
    fn refs() {
        assert_eq!(step_refs("x {{steps.a.output}} {{steps.b}} {{steps.}} {{steps.c d}}"), vec!["a.output", "b"]);
    }
}
