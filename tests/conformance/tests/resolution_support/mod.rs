// Each test binary including this module uses only part of it.
#![allow(dead_code)]

use conformance::prelude::*;

// These wait far longer than a healthy run needs, to absorb a loaded machine.
pub const RES_HOLD_LIMIT: Duration = Duration::from_secs(30);
pub const RES_CONFIG_WAIT: Duration = Duration::from_secs(30);
pub const RES_STATUS_LIMIT: Duration = Duration::from_secs(60);

pub const RES_SIMPLE: &str = "workflows:
  - name: simple
    steps:
      - name: implementing
        prompt: \"Implement the task\"
";

pub const RES_STEP_BODY: &str = "steps:\n  - name: s\n    prompt: x\n";

// A not-before time no test run reaches.
const RES_FAR_FUTURE: &str = "2099-01-01T00:00:00Z";

pub fn res_wait_status(h: &H, id: u64, status: &str) {
    h.wait_status_in(id, status, RES_STATUS_LIMIT);
}

/// A project-config prefix defining the stub agent and no workflows.
pub fn res_base(h: &H) -> String {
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

pub fn res_inline(name: &str) -> String {
    format!("  - name: {name}\n    steps:\n      - name: s\n        prompt: x\n")
}

pub fn res_write_global_yml(h: &H, body: &str) {
    h.write_file(&format!("{}/sakusen/config.yml", h.home), body);
}

pub fn res_load_fails(h: &H, want: &str) {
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

pub fn res_load_ok(h: &H) {
    let out = h.sakusen(&["version"]);
    if out.code != 0 {
        errorf!(h, "load failed: code={} stderr={:?}", out.code, out.stderr);
    }
}

pub fn res_validate_fails(h: &H, want: &str, args: &[&str]) {
    let mut all = vec!["validate"];
    all.extend_from_slice(args);
    let out = h.sakusen(&all);
    if out.code == 0 || !out.stderr.contains(want) {
        errorf!(
            h,
            "code={} stdout={:?} stderr={:?}, want a failure containing {want:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

pub fn res_validate_ok(h: &H, args: &[&str]) -> String {
    let mut all = vec!["validate"];
    all.extend_from_slice(args);
    let out = h.sakusen(&all);
    if out.code != 0 {
        errorf!(
            h,
            "validate failed: code={} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    out.stdout
}

/// Runs an MCP tool expected to succeed and decodes its JSON text.
pub fn res_call(h: &H, m: &Mcp, tool: &str, args: Value) -> Value {
    let (text, is_err) = m.must_call(tool, args);
    if is_err {
        fatalf!(h, "{tool} returned an error: {text}");
    }
    match serde_json::from_str(&text) {
        Ok(out) => out,
        Err(e) => fatalf!(h, "{tool} returned non-JSON {text:?}: {e}"),
    }
}

pub fn res_workflows(h: &H, m: &Mcp, project: &str) -> Vec<Value> {
    res_call(h, m, "list_workflows", json!({"project_path": project}))["workflows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

pub fn res_names(wfs: &[Value]) -> Vec<String> {
    wfs.iter().map(|wf| res_str(wf, "name")).collect()
}

pub fn res_find(h: &H, wfs: &[Value], name: &str) -> Value {
    match wfs.iter().find(|wf| wf["name"].as_str() == Some(name)) {
        Some(wf) => wf.clone(),
        None => fatalf!(h, "workflow {name:?} not listed in {:?}", res_names(wfs)),
    }
}

pub fn res_step_names(wf: &Value) -> Vec<String> {
    wf["steps"]
        .as_array()
        .map(|steps| steps.iter().map(|step| res_str(step, "name")).collect())
        .unwrap_or_default()
}

pub fn res_first_step_agent(wf: &Value) -> String {
    res_str(&wf["steps"][0], "agent")
}

pub fn res_create(h: &H, args: &[&str]) {
    let mut all = vec!["create", "--title", "t"];
    all.extend_from_slice(args);
    h.must_sakusen(&all);
}

/// Blocks the step until `res_release` is called with the same name.
pub fn res_hold(h: &H, step: &str, name: &str) {
    let release = format!("{}/release-{name}", h.root);
    h.hook(
        step,
        &format!(
            "i=0; while [ ! -f {release:?} ] && [ $i -lt 1600 ]; do sleep 0.05; i=$((i+1)); done"
        ),
    );
}

pub fn res_release(h: &H, name: &str) {
    h.write_file(&format!("{}/release-{name}", h.root), "go\n");
}

pub fn res_str(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or("").to_string()
}

pub fn res_bool(value: &Value, key: &str) -> bool {
    value[key].as_bool().unwrap_or(false)
}

pub fn res_read_file(h: &H, path: &str) -> String {
    match std::fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    }
}

pub fn res_exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

/// Defines the workflows for a task parked by `res_park_task`.
pub fn res_parked_config(h: &H, listing: &str) -> String {
    format!("{}workflows:\n{listing}", res_base(h))
}

/// Creates task 1 pending behind a far-future not-before time, so nothing
/// resolves its workflow until `res_start_parked` runs it.
pub fn res_park_task(h: &H) {
    h.start_daemon();
    res_create(
        h,
        &[
            "--workflow",
            "two",
            "--not-before",
            RES_FAR_FUTURE,
            "parked",
        ],
    );
    h.consistently(
        Duration::from_millis(500),
        "the parked task has not launched",
        || h.stub_calls("step").is_empty(),
    );
}

pub fn res_start_parked(h: &H) {
    h.must_sakusen(&["start", "1"]);
    res_wait_status(h, 1, "completed");
}

pub fn res_workflow_two(prompt: &str) -> String {
    format!("  - name: two\n    steps:\n      - name: work\n        prompt: {prompt:?}\n")
}

pub fn res_project_list(h: &H) -> Vec<Value> {
    let m = h.mcp();
    res_workflows(h, &m, &h.project_dir)
}
