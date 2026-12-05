#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;

// Generous limits that absorb a loaded machine.
const OVL_STATUS_LIMIT: Duration = Duration::from_secs(60);
const OVL_RELOAD_LIMIT: Duration = Duration::from_secs(30);

const OVL_GLOBAL_THREE: &str = "workflows:
  - name: flow
    description: global text
    input: global input
    steps:
      - name: one
        description: base one
        prompt: global one
      - name: two
        prompt: global two
      - name: three
        prompt: global three
";

const OVL_NO_BASE: &str = "workflow \"flow\": overlay has no global workflow \"flow\" to extend";

/// A project-config prefix defining the stub agent and no workflows.
fn ovl_base(h: &H) -> String {
    format!(
        "default_agent: stub
agents:
  stub:
    mode: headless
    command: \"{}\"
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
",
        h.stub_path
    )
}

/// The project config: `ovl_base` plus a `workflows:` body.
fn ovl_project(h: &H, workflows: &str) -> String {
    format!("{}workflows:\n{workflows}", ovl_base(h))
}

fn ovl_write_global(h: &H, body: &str) {
    h.write_file(&format!("{}/sakusen/config.yml", h.home), body);
}

fn ovl_workflows(h: &H) -> Vec<Value> {
    let m = h.mcp();
    let (text, is_err) = m.must_call("list_workflows", json!({"project_path": h.project_dir}));
    if is_err {
        fatalf!(h, "list_workflows returned an error: {text}");
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(out) => out["workflows"].as_array().cloned().unwrap_or_default(),
        Err(e) => fatalf!(h, "list_workflows returned non-JSON {text:?}: {e}"),
    }
}

fn ovl_flow(h: &H) -> Value {
    let wfs = ovl_workflows(h);
    match wfs.iter().find(|wf| wf["name"].as_str() == Some("flow")) {
        Some(wf) => wf.clone(),
        None => fatalf!(h, "workflow \"flow\" not listed in {wfs:?}"),
    }
}

fn ovl_str(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or("").to_string()
}

fn ovl_step_names(wf: &Value) -> Vec<String> {
    wf["steps"]
        .as_array()
        .map(|steps| steps.iter().map(|s| ovl_str(s, "name")).collect())
        .unwrap_or_default()
}

fn ovl_step<'a>(wf: &'a Value, name: &str) -> Option<&'a Value> {
    wf["steps"]
        .as_array()
        .and_then(|steps| steps.iter().find(|s| s["name"].as_str() == Some(name)))
}

/// Creates a task on `flow` and waits for it to complete. Failures are
/// assertions, because a binary without overlays resolves a different flow.
fn ovl_run_flow(h: &H, id: u64) {
    let out = h.sakusen(&["create", "--title", "t", "--workflow", "flow", "go"]);
    if out.code != 0 {
        fatalf!(
            h,
            "create on flow: code={} stderr={:?}",
            out.code,
            out.stderr
        );
    }
    h.wait_status_in(id, "completed", OVL_STATUS_LIMIT);
}

fn ovl_load_fails(h: &H, want: &str) {
    let out = h.sakusen(&["version"]);
    if out.code == 0
        || !out.stderr.contains("failed to load config: ")
        || !out.stderr.contains(want)
    {
        errorf!(
            h,
            "code={} stderr={:?}, want a load failure containing {want:?}",
            out.code,
            out.stderr
        );
    }
}

fn ovl_validate(h: &H, args: &[&str]) -> Output {
    let mut all = vec!["validate"];
    all.extend_from_slice(args);
    h.sakusen(&all)
}

