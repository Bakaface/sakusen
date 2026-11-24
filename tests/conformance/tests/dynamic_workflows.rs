#![allow(non_snake_case)]
use conformance::harness::Mcp;
use conformance::prelude::*;
use std::fs;

const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";

const VALID_FIELDS: &str = "agent, branch, checkout, description, exclusive_workdir, idle_timeout, input, name, notifications, on_complete, retry, steps, summarizer_prompt, target, tmux-setup-command, workdir, worktree, worktree-setup-command, worktree-setup-commands, worktree-sync-paths";
const STEP_FIELDS: &str = "advance, agent, description, fanout, human, idle_timeout, loop, mode, name, parallel, prompt, require_context, retry, summarization_prompt, summarization_strategy, timeout";
const FROZEN: &str =
    "is frozen (started, or inside the current loop) and must stay identical and in this position";

const EDIT_BASE: &str = "steps:\n  - name: implement\n    prompt: \"Implement\"\n  - name: finish\n    prompt: \"Finish\"\n";

/// A project with no workflows of its own, a headless agent with one variant,
/// a tmux agent, and two named workflows that fanout steps can target.
fn dyn_config(h: &H) -> String {
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: \"{stub}\"\n    variants:\n      fast:\n        env: {{CONF_FAST: \"1\"}}\n  tm:\n    mode: tmux\n    command: \"{stub}\"\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: merge\nworkflows:\n  - name: child\n    steps:\n      - {{name: work, prompt: x}}\n  - name: gated\n    steps:\n      - {{name: g, prompt: x, human: true}}\n",
        stub = h.stub_path
    )
}

fn start(h: &H) -> Mcp {
    h.write_config(&dyn_config(h));
    h.start_daemon();
    h.mcp()
}

fn ok(h: &H, mcp: &Mcp, tool: &str, args: Value) -> Value {
    let (text, is_err) = mcp.must_call(tool, args);
    if is_err {
        fatalf!(h, "{tool}: unexpected tool error: {text}");
    }
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "{tool}: decode JSON: {e}\nraw: {text}"),
    }
}

/// Returns the text of a call that must fail as a tool error.
fn tool_err(h: &H, mcp: &Mcp, label: &str, tool: &str, args: Value) -> String {
    match mcp.call(tool, args) {
        Ok((text, true)) => text,
        Ok((text, false)) => {
            errorf!(h, "{label}: accepted: {text}");
            String::new()
        }
        Err(e) => {
            errorf!(h, "{label}: protocol-level failure: {e}");
            String::new()
        }
    }
}

fn want_err(h: &H, mcp: &Mcp, label: &str, tool: &str, args: Value, want: &str) {
    let text = tool_err(h, mcp, label, tool, args);
    if text != want {
        errorf!(h, "{label}: error = {text:?}\nwant {want:?}");
    }
}

fn validate(h: &H, mcp: &Mcp, doc: &str) -> Value {
    ok(h, mcp, "validate_workflow", json!({"workflow_yaml": doc}))
}

/// Requires `doc` to fail validation with exactly `want` as its errors.
fn want_errors(h: &H, mcp: &Mcp, label: &str, doc: &str, want: Value) {
    let got = validate(h, mcp, doc);
    if got["valid"] != false || got["errors"] != want {
        errorf!(h, "{label}: result = {got}\nwant errors {want}");
    }
}

fn create_dynamic(h: &H, mcp: &Mcp, doc: &str, extra: Value) -> i64 {
    let mut args = json!({"workflow_yaml": doc, "input": "go", "title": "dyn"});
    if let (Some(base), Some(more)) = (args.as_object_mut(), extra.as_object()) {
        for (k, v) in more {
            base.insert(k.clone(), v.clone());
        }
    }
    let task = ok(h, mcp, "create_task", args);
    match task["id"].as_i64() {
        Some(id) => id,
        None => fatalf!(h, "create_task: no id in {task}"),
    }
}

fn edit(h: &H, mcp: &Mcp, id: i64, doc: &str) -> Value {
    ok(
        h,
        mcp,
        "update_task",
        json!({"task_id": id, "workflow_yaml": doc}),
    )
}

fn clear_not_before(h: &H, mcp: &Mcp, id: i64) {
    ok(
        h,
        mcp,
        "update_task",
        json!({"task_id": id, "clear_not_before": true}),
    );
}

