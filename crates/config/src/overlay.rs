//! Project overlays of global workflows: a project workflow that sets
//! `overlay:` is its delta on the same-named global workflow.

use crate::file::{OverlayBody, OverlayValue, StepBody, WorkflowBody};
use crate::messages;
use crate::pool::Pool;
use crate::workflow::{Step, Workflow, compile_inline_step};
use std::collections::BTreeSet;

/// Compiles `body` named `name` over its global base when it sets `overlay:`;
/// `None` when it does not, so it compiles as before. Validation warnings about
/// `based_on` go to `warnings`.
pub(crate) fn resolve(
    name: &str,
    body: &WorkflowBody,
    global_pool: &Pool,
    warnings: &mut Vec<String>,
) -> Result<Option<Workflow>, String> {
    let Some(value) = &body.overlay else {
        return Ok(None);
    };
    let overlay = match value {
        OverlayValue::NotMapping => return Err(messages::overlay_not_mapping(name)),
        OverlayValue::UnknownKey(key) => return Err(messages::overlay_unknown_key(name, key)),
        OverlayValue::Mapping(overlay) => overlay,
    };
    if body.steps.is_some() {
        return Err(messages::overlay_with_steps(name));
    }
    let base = global_pool
        .get(name)
        .ok_or_else(|| messages::overlay_no_base(name))?;
    let mut wf = Workflow::compile(name.to_owned(), body);
    wf.inherit(base, body);
    wf.steps = steps(name, &base.steps, overlay)?;
    warnings.extend(based_on_warnings(name, &base.steps, overlay));
    Ok(Some(wf))
}

/// The base's current steps with the removals, patches and inserts applied;
/// steps the overlay does not name keep their base position.
fn steps(name: &str, base: &[Step], overlay: &OverlayBody) -> Result<Vec<Step>, String> {
    let in_base = |step: &str| base.iter().any(|s| s.name == step);
    for (step, patch) in &overlay.patch {
        if !in_base(step) {
            return Err(messages::overlay_patch_unknown(name, step));
        }
        if patch.name.is_some() {
            return Err(messages::overlay_patch_name(name, step));
        }
        if patch.prompt.is_some() && patch.prompt_append.is_some() {
            return Err(messages::overlay_patch_prompt_and_append(name, step));
        }
    }
    for step in &overlay.remove {
        if !in_base(step) {
            return Err(messages::overlay_remove_unknown(name, step));
        }
        if overlay.patch.iter().any(|(p, _)| p == step) {
            return Err(messages::overlay_patch_and_remove(name, step));
        }
    }
    let removed = |step: &str| overlay.remove.iter().any(|r| r == step);
    let mut inserted = BTreeSet::new();
    let mut placed = Vec::with_capacity(overlay.insert.len());
    for entry in &overlay.insert {
        let body = entry.step.clone().unwrap_or_default();
        let step = match body.name.as_deref() {
            None | Some("") => return Err(messages::overlay_insert_missing_name(name)),
            Some(step) => step.to_owned(),
        };
        let (anchor, after) = match (&entry.after, &entry.before) {
            (Some(anchor), None) => (anchor, true),
            (None, Some(anchor)) => (anchor, false),
            _ => return Err(messages::overlay_insert_anchor_count(name, &step)),
        };
        if in_base(&step) {
            return Err(messages::overlay_insert_base_name(name, &step));
        }
        if !inserted.insert(step.clone()) {
            return Err(messages::overlay_insert_twice(name, &step));
        }
        if !in_base(anchor) || removed(anchor) {
            return Err(messages::overlay_insert_bad_anchor(name, &step, anchor));
        }
        placed.push((anchor.as_str(), after, compile_inline_step(&body)));
    }
    let mut out = Vec::with_capacity(base.len().saturating_add(placed.len()));
    for step in base.iter().filter(|s| !removed(&s.name)) {
        let at = |after: bool| {
            placed
                .iter()
                .filter(move |(anchor, a, _)| *anchor == step.name && *a == after)
                .map(|(_, _, s)| s.clone())
        };
        out.extend(at(false));
        let mut kept = step.clone();
        if let Some((_, patch)) = overlay.patch.iter().find(|(p, _)| *p == step.name) {
            kept.patch(patch);
        }
        out.push(kept);
        out.extend(at(true));
    }
    Ok(out)
}

/// One warning per patched step whose `based_on` is missing or no longer the
/// base step's fingerprint; an append-only patch does not depend on the base
/// wording and gets none.
fn based_on_warnings(name: &str, base: &[Step], overlay: &OverlayBody) -> Vec<String> {
    overlay
        .patch
        .iter()
        .filter_map(|(step, patch)| {
            if append_only(patch) {
                return None;
            }
            let current = fingerprint(base.iter().find(|s| s.name == *step)?);
            match patch.based_on.as_deref() {
                None | Some("") => Some(messages::overlay_no_based_on(name, step, &current)),
                Some(old) if old != current => Some(messages::overlay_stale_based_on(name, step, old, &current)),
                Some(_) => None,
            }
        })
        .collect()
}

/// Whether `patch` sets `prompt_append` and no other step field but `based_on`.
fn append_only(patch: &StepBody) -> bool {
    patch.prompt_append.is_some()
        && StepBody {
            prompt_append: None,
            based_on: None,
            ..patch.clone()
        } == StepBody::default()
}

