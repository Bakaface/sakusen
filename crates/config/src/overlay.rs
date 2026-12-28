//! Overlays: a project workflow that sets `overlay:` is its delta on the
//! same-named global workflow, and a task's `workflow_overlay` is its delta on
//! the named workflow it runs.

use crate::file::{OverlayBody, OverlayValue, StepBody, WorkflowBody};
use crate::check;
use crate::messages;
use crate::origin::{Provenance, Site, StepOrigin};
use crate::pool::Pool;
use crate::resolved::Config;
use crate::workflow::{Step, Workflow, compile_inline_step};
use std::collections::BTreeSet;

/// Compiles `body` named `name` over its global base when it sets `overlay:`;
/// `None` when it does not, so it compiles as before. `site` holds `body`. Validation warnings about
/// `based_on` go to `warnings`.
pub(crate) fn resolve(
    name: &str,
    body: &WorkflowBody,
    site: &Site,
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
    wf.steps = steps(&base.steps, overlay).map_err(|e| file_message(name, &e))?;
    wf.provenance = provenance(&wf, base, body, overlay, site);
    warnings.extend(based_on_warnings(name, &base.steps, overlay));
    Ok(Some(wf))
}

/// The origins of `wf`, the result of applying `overlay` to `base`.
fn provenance(wf: &Workflow, base: &Workflow, body: &WorkflowBody, overlay: &OverlayBody, site: &Site) -> Provenance {
    let steps = wf.steps.iter().map(|step| {
        let patch = overlay.patch.iter().find(|(p, _)| *p == step.name).map(|(_, patch)| patch);
        let origin = match (base.provenance.steps.get(&step.name), patch) {
            (None, _) => StepOrigin::Inserted(site.clone()),
            (Some(origin), Some(patch)) => StepOrigin::Patched {
                base: origin.definition().clone(),
                overlay: site.clone(),
                appends: patch.prompt_append.is_some(),
            },
            (Some(origin), None) => origin.clone(),
        };
        (step.name.clone(), origin)
    });
    let set = |here: bool, inherited: &Option<Site>| if here { Some(site.clone()) } else { inherited.clone() };
    Provenance {
        site: Some(site.clone()),
        base: base.provenance.site.clone(),
        steps: steps.collect(),
        on_complete: set(body.on_complete.is_some(), &base.provenance.on_complete),
        summarizer_prompt: set(body.summarizer_prompt.is_some(), &base.provenance.summarizer_prompt),
    }
}