fn step_runs(h: &H, step: &str) -> usize {
    h.stub_calls("step")
        .iter()
        .filter(|c| c.step == step)
        .count()
}

fn root_path(h: &H, name: &str) -> String {
    format!("{}/{name}", h.root)
}

/// Holds `step` until the test creates `release`, recording its start.
fn hold_step(h: &H, step: &str) {
    let started = root_path(h, "started");
    let release = root_path(h, "release");
    h.hook(
        step,
        &format!(
            r#"touch "{started}"
for _ in $(seq 1 600); do
  [ -e "{release}" ] && exit 0
  sleep 0.1
done
exit 1"#
        ),
    );
}

fn wait_held(h: &H) {
    let started = root_path(h, "started");
    h.eventually(Duration::from_secs(45), "held step to start", || {
        fs::metadata(&started).is_ok()
    });
}

fn release(h: &H) {
    h.write_file(&root_path(h, "release"), "");
}

fn debug_copy(h: &H, id: i64) -> String {
    let path = format!("{}/.sakusen/logs/{id}/workflow.yml", h.project_dir);
    fs::read_to_string(&path).unwrap_or_else(|e| format!("<unreadable {path}: {e}>"))
}

#[test]
fn TestDYN_Validate_EveryErrorInOnePassSorted() {
    let h = H::new();
    let mcp = start(&h);
    let doc = "tmux: true\nbogus: 1\nsteps:\n  - name: a\n    print: true\n    agent: nope\n";
    let bogus = format!("unknown field \"bogus\"; valid fields: {VALID_FIELDS}");
    let valid_fields: Vec<&str> = VALID_FIELDS.split(", ").collect();
    want_errors(
        &h,
        &mcp,
        "four errors",
        doc,
        json!([
            {"path": "tmux", "line": 1, "kind": "removed_field",
             "message": "workflow field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"tmux\" or \"headless\""},
            {"path": "bogus", "line": 2, "kind": "unknown_field", "message": bogus,
             "value": "bogus", "valid_values": valid_fields},
            {"path": "steps[0].print", "line": 5, "kind": "removed_field",
             "message": "step field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"headless\" (print) or \"tmux\""},
            {"path": "steps[0].agent", "line": 6, "kind": "unknown_agent",
             "message": "unknown agent \"nope\"; known: stub, stub:fast, tm",
             "value": "nope", "valid_values": ["stub", "stub:fast", "tm"]},
        ]),
    );

    // The same list, rendered one error per line, rejects a create.
    let text = tool_err(
        &h,
        &mcp,
        "create",
        "create_task",
        json!({"workflow_yaml": doc, "input": "go", "title": "t"}),
    );
    let want = format!(
        "create task failed: workflow_yaml is invalid (4 error(s)):\ntmux (line 1): workflow field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"tmux\" or \"headless\"\nbogus (line 2): {bogus}\nsteps[0].print (line 5): step field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"headless\" (print) or \"tmux\"\nsteps[0].agent (line 6): unknown agent \"nope\"; known: stub, stub:fast, tm"
    );
    if text != want {
        errorf!(h, "create error = {text:?}\nwant {want:?}");
    }
    let listing = ok(
        &h,
        &mcp,
        "list_tasks",
        json!({"all_projects": true, "limit": 0}),
    );
    if listing["count"] != 0 {
        errorf!(h, "rejected create left a task: {listing}");
    }
}