/// Runs `sakusen validate` and returns stdout, failing as an assertion when
/// validation fails.
fn ovl_validate_ok(h: &H, args: &[&str]) -> String {
    let out = ovl_validate(h, args);
    if out.code != 0 {
        errorf!(
            h,
            "validate {args:?}: code={} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    out.stdout
}

/// Returns the fingerprint the no-`based_on` warning reports for `step`.
fn ovl_missing_based_on(h: &H, stdout: &str, step: &str) -> Option<String> {
    let re = Regex::new(&format!(
        r#"warning: workflow "flow": patched step "{step}" has no based_on; its global base is ([0-9a-f]{{12}})\n"#
    ))
    .unwrap();
    match re.captures(stdout) {
        Some(c) => Some(c[1].to_string()),
        None => {
            errorf!(
                h,
                "validate stdout = {stdout:?}, want the no-based_on warning for step {step:?} with a 12-hex fingerprint"
            );
            None
        }
    }
}

#[test]
fn TestOVL_OptIn_EmptyOverlayEqualsBase() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(&h, "  - name: flow\n    overlay: {}\n"));
    h.start_daemon();

    let wf = ovl_flow(&h);
    let steps = ovl_step_names(&wf);
    if steps != ["one", "two", "three"] {
        fatalf!(h, "steps = {steps:?}, want the base's [one two three]");
    }
    let description = ovl_str(&wf, "description");
    if description != "global text" {
        errorf!(h, "description = {description:?}, want the base's");
    }
    ovl_run_flow(&h, 1);
    for (step, want) in [
        ("one", "global one"),
        ("two", "global two"),
        ("three", "global three"),
    ] {
        let got = h.captured_prompt(1, step);
        if !got.contains(want) {
            errorf!(h, "step {step} prompt = {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestOVL_OptIn_ProjectFileOverlay() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&format!("{}workflows: [flow]\n", ovl_base(&h)));
    h.write_file(
        ".sakusen/workflows/flow.yml",
        "overlay:\n  patch:\n    two:\n      prompt: file two\n",
    );
    h.start_daemon();

    let wf = ovl_flow(&h);
    let steps = ovl_step_names(&wf);
    if steps != ["one", "two", "three"] {
        fatalf!(h, "steps = {steps:?}, want the base's [one two three]");
    }
    if wf["hidden"].as_bool().unwrap_or(false) {
        errorf!(h, "a listed overlay file must not be hidden");
    }
    ovl_run_flow(&h, 1);
    let got = h.captured_prompt(1, "two");
    if !got.contains("file two") {
        errorf!(h, "patched step prompt = {got:?}, want \"file two\"");
    }
}

#[test]
fn TestOVL_OptIn_WithoutOverlayLoadsUnchanged() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow
    steps:
      - three
      - name: one
        prompt: local one
",
    ));
    h.start_daemon();

    let wf = ovl_flow(&h);
    let steps = ovl_step_names(&wf);
    if steps != ["three", "one"] {
        errorf!(h, "steps = {steps:?}, want the project's own list");
    }
    for key in ["description", "input"] {
        let got = ovl_str(&wf, key);
        if !got.is_empty() {
            errorf!(h, "{key} = {got:?} inherited without overlay:");
        }
    }
    let one = ovl_step(&wf, "one").cloned().unwrap_or(Value::Null);
    if !ovl_str(&one, "description").is_empty() {
        errorf!(h, "inline step one merged the base description: {one}");
    }
}

/// Asserts that a project `workflows:` body fails both config load and
/// `sakusen validate` with `want`; `global` is written first when not empty.
fn ovl_opt_in_error(h: &H, global: &str, workflows: &str, want: &str) {
    if !global.is_empty() {
        ovl_write_global(h, global);
    }
    h.write_file(".sakusen.yml", &ovl_project(h, workflows));
    ovl_load_fails(h, want);
    let out = ovl_validate(h, &[]);
    if out.code == 0 || !out.stderr.contains(want) {
        errorf!(
            h,
            "validate: code={} stdout={:?} stderr={:?}, want a failure containing {want:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestOVL_OptIn_ErrorNoBase() {
    let h = H::new();
    ovl_opt_in_error(&h, "", "  - name: flow\n    overlay: {}\n", OVL_NO_BASE);
}

#[test]
fn TestOVL_OptIn_ErrorGlobalTier() {
    let h = H::new();
    ovl_opt_in_error(
        &h,
        "workflows:\n  - name: flow\n    overlay: {}\n",
        "  - name: other\n    steps:\n      - name: s\n        prompt: x\n",
        OVL_NO_BASE,
    );
}

#[test]
fn TestOVL_OptIn_ErrorWithSteps() {
    let h = H::new();
    ovl_opt_in_error(
        &h,
        OVL_GLOBAL_THREE,
        "  - name: flow\n    overlay: {}\n    steps:\n      - one\n",
        "workflow \"flow\": overlay cannot be combined with steps (list step changes under overlay)",
    );
}

#[test]
fn TestOVL_OptIn_ErrorNotAMapping() {
    let h = H::new();
    ovl_opt_in_error(
        &h,
        OVL_GLOBAL_THREE,
        "  - name: flow\n    overlay: [one]\n",
        "workflow \"flow\": overlay must be a mapping",
    );
}

#[test]
fn TestOVL_OptIn_ErrorUnknownKey() {
    let h = H::new();
    ovl_opt_in_error(
        &h,
        OVL_GLOBAL_THREE,
        "  - name: flow\n    overlay:\n      replace: [one]\n",
        "workflow \"flow\": overlay: unknown key \"replace\" (want patch, remove or insert)",
    );
}

#[test]
fn TestOVL_Fields_UnsetInheritSetReplace() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow\n    description: local text\n    overlay: {}\n",
    ));
    h.start_daemon();

    let wf = ovl_flow(&h);
    let description = ovl_str(&wf, "description");
    if description != "local text" {
        errorf!(h, "description = {description:?}, want the overlay's");
    }
    let input = ovl_str(&wf, "input");
    if input != "global input" {
        errorf!(h, "input = {input:?}, want the base's inherited value");
    }
}

