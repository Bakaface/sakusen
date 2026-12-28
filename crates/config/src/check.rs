//! Rules over one compiled workflow, checked at load and by `sakusen validate`:
//! loops and step shapes, parallel groups included.
//!
//! Each rule appends to one ordered list and the first entry is the error,
//! because only the first issue is reported. Fanout steps are checked in
//! [`crate::fanout_check`].

use crate::messages;
use crate::retry;
use crate::workflow::{Step, StepKind, Workflow};
use domain::duration;
use domain::text::quote;
use std::collections::BTreeMap;

/// Summarization strategies a step or branch may name.
const STRATEGIES: [&str; 4] = ["", "last_message", "summarize_chat", "none"];

/// Valid workflow `on_complete` values; empty inherits.
const ON_COMPLETE: [&str; 4] = ["", "commit", "merge", "none"];

/// The first problem in `w`, checked in this order: pins, loops, steps,
/// `on_complete`, notifications. A pin error names the workflow itself; the
/// others are wrapped as `workflow "<name>": <issue>`.
pub(crate) fn check_workflow(w: &Workflow) -> Result<(), String> {
    if let Some(issue) = crate::routines::pin_issue("workflow", &w.name, &w.pins) {
        return Err(issue);
    }
    match workflow_issues(w).into_iter().next() {
        None => Ok(()),
        Some(issue) => Err(messages::in_workflow(&w.name, &issue)),
    }
}

/// Every problem [`check_workflow`] finds after the pins, in its order and
/// without the workflow's name.
pub(crate) fn workflow_issues(w: &Workflow) -> Vec<String> {
    kinded_workflow_issues(w).into_iter().map(|issue| issue.message).collect()
}

/// One problem with its submitted-definition kind and location. `candidates`
/// feeds suggestions and never alters `message`, which stays the text normal
/// loading reports.
#[derive(Debug, Clone)]
pub(crate) struct Located {
    pub kind: &'static str,
    /// Dotted path with `[i]` list indexes; empty for the whole document.
    pub path: String,
    pub message: String,
    /// The offending value; empty when the problem has none.
    pub value: String,
    pub candidates: Vec<String>,
}

impl Located {
    pub(crate) fn new(kind: &'static str, path: impl Into<String>, message: String) -> Located {
        Located { kind, path: path.into(), message, value: String::new(), candidates: Vec::new() }
    }

    /// Records the offending value and what it could have been.
    pub(crate) fn suggest(mut self, value: &str, candidates: Vec<String>) -> Located {
        value.clone_into(&mut self.value);
        self.candidates = candidates.into_iter().filter(|c| !c.is_empty()).collect();
        self
    }
}

/// [`workflow_issues`], each with its submitted-definition kind and path.
pub(crate) fn kinded_workflow_issues(w: &Workflow) -> Vec<Located> {
    let mut issues = loop_issues(w);
    issues.extend(step_issues(w));
    if !ON_COMPLETE.contains(&w.on_complete.as_str()) {
        issues.push(
            Located::new("on_complete", "on_complete", messages::invalid_on_complete(&w.on_complete))
                .suggest(&w.on_complete, on_complete_values()),
        );
    }
    if let Some(issue) = w.notifications.as_ref().and_then(|n| n.issue(&w.all_step_names())) {
        issues.push(Located::new("notifications", "notifications", issue));
    }
    issues
}

/// The accepted `on_complete` values.
pub(crate) fn on_complete_values() -> Vec<String> {
    ON_COMPLETE.iter().filter(|v| !v.is_empty()).map(|v| (*v).to_owned()).collect()
}

fn names(steps: &[Step]) -> Vec<String> {
    steps.iter().map(|s| s.name.clone()).collect()
}