#[test]
fn TestDYN_Validate_DocumentShapeErrors() {
    let h = H::new();
    let mcp = start(&h);
    let one = |path: &str, line: i64, kind: &str, message: &str| json!([{"path": path, "line": line, "kind": kind, "message": message}]);
    let cases = [
        (
            "comment only",
            "# nothing\n",
            one("", 1, "syntax", "workflow document is empty"),
        ),
        (
            "list root",
            "- a\n- b\n",
            one(
                "",
                1,
                "syntax",
                "workflow document must be a mapping with a `steps:` list",
            ),
        ),
        (
            "two documents",
            "steps:\n  - {name: a, prompt: b}\n---\nsteps: []\n",
            one(
                "",
                3,
                "syntax",
                "expected a single YAML document, found more than one",
            ),
        ),
        (
            "parser error",
            "steps: []\nfoo: bar: baz\n",
            one(
                "",
                2,
                "syntax",
                "yaml: line 2: mapping values are not allowed in this context",
            ),
        ),
        (
            "duplicate key",
            "steps:\n  - {name: a, prompt: b}\nsteps: []\n",
            one("steps", 3, "syntax", "duplicate key \"steps\""),
        ),
        (
            "name set",
            "name: x\nsteps:\n  - {name: a, prompt: b}\n",
            one(
                "name",
                1,
                "name_forbidden",
                "dynamic workflows must not set `name:` (the daemon assigns the name)",
            ),
        ),
        (
            "no steps",
            "description: x\n",
            one(
                "steps",
                1,
                "missing_steps",
                "a dynamic workflow must define at least one step under `steps:`",
            ),
        ),
        (
            "empty steps",
            "steps: []\n",
            one(
                "steps",
                1,
                "missing_steps",
                "a dynamic workflow must define at least one step under `steps:`",
            ),
        ),
        (
            "bare step reference",
            "steps:\n  - {name: a, prompt: b}\n  - planning\n",
            one(
                "steps[1]",
                3,
                "step_ref",
                "bare step reference \"planning\" is not allowed: a dynamic workflow has no base workflow to merge from, so define the step inline",
            ),
        ),
    ];
    for (label, doc, want) in cases {
        want_errors(&h, &mcp, label, doc, want);
    }
}

#[test]
fn TestDYN_Validate_StrictFields() {
    let h = H::new();
    let mcp = start(&h);
    let step_fields: Vec<&str> = STEP_FIELDS.split(", ").collect();
    want_errors(
        &h,
        &mcp,
        "unknown step field",
        "steps:\n  - name: a\n    promt: b\n",
        json!([{
            "path": "steps[0].promt", "line": 3, "kind": "unknown_field",
            "message": format!("unknown field \"promt\" (did you mean \"prompt\"?); valid fields: {STEP_FIELDS}"),
            "value": "promt", "did_you_mean": "prompt", "valid_values": step_fields,
        }]),
    );
    let top = validate(&h, &mcp, "stepz: 1\nsteps:\n  - {name: a, prompt: b}\n");
    let e = &top["errors"][0];
    if top["errors"].as_array().map(Vec::len) != Some(1)
        || e["path"] != "stepz"
        || e["did_you_mean"] != "steps"
        || e["message"]
            != format!(
                "unknown field \"stepz\" (did you mean \"steps\"?); valid fields: {VALID_FIELDS}"
            )
    {
        errorf!(h, "unknown top-level field: {top}");
    }
    want_errors(
        &h,
        &mcp,
        "scalar for a mapping",
        "steps:\n  - name: a\n    loop: 3\n",
        json!([{"path": "steps[0].loop", "line": 3, "kind": "invalid_type", "message": "expected a mapping, got \"3\""}]),
    );
    want_errors(
        &h,
        &mcp,
        "text for an integer",
        "steps:\n  - name: a\n    loop:\n      goto: a\n      max_iterations: abc\n",
        json!([{"path": "steps[0].loop.max_iterations", "line": 5, "kind": "invalid_type", "message": "expected integer, got \"abc\""}]),
    );
}

