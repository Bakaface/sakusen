#![allow(non_snake_case)]
use conformance::prelude::*;
use std::fmt;
use std::path::Path;

const STEPS: &str = "    steps:\n      - name: s\n        prompt: p\n";
const STEP_FILE: &str = "steps:\n  - name: s\n    prompt: p\n";
const WAIT: Duration = Duration::from_secs(15);

const BASE_GLOBAL: &str = r#"workflows:
  - name: base
    steps:
      - name: one
        prompt: global-one
      - name: two
        prompt: global-two
      - name: three
        prompt: global-three
"#;

fn with_steps(head: &str) -> String {
    format!("{head}{STEPS}")
}

fn header(h: &H) -> String {
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: \"{}\"\npoll_interval: 100ms\ngit:\n  base_branch: main\n",
        h.stub_path
    )
}

fn config(h: &H, workflows: &str) -> String {
    header(h) + "workflows:\n" + workflows
}

fn write_home(h: &H, yaml: &str) {
    h.write_file(&format!("{}/.sakusen.yml", h.home), yaml);
}

/// One `validate` run against a fresh installation.
struct Case {
    name: &'static str,
    workflows: String,
    global: &'static str,
    /// The user-level ~/.sakusen.yml, the global workflow pool.
    home: &'static str,
    files: Vec<(&'static str, String)>,
    extra: &'static str,
    /// A substring of the validate error; empty means the file is valid.
    want: String,
}

impl fmt::Debug for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

impl Case {
    fn new(name: &'static str, workflows: impl Into<String>) -> Case {
        Case {
            name,
            workflows: workflows.into(),
            global: "",
            home: "",
            files: Vec::new(),
            extra: "",
            want: String::new(),
        }
    }

    fn want(mut self, want: impl Into<String>) -> Case {
        self.want = want.into();
        self
    }

    fn global(mut self, global: &'static str) -> Case {
        self.global = global;
        self
    }

    fn home(mut self, home: &'static str) -> Case {
        self.home = home;
        self
    }

    fn file(mut self, rel: &'static str, body: impl Into<String>) -> Case {
        self.files.push((rel, body.into()));
        self
    }

    fn extra(mut self, extra: &'static str) -> Case {
        self.extra = extra;
        self
    }
}

fn validate(h: &H, args: &[&str]) -> (String, i32) {
    let mut all = vec!["validate"];
    all.extend_from_slice(args);
    let out = h.sakusen(&all);
    (out.stdout + &out.stderr, out.code)
}

fn check_case(c: &Case) {
    let h = H::new();
    if !c.global.is_empty() {
        h.write_global_config(c.global);
    }
    if !c.home.is_empty() {
        write_home(&h, c.home);
    }
    for (rel, body) in &c.files {
        h.write_file(rel, body);
    }
    h.write_file(".sakusen.yml", &(config(&h, &c.workflows) + c.extra));
    let (out, code) = validate(&h, &[]);
    if c.want.is_empty() {
        if code != 0 {
            errorf!(h, "validate: exit {code}, want valid\n{out}");
        }
        return;
    }
    if code == 0 || !out.contains(&c.want) {
        errorf!(
            h,
            "validate: exit {code}, want failure containing {:?}\n{out}",
            c.want
        );
    }
}

/// Returns `list_workflows` as an object keyed by workflow name.
fn workflows(h: &H) -> Value {
    let (text, is_err) = h.mcp().must_call("list_workflows", json!({}));
    if is_err {
        fatalf!(h, "list_workflows: {text}");
    }
    let resp: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode list_workflows: {e}\n{text}"),
    };
    let mut out = serde_json::Map::new();
    for wf in resp["workflows"].as_array().into_iter().flatten() {
        let name = wf["name"].as_str().unwrap_or("").to_string();
        out.insert(name, wf.clone());
    }
    Value::Object(out)
}