#[test]
fn TestOVL_Patch_ReplacesOnlyListedFields() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow
    overlay:
      patch:
        one:
          prompt: local one
        two:
          description: local two
",
    ));
    h.start_daemon();

    let wf = ovl_flow(&h);
    let steps = ovl_step_names(&wf);
    if steps != ["one", "two", "three"] {
        fatalf!(h, "steps = {steps:?}, want patched steps in base position");
    }
    let one = ovl_step(&wf, "one").cloned().unwrap_or(Value::Null);
    if ovl_str(&one, "description") != "base one" {
        errorf!(h, "step one = {one}, want the base description kept");
    }
    let two = ovl_step(&wf, "two").cloned().unwrap_or(Value::Null);
    if ovl_str(&two, "description") != "local two" {
        errorf!(h, "step two = {two}, want the patched description");
    }
    ovl_run_flow(&h, 1);
    for (step, want) in [("one", "local one"), ("two", "global two")] {
        let got = h.captured_prompt(1, step);
        if !got.contains(want) {
            errorf!(h, "step {step} prompt = {got:?}, want {want:?}");
        }
    }
}

/// Asserts that an `overlay:` body over `OVL_GLOBAL_THREE` fails config load with `want`.
fn ovl_overlay_error(h: &H, overlay: &str, want: &str) {
    ovl_write_global(h, OVL_GLOBAL_THREE);
    h.write_file(
        ".sakusen.yml",
        &ovl_project(h, &format!("  - name: flow\n    overlay:\n{overlay}")),
    );
    ovl_load_fails(h, want);
}

#[test]
fn TestOVL_Patch_ErrorUnknownStep() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      patch:\n        ghost:\n          prompt: x\n",
        "workflow \"flow\": overlay patches step \"ghost\", which is not in global workflow \"flow\"",
    );
}

#[test]
fn TestOVL_Patch_ErrorSetsName() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      patch:\n        one:\n          name: renamed\n",
        "workflow \"flow\": overlay patch for step \"one\" cannot set name",
    );
}

#[test]
fn TestOVL_Patch_PromptAppendExtendsBasePrompt() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow
    overlay:
      patch:
        one:
          prompt_append: local extra
",
    ));
    let stdout = ovl_validate_ok(&h, &[]);
    if stdout.contains("patched step \"one\"") {
        errorf!(h, "validate warned about an append-only patch: {stdout:?}");
    }
    h.start_daemon();

    ovl_run_flow(&h, 1);
    for (step, want) in [("one", "global one\n\nlocal extra"), ("two", "global two")] {
        let got = h.captured_prompt(1, step);
        if !got.contains(want) {
            errorf!(h, "step {step} prompt = {got:?}, want {want:?}");
        }
    }
    let two = h.captured_prompt(1, "two");
    if two.contains("local extra") {
        errorf!(h, "step two prompt = {two:?}, want no appended text");
    }
}