#[test]
fn TestDYN_Validate_RuleErrorsWithSuggestions() {
    let h = H::new();
    let mcp = start(&h);
    h.write_file(
        &format!("{}/.sakusen/prompts/style.md", h.project_dir),
        "house style",
    );
    let cases = [
        (
            "on_complete",
            "on_complete: mege\nsteps:\n  - {name: a, prompt: b}\n",
            json!({"path": "on_complete", "line": 1, "kind": "on_complete",
                   "message": "on_complete: invalid value \"mege\" (must be \"commit\", \"merge\", or \"none\"); did you mean \"merge\"?",
                   "value": "mege", "did_you_mean": "merge", "valid_values": ["commit", "merge", "none"]}),
        ),
        (
            "loop goto",
            "steps:\n  - {name: build, prompt: b}\n  - name: c\n    prompt: d\n    loop: {goto: biuld, max_iterations: 2}\n",
            json!({"path": "steps[1].loop.goto", "line": 5, "kind": "loop",
                   "message": "step \"c\": loop goto references unknown step \"biuld\"; did you mean \"build\"?",
                   "value": "biuld", "did_you_mean": "build", "valid_values": ["build", "c"]}),
        ),
        (
            "duplicate step",
            "steps:\n  - {name: a, prompt: b}\n  - name: a\n    prompt: c\n",
            json!({"path": "steps[1].name", "line": 3, "kind": "step",
                   "message": "duplicate step name \"a\" (steps and parallel branches share one namespace)"}),
        ),
        (
            "missing name",
            "steps:\n  - prompt: b\n",
            json!({"path": "steps[0].name", "line": 2, "kind": "step", "message": "step 0 is missing a name"}),
        ),
        (
            "pins",
            "branch: x\ncheckout: y\nsteps:\n  - {name: a, prompt: b}\n",
            json!({"path": "checkout", "line": 2, "kind": "pins", "message": "cannot set both branch and checkout"}),
        ),
        (
            "unknown agent",
            "steps:\n  - name: a\n    agent: stb\n    prompt: x\n",
            json!({"path": "steps[0].agent", "line": 3, "kind": "unknown_agent",
                   "message": "unknown agent \"stb\"; known: stub, stub:fast, tm",
                   "value": "stb", "did_you_mean": "stub", "valid_values": ["stub", "stub:fast", "tm"]}),
        ),
        (
            "unknown modifier",
            "steps:\n  - name: a\n    agent: stub:turbo\n    prompt: x\n",
            json!({"path": "steps[0].agent", "line": 3, "kind": "agent",
                   "message": "agent ref \"stub:turbo\": unknown modifier \"turbo\" for agent \"stub\" (declared variants: fast)",
                   "value": "stub:turbo"}),
        ),
        (
            "tmux loop",
            "steps:\n  - name: a\n    agent: tm\n    prompt: x\n    loop: {goto: a, max_iterations: 2}\n",
            json!({"path": "steps[0].loop", "line": 5, "kind": "agent",
                   "message": "step \"a\": loop steps cannot use a tmux-mode agent"}),
        ),
        (
            "unknown fanout workflow",
            "steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout:\n      from: a\n      workflow: chlid\n",
            json!({"path": "steps[1].fanout.workflow", "line": 6, "kind": "fanout_target",
                   "message": "step \"f\": fanout workflow \"chlid\" is not defined; did you mean \"child\"?",
                   "value": "chlid", "did_you_mean": "child", "valid_values": ["child", "gated"]}),
        ),
        (
            "human fanout workflow",
            "steps:\n  - {name: a, prompt: b}\n  - name: f\n    fanout:\n      from: a\n      workflow: gated\n",
            json!({"path": "steps[1].fanout.workflow", "line": 6, "kind": "fanout_target",
                   "message": "step \"f\": fanout workflow \"gated\" step \"g\" has human: true (fanout children cannot wait on a human gate)"}),
        ),
    ];
    for (label, doc, want) in cases {
        want_errors(&h, &mcp, label, doc, json!([want]));
    }

    let include = validate(
        &h,
        &mcp,
        "steps:\n  - name: a\n    prompt: '{{prompt.styel}}'\n",
    );
    let e = &include["errors"][0];
    let message = e["message"].as_str().unwrap_or("");
    if include["errors"].as_array().map(Vec::len) != Some(1)
        || e["path"] != "steps[0].prompt"
        || e["line"] != 3
        || e["kind"] != "prompt_include"
        || e["value"] != "styel"
        || e["did_you_mean"] != "style"
        || e["valid_values"] != json!(["style"])
        || !message.starts_with("prompt include {{prompt.styel}} not found (searched: ")
        || !message.ends_with("); did you mean \"style\"?")
    {
        errorf!(h, "prompt include: {include}");
    }
}

#[test]
fn TestDYN_Validate_WarningsKeepItValid() {
    let h = H::new();
    let mcp = start(&h);
    let got = validate(
        &h,
        &mcp,
        "worktree: false\nsteps:\n  - {name: a, prompt: b}\n",
    );
    let want = json!({"valid": true, "errors": [], "warnings": [{
        "severity": "warning",
        "message": "on_complete: merge never runs because the workflow pins worktree: false — no-worktree tasks are left uncommitted and nothing is merged",
        "path": "worktree", "line": 1,
    }]});
    if got != want {
        errorf!(h, "worktree warning: {got}\nwant {want}");
    }
    let got = validate(
        &h,
        &mcp,
        "steps:\n  - name: a\n    prompt: '{{steps.zz.context}}'\n",
    );
    let want = json!({"valid": true, "errors": [], "warnings": [{
        "severity": "warning",
        "message": "references {{steps.zz.context}}, which names no step or branch of this workflow and resolves to an empty string; did you mean \"a\"?",
        "path": "steps[0].prompt", "line": 3,
    }]});
    if got != want {
        errorf!(h, "step reference warning: {got}\nwant {want}");
    }
}