fn loop_issues(w: &Workflow) -> Vec<Located> {
    let mut index = BTreeMap::new();
    for (i, s) in w.steps.iter().enumerate() {
        index.insert(s.name.as_str(), i);
    }
    let mut owner = BTreeMap::new();
    let mut output_names = names(&w.steps);
    for s in &w.steps {
        if let Some(p) = &s.parallel {
            for b in &p.branches {
                owner.insert(b.name.as_str(), s.name.as_str());
                output_names.push(b.name.clone());
            }
        }
    }
    let known = |name: &str| index.contains_key(name) || owner.contains_key(name);

    let mut ranges: Vec<(usize, usize, &str)> = Vec::new();
    let mut out = Vec::new();
    for (i, step) in w.steps.iter().enumerate() {
        let Some(spec) = &step.loop_spec else { continue };
        if step.kind == StepKind::Fanout {
            continue;
        }
        let at = format!("steps[{i}].loop");
        let add = |out: &mut Vec<Located>, field: &str, message: String| {
            out.push(Located::new("loop", format!("{at}{field}"), message));
        };
        let name = quote(&step.name);
        let target = index.get(spec.goto.as_str()).copied();
        match target {
            Some(t) if t > i => add(
                &mut out,
                ".goto",
                format!(
                    "step {name}: loop goto must reference an earlier step or itself (got {} at index {t}, current at {i})",
                    quote(&spec.goto)
                ),
            ),
            Some(_) => {}
            None => match owner.get(spec.goto.as_str()) {
                Some(group) => add(
                    &mut out,
                    ".goto",
                    format!(
                        "step {name}: loop goto {} targets a branch of parallel group {}; target the group",
                        quote(&spec.goto),
                        quote(group)
                    ),
                ),
                None => out.push(
                    Located::new(
                        "loop",
                        format!("{at}.goto"),
                        format!("step {name}: loop goto references unknown step {}", quote(&spec.goto)),
                    )
                    .suggest(&spec.goto, names(w.steps.get(..=i).unwrap_or_default())),
                ),
            },
        }
        let range = target.filter(|t| *t <= i);
        if let Some(t) = range {
            for s in w.steps.iter().take(i.saturating_add(1)).skip(t) {
                if s.kind == StepKind::Fanout {
                    add(
                        &mut out,
                        ".goto",
                        format!(
                            "step {name}: loop range contains fanout step {} (a fanout cannot sit inside a loop)",
                            quote(&s.name)
                        ),
                    );
                }
            }
        }
        if spec.max_iterations < 1 {
            add(&mut out, ".max_iterations", format!("step {name}: loop max_iterations must be >= 1"));
        }
        match spec.on_max_iterations.as_str() {
            "" | "continue" => {}
            "fail" => {
                if spec.exit_condition.is_none() {
                    add(
                        &mut out,
                        ".on_max_iterations",
                        format!("step {name}: loop on_max_iterations \"fail\" requires an exit_condition"),
                    );
                }
            }
            other => out.push(
                Located::new(
                    "loop",
                    format!("{at}.on_max_iterations"),
                    format!(
                        "step {name}: loop on_max_iterations must be \"fail\" or \"continue\" (got {})",
                        quote(other)
                    ),
                )
                .suggest(other, vec!["continue".to_owned(), "fail".to_owned()]),
            ),
        }
        if step.human {
            out.push(Located::new(
                "loop",
                format!("steps[{i}].human"),
                format!("step {name}: loop steps cannot have human: true"),
            ));
        }
        if let Some(ec) = &spec.exit_condition {
            let unknown = |out: &mut Vec<Located>, field: &str, reference: &str| {
                out.push(
                    Located::new(
                        "loop",
                        format!("{at}.exit_condition.{field}"),
                        format!("step {name}: exit_condition {field} references unknown step {}", quote(reference)),
                    )
                    .suggest(reference, output_names.clone()),
                );
            };
            if !ec.step_output_empty.is_empty() && !known(&ec.step_output_empty) {
                unknown(&mut out, "step_output_empty", &ec.step_output_empty);
            }
            if !ec.step_output_contains.is_empty() {
                if !known(&ec.step_output_contains) {
                    unknown(&mut out, "step_output_contains", &ec.step_output_contains);
                }
                if ec.marker.trim().is_empty() {
                    add(
                        &mut out,
                        ".exit_condition.marker",
                        format!("step {name}: exit_condition step_output_contains requires a non-empty marker"),
                    );
                }
            }
            if !ec.marker.is_empty() && ec.step_output_contains.is_empty() {
                add(
                    &mut out,
                    ".exit_condition.marker",
                    format!("step {name}: exit_condition marker requires step_output_contains"),
                );
            }
            if !ec.command.is_empty() && ec.command.trim().is_empty() {
                add(&mut out, ".exit_condition.command", format!("step {name}: exit_condition command must not be blank"));
            }
            if ec.command.is_empty() {
                if !ec.stdin_from.is_empty() {
                    add(
                        &mut out,
                        ".exit_condition.stdin_from",
                        format!("step {name}: exit_condition stdin_from requires command"),
                    );
                }
                if !ec.timeout.is_empty() {
                    add(&mut out, ".exit_condition.timeout", format!("step {name}: exit_condition timeout requires command"));
                }
            }
            if !ec.stdin_from.is_empty() && !known(&ec.stdin_from) {
                unknown(&mut out, "stdin_from", &ec.stdin_from);
            }
            if !ec.timeout.is_empty() {
                match duration::parse(&ec.timeout) {
                    Err(e) => add(
                        &mut out,
                        ".exit_condition.timeout",
                        format!("step {name}: exit_condition timeout {}: {e}", quote(&ec.timeout)),
                    ),
                    Ok(d) if d.positive().is_none() => add(
                        &mut out,
                        ".exit_condition.timeout",
                        format!("step {name}: exit_condition timeout {} must be > 0", quote(&ec.timeout)),
                    ),
                    Ok(_) => {}
                }
            }
            if ec.step_output_empty.is_empty() && ec.step_output_contains.is_empty() && ec.command.is_empty() {
                add(
                    &mut out,
                    ".exit_condition",
                    format!(
                        "step {name}: exit_condition must set step_output_empty, step_output_contains or command"
                    ),
                );
            }
        }
        let Some(from) = range else { continue };
        for &(efrom, eto, ename) in &ranges {
            let overlaps = (from > efrom && from < eto)
                || (i > efrom && i < eto)
                || (efrom > from && efrom < i)
                || (efrom == eto && eto >= from);
            if overlaps {
                add(
                    &mut out,
                    ".goto",
                    format!(
                        "step {name}: loop range [{from}..{i}] overlaps with step {} range [{efrom}..{eto}]",
                        quote(ename)
                    ),
                );
                break;
            }
        }
        ranges.push((from, i, step.name.as_str()));
    }
    out
}