#[test]
fn TestOVL_Patch_ErrorPromptAndPromptAppend() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      patch:\n        one:\n          prompt: x\n          prompt_append: y\n",
        "workflow \"flow\": overlay patch for step \"one\" sets both prompt and prompt_append",
    );
}

#[test]
fn TestOVL_Remove_KeepsBaseOrderWithoutWarning() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow\n    overlay:\n      remove: [two]\n",
    ));
    h.start_daemon();

    let steps = ovl_step_names(&ovl_flow(&h));
    if steps != ["one", "three"] {
        fatalf!(h, "steps = {steps:?}, want [one three]");
    }
    let stdout = ovl_validate_ok(&h, &[]);
    if stdout.contains("overlay drops global steps") {
        errorf!(h, "validate warned about an explicit removal: {stdout:?}");
    }
    ovl_run_flow(&h, 1);
    let got = h.captured_prompt(1, "three");
    if !got.contains("global three") {
        errorf!(h, "step three prompt = {got:?}");
    }
    if !h.stub_calls("step").iter().all(|c| c.step != "two") {
        errorf!(h, "removed step two ran");
    }
}

#[test]
fn TestOVL_Remove_ErrorUnknownStep() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      remove: [ghost]\n",
        "workflow \"flow\": overlay removes step \"ghost\", which is not in global workflow \"flow\"",
    );
}

#[test]
fn TestOVL_Remove_ErrorPatchedAndRemoved() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      patch:\n        one:\n          prompt: x\n      remove: [one]\n",
        "workflow \"flow\": overlay both patches and removes step \"one\"",
    );
}

#[test]
fn TestOVL_Insert_AfterAndBeforeInListingOrder() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow
    overlay:
      remove: [three]
      insert:
        - after: one
          step:
            name: x
            prompt: inserted x
        - before: one
          step:
            name: p
            prompt: inserted p
        - after: one
          step:
            name: y
            prompt: inserted y
        - before: one
          step:
            name: q
            prompt: inserted q
",
    ));
    h.start_daemon();

    let steps = ovl_step_names(&ovl_flow(&h));
    if steps != ["p", "q", "one", "x", "y", "two"] {
        fatalf!(h, "steps = {steps:?}, want [p q one x y two]");
    }
    ovl_run_flow(&h, 1);
    for (step, want) in [("p", "inserted p"), ("y", "inserted y")] {
        let got = h.captured_prompt(1, step);
        if !got.contains(want) {
            errorf!(h, "step {step} prompt = {got:?}, want {want:?}");
        }
    }
}

const OVL_STEP_X: &str = "          step:\n            name: x\n            prompt: x\n";

#[test]
fn TestOVL_Insert_ErrorBothAnchors() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        &format!("      insert:\n        - after: one\n          before: two\n{OVL_STEP_X}"),
        "workflow \"flow\": overlay insert \"x\" must set exactly one of after or before",
    );
}

#[test]
fn TestOVL_Insert_ErrorNoAnchor() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      insert:\n        - step:\n            name: x\n            prompt: x\n",
        "workflow \"flow\": overlay insert \"x\" must set exactly one of after or before",
    );
}

#[test]
fn TestOVL_Insert_ErrorUnknownAnchor() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        &format!("      insert:\n        - after: ghost\n{OVL_STEP_X}"),
        "workflow \"flow\": overlay insert \"x\" is anchored to step \"ghost\", which is not a kept step of global workflow \"flow\"",
    );
}

#[test]
fn TestOVL_Insert_ErrorRemovedAnchor() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        &format!("      remove: [two]\n      insert:\n        - after: two\n{OVL_STEP_X}"),
        "workflow \"flow\": overlay insert \"x\" is anchored to step \"two\", which is not a kept step of global workflow \"flow\"",
    );
}

#[test]
fn TestOVL_Insert_ErrorMissingName() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      insert:\n        - after: one\n          step:\n            prompt: x\n",
        "workflow \"flow\": overlay insert is missing a step name",
    );
}

#[test]
fn TestOVL_Insert_ErrorBaseName() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        "      insert:\n        - after: one\n          step:\n            name: two\n            prompt: x\n",
        "workflow \"flow\": overlay inserts step \"two\", which global workflow \"flow\" already has (patch it instead)",
    );
}