#[test]
fn TestDYN_Run_StoredPerTaskUnderDynamicName() {
    let h = H::new();
    let mcp = start(&h);
    let doc = "branch: \"custom/{{task.id}}\"\nsteps:\n  - {name: plan, prompt: \"Plan\"}\n  - {name: build, prompt: \"Build\"}\n";
    let id = create_dynamic(&h, &mcp, doc, json!({}));
    h.wait_status(id, "completed");
    let task = ok(&h, &mcp, "get_task", json!({"task_id": id}));
    if task["task"]["workflow"] != format!("dynamic:{id}") {
        errorf!(h, "workflow = {}", task["task"]["workflow"]);
    }
    if task["task"]["branch"] != format!("custom/{id}") {
        errorf!(
            h,
            "branch pin not applied: branch = {}",
            task["task"]["branch"]
        );
    }
    let order: Vec<String> = h.stub_calls("step").into_iter().map(|c| c.step).collect();
    if order != ["plan", "build"] {
        errorf!(h, "steps ran {order:?}, want [plan, build]");
    }
    let copy = debug_copy(&h, id);
    if copy != doc {
        errorf!(h, "workflow.yml = {copy:?}, want the submitted text");
    }
}

#[test]
fn TestDYN_Run_SurvivesRestartWhilePending() {
    let h = H::new();
    let mcp = start(&h);
    let doc =
        "steps:\n  - {name: plan, prompt: \"Plan\"}\n  - {name: finish, prompt: \"Finish\"}\n";
    let id = create_dynamic(&h, &mcp, doc, json!({"not_before": FAR_FUTURE}));
    h.wait_status(id, "pending");
    h.restart_daemon();
    let mcp = h.mcp();
    clear_not_before(&h, &mcp, id);
    h.wait_status(id, "completed");
    let order: Vec<String> = h.stub_calls("step").into_iter().map(|c| c.step).collect();
    if order != ["plan", "finish"] {
        errorf!(h, "steps ran {order:?}, want [plan, finish]");
    }
}

#[test]
fn TestDYN_Run_EmptyInputFollowsSubmittedFirstStep() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "headless first step",
        "create_task",
        json!({"workflow_yaml": "steps:\n  - {name: a, prompt: x}\n", "title": "t"}),
        "create task failed: input cannot be empty",
    );
    let id = create_dynamic(
        &h,
        &mcp,
        "steps:\n  - {name: a, agent: tm, prompt: x}\n",
        json!({"input": "", "not_before": FAR_FUTURE}),
    );
    if id <= 0 {
        errorf!(h, "tmux first step without input: id = {id}");
    }
}

#[test]
fn TestDYN_Namespace_HiddenAndNotAddressable() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_dynamic(&h, &mcp, "steps:\n  - {name: a, prompt: x}\n", json!({}));
    h.wait_status(id, "completed");

    let listing = ok(&h, &mcp, "list_workflows", json!({}));
    let names: Vec<&str> = listing["workflows"]
        .as_array()
        .map(|a| a.iter().filter_map(|w| w["name"].as_str()).collect())
        .unwrap_or_default();
    if names != ["child", "gated"] {
        errorf!(h, "list_workflows names = {names:?}, want [child, gated]");
    }
    let text = tool_err(
        &h,
        &mcp,
        "by name",
        "create_task",
        json!({"workflow": format!("dynamic:{id}"), "input": "go", "title": "t"}),
    );
    let want_prefix = format!("create task failed: unknown workflow \"dynamic:{id}\" for project ");
    if !text.starts_with(&want_prefix)
        || !text.ends_with(" (check the `workflows:` list in .sakusen.yml)")
    {
        errorf!(h, "create by name: {text:?}");
    }
    want_errors(
        &h,
        &mcp,
        "fanout target",
        &format!(
            "steps:\n  - {{name: a, prompt: b}}\n  - name: f\n    fanout:\n      from: a\n      workflow: dynamic:{id}\n"
        ),
        json!([{"path": "steps[1].fanout.workflow", "line": 6, "kind": "fanout_target",
                "message": format!("step \"f\": fanout workflow \"dynamic:{id}\" is not defined"),
                "value": format!("dynamic:{id}"), "valid_values": ["child", "gated"]}]),
    );
    let other = id + 41;
    let text = tool_err(
        &h,
        &mcp,
        "continue",
        "continue_task",
        json!({"task_id": id, "workflow": format!("dynamic:{other}")}),
    );
    if !text.contains(&format!(
        "workflow \"dynamic:{other}\" belongs to another task"
    )) {
        errorf!(h, "continue with another task's workflow: {text:?}");
    }
}