/// Every message of `messages` as an issue of `kind` at `path`.
fn at(kind: &'static str, path: &str, messages: Vec<String>) -> Vec<Located> {
    messages.into_iter().map(|m| Located::new(kind, path, m)).collect()
}

/// Claims `name` in the one step namespace; `what` names it when blank.
fn claim(seen: &mut std::collections::BTreeSet<String>, out: &mut Vec<Located>, name: &str, what: String, path: &str) {
    let path = format!("{path}.name");
    if name.is_empty() {
        out.push(Located::new("step", path, format!("{what} is missing a name")));
    } else if name.contains('/') {
        out.push(Located::new("step", path, messages::step_name_slash(name)));
    } else if !seen.insert(name.to_owned()) {
        out.push(Located::new(
            "step",
            path,
            format!("duplicate step name {} (steps and parallel branches share one namespace)", quote(name)),
        ));
    }
}

pub(crate) fn strategy_names() -> Vec<String> {
    STRATEGIES.iter().filter(|v| !v.is_empty()).map(|v| (*v).to_owned()).collect()
}

fn step_issues(w: &Workflow) -> Vec<Located> {
    let mut out: Vec<Located> = at("retry", "retry", retry::field_issues(w.retry.as_ref(), ""));
    out.extend(idle_timeout_issues(w));
    out.extend(timeout_issues(w));
    let mut seen = std::collections::BTreeSet::new();
    // Steps, branches and fanout nodes share one namespace.
    let taken: std::collections::BTreeSet<&str> = w
        .steps
        .iter()
        .flat_map(|s| {
            std::iter::once(s.name.as_str())
                .chain(s.parallel.iter().flat_map(|p| &p.branches).map(|b| b.name.as_str()))
        })
        .collect();
    for (i, step) in w.steps.iter().enumerate() {
        let path = format!("steps[{i}]");
        claim(&mut seen, &mut out, &step.name, format!("step {i}"), &path);
        out.extend(at(
            "retry",
            &format!("{path}.retry"),
            retry::field_issues(step.retry.as_ref(), &format!("step {}: ", quote(&step.name))),
        ));
        if let Some(f) = step.fanout.as_ref().filter(|_| step.kind == StepKind::Fanout) {
            out.extend(at("step", &format!("{path}.fanout"), crate::fanout_check::step_issues(w, i, step, f)));
            for (j, n) in f.nodes.iter().enumerate().filter(|(_, n)| !n.name.is_empty()) {
                if taken.contains(n.name.as_str()) || seen.contains(&n.name) {
                    out.push(Located::new(
                        "step",
                        format!("{path}.fanout.nodes[{j}].name"),
                        format!(
                            "step {}: fanout node {} duplicates another step name (steps, parallel branches and fanout nodes share one namespace)",
                            quote(&step.name),
                            quote(&n.name)
                        ),
                    ));
                }
                seen.insert(n.name.clone());
            }
            continue;
        }
        if let Some(p) = &step.parallel {
            out.extend(at("step", &path, group_issues(step)));
            for (j, b) in p.branches.iter().enumerate() {
                let branch_path = format!("{path}.parallel.branches[{j}]");
                claim(&mut seen, &mut out, &b.name, format!("step {}: branch {j}", quote(&step.name)), &branch_path);
                out.extend(at(
                    "retry",
                    &format!("{branch_path}.retry"),
                    retry::field_issues(b.retry.as_ref(), &format!("step {}: ", quote(&b.name))),
                ));
            }
            if p.is_isolated() && w.pins.worktree == Some(false) {
                out.push(Located::new(
                    "step",
                    format!("{path}.parallel.isolation"),
                    format!(
                        "parallel group {} sets isolation: worktree but the workflow pins worktree: false",
                        quote(&step.name)
                    ),
                ));
            }
            continue;
        }
        let name = quote(&step.name);
        if !STRATEGIES.contains(&step.summarization_strategy.as_str()) {
            out.push(
                Located::new(
                    "step",
                    format!("{path}.summarization_strategy"),
                    format!(
                        "step {name}: invalid summarization_strategy {} (must be \"last_message\", \"summarize_chat\", or \"none\")",
                        quote(&step.summarization_strategy)
                    ),
                )
                .suggest(&step.summarization_strategy, strategy_names()),
            );
        }
        match step.advance.as_str() {
            "" | "auto" | "explicit" => {}
            other => out.push(
                Located::new(
                    "step",
                    format!("{path}.advance"),
                    format!("step {name}: invalid advance {} (must be \"auto\" or \"explicit\")", quote(other)),
                )
                .suggest(other, vec!["auto".to_owned(), "explicit".to_owned()]),
            ),
        }
        if step.advance == "explicit" && step.human {
            out.push(Located::new(
                "step",
                format!("{path}.advance"),
                format!(
                    "step {name}: advance: explicit cannot be combined with human: true (a human step never auto-advances)"
                ),
            ));
        }
    }
    out
}

