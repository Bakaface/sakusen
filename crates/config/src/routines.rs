//! `routines:` checks: routines bind existing workflows, so their workflow
//! references, effective pins and `after:` chains are checked once every
//! workflow tier is assembled.

use crate::file::RoutineBody;
use crate::workflow::{Pins, Workflow};
use crate::Config;
use domain::text::quote;
use std::collections::{BTreeMap, BTreeSet};

/// The keys that define a workflow, rejected on a binding.
const DEFINITION_KEYS: [&str; 4] = ["steps", "agent", "summarizer_prompt", "exclusive_workdir"];

/// The decode-time checks of one entry: workflow-definition keys, then the
/// removed mode keys.
pub(crate) fn validate_entry(r: &RoutineBody) -> Result<(), String> {
    let written = [r.steps, r.agent, r.summarizer_prompt, r.exclusive_workdir];
    if let Some((key, _)) = DEFINITION_KEYS.iter().zip(written).find(|(_, set)| *set) {
        return Err(format!(
            "routine field `{key}` is not allowed: routines are bindings — define steps under `workflows:` and reference them with `workflow:`"
        ));
    }
    if r.tmux {
        return Err(crate::messages::removed_mode_field("routine", "tmux"));
    }
    if r.print {
        return Err(crate::messages::removed_mode_field("routine", "print"));
    }
    Ok(())
}

/// The routine's pins over the workflow's: per key, except `branch` and
/// `checkout`, which override as a pair.
pub fn effective_pins(r: &RoutineBody, wf: &Workflow) -> Pins {
    let pick = |own: &str, inherited: &str| if own.is_empty() { inherited.to_owned() } else { own.to_owned() };
    let pair = r.branch.is_empty() && r.checkout.is_empty();
    Pins {
        input: pick(&r.input, &wf.pins.input),
        worktree: r.worktree.or(wf.pins.worktree),
        branch: if pair { wf.pins.branch.clone() } else { r.branch.clone() },
        checkout: if pair { wf.pins.checkout.clone() } else { r.checkout.clone() },
        target: pick(&r.target, &wf.pins.target),
        workdir: pick(&r.workdir, &wf.pins.workdir),
    }
}

/// Whether running the routine needs an input argument: no effective input
/// and the workflow references `{{task.input}}`.
pub fn requires_input(r: &RoutineBody, wf: &Workflow) -> bool {
    effective_pins(r, wf).input.is_empty() && wf.task_input_ref().is_some()
}

/// Whether `workdir` is a relative path that stays inside the checkout once
/// its `.` and `..` segments are resolved; empty is the checkout itself.
pub fn workdir_is_local(workdir: &str) -> bool {
    if workdir.is_empty() || workdir.starts_with('/') {
        return workdir.is_empty();
    }
    let mut depth: usize = 0;
    for part in workdir.split('/') {
        match part {
            "" | "." => {}
            ".." => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            _ => depth = depth.saturating_add(1),
        }
    }
    true
}

/// The pin consistency rules, `kind` being
/// `workflow` or `routine`.
pub fn pin_issue(kind: &str, name: &str, pins: &Pins) -> Option<String> {
    pin_issue_at(kind, name, pins).map(|(_, message)| message)
}

/// [`pin_issue`] with the key the problem sits at.
pub(crate) fn pin_issue_at(kind: &str, name: &str, pins: &Pins) -> Option<(&'static str, String)> {
    if !workdir_is_local(&pins.workdir) {
        return Some((
            "workdir",
            format!(
                "{kind} {}: workdir {} must be a relative path inside the checkout",
                quote(name),
                quote(&pins.workdir)
            ),
        ));
    }
    if !pins.branch.is_empty() && !pins.checkout.is_empty() {
        return Some(("checkout", format!("{kind} {}: cannot set both branch and checkout", quote(name))));
    }
    if pins.worktree == Some(false) {
        let set = [("branch", &pins.branch), ("checkout", &pins.checkout), ("target", &pins.target)];
        if let Some((key, _)) = set.iter().find(|(_, v)| !v.is_empty()) {
            return Some((
                key,
                format!("{kind} {}: branch/checkout/target cannot be set when worktree: false", quote(name)),
            ));
        }
    }
    None
}