#[test]
fn TestOVL_Insert_ErrorTwice() {
    let h = H::new();
    ovl_overlay_error(
        &h,
        &format!("      insert:\n        - after: one\n{OVL_STEP_X}        - before: three\n{OVL_STEP_X}"),
        "workflow \"flow\": overlay inserts step \"x\" more than once",
    );
}

#[test]
fn TestOVL_FlowIn_NewGlobalStepReachesOverlay() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow
    overlay:
      patch:
        one:
          prompt: local one
      remove: [three]
",
    ));
    h.start_daemon();

    let steps = ovl_step_names(&ovl_flow(&h));
    if steps != ["one", "two"] {
        fatalf!(
            h,
            "steps = {steps:?}, want [one two] before the global edit"
        );
    }

    ovl_write_global(
        &h,
        "workflows:
  - name: flow
    steps:
      - name: one
        prompt: global one
      - name: added
        prompt: global added
      - name: two
        prompt: global two changed
      - name: three
        prompt: global three
",
    );
    let want = ["one", "added", "two"];
    let deadline = std::time::Instant::now() + OVL_RELOAD_LIMIT;
    let mut last = ovl_step_names(&ovl_flow(&h));
    while last != want && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        last = ovl_step_names(&ovl_flow(&h));
    }
    let reached = last == want;
    if !reached {
        fatalf!(
            h,
            "steps = {last:?} after the global edit, want [one added two] without a restart"
        );
    }
    ovl_run_flow(&h, 1);
    for (step, want) in [
        ("one", "local one"),
        ("added", "global added"),
        ("two", "global two changed"),
    ] {
        let got = h.captured_prompt(1, step);
        if !got.contains(want) {
            errorf!(h, "step {step} prompt = {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestOVL_Validate_FlagsPatchedStepWhoseBaseChanged() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    let project = |based_on: &str| {
        ovl_project(
            &h,
            &format!(
                "  - name: flow\n    overlay:\n      patch:\n        one:\n{based_on}          prompt: local one\n"
            ),
        )
    };
    h.write_file(".sakusen.yml", &project(""));

    let stdout = ovl_validate_ok(&h, &[]);
    let Some(fingerprint) = ovl_missing_based_on(&h, &stdout, "one") else {
        return;
    };
    let file_only = ovl_validate_ok(&h, &["--file-only"]);
    if ovl_missing_based_on(&h, &file_only, "one").as_deref() != Some(fingerprint.as_str()) {
        errorf!(
            h,
            "--file-only stdout = {file_only:?}, want fingerprint {fingerprint}"
        );
    }

    h.write_file(
        ".sakusen.yml",
        &project(&format!("          based_on: {fingerprint}\n")),
    );
    let stdout = ovl_validate_ok(&h, &[]);
    if stdout.contains("patched step") {
        errorf!(h, "validate warned with a current based_on: {stdout:?}");
    }

    // A change to a step the overlay does not patch flags nothing.
    ovl_write_global(
        &h,
        &OVL_GLOBAL_THREE.replace("prompt: global two", "prompt: global two changed"),
    );
    let stdout = ovl_validate_ok(&h, &[]);
    if stdout.contains("patched step") {
        errorf!(h, "validate flagged an unpatched base change: {stdout:?}");
    }

    ovl_write_global(
        &h,
        &OVL_GLOBAL_THREE.replace("description: base one", "description: base one changed"),
    );
    let stdout = ovl_validate_ok(&h, &[]);
    let re = Regex::new(&format!(
        r#"warning: workflow "flow": patched step "one" was based on {fingerprint}, but its global base is now ([0-9a-f]{{12}}); review the patch, then set based_on: ([0-9a-f]{{12}})\n"#
    ))
    .unwrap();
    match re.captures(&stdout) {
        Some(c) if &c[1] == &c[2] && c[1] != fingerprint => {}
        _ => errorf!(
            h,
            "validate stdout = {stdout:?}, want the changed-base warning against {fingerprint}"
        ),
    }
    let out = h.sakusen(&["version"]);
    if out.code != 0 {
        errorf!(
            h,
            "a stale based_on failed ordinary loading: {:?}",
            out.stderr
        );
    }
}

const OVL_TASK_APPEND: &str = "patch:\n  one:\n    prompt_append: task extra\n";

/// Calls MCP `create_task` on the project and returns the result text and
/// whether it is a tool error.
fn ovl_create_task(h: &H, extra: Value) -> (String, bool) {
    let mut args = json!({"project_path": h.project_dir, "title": "t", "input": "go"});
    if let (Some(args), Some(extra)) = (args.as_object_mut(), extra.as_object()) {
        args.extend(extra.clone());
    }
    h.mcp().must_call("create_task", args)
}

#[test]
fn TestOVL_Task_PromptAppendStacksAndShowsInGetTask() {
    let h = H::new();
    ovl_write_global(&h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(
        &h,
        "  - name: flow
    overlay:
      patch:
        one:
          prompt_append: project extra
",
    ));
    h.start_daemon();

    let (text, is_err) = ovl_create_task(&h, json!({"workflow": "flow", "workflow_overlay": OVL_TASK_APPEND}));
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    h.wait_status_in(1, "completed", OVL_STATUS_LIMIT);
    let one = h.captured_prompt(1, "one");
    if !one.contains("global one\n\nproject extra\n\ntask extra") {
        errorf!(h, "step one prompt = {one:?}, want base, project and task text stacked");
    }
    let two = h.captured_prompt(1, "two");
    if two.contains("task extra") {
        errorf!(h, "step two prompt = {two:?}, want no task text");
    }

    let (text, _) = h.mcp().must_call("get_task", json!({"task_id": 1}));
    let got: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "get_task returned non-JSON {text:?}: {e}"),
    };
    let task = &got["task"];
    if task["workflow"].as_str() != Some("flow") {
        errorf!(h, "get_task workflow = {}, want \"flow\"", task["workflow"]);
    }
    if task["workflow_overlay"].as_str() != Some(OVL_TASK_APPEND) {
        errorf!(h, "get_task workflow_overlay = {}, want {OVL_TASK_APPEND:?}", task["workflow_overlay"]);
    }
}