/// A base step's fingerprint: 12 lowercase hex characters of a 64-bit
/// FNV-1a hash over the step's stored JSON form, whose object keys are
/// sorted, so equal definitions give equal fingerprints.
pub(crate) fn fingerprint(step: &Step) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let text = serde_json::to_string(step).unwrap_or_default();
    let hash = text
        .bytes()
        .fold(OFFSET, |h, b| (h ^ u64::from(b)).wrapping_mul(PRIME));
    let hex = format!("{hash:016x}");
    hex.chars().take(12).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::ProjectFile;
    use crate::yaml::decode_first;

    fn base() -> Pool {
        let file: ProjectFile = decode_first(
            "workflows:\n  - name: flow\n    description: d\n    steps:\n      - name: one\n        prompt: p1\n      - name: two\n        prompt: p2\n        timeout: 45m\n      - name: three\n",
        )
        .ok()
        .flatten()
        .unwrap_or_default();
        let wfs = crate::load::resolve_workflows(&file.workflows.unwrap_or_default(), Default::default(), &Pool::new())
            .map(|r| r.workflows)
            .unwrap_or_default();
        wfs.into_iter().map(|w| (w.name.clone(), w)).collect()
    }

    fn overlay(yaml: &str) -> Result<(Workflow, Vec<String>), String> {
        let file: ProjectFile = decode_first(&format!("workflows:\n  - name: flow\n{yaml}"))
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let Some(crate::file::WorkflowEntry::Inline(body)) = file.workflows.unwrap_or_default().into_iter().next()
        else {
            return Err("no inline entry".into());
        };
        let mut warnings = Vec::new();
        let wf = resolve("flow", &body, &base(), &mut warnings)?.ok_or("no overlay")?;
        Ok((wf, warnings))
    }

    fn names(wf: &Workflow) -> Vec<&str> {
        wf.steps.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn applies_patch_remove_and_insert() {
        let (wf, warnings) = overlay(
            "    overlay:\n      patch:\n        two:\n          prompt: x\n      insert:\n        - before: two\n          step:\n            name: a\n        - after: one\n          step:\n            name: b\n",
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(names(&wf), ["one", "b", "a", "two", "three"]);
        assert_eq!(wf.description, "d");
        assert_eq!(wf.steps[3].prompt, "x");
        assert_eq!(warnings.len(), 1);
        let (wf, _) = overlay("    overlay:\n      remove: [one]\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(names(&wf), ["two", "three"]);
    }

    #[test]
    fn malformed_values_are_named() {
        assert_eq!(overlay("    overlay: [x]\n").err().as_deref(), Some(messages::overlay_not_mapping("flow").as_str()));
        assert_eq!(
            overlay("    overlay:\n      bad: 1\n").err().as_deref(),
            Some(messages::overlay_unknown_key("flow", "bad").as_str())
        );
    }

    #[test]
    fn fingerprints_follow_the_definition() {
        let pool = base();
        let steps = &pool["flow"].steps;
        assert_eq!(fingerprint(&steps[0]), fingerprint(&steps[0].clone()));
        assert_ne!(fingerprint(&steps[0]), fingerprint(&steps[1]));
        assert_eq!(fingerprint(&steps[0]).len(), 12);
    }

    #[test]
    fn prompt_append_extends_the_base_prompt() {
        let (wf, _) = overlay("    overlay:\n      patch:\n        two:\n          prompt_append: x\n")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(wf.steps[0].prompt, "p1");
        assert_eq!(wf.steps[1].prompt, "p2\n\nx");
        assert_eq!(wf.steps[1].timeout, "45m");
    }

    #[test]
    fn prompt_append_onto_an_empty_prompt_is_the_text() {
        let (wf, _) = overlay("    overlay:\n      patch:\n        three:\n          prompt_append: x\n")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(wf.steps[2].prompt, "x");
    }

    #[test]
    fn prompt_and_prompt_append_are_rejected_together() {
        assert_eq!(
            overlay("    overlay:\n      patch:\n        one:\n          prompt: a\n          prompt_append: b\n")
                .err()
                .as_deref(),
            Some(messages::overlay_patch_prompt_and_append("flow", "one").as_str())
        );
    }

    #[test]
    fn append_only_patch_needs_no_based_on() {
        for extra in ["", "          based_on: stale\n"] {
            let (_, warnings) = overlay(&format!(
                "    overlay:\n      patch:\n        one:\n          prompt_append: x\n{extra}"
            ))
            .unwrap_or_else(|e| panic!("{e}"));
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }

    #[test]
    fn prompt_append_with_another_field_keeps_the_warning() {
        let current = fingerprint(&base()["flow"].steps[0]);
        for other in ["timeout: 1h", "description: z", "retry:\n            max_attempts: 2"] {
            let (_, warnings) = overlay(&format!(
                "    overlay:\n      patch:\n        one:\n          prompt_append: x\n          {other}\n"
            ))
            .unwrap_or_else(|e| panic!("{other}: {e}"));
            assert_eq!(warnings, [messages::overlay_no_based_on("flow", "one", &current)], "{other}");
        }
    }
}