/// The workflow's, steps' and branches' own `idle_timeout` values.
fn idle_timeout_issues(w: &Workflow) -> Vec<Located> {
    let mut out = Vec::new();
    let mut check = |where_: String, path: String, value: &str| {
        if value.is_empty() {
            return;
        }
        if let Err(e) = retry::parse_idle_timeout(value) {
            let message = if where_.is_empty() { e } else { format!("{where_}: {e}") };
            out.push(Located::new("step", path, message));
        }
    };
    check(String::new(), "idle_timeout".to_owned(), &w.idle_timeout);
    for (i, step) in w.steps.iter().enumerate() {
        check(format!("step {}", quote(&step.name)), format!("steps[{i}].idle_timeout"), &step.idle_timeout);
        for (j, b) in step.parallel.iter().flat_map(|p| &p.branches).enumerate() {
            check(
                format!("step {} branch {}", quote(&step.name), quote(&b.name)),
                format!("steps[{i}].parallel.branches[{j}].idle_timeout"),
                &b.idle_timeout,
            );
        }
    }
    out
}

/// A step's or branch's wall-clock `timeout` that does not parse.
fn timeout_issues(w: &Workflow) -> Vec<Located> {
    let mut out = Vec::new();
    let mut check = |where_: String, path: String, value: &str| {
        if !value.trim().is_empty() && duration::parse(value.trim()).is_err() {
            out.push(Located::new("step", path, format!("{where_}: invalid timeout {}", quote(value))));
        }
    };
    for (i, step) in w.steps.iter().enumerate() {
        check(format!("step {}", quote(&step.name)), format!("steps[{i}].timeout"), &step.timeout);
        for (j, b) in step.parallel.iter().flat_map(|p| &p.branches).enumerate() {
            check(
                format!("step {} branch {}", quote(&step.name), quote(&b.name)),
                format!("steps[{i}].parallel.branches[{j}].timeout"),
                &b.timeout,
            );
        }
    }
    out
}