#[test]
fn TestDYN_EditBeforeStart_ReplacesWholeDefinition() {
    let h = H::new();
    let mcp = start(&h);
    let original =
        "steps:\n  - {name: plan, prompt: \"Plan\"}\n  - {name: build, prompt: \"Build\"}\n";
    let edited = "steps:\n  - name: implementing\n    prompt: \"Edited prompt\"\n";
    let id = create_dynamic(&h, &mcp, original, json!({"not_before": FAR_FUTURE}));
    h.wait_status(id, "pending");
    let task = edit(&h, &mcp, id, edited);
    if task["id"] != id || task["workflow"] != format!("dynamic:{id}") {
        errorf!(h, "edit result = {task}");
    }
    clear_not_before(&h, &mcp, id);
    h.wait_status(id, "completed");
    let order: Vec<String> = h.stub_calls("step").into_iter().map(|c| c.step).collect();
    if order != ["implementing"] {
        errorf!(h, "steps ran {order:?}, want only the edited step");
    }
    if !h
        .captured_prompt(id, "implementing")
        .contains("Edited prompt")
    {
        errorf!(h, "edited prompt not used");
    }
    let copy = debug_copy(&h, id);
    if copy != edited {
        errorf!(h, "workflow.yml = {copy:?}, want the edited text");
    }
}

#[test]
fn TestDYN_EditBeforeStart_Rejections() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_dynamic(
        &h,
        &mcp,
        "steps:\n  - {name: a, prompt: x}\n",
        json!({"not_before": FAR_FUTURE}),
    );
    h.wait_status(id, "pending");
    want_err(
        &h,
        &mcp,
        "pin change",
        "update_task",
        json!({"task_id": id, "workflow_yaml": "branch: x\ntarget: main\nsteps:\n  - {name: a, prompt: x}\n"}),
        "failed to update workflow_yaml: workflow_yaml changes the pinned branch, target; pins are applied when a task is created, so create a new task instead",
    );

    let tmux_first = create_dynamic(
        &h,
        &mcp,
        "steps:\n  - {name: a, agent: tm, prompt: x}\n",
        json!({"input": "", "not_before": FAR_FUTURE}),
    );
    h.wait_status(tmux_first, "pending");
    want_err(
        &h,
        &mcp,
        "headless first step without input",
        "update_task",
        json!({"task_id": tmux_first, "workflow_yaml": "steps:\n  - {name: a, prompt: x}\n"}),
        &format!(
            "failed to update workflow_yaml: task #{tmux_first} has no input and this workflow's first step is not tmux; set the input in an earlier call"
        ),
    );

    let named = ok(
        &h,
        &mcp,
        "create_task",
        json!({"workflow": "child", "input": "go", "title": "named", "not_before": FAR_FUTURE}),
    );
    let named_id = named["id"].as_i64().unwrap_or(0);
    h.wait_status(named_id, "pending");
    want_err(
        &h,
        &mcp,
        "named workflow",
        "update_task",
        json!({"task_id": named_id, "workflow_yaml": "steps:\n  - {name: a, prompt: x}\n"}),
        &format!(
            "failed to update workflow_yaml: task #{named_id} runs the named workflow \"child\" and cannot be converted to a dynamic workflow"
        ),
    );

    // Nothing above changed the stored definition.
    clear_not_before(&h, &mcp, id);
    h.wait_status(id, "completed");
    if debug_copy(&h, id) != "steps:\n  - {name: a, prompt: x}\n" {
        errorf!(
            h,
            "rejected edit changed the definition: {:?}",
            debug_copy(&h, id)
        );
    }
}