fn is_kebab(name: &str) -> bool {
    name.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Every routine against the merged configuration, in the order below; the
/// first failure is the error.
pub(crate) fn validate(cfg: &Config) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for (i, r) in cfg.routines.iter().enumerate() {
        let name = quote(&r.name);
        if r.name.is_empty() {
            return Err(format!("routines: entry {i} is missing a name"));
        }
        if !is_kebab(&r.name) {
            return Err(format!("routines: invalid name {name} (must be kebab-case)"));
        }
        if !seen.insert(r.name.as_str()) {
            return Err(format!("routines: duplicate name {name}"));
        }
        if r.workflow.is_empty() {
            return Err(format!(
                "routine {name}: `workflow` is required (routines are bindings: define steps under `workflows:`)"
            ));
        }
        let Some(wf) = cfg.workflows.iter().find(|w| w.name == r.workflow) else {
            return Err(format!("routine {name}: referenced workflow {} does not exist", quote(&r.workflow)));
        };
        if !r.cadence.is_empty() && !r.after.is_empty() {
            return Err(format!("routine {name}: cadence and after are mutually exclusive"));
        }
        if !r.cadence.is_empty() {
            let checked = crate::cadence::parse(&r.cadence).and_then(|c| {
                // A cron that can never match would otherwise fire on every
                // pass. The five-year search window always spans a leap day.
                c.next_after(jiff::Timestamp::now())
                    .map(|_| ())
                    .ok_or_else(|| "the expression never fires".to_owned())
            });
            if let Err(e) = checked {
                return Err(format!("routine {name}: invalid cadence {}: {e}", quote(&r.cadence)));
            }
        }
        if !r.priority.is_empty() && !["low", "medium", "high", "urgent"].contains(&r.priority.as_str()) {
            return Err(format!(
                "routine {name}: invalid priority {} (must be \"low\", \"medium\", \"high\", or \"urgent\")",
                quote(&r.priority)
            ));
        }
        let pins = effective_pins(r, wf);
        if let Some(issue) = pin_issue("routine", &r.name, &pins) {
            return Err(issue);
        }
        if pins.worktree == Some(false)
            && let Some(group) = wf.isolated_group()
        {
            return Err(format!(
                "routine {name}: workflow {} parallel group {} sets isolation: worktree but the routine pins worktree: false",
                quote(&r.workflow),
                quote(group)
            ));
        }
        if let Some(issue) = r.notifications.as_ref().and_then(|n| n.issue(&wf.all_step_names())) {
            return Err(format!("routine {name}: {issue}"));
        }
        let triggered = !r.cadence.is_empty() || !r.after.is_empty();
        if triggered
            && pins.input.is_empty()
            && let Some(location) = wf.task_input_ref()
        {
            let trigger = if r.after.is_empty() { "a cadence" } else { "an after trigger" };
            return Err(format!(
                "routine {name}: {location} references {{{{task.input}}}} but no input is set and the routine has {trigger}"
            ));
        }
    }
    validate_after(&cfg.routines)
}

/// `after:` names another routine and chains never loop.
fn validate_after(routines: &[RoutineBody]) -> Result<(), String> {
    let after: BTreeMap<&str, &str> = routines.iter().map(|r| (r.name.as_str(), r.after.as_str())).collect();
    for r in routines.iter().filter(|r| !r.after.is_empty()) {
        let name = quote(&r.name);
        if r.after == r.name {
            return Err(format!("routine {name}: after must name another routine, not itself"));
        }
        if !after.contains_key(r.after.as_str()) {
            return Err(format!("routine {name}: after references unknown routine {}", quote(&r.after)));
        }
        let mut visited = BTreeSet::from([r.name.as_str()]);
        let mut cur = r.after.as_str();
        while !cur.is_empty() {
            if !visited.insert(cur) {
                return Err(format!("routine {name}: after chain forms a cycle through {}", quote(cur)));
            }
            cur = after.get(cur).copied().unwrap_or_default();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workdir_locality() {
        for ok in ["", "sub", "a/../b", "./x", "a/b/"] {
            assert!(workdir_is_local(ok), "{ok}");
        }
        for bad in ["../out", "/abs", "a/../../b", ".."] {
            assert!(!workdir_is_local(bad), "{bad}");
        }
    }

    #[test]
    fn pins_merge_branch_and_checkout_as_a_pair() {
        let mut wf = Workflow::builtin();
        wf.pins.branch = "wb".into();
        wf.pins.target = "wt".into();
        let r = RoutineBody { checkout: "c".into(), ..RoutineBody::default() };
        let p = effective_pins(&r, &wf);
        assert_eq!((p.branch.as_str(), p.checkout.as_str(), p.target.as_str()), ("", "c", "wt"));
    }

    #[test]
    fn after_cycle() {
        let r = |name: &str, after: &str| RoutineBody { name: name.into(), after: after.into(), ..RoutineBody::default() };
        assert_eq!(
            validate_after(&[r("a", "b"), r("b", "a")]),
            Err("routine \"a\": after chain forms a cycle through \"a\"".to_owned())
        );
        assert_eq!(validate_after(&[r("a", "b"), r("b", "")]), Ok(()));
    }
}