/// The base's current steps with the removals, patches and inserts applied;
/// steps the overlay does not name keep their base position.
fn steps(base: &[Step], overlay: &OverlayBody) -> Result<Vec<Step>, StepsError> {
    let in_base = |step: &str| base.iter().any(|s| s.name == step);
    for (step, patch) in &overlay.patch {
        if !in_base(step) {
            return Err(StepsError::PatchUnknown(step.clone()));
        }
        if patch.name.is_some() {
            return Err(StepsError::PatchName(step.clone()));
        }
        if patch.prompt.is_some() && patch.prompt_append.is_some() {
            return Err(StepsError::PromptAndAppend(step.clone()));
        }
    }
    for step in &overlay.remove {
        if !in_base(step) {
            return Err(StepsError::RemoveUnknown(step.clone()));
        }
        if overlay.patch.iter().any(|(p, _)| p == step) {
            return Err(StepsError::PatchAndRemove(step.clone()));
        }
    }
    let removed = |step: &str| overlay.remove.iter().any(|r| r == step);
    let mut inserted = BTreeSet::new();
    let mut placed = Vec::with_capacity(overlay.insert.len());
    for entry in &overlay.insert {
        let body = entry.step.clone().unwrap_or_default();
        let step = match body.name.as_deref() {
            None | Some("") => return Err(StepsError::InsertMissingName),
            Some(step) => step.to_owned(),
        };
        let (anchor, after) = match (&entry.after, &entry.before) {
            (Some(anchor), None) => (anchor, true),
            (None, Some(anchor)) => (anchor, false),
            _ => return Err(StepsError::InsertAnchorCount(step)),
        };
        if in_base(&step) {
            return Err(StepsError::InsertBaseName(step));
        }
        if !inserted.insert(step.clone()) {
            return Err(StepsError::InsertTwice(step));
        }
        if !in_base(anchor) || removed(anchor) {
            return Err(StepsError::InsertBadAnchor { step, anchor: anchor.clone() });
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

/// Why an overlay does not apply to its base; rendered for a project file by
/// [`file_message`] and for a task by [`task_message`].
enum StepsError {
    PatchUnknown(String),
    PatchName(String),
    PromptAndAppend(String),
    RemoveUnknown(String),
    PatchAndRemove(String),
    InsertMissingName,
    InsertAnchorCount(String),
    InsertBaseName(String),
    InsertTwice(String),
    InsertBadAnchor { step: String, anchor: String },
}

fn file_message(name: &str, e: &StepsError) -> String {
    match e {
        StepsError::PatchUnknown(step) => messages::overlay_patch_unknown(name, step),
        StepsError::PatchName(step) => messages::overlay_patch_name(name, step),
        StepsError::PromptAndAppend(step) => messages::overlay_patch_prompt_and_append(name, step),
        StepsError::RemoveUnknown(step) => messages::overlay_remove_unknown(name, step),
        StepsError::PatchAndRemove(step) => messages::overlay_patch_and_remove(name, step),
        StepsError::InsertMissingName => messages::overlay_insert_missing_name(name),
        StepsError::InsertAnchorCount(step) => messages::overlay_insert_anchor_count(name, step),
        StepsError::InsertBaseName(step) => messages::overlay_insert_base_name(name, step),
        StepsError::InsertTwice(step) => messages::overlay_insert_twice(name, step),
        StepsError::InsertBadAnchor { step, anchor } => messages::overlay_insert_bad_anchor(name, step, anchor),
    }
}

fn task_message(workflow: &str, e: &StepsError) -> String {
    match e {
        StepsError::PatchUnknown(step) => messages::task_overlay_patch_unknown(workflow, step),
        StepsError::PatchName(step) => messages::task_overlay_patch_name(step),
        StepsError::PromptAndAppend(step) => messages::task_overlay_prompt_and_append(step),
        StepsError::RemoveUnknown(step) => messages::task_overlay_remove_unknown(workflow, step),
        StepsError::PatchAndRemove(step) => messages::task_overlay_patch_and_remove(step),
        StepsError::InsertMissingName => messages::TASK_OVERLAY_INSERT_MISSING_NAME.to_owned(),
        StepsError::InsertAnchorCount(step) => messages::task_overlay_insert_anchor_count(step),
        StepsError::InsertBaseName(step) => messages::task_overlay_insert_base_name(workflow, step),
        StepsError::InsertTwice(step) => messages::task_overlay_insert_twice(step),
        StepsError::InsertBadAnchor { step, anchor } => {
            messages::task_overlay_insert_bad_anchor(workflow, step, anchor)
        }
    }
}

/// `base`, a workflow of `cfg`, with a task's `workflow_overlay` YAML applied
/// to its steps and the result given the checks a named workflow gets. Only
/// `patch`, `remove` and `insert` are accepted; `based_on` is ignored. The
/// name, pins and workflow-level fields stay the base's; a comments-only
/// overlay leaves it unchanged.
pub fn apply_task_overlay(cfg: &Config, base: &Workflow, yaml: &str) -> Result<Workflow, String> {
    let value = crate::yaml::decode_first::<OverlayValue>(yaml)
        .map_err(|e| messages::task_overlay_yaml(&e.to_string()))?;
    let body = match value {
        None => return Ok(base.clone()),
        Some(OverlayValue::NotMapping) => return Err(messages::TASK_OVERLAY_NOT_MAPPING.to_owned()),
        Some(OverlayValue::UnknownKey(key)) => return Err(messages::task_overlay_unknown_key(&key)),
        Some(OverlayValue::Mapping(body)) => body,
    };
    let mut wf = base.clone();
    wf.steps = steps(&base.steps, &body).map_err(|e| task_message(&base.name, &e))?;
    let invalid = |issue: &str| messages::task_overlay_invalid(&wf.name, issue);
    if let Some(issue) = check::workflow_issues(&wf).into_iter().next() {
        return Err(invalid(&issue));
    }
    cfg.check_workflow_retries(&wf).map_err(|e| invalid(&e))?;
    crate::agents::workflow_ref_issue(cfg, &wf).map_err(|e| invalid(&e))?;
    for step in &wf.steps {
        if let Some(f) = &step.fanout
            && let Some(issue) = crate::fanout_check::target_issues(cfg, &wf, step, f).into_iter().next()
        {
            return Err(invalid(&issue.message));
        }
    }
    Ok(wf)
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
    use crate::origin::Tier;
    use crate::yaml::decode_first;
    use std::path::Path;

    const GLOBAL: &str = "/home/.sakusen.yml";

    fn site() -> Site {
        Site { tier: Tier::Project, file: "/p/.sakusen.yml".into(), inline: true }
    }

    fn base() -> Pool {
        let file: ProjectFile = decode_first(
            "workflows:\n  - name: flow\n    description: d\n    steps:\n      - name: one\n        prompt: p1\n      - name: two\n        prompt: p2\n        timeout: 45m\n      - name: three\n",
        )
        .ok()
        .flatten()
        .unwrap_or_default();
        let entries = file.workflows.unwrap_or_default();
        let wfs = crate::load::resolve_workflows(&entries, Default::default(), &Pool::new(), Tier::Global, Path::new(GLOBAL))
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
        let wf = resolve("flow", &body, &site(), &base(), &mut warnings)?.ok_or("no overlay")?;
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

    fn task(yaml: &str) -> Result<Workflow, String> {
        apply_task_overlay(&Config::default(), &base()["flow"], yaml)
    }

    #[test]
    fn task_overlay_appends_and_keeps_the_workflow() {
        let wf = task("patch:\n  two:\n    prompt_append: x\n").unwrap_or_else(|e| panic!("{e}"));
        let flow = &base()["flow"];
        assert_eq!(wf.steps[1].prompt, "p2\n\nx");
        assert_eq!(wf.steps[1].timeout, "45m");
        assert_eq!(wf.steps[0], flow.steps[0]);
        assert_eq!(wf.steps[2], flow.steps[2]);
        assert_eq!(wf.name, "flow");
        assert_eq!(wf.description, "d");
        assert_eq!(wf.pins, flow.pins);
    }

    #[test]
    fn task_overlay_inserts_and_removes() {
        let wf = task("insert:\n  - before: two\n    step:\n      name: a\n  - after: three\n    step:\n      name: b\n")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(names(&wf), ["one", "a", "two", "three", "b"]);
        let wf = task("remove: [two]\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(names(&wf), ["one", "three"]);
    }

    #[test]
    fn task_overlay_errors_name_the_task_parameter() {
        let cases = [
            (
                "patch:\n  nope:\n    prompt: x\n",
                "workflow_overlay: patch names step \"nope\", which workflow \"flow\" does not have",
            ),
            ("patch:\n  one:\n    name: z\n", "workflow_overlay: patch for step \"one\" cannot set name"),
            (
                "patch:\n  one:\n    prompt: a\n    prompt_append: b\n",
                "workflow_overlay: patch for step \"one\" sets both prompt and prompt_append",
            ),
            (
                "remove: [nope]\n",
                "workflow_overlay: remove names step \"nope\", which workflow \"flow\" does not have",
            ),
            (
                "patch:\n  one:\n    timeout: 1h\nremove: [one]\n",
                "workflow_overlay: step \"one\" is both patched and removed",
            ),
            ("insert:\n  - after: one\n    step:\n      prompt: x\n", "workflow_overlay: insert is missing a step name"),
            (
                "insert:\n  - after: one\n    before: two\n    step:\n      name: a\n",
                "workflow_overlay: insert \"a\" must set exactly one of after or before",
            ),
            (
                "insert:\n  - after: one\n    step:\n      name: one\n",
                "workflow_overlay: insert \"one\" names a step workflow \"flow\" already has (patch it instead)",
            ),
            (
                "insert:\n  - after: one\n    step:\n      name: a\n  - after: two\n    step:\n      name: a\n",
                "workflow_overlay: insert \"a\" is listed more than once",
            ),
            (
                "remove: [one]\ninsert:\n  - after: one\n    step:\n      name: a\n",
                "workflow_overlay: insert \"a\" is anchored to step \"one\", which is not a kept step of workflow \"flow\"",
            ),
        ];
        for (yaml, want) in cases {
            assert_eq!(task(yaml).err().as_deref(), Some(want), "{yaml}");
        }
    }

    #[test]
    fn file_overlay_patch_and_remove_text_is_unchanged() {
        assert_eq!(
            overlay("    overlay:\n      patch:\n        one:\n          timeout: 1h\n      remove: [one]\n")
                .err()
                .as_deref(),
            Some("workflow \"flow\": overlay both patches and removes step \"one\"")
        );
    }

    #[test]
    fn task_overlay_rejects_other_keys_and_shapes() {
        for (yaml, key) in [("bogus: 1\n", "bogus"), ("description: x\n", "description"), ("steps: []\n", "steps")] {
            assert_eq!(task(yaml).err().as_deref(), Some(messages::task_overlay_unknown_key(key).as_str()), "{yaml}");
        }
        assert_eq!(
            task("bogus: 1\n").err().as_deref(),
            Some("workflow_overlay: unknown key \"bogus\" (want patch, remove or insert)")
        );
        for yaml in ["[x]\n", "x\n"] {
            assert_eq!(
                task(yaml).err().as_deref(),
                Some("workflow_overlay must be a mapping with patch, remove or insert"),
                "{yaml}"
            );
        }
        let err = task("patch: [\n").err().unwrap_or_default();
        assert!(err.starts_with("workflow_overlay is not valid YAML: "), "{err}");
        let err = task("patch:\n  one:\n    tmux: true\n").err().unwrap_or_default();
        assert!(err.starts_with("workflow_overlay is not valid YAML: "), "{err}");
        assert!(err.contains("field `tmux` was removed"), "{err}");
    }

    #[test]
    fn task_overlay_ignores_based_on() {
        let wf = task("patch:\n  one:\n    timeout: 1h\n    based_on: stale\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(wf.steps[0].timeout, "1h");
    }

    #[test]
    fn task_overlay_comments_only_changes_nothing() {
        for yaml in ["# nothing\n", "null\n"] {
            let wf = task(yaml).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(wf, base()["flow"], "{yaml}");
        }
    }

    #[test]
    fn task_overlay_stacks_on_the_project_overlay() {
        let (project, _) = overlay("    overlay:\n      patch:\n        one:\n          prompt_append: proj\n")
            .unwrap_or_else(|e| panic!("{e}"));
        let wf = apply_task_overlay(&Config::default(), &project, "patch:\n  one:\n    prompt_append: task\n")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(wf.steps[0].prompt, "p1\n\nproj\n\ntask");
    }

    #[test]
    fn task_overlay_result_is_checked() {
        let err = task("insert:\n  - after: one\n    step:\n      name: a\n      timeout: soon\n")
            .err()
            .unwrap_or_default();
        assert!(err.starts_with("workflow_overlay makes workflow \"flow\" invalid: "), "{err}");
    }

    #[test]
    fn task_overlay_result_gets_the_config_checks() {
        let err = task("patch:\n  one:\n    agent: nope\n").err().unwrap_or_default();
        assert!(err.starts_with("workflow_overlay makes workflow \"flow\" invalid: "), "{err}");
        assert!(err.contains("unknown agent \"nope\""), "{err}");
    }
}