#[test]
fn TestDYN_EditAfterStart_RemainingStepsReplaced() {
    let h = H::new();
    let mcp = start(&h);
    hold_step(&h, "implement");
    let id = create_dynamic(&h, &mcp, EDIT_BASE, json!({}));
    wait_held(&h);
    let tail = "steps:\n  - name: implement\n    prompt: \"Implement\"\n  - name: extra\n    agent: stub:fast\n    prompt: \"Extra\"\n";
    edit(&h, &mcp, id, tail);
    release(&h);
    h.wait_status(id, "completed");
    if step_runs(&h, "implement") != 1 {
        errorf!(
            h,
            "implement ran {} times, want 1",
            step_runs(&h, "implement")
        );
    }
    let extra: Vec<_> = h
        .stub_calls("step")
        .into_iter()
        .filter(|c| c.step == "extra")
        .collect();
    if extra.len() != 1 || extra[0].env.get("CONF_FAST").map(String::as_str) != Some("1") {
        errorf!(h, "added step did not run once with its agent variant");
    }
    if step_runs(&h, "finish") != 0 {
        errorf!(h, "the removed step ran");
    }
    if debug_copy(&h, id) != tail {
        errorf!(
            h,
            "workflow.yml = {:?}, want the edited text",
            debug_copy(&h, id)
        );
    }
}

#[test]
fn TestDYN_EditAfterStart_RemovingRemainingStepsEndsRun() {
    let h = H::new();
    let mcp = start(&h);
    hold_step(&h, "implement");
    let id = create_dynamic(&h, &mcp, EDIT_BASE, json!({}));
    wait_held(&h);
    edit(
        &h,
        &mcp,
        id,
        "steps:\n  - name: implement\n    prompt: \"Implement\"\n",
    );
    release(&h);
    h.wait_status(id, "completed");
    if step_runs(&h, "finish") != 0 {
        errorf!(h, "the removed step ran");
    }
    h.assert_merged(id);
}

#[test]
fn TestDYN_EditAfterStart_FrozenPrefixAndFields() {
    let h = H::new();
    let mcp = start(&h);
    hold_step(&h, "implement");
    let looped = "steps:\n  - name: implement\n    prompt: \"Implement\"\n  - name: review\n    prompt: \"Review\"\n    loop: {goto: implement, max_iterations: 2, exit_condition: {command: 'test $SAKUSEN_LOOP_ITERATION -ge 1'}}\n  - name: finish\n    prompt: \"Finish\"\n";
    let id = create_dynamic(&h, &mcp, looped, json!({}));
    wait_held(&h);

    let violating = "description: new\nsteps:\n  - name: implement\n    prompt: \"Changed\"\n  - name: finish\n    prompt: \"Finish\"\n";
    want_err(
        &h,
        &mcp,
        "three violations",
        "update_task",
        json!({"task_id": id, "workflow_yaml": violating}),
        &format!(
            "failed to update workflow_yaml: workflow_yaml is invalid (3 error(s)):\ndescription (line 1): workflow field description is frozen once the task has started\nsteps[0] (line 3): step \"implement\" at position 1 {FROZEN}; it was changed\nsteps[1] (line 5): step \"review\" at position 2 {FROZEN}; found step \"finish\" here"
        ),
    );
    let removed = tool_err(
        &h,
        &mcp,
        "loop step removed",
        "update_task",
        json!({"task_id": id, "workflow_yaml": "steps:\n  - name: implement\n    prompt: \"Implement\"\n"}),
    );
    if !removed.contains(&format!(
        "step \"review\" at position 2 {FROZEN}; it was removed"
    )) {
        errorf!(h, "removed loop step: {removed:?}");
    }

    let after_loop = looped.replace("- name: finish", "- name: wrapup");
    edit(&h, &mcp, id, &after_loop);
    release(&h);
    h.wait_status(id, "completed");
    if step_runs(&h, "implement") != 2 {
        errorf!(
            h,
            "implement ran {} times, want 2 (one loop-back)",
            step_runs(&h, "implement")
        );
    }
    if step_runs(&h, "wrapup") != 1 || step_runs(&h, "finish") != 0 {
        errorf!(
            h,
            "wrapup ran {} times, finish ran {} times",
            step_runs(&h, "wrapup"),
            step_runs(&h, "finish")
        );
    }
}