/// Asserts that `create_task` with `extra` fails with exactly `want`.
fn ovl_task_error(h: &H, extra: Value, want: &str) {
    ovl_write_global(h, OVL_GLOBAL_THREE);
    h.write_config(&ovl_project(h, "  - name: flow\n    overlay: {}\n"));
    h.start_daemon();
    let (text, is_err) = ovl_create_task(h, extra);
    if !is_err || text != want {
        errorf!(h, "create_task = ({text:?}, is_err={is_err}), want error {want:?}");
    }
}

#[test]
fn TestOVL_Task_ErrorWithWorkflowYaml() {
    let h = H::new();
    ovl_task_error(
        &h,
        json!({
            "workflow_yaml": "name: x\nsteps:\n  - name: a\n    prompt: a\n",
            "workflow_overlay": OVL_TASK_APPEND,
        }),
        "create task failed: workflow_overlay and workflow_yaml are mutually exclusive",
    );
}

#[test]
fn TestOVL_Task_ErrorUnknownStep() {
    let h = H::new();
    ovl_task_error(
        &h,
        json!({"workflow": "flow", "workflow_overlay": "patch:\n  nope:\n    prompt: x\n"}),
        "create task failed: workflow_overlay: patch names step \"nope\", which workflow \"flow\" does not have",
    );
}

/// `one` pauses at its approval gate after running; `two` follows.
const OVL_GATED: &str = "  - name: flow
    steps:
      - {name: one, prompt: gated one, human: true}
      - {name: two, prompt: later two}
";

/// Calls MCP `update_task` and returns the result text and whether it is a
/// tool error.
fn ovl_update_task(h: &H, args: Value) -> (String, bool) {
    h.mcp().must_call("update_task", args)
}