/// A group and its branches.
fn group_issues(step: &Step) -> Vec<String> {
    let mut out = Vec::new();
    let Some(p) = &step.parallel else { return out };
    let name = quote(&step.name);
    let banned = [
        (!step.prompt.is_empty(), "prompt"),
        (step.loop_spec.is_some(), "loop"),
        (step.human, "human"),
        (!step.advance.is_empty(), "advance"),
        (!step.summarization_strategy.is_empty(), "summarization_strategy"),
        (!step.summarization_prompt.is_empty(), "summarization_prompt"),
        (step.require_output, "require_output"),
    ];
    for (set, field) in banned {
        if set {
            out.push(format!(
                "step {name}: a parallel group cannot set {field} (it belongs on a branch)"
            ));
        }
    }
    let count = p.branches.len();
    if count == 0 {
        out.push(format!("step {name}: parallel.branches must have at least one branch"));
    }
    if !(["", "all", "any"].contains(&p.require.as_str()) || count == 0) {
        match p.require.parse::<i64>() {
            Err(_) => out.push(format!(
                "step {name}: invalid parallel.require {} (must be \"all\", \"any\", or an integer 1..{count})",
                quote(&p.require)
            )),
            Ok(n) if n < 1 || usize::try_from(n).is_ok_and(|n| n > count) => out.push(format!(
                "step {name}: parallel.require {n} is out of range (must be 1..{count}, the branch count)"
            )),
            Ok(_) => {}
        }
    }
    if !["", "shared", "worktree"].contains(&p.isolation.as_str()) {
        out.push(format!(
            "step {name}: invalid parallel.isolation {} (must be \"shared\" or \"worktree\")",
            quote(&p.isolation)
        ));
    }
    for b in &p.branches {
        let branch = quote(&b.name);
        if b.kind == StepKind::Reference {
            out.push(format!(
                "step {name}: branch {branch} must be an inline mapping, not a step reference"
            ));
        }
        if b.parallel.is_some() {
            out.push(format!(
                "step {name}: branch {branch} cannot itself be a parallel group (no nesting)"
            ));
        }
        if b.loop_spec.is_some() {
            out.push(format!("step {name}: branch {branch} cannot have a loop"));
        }
        if b.human {
            out.push(format!("step {name}: branch {branch} cannot have human: true"));
        }
        if !b.advance.is_empty() {
            out.push(format!("step {name}: branch {branch} cannot set advance"));
        }
        if !STRATEGIES.contains(&b.summarization_strategy.as_str()) {
            out.push(format!(
                "step {name}: branch {branch}: invalid summarization_strategy {} (must be \"last_message\", \"summarize_chat\", or \"none\")",
                quote(&b.summarization_strategy)
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::file::ProjectFile;
    use crate::load::resolve_workflows;
    use crate::yaml::decode_first;

    fn check(steps: &str) -> Result<(), String> {
        let yaml = format!("workflows:\n  - name: w\n    steps:\n{steps}");
        let file: ProjectFile = decode_first(&yaml).unwrap().unwrap();
        resolve_workflows(&file.workflows.unwrap(), Default::default(), &Default::default(), crate::Tier::Project, std::path::Path::new("")).map(|_| ())
    }

    #[test]
    fn loops() {
        assert!(check("      - {name: s, prompt: x, loop: {goto: s, max_iterations: 1}}\n").is_ok());
        assert_eq!(
            check("      - {name: s, prompt: x, loop: {goto: s}}\n").unwrap_err(),
            r#"workflow "w": step "s": loop max_iterations must be >= 1"#
        );
        assert_eq!(
            check("      - {name: a, prompt: x}\n      - {name: b, prompt: x}\n      - {name: c, prompt: x, loop: {goto: a, max_iterations: 1}}\n      - {name: d, prompt: x, loop: {goto: b, max_iterations: 1}}\n").unwrap_err(),
            r#"workflow "w": step "d": loop range [1..3] overlaps with step "c" range [0..2]"#
        );
        assert_eq!(
            check("      - {name: s, prompt: x, loop: {goto: s, max_iterations: 1, exit_condition: {step_output_empty: s, marker: M}}}\n").unwrap_err(),
            r#"workflow "w": step "s": exit_condition marker requires step_output_contains"#
        );
    }

    #[test]
    fn groups() {
        let group = |body: &str| check(&format!("      - {{name: g, parallel: {{{body}}}}}\n"));
        assert!(group("require: 2, branches: [{name: a, prompt: x}, {name: b, prompt: x}]").is_ok());
        assert_eq!(
            group("require: 3, branches: [{name: a, prompt: x}]").unwrap_err(),
            r#"workflow "w": step "g": parallel.require 3 is out of range (must be 1..1, the branch count)"#
        );
        assert_eq!(
            group("branches: [nope]").unwrap_err(),
            r#"workflow "w": step "g": branch "nope" must be an inline mapping, not a step reference"#
        );
        assert_eq!(
            check("      - {name: a, prompt: x}\n      - {name: g, parallel: {branches: [{name: a, prompt: x}]}}\n").unwrap_err(),
            r#"workflow "w": duplicate step name "a" (steps and parallel branches share one namespace)"#
        );
    }

    fn check_workflow(keys: &str) -> Result<(), String> {
        let yaml = format!("workflows:\n  - name: w\n{keys}    steps:\n      - {{name: s, prompt: x}}\n");
        let file: ProjectFile = decode_first(&yaml).unwrap().unwrap();
        resolve_workflows(&file.workflows.unwrap(), Default::default(), &Default::default(), crate::Tier::Project, std::path::Path::new("")).map(|_| ())
    }

    #[test]
    fn workflow_keys_in_order() {
        assert!(check_workflow("    on_complete: merge\n").is_ok());
        // Pins come first and name the workflow themselves.
        assert_eq!(
            check_workflow("    branch: a\n    checkout: b\n    on_complete: bogus\n").unwrap_err(),
            r#"workflow "w": cannot set both branch and checkout"#
        );
        assert_eq!(
            check_workflow("    worktree: false\n    target: main\n").unwrap_err(),
            r#"workflow "w": branch/checkout/target cannot be set when worktree: false"#
        );
        assert_eq!(
            check_workflow("    workdir: a/../../out\n").unwrap_err(),
            r#"workflow "w": workdir "a/../../out" must be a relative path inside the checkout"#
        );
        assert_eq!(
            check_workflow("    on_complete: push\n    notifications: {notify_if: {step_output_nonempty: ghost}}\n").unwrap_err(),
            r#"workflow "w": on_complete: invalid value "push" (must be "commit", "merge", or "none")"#
        );
        assert_eq!(
            check_workflow("    notifications: {notify_if: {step_output_nonempty: ghost}}\n").unwrap_err(),
            r#"workflow "w": notifications.notify_if: step "ghost" does not exist"#
        );
    }

    #[test]
    fn malformed_step_timeout() {
        assert!(check("      - {name: s, prompt: x, timeout: 90m}\n").is_ok());
        assert_eq!(
            check("      - {name: s, prompt: x, timeout: soon}\n").unwrap_err(),
            r#"workflow "w": step "s": invalid timeout "soon""#
        );
    }

    #[test]
    fn removed_keys() {
        let err = |yaml: &str| decode_first::<ProjectFile>(yaml).unwrap_err().to_string();
        assert!(err("workflows:\n  - name: w\n    tmux: true\n").contains("workflow field `tmux` was removed"));
        assert!(err("workflows:\n  - name: w\n    steps:\n      - {name: s, print: true}\n")
            .contains("step field `print` was removed"));
        assert!(
            err("workflows:\n  - name: w\n    steps:\n      - {name: s, allowed_summarization_models: [a]}\n")
                .contains("step field `allowed_summarization_models` was removed")
        );
        assert!(err("workflows:\n  - name: w\n    steps:\n      - {name: s, require_context: true}\n")
            .contains("step field `require_context` was removed: use `require_output`"));
    }

    #[test]
    fn slash_in_step_name() {
        assert_eq!(
            check("      - {name: a/b, prompt: x}\n").unwrap_err(),
            r#"workflow "w": step name "a/b" must not contain "/" (step names become file names)"#
        );
        assert_eq!(
            check("      - {name: g, parallel: {branches: [{name: x/y, prompt: x}]}}\n").unwrap_err(),
            r#"workflow "w": step name "x/y" must not contain "/" (step names become file names)"#
        );
    }
}