#[test]
fn TestDYN_EditAfterStart_AppendAtHumanGate() {
    let h = H::new();
    let mcp = start(&h);
    let gated = "steps:\n  - name: approve\n    human: true\n    prompt: \"Approve\"\n";
    let id = create_dynamic(&h, &mcp, gated, json!({}));
    h.wait_status(id, "awaiting-approval");
    edit(
        &h,
        &mcp,
        id,
        &format!("{gated}  - name: appended\n    prompt: \"Appended\"\n"),
    );
    h.must_sakusen(&["continue", &id.to_string()]);
    h.wait_status(id, "completed");
    if step_runs(&h, "appended") != 1 {
        errorf!(
            h,
            "the step appended at the gate ran {} times",
            step_runs(&h, "appended")
        );
    }
}

#[test]
fn TestDYN_EditAfterStart_FinishedTaskRejected() {
    let h = H::new();
    let mcp = start(&h);
    let doc = "steps:\n  - {name: a, prompt: x}\n";
    let id = create_dynamic(&h, &mcp, doc, json!({}));
    h.wait_status(id, "completed");
    want_err(
        &h,
        &mcp,
        "completed",
        "update_task",
        json!({"task_id": id, "workflow_yaml": "steps:\n  - {name: a, prompt: x}\n  - {name: b, prompt: y}\n"}),
        &format!(
            "failed to update workflow_yaml: task #{id} is completed; a finished task's workflow_yaml cannot be edited"
        ),
    );
}

#[test]
fn TestDYN_Definition_PromptIncludeFixedAtCreation() {
    let h = H::new();
    let mcp = start(&h);
    let style = format!("{}/.sakusen/prompts/style.md", h.project_dir);
    h.write_file(&style, "STYLE-ONE");
    let id = create_dynamic(
        &h,
        &mcp,
        "steps:\n  - {name: a, prompt: 'x {{prompt.style}}'}\n",
        json!({"not_before": FAR_FUTURE}),
    );
    h.wait_status(id, "pending");
    h.write_file(&style, "STYLE-TWO");
    clear_not_before(&h, &mcp, id);
    h.wait_status(id, "completed");
    let prompt = h.captured_prompt(id, "a");
    if !prompt.contains("x STYLE-ONE") {
        errorf!(
            h,
            "prompt = {prompt:?}, want the include as it was at creation"
        );
    }
}

const ISOLATED_DOC: &str = "on_complete: none\nsteps:\n  - {name: implement, prompt: \"Implement\"}\n  - name: explore\n    parallel:\n      isolation: worktree\n      require: 1\n      branches:\n        - {name: try-a, prompt: \"A\"}\n        - {name: try-b, prompt: \"B\"}\n";

#[test]
fn TestDYN_Run_DeleteRemovesIsolatedBranchWorktrees() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_dynamic(&h, &mcp, ISOLATED_DOC, json!({}));
    h.wait_status(id, "completed");
    let task = h.task(id);
    let wt = task["worktree_path"].as_str().unwrap_or_default().to_string();
    let br = task["branch"].as_str().unwrap_or_default().to_string();
    if wt.is_empty() || br.is_empty() {
        fatalf!(h, "task has no worktree or branch: {task}");
    }
    for n in ["try-a", "try-b"] {
        if fs::metadata(format!("{wt}-{n}")).is_err() {
            fatalf!(h, "branch worktree {wt}-{n} missing before the delete");
        }
        let branch = format!("refs/heads/{br}-{n}");
        if h.git(&["rev-parse", "--verify", "--quiet", &branch]).code != 0 {
            fatalf!(h, "branch {br}-{n} missing before the delete");
        }
    }
    // A fresh daemon has no cached definition for a finished dynamic task.
    h.restart_daemon();

    h.must_sakusen(&["delete", &id.to_string(), "--yes"]);
    h.eventually(Duration::from_secs(30), "task branch deleted", || {
        h.git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{br}")])
            .code
            != 0
    });
    for n in ["try-a", "try-b"] {
        if fs::metadata(format!("{wt}-{n}")).is_ok() {
            errorf!(h, "branch worktree {wt}-{n} survived the delete");
        }
        let branch = format!("refs/heads/{br}-{n}");
        if h.git(&["rev-parse", "--verify", "--quiet", &branch]).code == 0 {
            errorf!(h, "branch {br}-{n} survived the delete");
        }
    }
}