fn step_list(wf: &Value) -> Vec<Value> {
    wf["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s.is_object())
        .cloned()
        .collect()
}

fn step_names(wf: &Value) -> String {
    step_list(wf)
        .iter()
        .map(|s| s["name"].as_str().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(",")
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

fn create_mcp(h: &H, args: Value) -> i64 {
    let (text, is_err) = h.mcp().must_call("create_task", args);
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    let created: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode create_task: {e}\n{text}"),
    };
    match created["id"].as_i64() {
        Some(id) => id,
        None => fatalf!(h, "create_task returned no id: {text}"),
    }
}

#[test]
fn TestWKeyA_EntryShapes_ResolveToWorkflows() {
    let h = H::new();
    write_home(
        &h,
        "workflows:\n  - name: from-global\n    steps:\n      - name: g\n        prompt: p\n",
    );
    h.write_file(
        ".sakusen/workflows/from-file.yml",
        "steps:\n  - name: f\n    prompt: p\n",
    );
    h.write_file(
        ".sakusen/workflows/null-body.yml",
        "steps:\n  - name: n\n    prompt: p\n",
    );
    h.write_config(&config(
        &h,
        r#"  - from-file
  - from-global
  - null-body:
  - keyed:
      name: ignored-name
      steps:
        - name: k
          prompt: p
  - empty-body: {}
  - name: standard
    steps:
      - name: st
        prompt: p
"#,
    ));
    h.start_daemon();

    let got = workflows(&h);
    for (name, steps) in [
        ("from-file", "f"),
        ("from-global", "g"),
        ("null-body", "n"),
        ("keyed", "k"),
        ("standard", "st"),
        ("empty-body", ""),
    ] {
        let Some(wf) = got.get(name) else {
            errorf!(h, "workflow {name:?} not listed: {got:?}");
            continue;
        };
        let names = step_names(wf);
        if names != steps {
            errorf!(h, "workflow {name:?}: steps {names:?}, want {steps:?}");
        }
    }
    if got.get("ignored-name").is_some() {
        errorf!(h, "name inside a named body was not overwritten by the key");
    }
}

const UNRESOLVED: &str = r#"workflows: referenced workflow "ghost" has no file at .sakusen/workflows/ghost.yml and is not defined in the global config"#;

#[test]
fn TestWKeyA_EntryShapes_Validation() {
    subtests(
        &[
            Case::new("sequence-entry", "  - [a, b]\n")
                .want("workflow entry must be a string (ref) or mapping (inline), got"),
            Case::new("unresolved-scalar", "  - ghost\n").want(UNRESOLVED),
            Case::new("unresolved-null-body", "  - ghost:\n").want(UNRESOLVED),
            Case::new(
                "sibling-steps-is-inline",
                "  - the-work:\n    steps:\n      - name: s\n        prompt: p\n",
            )
            .want("workflows: inline workflow is missing a name"),
            Case::new("empty-body-is-not-a-ref", "  - empty-body: {}\n"),
            Case::new("known-key-is-not-named-body", "  - description: only\n")
                .want("workflows: inline workflow is missing a name"),
            Case::new("retry-is-not-named-body", "  - retry: {max_attempts: 2}\n")
                .want("workflows: inline workflow is missing a name"),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_SingleKeyPinsAreWorkflowKeys() {
    let h = H::new();
    for entry in [
        "worktree: true",
        "branch: feature",
        "checkout: existing",
        "target: main",
        "exclusive_workdir: true",
        "idle_timeout: 5m",
    ] {
        h.write_file(".sakusen.yml", &config(&h, &format!("  - {entry}\n")));
        let (out, code) = validate(&h, &[]);
        if code == 0 || !out.contains("workflows: inline workflow is missing a name") {
            errorf!(
                h,
                "entry {entry:?}: exit {code}, want it read as an inline workflow without a name\n{out}"
            );
        }
    }
}

#[test]
fn TestWKeyA_Name_Rules() {
    subtests(
        &[
            Case::new("missing", with_steps("  - description: d\n"))
                .want("workflows: inline workflow is missing a name"),
            Case::new("empty", with_steps("  - name: \"\"\n"))
                .want("workflows: inline workflow is missing a name"),
            Case::new(
                "duplicate",
                with_steps("  - name: dup\n") + &with_steps("  - name: dup\n"),
            )
            .want(r#"workflows: duplicate workflow name "dup""#),
            Case::new("inline-collides-with-file", with_steps("  - name: both\n"))
                .file(".sakusen/workflows/both.yml", STEP_FILE)
                .want(r#"workflows: inline workflow "both" collides with file at .sakusen/workflows/both.yml — define it in one place only"#),
            Case::new("inline-overrides-global", with_steps("  - name: shared\n")).home(
                "workflows:\n  - name: shared\n    steps:\n      - name: g\n        prompt: p\n",
            ),
            Case::new("file-sets-name", "  - named\n")
                .file(
                    ".sakusen/workflows/named.yml",
                    format!("name: named\n{STEP_FILE}"),
                )
                .want("file-based workflows must not set `name:` (filename is the name)"),
            Case::new("bad-extension", with_steps("  - name: w\n"))
                .file(".sakusen/workflows/wrong.txt", STEP_FILE)
                .want(r#"workflows: invalid file extension "wrong.txt" (must be .yml or .yaml)"#),
            Case::new("bad-base-name", with_steps("  - name: w\n"))
                .file(".sakusen/workflows/Bad_Name.yml", STEP_FILE)
                .want(r#"workflows: invalid filename "Bad_Name.yml" (must be kebab-case: [a-z0-9-]+)"#),
            Case::new("yaml-extension-accepted", "  - alt\n")
                .file(".sakusen/workflows/alt.yaml", STEP_FILE),
            Case::new("track-file-bad-base-name", with_steps("  - name: w\n"))
                .file(".sakusen/tracks/pay/workflows/Bad_Name.yml", STEP_FILE)
                .want(r#"invalid filename "Bad_Name.yml""#),
            Case::new("track-file-sets-name", with_steps("  - name: w\n"))
                .file(
                    ".sakusen/tracks/pay/workflows/impl.yml",
                    format!("name: impl\n{STEP_FILE}"),
                )
                .want("file-based workflows must not set `name:`"),
        ],
        check_case,
    );
}

fn order_workflow(
    pins: bool,
    loops: bool,
    steps: bool,
    on_complete: bool,
    notifications: bool,
) -> String {
    let mut b = String::from("  - name: ord\n");
    if pins {
        b.push_str("    branch: a\n    checkout: b\n");
    }
    if on_complete {
        b.push_str("    on_complete: bogus\n");
    }
    if notifications {
        b.push_str("    notifications:\n      notify_if:\n        step_context_nonempty: ghost\n");
    }
    b.push_str("    steps:\n      - name: first\n        prompt: p\n");
    if loops {
        b.push_str("        loop:\n          goto: ghost\n          max_iterations: 2\n");
    }
    if steps {
        b.push_str("      - name: first\n        prompt: p\n");
    }
    b
}

#[test]
fn TestWKeyA_Validation_Order() {
    subtests(
        &[
            Case::new("pins-first", order_workflow(true, true, true, true, true))
                .want(r#"workflow "ord": cannot set both branch and checkout"#),
            Case::new(
                "loops-second",
                order_workflow(false, true, true, true, true),
            )
            .want(r#"workflow "ord": step "first": loop goto references unknown step "ghost""#),
            Case::new(
                "steps-third",
                order_workflow(false, false, true, true, true),
            )
            .want(r#"workflow "ord": duplicate step name "first""#),
            Case::new(
                "on-complete-fourth",
                order_workflow(false, false, false, true, true),
            )
            .want(r#"workflow "ord": on_complete: invalid value "bogus""#),
            Case::new(
                "notifications-last",
                order_workflow(false, false, false, false, true),
            )
            .want(r#"workflow "ord": notifications.notify_if: step "ghost" does not exist"#),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Validation_UnknownKeysIgnored() {
    subtests(
        &[
            Case::new("workflow", with_steps("  - name: w\n    not_a_key: 1\n")),
            Case::new(
                "step",
                "  - name: w\n    steps:\n      - name: s\n        prompt: p\n        not_a_key: 1\n",
            ),
            Case::new(
                "loop",
                "  - name: w\n    steps:\n      - name: a\n        prompt: p\n      - name: b\n        prompt: p\n        loop:\n          goto: a\n          max_iterations: 2\n          not_a_key: 1\n",
            ),
            Case::new(
                "parallel",
                "  - name: w\n    steps:\n      - name: g\n        parallel:\n          not_a_key: 1\n          branches:\n            - name: b1\n              prompt: p\n              not_a_key: 1\n",
            ),
            Case::new(
                "fanout",
                with_steps("  - name: child\n")
                    + "  - name: w\n    steps:\n      - name: f\n        fanout:\n          not_a_key: 1\n          nodes:\n            - name: n1\n              workflow: child\n              input: x\n              not_a_key: 1\n",
            ),
            Case::new(
                "notifications-rejects",
                with_steps("  - name: w\n    notifications:\n      not_a_key: true\n"),
            )
            .want(r#"notifications: unknown field "not_a_key""#),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Validation_TrackWorkflowsUseSameValidators() {
    subtests(
        &[
            Case::new("invalid-on-complete", with_steps("  - name: w\n"))
                .file(
                    ".sakusen/tracks/pay/workflows/impl.yml",
                    format!("on_complete: bogus\n{STEP_FILE}"),
                )
                .want(r#"on_complete: invalid value "bogus""#),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Validation_CrossTierChecksSeeAllWorkflows() {
    subtests(
        &[
            Case::new(
                "agent-from-global-tier",
                with_steps("  - name: w\n    agent: elsewhere\n"),
            )
            .global("agents:\n  elsewhere:\n    mode: headless\n    command: /bin/true\n"),
            Case::new(
                "fanout-child-from-file",
                "  - name: w\n    steps:\n      - name: f\n        fanout:\n          nodes:\n            - name: n1\n              workflow: child\n              input: x\n",
            )
            .file(".sakusen/workflows/child.yml", STEP_FILE),
            Case::new(
                "prompt-include-from-global-tier",
                "  - name: w\n    steps:\n      - name: s\n        prompt: \"{{prompt.shared}}\"\n",
            )
            .file("../home/.sakusen/prompts/shared.md", "body\n"),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Validation_DaemonLoadRejectsInvalidWorkflow() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let bad = h.add_project(&config(
        &h,
        &with_steps("  - name: w\n    on_complete: bogus\n"),
    ));
    let res = h.sakusen_in(&bad, &["create", "--title", "t", "-w", "w", "input"]);
    let out = res.stdout + &res.stderr;
    if res.code == 0 || !out.contains(r#"workflow "w": on_complete: invalid value "bogus""#) {
        errorf!(h, "create: exit {}, want the load error\n{out}", res.code);
    }
}

#[test]
fn TestWKeyA_Descriptions_AreMetadataOnly() {
    let h = H::new();
    h.write_config(&config(
        &h,
        r#"  - name: described
    description: WF-DESC-MARKER
    steps:
      - name: s
        description: STEP-DESC-MARKER
        prompt: "input={{task.input}}"
  - name: plain
    steps:
      - name: s
        prompt: p
"#,
    ));
    h.start_daemon();

    let got = workflows(&h);
    let wf = &got["described"];
    if wf["description"] != "WF-DESC-MARKER" {
        errorf!(h, "workflow description = {}", wf["description"]);
    }
    let steps = step_list(wf);
    if steps.len() != 1 || steps[0]["description"] != "STEP-DESC-MARKER" {
        errorf!(h, "steps = {steps:?}");
    }
    if wf["fully_spec"].as_bool() != Some(false) {
        errorf!(
            h,
            "fully_spec = {}, a description must not act as a pin",
            wf["fully_spec"]
        );
    }
    if got["plain"].get("description").is_some_and(|d| d != "") {
        errorf!(
            h,
            "default description = {}, want empty",
            got["plain"]["description"]
        );
    }

    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"workflow": "described", "title": "t"}),
    );
    if !is_err || !text.contains("input cannot be empty") {
        errorf!(
            h,
            "create_task without input: isErr={is_err} text={text:?}, a description must not seed the input"
        );
    }

    h.must_sakusen(&["create", "--title", "t", "-w", "described", "real-input"]);
    let prompt = h.captured_prompt(1, "s");
    if !prompt.contains("input=real-input") {
        errorf!(h, "prompt = {prompt:?}");
    }
    for marker in ["WF-DESC-MARKER", "STEP-DESC-MARKER"] {
        if prompt.contains(marker) {
            errorf!(h, "prompt contains description {marker}: {prompt:?}");
        }
    }
}

#[test]
fn TestWKeyA_InputPin_SuppliesTaskInput() {
    let h = H::new();
    h.write_config(&config(
        &h,
        r#"  - name: pinned
    input: PINNED-INPUT
    worktree: false
    on_complete: none
    steps:
      - name: s
        prompt: "input={{task.input}}"
"#,
    ));
    h.start_daemon();

    let got = workflows(&h);
    if got["pinned"]["input"] != "PINNED-INPUT" {
        errorf!(h, "input = {}", got["pinned"]["input"]);
    }

    let id = create_mcp(&h, json!({"workflow": "pinned", "title": "t"}));
    let prompt = h.captured_prompt(id, "s");
    if !prompt.contains("input=PINNED-INPUT") {
        errorf!(h, "prompt = {prompt:?}, want the literal pinned input");
    }
    h.wait_status(id, "completed");
}

#[test]
fn TestWKeyA_Pins_FullySpec() {
    let h = H::new();
    let entries = [
        "  - name: none\n",
        "  - name: input-only\n    input: i\n",
        "  - name: no-worktree\n    input: i\n    worktree: false\n",
        "  - name: worktree-only\n    input: i\n    worktree: true\n",
        "  - name: no-target\n    input: i\n    worktree: true\n    branch: b\n",
        "  - name: full-branch\n    input: i\n    worktree: true\n    branch: b\n    target: main\n",
        "  - name: full-checkout\n    input: i\n    worktree: true\n    checkout: existing\n    target: main\n",
        "  - name: workdir-does-not-count\n    input: i\n    workdir: sub\n",
    ]
    .map(with_steps)
    .concat();
    h.write_config(&config(&h, &entries));
    h.start_daemon();

    let got = workflows(&h);
    for (name, want) in [
        ("none", false),
        ("input-only", false),
        ("no-worktree", true),
        ("worktree-only", false),
        ("no-target", false),
        ("full-branch", true),
        ("full-checkout", true),
        ("workdir-does-not-count", false),
    ] {
        if got[name]["fully_spec"].as_bool() != Some(want) {
            errorf!(
                h,
                "workflow {name:?}: fully_spec = {}, want {want}",
                got[name]["fully_spec"]
            );
        }
    }
    if let Some(v) = got["none"].get("worktree") {
        errorf!(h, "absent worktree listed as {v}, want unpinned");
    }
    if got["no-worktree"]["worktree"].as_bool() != Some(false) {
        errorf!(
            h,
            "explicit worktree: false listed as {}",
            got["no-worktree"]["worktree"]
        );
    }
    let wf = &got["full-branch"];
    if wf["branch"] != "b" || wf["target"] != "main" || wf["worktree"].as_bool() != Some(true) {
        errorf!(h, "full-branch pins = {wf:?}");
    }
    if got["full-checkout"]["checkout"] != "existing" {
        errorf!(h, "full-checkout pins = {:?}", got["full-checkout"]);
    }
}

#[test]
fn TestWKeyA_Pins_ApplyToCreatedTasks() {
    let h = H::new();
    h.must_git(&["branch", "release"]);
    h.must_git(&["branch", "existing"]);
    let entries = [
        "  - name: new-branch\n    branch: pinned-new-branch\n    target: release\n    on_complete: none\n",
        "  - name: existing-branch\n    checkout: existing\n    on_complete: none\n",
        "  - name: in-place\n    worktree: false\n    on_complete: none\n",
    ]
    .map(with_steps)
    .concat();
    h.write_config(&config(&h, &entries));
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "a", "-w", "new-branch", "input"]);
    h.wait_status(1, "completed");
    let task = h.task(1);
    if task["branch"] != "pinned-new-branch" || task["target_branch"] != "release" {
        errorf!(h, "new-branch task = {task:?}");
    }

    h.must_sakusen(&["create", "--title", "b", "-w", "existing-branch", "input"]);
    h.wait_status(2, "completed");
    let task = h.task(2);
    if task["branch"] != "existing" {
        errorf!(h, "existing-branch task = {task:?}");
    }

    h.must_sakusen(&["create", "--title", "c", "-w", "in-place", "input"]);
    h.wait_status(3, "completed");
    let calls = h.stub_calls("step");
    let Some(last) = calls.last() else {
        fatalf!(h, "no step calls recorded");
    };
    if last.cwd != h.project_dir {
        errorf!(
            h,
            "worktree: false ran in {:?}, want {:?}",
            last.cwd,
            h.project_dir
        );
    }
}

const NO_PINS: &str = r#"workflow "w": branch/checkout/target cannot be set when worktree: false"#;

#[test]
fn TestWKeyA_Pins_Errors() {
    subtests(
        &[
            Case::new(
                "branch-and-checkout",
                with_steps("  - name: w\n    branch: a\n    checkout: b\n"),
            )
            .want(r#"workflow "w": cannot set both branch and checkout"#),
            Case::new(
                "branch-without-worktree",
                with_steps("  - name: w\n    worktree: false\n    branch: a\n"),
            )
            .want(NO_PINS),
            Case::new(
                "checkout-without-worktree",
                with_steps("  - name: w\n    worktree: false\n    checkout: a\n"),
            )
            .want(NO_PINS),
            Case::new(
                "target-without-worktree",
                with_steps("  - name: w\n    worktree: false\n    target: a\n"),
            )
            .want(NO_PINS),
            Case::new(
                "worktree-true-with-pins",
                with_steps("  - name: w\n    worktree: true\n    branch: a\n    target: b\n"),
            ),
        ],
        check_case,
    );
}

const WORKDIR_REJECTED: &str = "must be a relative path inside the checkout";
fn workdir_workflow(value: &str) -> String {
    with_steps(&format!("  - name: w\n    workdir: {value:?}\n"))
}

#[test]
fn TestWKeyA_Workdir_Validation() {
    subtests(
        &[
            Case::new("empty", workdir_workflow("")),
            Case::new("dot", workdir_workflow(".")),
            Case::new("missing-dir-not-checked", workdir_workflow("no/such/dir")),
            Case::new("normalized-inside", workdir_workflow("a/../b")),
            Case::new("absolute", workdir_workflow("/abs")).want(format!(
                r#"workflow "w": workdir "/abs" {WORKDIR_REJECTED}"#
            )),
            Case::new("parent", workdir_workflow("../out")).want(format!(
                r#"workflow "w": workdir "../out" {WORKDIR_REJECTED}"#
            )),
            Case::new("normalized-outside", workdir_workflow("a/../../out")).want(format!(
                r#"workflow "w": workdir "a/../../out" {WORKDIR_REJECTED}"#
            )),
        ],
        check_case,
    );
}

fn exclusive_workflow() -> String {
    with_steps("  - name: w\n    worktree: false\n    exclusive_workdir: true\n")
}

#[test]
fn TestWKeyA_ExclusiveWorkdir_WorkflowOnly() {
    subtests(
        &[
            Case::new("workflow-accepts", exclusive_workflow()),
            Case::new("routine-rejects", exclusive_workflow())
                .extra("routines:\n  - name: bad\n    workflow: w\n    exclusive_workdir: true\n")
                .want("routines are bindings"),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Agent_Cascade() {
    let h = H::new();
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: fallback
agents:
  fallback:
    mode: headless
    command: "{stub}"
  wf-agent:
    mode: headless
    command: "{stub}"
  step-agent:
    mode: headless
    command: "{stub}"
workflows:
  - name: w
    agent: wf-agent
    steps:
      - name: own
        agent: step-agent
        prompt: p
      - name: inherited
        prompt: p
  - name: bare
    steps:
      - name: defaulted
        prompt: p
"#
    ));
    h.start_daemon();

    let got = workflows(&h);
    let steps = step_list(&got["w"]);
    if steps.len() != 2 || steps[0]["agent"] != "step-agent" || steps[1]["agent"] != "wf-agent" {
        errorf!(h, "workflow agent cascade: {steps:?}");
    }
    let bare = step_list(&got["bare"]);
    if bare.len() != 1 || bare[0]["agent"] != "fallback" {
        errorf!(h, "default_agent cascade: {bare:?}");
    }
}

#[test]
fn TestWKeyA_Agent_FallsBackToClaude() {
    let h = H::new();
    h.write_config(&format!("workflows:\n  - name: w\n{STEPS}"));
    h.start_daemon();

    let steps = step_list(&workflows(&h)["w"]);
    if steps.len() != 1 || steps[0]["agent"] != "claude" {
        errorf!(h, "steps = {steps:?}, want agent claude");
    }
}

#[test]
fn TestWKeyA_Agent_UnknownRejected() {
    subtests(
        &[
            Case::new("workflow", with_steps("  - name: w\n    agent: ghost\n")).want(
                r#"workflow "w": unknown agent "ghost" (no such slug under `agents:`)"#,
            ),
            Case::new(
                "step",
                "  - name: w\n    steps:\n      - name: s\n        agent: ghost\n        prompt: p\n",
            )
            .want(r#"workflow "w" step "s": unknown agent "ghost" (no such slug under `agents:`)"#),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Agent_FileOnlySkipsResolution() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        &config(
            &h,
            "  - name: w\n    agent: ghost\n    steps:\n      - name: s\n        agent: ghost2\n        prompt: p\n",
        ),
    );
    let (out, code) = validate(&h, &["--file-only"]);
    if code != 0 {
        errorf!(h, "validate --file-only: exit {code}\n{out}");
    }
}

fn on_complete_workflow(value: &str) -> String {
    with_steps(&format!("  - name: w\n    on_complete: {value:?}\n"))
}

#[test]
fn TestWKeyA_OnComplete_Values() {
    subtests(
        &[
            Case::new("commit", on_complete_workflow("commit")),
            Case::new("merge", on_complete_workflow("merge")),
            Case::new("none", on_complete_workflow("none")),
            Case::new("empty-inherits", on_complete_workflow("")),
            Case::new("invalid", on_complete_workflow("push")).want(
                r#"workflow "w": on_complete: invalid value "push" (must be "commit", "merge", or "none")"#,
            ),
        ],
        check_case,
    );
}

fn main_commits(h: &H) -> usize {
    h.must_git(&["log", "main", "--oneline"])
        .trim()
        .split('\n')
        .count()
}

#[test]
fn TestWKeyA_OnComplete_NoneBeatsProjectMerge() {
    let h = H::new();
    h.write_config(
        &(header(&h)
            + "on_complete: merge\nworkflows:\n  - name: w\n    on_complete: none\n"
            + STEPS),
    );
    h.hook("s", "echo x > made.txt");
    h.start_daemon();
    let before = main_commits(&h);

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.wait_status(1, "completed");
    let after = main_commits(&h);
    if after != before {
        errorf!(
            h,
            "main moved from {before} to {after} commits under on_complete: none"
        );
    }
}

#[test]
fn TestWKeyA_OnComplete_MergeBeatsProjectNone() {
    let h = H::new();
    h.write_config(
        &(header(&h)
            + "on_complete: none\nworkflows:\n  - name: w\n    on_complete: merge\n"
            + STEPS),
    );
    h.hook("s", "echo x > made.txt");
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.wait_status(1, "completed");
    h.assert_merged(1);
}

#[test]
fn TestWKeyA_OnComplete_AdoptedGlobalWorkflowKeepsItsValue() {
    let h = H::new();
    write_home(
        &h,
        "workflows:\n  - name: adopted\n    on_complete: none\n    steps:\n      - name: s\n        prompt: p\n",
    );
    h.write_config(&(header(&h) + "on_complete: merge\nworkflows:\n  - adopted\n"));
    h.hook("s", "echo x > made.txt");
    h.start_daemon();
    let before = main_commits(&h);

    h.must_sakusen(&["create", "--title", "t", "-w", "adopted", "input"]);
    h.wait_status(1, "completed");
    let after = main_commits(&h);
    if after != before {
        errorf!(
            h,
            "main moved from {before} to {after} commits under the workflow's on_complete: none"
        );
    }
}

#[test]
fn TestWKeyA_OnComplete_DefaultsToCommit() {
    let h = H::new();
    h.write_config(&config(&h, &with_steps("  - name: w\n")));
    h.hook("s", "echo x > made.txt");
    h.start_daemon();
    let before = main_commits(&h);

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.wait_status(1, "completed");
    let after = main_commits(&h);
    if after != before {
        errorf!(
            h,
            "main moved from {before} to {after} commits under the commit default"
        );
    }
    let task = h.task(1);
    let branch = task["branch"].as_str().unwrap_or("");
    let out = h.must_git(&["show", &format!("{branch}:made.txt")]);
    if !out.contains('x') {
        errorf!(
            h,
            "made.txt on {branch} = {out:?}, want the agent's work committed"
        );
    }
}

#[test]
fn TestWKeyA_Steps_ShapesAccepted() {
    subtests(
        &[
            Case::new("absent", "  - name: w\n"),
            Case::new("empty", "  - name: w\n    steps: []\n"),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Steps_KindsListed() {
    let h = H::new();
    h.write_config(&config(
        &h,
        r#"  - name: child
    steps:
      - name: c
        prompt: p
  - name: kinds
    steps:
      - name: agent-step
        prompt: p
      - name: group
        parallel:
          branches:
            - name: b1
              prompt: p
      - name: fan
        fanout:
          nodes:
            - name: n1
              workflow: child
              input: x
"#,
    ));
    h.start_daemon();

    let steps = step_list(&workflows(&h)["kinds"]);
    if steps.len() != 3 {
        fatalf!(h, "steps = {steps:?}");
    }
    if !steps[0]["parallel"].is_null() || !steps[0]["fanout"].is_null() {
        errorf!(h, "agent step = {:?}", steps[0]);
    }
    if steps[1]["parallel"].is_null() || !steps[1]["fanout"].is_null() {
        errorf!(h, "parallel group = {:?}", steps[1]);
    }
    if steps[2]["fanout"].is_null() || !steps[2]["parallel"].is_null() {
        errorf!(h, "fanout = {:?}", steps[2]);
    }
}

#[test]
fn TestWKeyA_StepRefs_Resolution() {
    let h = H::new();
    write_home(&h, BASE_GLOBAL);
    h.write_config(&config(
        &h,
        r#"  - name: base
    on_complete: none
    steps:
      - three
      - name: one
        prompt: "local-one"
      - name: added
        prompt: "local-added"
"#,
    ));
    h.start_daemon();

    let names = step_names(&workflows(&h)["base"]);
    if names != "three,one,added" {
        errorf!(
            h,
            "steps = {names:?}, want a reordered list without the omitted step"
        );
    }

    h.must_sakusen(&["create", "--title", "t", "-w", "base", "input"]);
    let prompt = h.captured_prompt(1, "three");
    if !prompt.contains("global-three") {
        errorf!(h, "referenced step prompt = {prompt:?}");
    }
    let prompt = h.captured_prompt(1, "one");
    if !prompt.contains("local-one") || prompt.contains("global-one") {
        errorf!(h, "inline override prompt = {prompt:?}");
    }
    h.wait_status(1, "completed");
}

const UNKNOWN_STEP_REF: &str = "which is not defined in the base workflow (define it inline or add it to the same-named global workflow)";

#[test]
fn TestWKeyA_StepRefs_Errors() {
    subtests(
        &[
            Case::new(
                "unknown-step",
                "  - name: base\n    steps:\n      - ghost\n",
            )
            .home(BASE_GLOBAL)
            .want(format!(
                r#"workflows: workflow "base" references step "ghost", {UNKNOWN_STEP_REF}"#
            )),
            Case::new(
                "no-base-workflow",
                "  - name: lonely\n    steps:\n      - one\n",
            )
            .home(BASE_GLOBAL)
            .want(format!(
                r#"workflows: workflow "lonely" references step "one", {UNKNOWN_STEP_REF}"#
            )),
            Case::new(
                "duplicate-after-resolution",
                "  - name: base\n    steps:\n      - one\n      - name: one\n        prompt: p\n",
            )
            .home(BASE_GLOBAL)
            .want(r#"workflows: workflow "base" has a duplicate step "one""#),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_SummarizerPrompt_Includes() {
    subtests(
        &[
            Case::new(
                "plain",
                with_steps("  - name: w\n    summarizer_prompt: \"sum {{task.input}}\"\n"),
            ),
            Case::new(
                "include-resolves",
                with_steps("  - name: w\n    summarizer_prompt: \"{{prompt.wrap}}\"\n"),
            )
            .file(".sakusen/prompts/wrap.md", "wrap\n"),
            Case::new(
                "include-missing",
                with_steps("  - name: w\n    summarizer_prompt: \"{{prompt.ghost}}\"\n"),
            )
            .want(r#"workflow "w": summarizer_prompt: "#),
        ],
        check_case,
    );
}

fn listing(h: &H, marker: &str) -> String {
    let path = format!("{}/{marker}", h.root);
    match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {marker}: {e}"),
    }
}

fn sync_probe(h: &H) {
    h.hook(
        "s",
        &format!(
            "for f in copied.txt linked.txt project.txt; do\n  if [ \"$f\" -ef \"{}/$f\" ]; then echo \"$f link\"; elif [ -e \"$f\" ]; then echo \"$f copy\"; else echo \"$f absent\"; fi\ndone > {:?}",
            h.project_dir,
            format!("{}/sync.txt", h.root)
        ),
    );
}

fn sync_sources(h: &H) {
    for name in ["copied.txt", "linked.txt", "project.txt"] {
        h.write_file(name, &format!("{name}\n"));
    }
}

#[test]
fn TestWKeyA_SyncPaths_WorkflowReplacesProjectWholesale() {
    let h = H::new();
    sync_sources(&h);
    h.write_config(
        &(header(&h)
            + r#"worktree-sync-paths:
  copy: [project.txt]
workflows:
  - name: w
    on_complete: none
    worktree-sync-paths:
      copy: [copied.txt]
      link: [linked.txt]
"# + STEPS),
    );
    sync_probe(&h);
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.wait_status(1, "completed");
    let got = listing(&h, "sync.txt");
    for want in ["copied.txt copy", "linked.txt link", "project.txt absent"] {
        if !got.contains(want) {
            errorf!(h, "sync listing {got:?} lacks {want:?}");
        }
    }
}

#[test]
fn TestWKeyA_SyncPaths_EmptyFallsBackToProject() {
    let h = H::new();
    sync_sources(&h);
    h.write_config(
        &(header(&h)
            + r#"worktree-sync-paths:
  copy: [project.txt]
workflows:
  - name: w
    on_complete: none
    worktree-sync-paths: {}
"# + STEPS),
    );
    sync_probe(&h);
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.wait_status(1, "completed");
    let got = listing(&h, "sync.txt");
    if !got.contains("project.txt copy") {
        errorf!(h, "sync listing {got:?}, want the project path copied");
    }
}

#[test]
fn TestWKeyA_SyncPaths_PlainListRejected() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        &config(
            &h,
            &with_steps("  - name: w\n    worktree-sync-paths: [a.txt]\n"),
        ),
    );
    let (out, code) = validate(&h, &[]);
    if code == 0 {
        errorf!(h, "validate accepted the plain-list shorthand\n{out}");
    }
}

fn touch(h: &H, name: &str) -> String {
    format!("touch {}/{name}", h.root)
}

fn marker_exists(h: &H, name: &str) -> bool {
    exists(&format!("{}/{name}", h.root))
}

#[test]
fn TestWKeyA_SetupCommands_OverrideIndependently() {
    let h = H::new();
    let yaml = header(&h)
        + &format!(
            r#"worktree-setup-command: "{}"
worktree-setup-commands:
  - "{}"
workflows:
  - name: list-only
    on_complete: none
    worktree-setup-commands:
      - "{}"
"#,
            touch(&h, "project-single"),
            touch(&h, "project-list"),
            touch(&h, "workflow-list")
        )
        + STEPS;
    h.write_config(&yaml);
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "list-only", "input"]);
    h.wait_status(1, "completed");
    for (name, want) in [
        ("project-single", true),
        ("workflow-list", true),
        ("project-list", false),
    ] {
        let got = marker_exists(&h, name);
        if got != want {
            errorf!(h, "marker {name} exists = {got}, want {want}");
        }
    }
}

#[test]
fn TestWKeyA_SetupCommands_SingleOverridesAndEmptyFallsBack() {
    let h = H::new();
    let yaml = header(&h)
        + &format!(
            r#"worktree-setup-command: "{}"
worktree-setup-commands:
  - "{}"
workflows:
  - name: single
    on_complete: none
    worktree-setup-command: "{}"
"#,
            touch(&h, "project-single"),
            touch(&h, "project-list"),
            touch(&h, "workflow-single")
        )
        + STEPS
        + r#"  - name: empty
    on_complete: none
    worktree-setup-command: ""
    worktree-setup-commands: []
"# + STEPS;
    h.write_config(&yaml);
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "single", "input"]);
    h.wait_status(1, "completed");
    for (name, want) in [
        ("workflow-single", true),
        ("project-list", true),
        ("project-single", false),
    ] {
        let got = marker_exists(&h, name);
        if got != want {
            errorf!(
                h,
                "after single override: marker {name} exists = {got}, want {want}"
            );
        }
    }

    h.must_sakusen(&["create", "--title", "t2", "-w", "empty", "input"]);
    h.wait_status(2, "completed");
    if !marker_exists(&h, "project-single") {
        errorf!(
            h,
            "empty workflow value did not fall back to the project setup command"
        );
    }
}

fn tmux_config(h: &H, workflow_line: &str) -> String {
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: tmux\n    command: \"{}\"\npoll_interval: 100ms\ngit:\n  base_branch: main\ntmux-setup-command: \"{}\"\nworkflows:\n  - name: w\n    on_complete: none\n{workflow_line}{STEPS}",
        h.stub_path,
        touch(h, "project-tmux")
    )
}

#[test]
fn TestWKeyA_TmuxSetup_WorkflowOverridesProject() {
    let h = H::new();
    h.write_config(&tmux_config(
        &h,
        &format!("    tmux-setup-command: {:?}\n", touch(&h, "workflow-tmux")),
    ));
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.eventually(WAIT, "workflow tmux setup ran", || {
        marker_exists(&h, "workflow-tmux")
    });
    h.consistently(
        Duration::from_millis(500),
        "project tmux setup did not run",
        || !marker_exists(&h, "project-tmux"),
    );
}

#[test]
fn TestWKeyA_TmuxSetup_EmptyFallsBackToProject() {
    let h = H::new();
    h.write_config(&tmux_config(&h, "    tmux-setup-command: \"\"\n"));
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.eventually(WAIT, "project tmux setup ran", || {
        marker_exists(&h, "project-tmux")
    });
}

#[test]
fn TestWKeyA_TmuxSetup_ClaudeCommandRejected() {
    subtests(
        &[Case::new(
            "removed-variable",
            with_steps("  - name: w\n    tmux-setup-command: \"x {{claude_command}}\"\n"),
        )
        .want(r#"workflow "w" tmux-setup-command: template variable {{claude_command}} was removed — use {{agent_command}} or {{run_agent}}"#)],
        check_case,
    );
}

#[test]
fn TestWKeyA_Notifications_Validation() {
    subtests(
        &[
            Case::new(
                "all-switches",
                with_steps(
                    "  - name: w\n    notifications:\n      on_complete: false\n      on_failed: true\n      on_waiting_input: false\n",
                ),
            ),
            Case::new(
                "unknown-key",
                with_steps("  - name: w\n    notifications:\n      bogus: true\n"),
            )
            .want(r#"notifications: unknown field "bogus" (valid: on_complete, on_failed, on_waiting_input, notify_if)"#),
            Case::new(
                "no-enabled-key",
                with_steps("  - name: w\n    notifications:\n      enabled: true\n"),
            )
            .want(r#"notifications: unknown field "enabled""#),
        ],
        check_case,
    );
}

fn notify_global(on_complete: bool) -> String {
    format!("notifications:\n  enabled: true\n  on_complete: {on_complete}\n")
}

#[test]
fn TestWKeyA_Notifications_WorkflowDisablesGlobalOn() {
    let h = H::new();
    h.write_global_config(&notify_global(true));
    h.write_config(&config(
        &h,
        &(with_steps("  - name: quiet\n    on_complete: none\n    notifications:\n      on_complete: false\n")
            + &with_steps("  - name: loud\n    on_complete: none\n")),
    ));
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "quiet", "-w", "quiet", "input"]);
    h.wait_status(1, "completed");
    h.consistently(
        Duration::from_secs(1),
        "no notification for the quiet task",
        || h.notifications().is_empty(),
    );

    h.must_sakusen(&["create", "--title", "loud", "-w", "loud", "input"]);
    h.wait_status(2, "completed");
    h.eventually(WAIT, "notification from the global switch", || {
        !h.notifications().is_empty()
    });
}

#[test]
fn TestWKeyA_Notifications_WorkflowEnablesGlobalOff() {
    let h = H::new();
    h.write_global_config(&notify_global(false));
    h.write_config(&config(
        &h,
        &with_steps(
            "  - name: w\n    on_complete: none\n    notifications:\n      on_complete: true\n",
        ),
    ));
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.wait_status(1, "completed");
    h.eventually(WAIT, "notification from the workflow override", || {
        !h.notifications().is_empty()
    });
}

fn notify_if_workflow(body: &str) -> String {
    with_steps(&format!(
        "  - name: w\n    notifications:\n      notify_if:\n{body}"
    ))
}
const MARKER_REQUIRED: &str =
    "notifications.notify_if: `marker` is required with `step_context_contains`";

#[test]
fn TestWKeyA_NotifyIf_Validation() {
    subtests(
        &[
            Case::new("nonempty", notify_if_workflow("        step_context_nonempty: s\n")),
            Case::new(
                "contains",
                notify_if_workflow("        step_context_contains: s\n        marker: NEW\n"),
            ),
            Case::new("unknown-key", notify_if_workflow("        bogus: x\n")).want(
                r#"notify_if: unknown field "bogus" (valid: step_context_nonempty, step_context_contains, marker)"#,
            ),
            Case::new(
                "both-forms",
                notify_if_workflow(
                    "        step_context_nonempty: s\n        step_context_contains: s\n        marker: m\n",
                ),
            )
            .want("notifications.notify_if: set exactly one of `step_context_nonempty` or `step_context_contains`, not both"),
            Case::new(
                "neither-form",
                with_steps("  - name: w\n    notifications:\n      notify_if: {}\n"),
            )
            .want("notifications.notify_if: set one of `step_context_nonempty` or `step_context_contains`"),
            Case::new("missing-marker", notify_if_workflow("        step_context_contains: s\n"))
                .want(MARKER_REQUIRED),
            Case::new(
                "blank-marker",
                notify_if_workflow("        step_context_contains: s\n        marker: \"  \"\n"),
            )
            .want(MARKER_REQUIRED),
            Case::new(
                "marker-with-nonempty",
                notify_if_workflow("        step_context_nonempty: s\n        marker: m\n"),
            )
            .want("notifications.notify_if: `marker` is only valid with `step_context_contains`"),
            Case::new("unknown-step", notify_if_workflow("        step_context_nonempty: ghost\n"))
                .want(r#"notifications.notify_if: step "ghost" does not exist"#),
            Case::new(
                "parallel-branch-is-a-step",
                "  - name: w\n    notifications:\n      notify_if:\n        step_context_nonempty: b1\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - name: b1\n              prompt: p\n",
            ),
            Case::new(
                "fanout-node-is-a-step",
                with_steps("  - name: child\n")
                    + "  - name: w\n    notifications:\n      notify_if:\n        step_context_nonempty: n1\n    steps:\n      - name: f\n        fanout:\n          nodes:\n            - name: n1\n              workflow: child\n              input: x\n",
            ),
        ],
        check_case,
    );
}

const DUPLICATE_STEP: &str =
    r#"duplicate step name "x" (steps and parallel branches share one namespace)"#;

#[test]
fn TestWKeyA_StepName_Rules() {
    subtests(
        &[
            Case::new("missing", "  - name: w\n    steps:\n      - prompt: p\n")
                .want("step 0 is missing a name"),
            Case::new(
                "duplicate-steps",
                "  - name: w\n    steps:\n      - name: x\n        prompt: p\n      - name: x\n        prompt: p\n",
            )
            .want(DUPLICATE_STEP),
            Case::new(
                "step-and-branch",
                "  - name: w\n    steps:\n      - name: x\n        prompt: p\n      - name: g\n        parallel:\n          branches:\n            - name: x\n              prompt: p\n",
            )
            .want(DUPLICATE_STEP),
            Case::new(
                "two-branches",
                "  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - name: x\n              prompt: p\n            - name: x\n              prompt: p\n",
            )
            .want(DUPLICATE_STEP),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_StepName_SlashRejected() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        &config(
            &h,
            "  - name: w\n    steps:\n      - name: a/b\n        prompt: p\n",
        ),
    );
    let (out, code) = validate(&h, &[]);
    if code == 0 || !out.contains("a/b") {
        errorf!(
            h,
            "validate: exit {code}, want a failure naming the step\n{out}"
        );
    }
}

#[test]
fn TestWKeyA_Prompt_LoadRules() {
    subtests(
        &[
            Case::new("missing-accepted", "  - name: w\n    steps:\n      - name: s\n"),
            Case::new(
                "empty-accepted",
                "  - name: w\n    steps:\n      - name: s\n        prompt: \"\"\n",
            ),
            Case::new(
                "include-resolves",
                "  - name: w\n    steps:\n      - name: s\n        prompt: \"{{prompt.craft}}\"\n",
            )
            .file(".sakusen/prompts/craft.md", "craft\n"),
            Case::new(
                "step-include-missing",
                "  - name: w\n    steps:\n      - name: s\n        prompt: \"{{prompt.ghost}}\"\n",
            )
            .want(r#"workflow "w": step "s": prompt: "#),
            Case::new(
                "branch-include-missing",
                "  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - name: b1\n              prompt: \"{{prompt.ghost}}\"\n",
            )
            .want(r#"workflow "w": step "g": branch "b1": prompt: "#),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Prompt_SentToAgent() {
    let h = H::new();
    h.write_config(&config(
        &h,
        "  - name: w\n    on_complete: none\n    steps:\n      - name: s\n        prompt: \"PROMPT-MARKER {{task.input}}\"\n",
    ));
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "the-input"]);
    let prompt = h.captured_prompt(1, "s");
    if !prompt.contains("PROMPT-MARKER the-input") {
        errorf!(h, "prompt = {prompt:?}");
    }
    h.wait_status(1, "completed");
}

fn timeout_workflow(value: &str) -> String {
    format!(
        "  - name: w\n    steps:\n      - name: s\n        prompt: p\n        timeout: {value:?}\n"
    )
}

#[test]
fn TestWKeyA_Timeout_ValidValuesAccepted() {
    subtests(
        &[
            Case::new("minutes", timeout_workflow("30m")),
            Case::new("compound", timeout_workflow("1h30m")),
            Case::new("absent", with_steps("  - name: w\n")),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Timeout_ParallelGroupIsBranchFallback() {
    let h = H::new();
    h.write_config(&config(
        &h,
        r#"  - name: w
    on_complete: none
    retry: {max_attempts: 0}
    steps:
      - name: g
        timeout: 1s
        parallel:
          branches:
            - name: slow
              prompt: p
"#,
    ));
    h.hook("slow", "sleep 25");
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "w", "input"]);
    h.wait_status_in(1, "failed", WAIT);
}

#[test]
fn TestWKeyA_Timeout_MalformedRejected() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        &config(
            &h,
            "  - name: w\n    steps:\n      - name: s\n        prompt: p\n        timeout: soon\n",
        ),
    );
    let (out, code) = validate(&h, &[]);
    if code == 0 || !out.contains("timeout") {
        errorf!(
            h,
            "validate: exit {code}, want a failure naming the timeout\n{out}"
        );
    }
}

#[test]
fn TestWKeyA_Human_Rejections() {
    subtests(
        &[
            Case::new(
                "accepted-on-agent-step",
                "  - name: w\n    steps:\n      - name: s\n        prompt: p\n        human: true\n",
            ),
            Case::new(
                "loop-step",
                "  - name: w\n    steps:\n      - name: a\n        prompt: p\n      - name: b\n        prompt: p\n        human: true\n        loop:\n          goto: a\n          max_iterations: 2\n",
            )
            .want(r#"step "b": loop steps cannot have human: true"#),
            Case::new(
                "parallel-group",
                "  - name: w\n    steps:\n      - name: g\n        human: true\n        parallel:\n          branches:\n            - name: b1\n              prompt: p\n",
            )
            .want(r#"step "g""#),
            Case::new(
                "parallel-branch",
                "  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - name: b1\n              prompt: p\n              human: true\n",
            )
            .want(r#"step "g": branch "b1" cannot have human: true"#),
            Case::new(
                "advance-explicit",
                "  - name: w\n    steps:\n      - name: s\n        prompt: p\n        human: true\n        advance: explicit\n",
            )
            .want(r#"step "s": advance: explicit cannot be combined with human: true"#),
            Case::new(
                "fanout-child",
                "  - name: child\n    steps:\n      - name: c\n        prompt: p\n        human: true\n  - name: w\n    steps:\n      - name: f\n        fanout:\n          nodes:\n            - name: n1\n              workflow: child\n              input: x\n",
            )
            .want("has human: true (fanout children cannot wait on a human gate)"),
        ],
        check_case,
    );
}

#[test]
fn TestWKeyA_Human_ListedPerStep() {
    let h = H::new();
    h.write_config(&config(
        &h,
        "  - name: w\n    steps:\n      - name: gate\n        prompt: p\n        human: true\n      - name: plain\n        prompt: p\n",
    ));
    h.start_daemon();

    let steps = step_list(&workflows(&h)["w"]);
    if steps.len() != 2 || steps[0]["human"].as_bool() != Some(true) {
        fatalf!(h, "steps = {steps:?}");
    }
    if let Some(v) = steps[1].get("human")
        && v.as_bool() != Some(false)
    {
        errorf!(h, "default human = {v}, want false");
    }
}

#[test]
fn TestWKeyA_RetryAndIdleTimeout_ListedByListWorkflows() {
    let h = H::new();
    h.write_config(&config(
        &h,
        r#"  - name: tuned
    idle_timeout: 0
    retry:
      max_attempts: 2
      backoff_min: 1s
      backoff_max: 2s
      quota_wait: "0"
      max_resumes: 0
    steps:
      - name: s
        prompt: p
        idle_timeout: 90s
        retry: {max_attempts: 1, backoff_max: 1s, backoff_min: 1s}
      - name: g
        idle_timeout: 0s
        retry: {max_attempts: 0}
        parallel:
          branches:
            - {name: b, prompt: p, idle_timeout: 1m, retry: {max_resumes: 1}}
"#,
    ));
    h.start_daemon();

    let got = workflows(&h);
    let Some(wf) = got.get("tuned") else {
        fatalf!(h, "workflow \"tuned\" not listed: {got:?}");
    };
    let names = step_names(wf);
    if names != "s,g" {
        errorf!(h, "steps {names:?}, want \"s,g\"");
    }
    let branch = &step_list(wf)
        .get(1)
        .map(|g| g["parallel"]["branches"][0]["name"].clone())
        .unwrap_or_default();
    if branch != "b" {
        errorf!(h, "group g: first branch {branch:?}, want \"b\"\n{wf}");
    }
}