#[test]
fn TestOVL_StepPromptAppend_ReachesLaterStep() {
    let h = H::new();
    h.write_config(&ovl_project(&h, OVL_GATED));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "flow", "go"]);
    h.wait_status_in(1, "awaiting-approval", OVL_STATUS_LIMIT);

    let (text, is_err) = ovl_update_task(&h, json!({"task_id": 1, "step_prompt_append": {"two": "extra"}}));
    if is_err {
        fatalf!(h, "update_task: {text}");
    }
    let (text, _) = h.mcp().must_call("get_task", json!({"task_id": 1}));
    let got: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "get_task returned non-JSON {text:?}: {e}"),
    };
    if got["task"]["step_prompt_append"] != json!({"two": "extra"}) {
        errorf!(h, "get_task step_prompt_append = {}, want {{\"two\":\"extra\"}}", got["task"]["step_prompt_append"]);
    }

    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", OVL_STATUS_LIMIT);
    let two = h.captured_prompt(1, "two");
    if !two.trim_end().ends_with("later two\n\nextra") {
        errorf!(h, "step two prompt = {two:?}, want it to end with \"later two\\n\\nextra\"");
    }
    let one = h.captured_prompt(1, "one");
    if one.contains("extra") {
        errorf!(h, "step one prompt = {one:?}, want no appended text");
    }
}

#[test]
fn TestOVL_StepPromptAppend_ReachesNamedParallelBranch() {
    let h = H::new();
    h.write_config(&ovl_project(
        &h,
        "  - name: flow
    steps:
      - {name: one, prompt: gated one, human: true}
      - {name: g, parallel: {branches: [{name: b1, prompt: first b1}, {name: b2, prompt: second b2}]}}
",
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "flow", "go"]);
    h.wait_status_in(1, "awaiting-approval", OVL_STATUS_LIMIT);

    let (text, is_err) = ovl_update_task(&h, json!({"task_id": 1, "step_prompt_append": {"b1": "extra"}}));
    if is_err {
        fatalf!(h, "update_task: {text}");
    }
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", OVL_STATUS_LIMIT);
    let b1 = h.captured_prompt(1, "b1");
    if !b1.trim_end().ends_with("first b1\n\nextra") {
        errorf!(h, "branch b1 prompt = {b1:?}, want it to end with \"first b1\\n\\nextra\"");
    }
    let b2 = h.captured_prompt(1, "b2");
    if b2.contains("extra") {
        errorf!(h, "branch b2 prompt = {b2:?}, want no appended text");
    }
}

#[test]
fn TestOVL_StepPromptAppend_RejectsActiveStep() {
    let h = H::new();
    h.write_config(&ovl_project(
        &h,
        "  - name: flow\n    steps:\n      - {name: one, prompt: busy one}\n      - {name: two, prompt: later two}\n",
    ));
    h.hook("one", "exec sleep 120");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "flow", "go"]);
    h.eventually(OVL_STATUS_LIMIT, "step one running", || {
        let t = h.task(1);
        t["status"] == "running" && t["current_step"] == "one"
    });

    let (text, is_err) = ovl_update_task(&h, json!({"task_id": 1, "step_prompt_append": {"one": "late"}}));
    let want = "failed to update step_prompt_append: step \"one\" is task #1's active step; its agent already has its prompt";
    if !is_err || text != want {
        errorf!(h, "update_task = ({text:?}, is_err={is_err}), want error {want:?}");
    }
    if h.task(1).get("step_prompt_append").is_some() {
        errorf!(h, "a rejected update stored step_prompt_append: {}", h.task(1));
    }
}

#[test]
fn TestOVL_StepPromptAppend_CliEditSetsAndClears() {
    let h = H::new();
    h.write_config(&ovl_project(&h, OVL_GATED));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "flow", "go"]);
    h.wait_status_in(1, "awaiting-approval", OVL_STATUS_LIMIT);

    let out = h.sakusen(&["edit", "1", "--step-prompt-append", "two=x"]);
    if out.code != 0 || out.stdout.trim() != "Task #1 updated (1 field(s))" {
        errorf!(h, "edit set: code={} stdout={:?} stderr={:?}", out.code, out.stdout, out.stderr);
    }
    let set = h.task(1)["step_prompt_append"].clone();
    if set != json!({"two": "x"}) {
        errorf!(h, "tasks --json step_prompt_append = {set}, want {{\"two\":\"x\"}}");
    }

    let out = h.sakusen(&["edit", "1", "--step-prompt-append", "two="]);
    if out.code != 0 {
        errorf!(h, "edit clear: code={} stderr={:?}", out.code, out.stderr);
    }
    if let Some(left) = h.task(1).get("step_prompt_append") {
        errorf!(h, "tasks --json step_prompt_append = {left} after clearing, want the field absent");
    }
}
