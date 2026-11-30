#![allow(dead_code)]
use conformance::harness::StubCall;
use conformance::prelude::*;
use std::fs;

pub const WAIT: Duration = Duration::from_secs(45);
/// Top-level YAML that lets a failing step fail its task at once.
pub const NO_RETRY: &str = "retry: {max_attempts: 0}\n";

/// Replaces each `<>` in `template` with the next argument.
pub fn fill(template: &str, args: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = template;
    for arg in args {
        let Some((head, tail)) = rest.split_once("<>") else {
            break;
        };
        out.push_str(head);
        out.push_str(arg);
        rest = tail;
    }
    out.push_str(rest);
    out
}

pub fn root_path(h: &H, name: &str) -> String {
    format!("{}/{name}", h.root)
}

/// A config with a headless stub, a second headless agent and a tmux agent.
/// `top` is extra top-level YAML; `workflows` is the list body.
pub fn wfc_yaml(h: &H, on_complete: &str, top: &str, workflows: &str) -> String {
    let stub = &h.stub_path;
    fill(
        r#"default_agent: stub
agents:
  stub: {mode: headless, command: "<>"}
  other: {mode: headless, command: "<>"}
  tm: {mode: tmux, command: "<>"}
summarizer:
  agent: stub
poll_interval: 100ms
git:
  base_branch: main
on_complete: <>
<>workflows:
<>"#,
        &[stub, stub, stub, on_complete, top, workflows],
    )
}

/// One `sakusen validate` run over a list of workflow bodies; `want` is a
/// required output fragment, or empty when the config is valid.
pub struct WfcCase {
    name: &'static str,
    top: String,
    body: String,
    want: String,
}

pub fn case(name: &'static str, body: impl Into<String>) -> WfcCase {
    WfcCase {
        name,
        top: String::new(),
        body: body.into(),
        want: String::new(),
    }
}

impl WfcCase {
    pub fn want(mut self, want: impl Into<String>) -> WfcCase {
        self.want = want.into();
        self
    }

    pub fn top(mut self, top: impl Into<String>) -> WfcCase {
        self.top = top.into();
        self
    }
}

pub fn wfc_validate(h: &H, cases: &[WfcCase]) {
    for (i, c) in cases.iter().enumerate() {
        h.sub(c.name, || {
            let rel = format!("cases/{i}/.sakusen.yml");
            h.write_file(&rel, &wfc_yaml(h, "none", &c.top, &c.body));
            let out = h.sakusen(&["validate", &rel]);
            let output = format!("{}{}", out.stdout, out.stderr);
            if c.want.is_empty() {
                if out.code != 0 {
                    errorf!(h, "want valid, got exit {}: {output}", out.code);
                }
                return;
            }
            if out.code == 0 || !output.contains(&c.want) {
                errorf!(
                    h,
                    "exit {}, output {output:?}, want failure containing {:?}",
                    out.code,
                    c.want
                );
            }
        });
    }
}

/// Wraps flow-style steps as workflow "w".
pub fn one_workflow(steps: &[&str]) -> String {
    let mut out = String::from("  - name: w\n    steps:\n");
    for step in steps {
        out.push_str(&format!("      - {step}\n"));
    }
    out
}

pub fn wfc_create(h: &H, workflow: &str, extra: &[&str]) {
    let mut args = vec!["create", "--title", "t", "--workflow", workflow];
    args.extend_from_slice(extra);
    args.push("task input");
    h.must_sakusen(&args);
}

pub fn wfc_run(h: &H, yaml: &str) -> Mcp {
    h.write_config(yaml);
    h.start_daemon();
    h.mcp()
}

pub fn hold_script(h: &H, name: &str) -> String {
    fill(
        r#"touch "<>"
i=0; while [ ! -f "<>" ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done
"#,
        &[
            &root_path(h, &format!("started-{name}")),
            &root_path(h, &format!("release-{name}")),
        ],
    )
}

/// Blocks the step until `release` is called with the same name.
pub fn hold(h: &H, step: &str, name: &str) {
    h.hook(step, &hold_script(h, name));
}

pub fn release(h: &H, name: &str) {
    h.write_file(&root_path(h, &format!("release-{name}")), "go\n");
}

pub fn started(h: &H, name: &str) -> bool {
    exists(&root_path(h, &format!("started-{name}")))
}

pub fn wait_started(h: &H, name: &str) {
    h.eventually(WAIT, &format!("{name} started"), || started(h, name));
}

pub fn get_task(h: &H, m: &Mcp, id: i64) -> Value {
    let (text, is_err) = m.must_call(
        "get_task",
        json!({"task_id": id, "include_steps": true, "include_step_contexts": true}),
    );
    if is_err {
        fatalf!(h, "get_task {id}: {text}");
    }
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "decode get_task: {e}\n{text}"),
    }
}

pub fn task_info(h: &H, m: &Mcp, id: i64) -> Value {
    get_task(h, m, id)["task"].clone()
}

pub fn want_steps(h: &H, m: &Mcp, id: i64, want: &[(&str, &str)]) {
    let task = get_task(h, m, id);
    let rows = task["steps"].as_array().cloned().unwrap_or_default();
    for (name, status) in want {
        let got = rows
            .iter()
            .find(|row| row["name"] == *name)
            .and_then(|row| row["status"].as_str())
            .unwrap_or("");
        if got != *status {
            errorf!(h, "step {name:?} status = {got:?}, want {status:?} (all: {rows:?})");
        }
    }
}

pub fn branch_status(h: &H, m: &Mcp, id: i64, branch: &str) -> String {
    task_info(h, m, id)["branch_status"][branch]
        .as_str()
        .unwrap_or("")
        .to_string()
}

pub fn task_err(h: &H, id: i64) -> String {
    task_str(h, id, "error_message")
}

pub fn task_str(h: &H, id: i64, field: &str) -> String {
    h.task(id)[field].as_str().unwrap_or("").to_string()
}

pub fn task_log(h: &H, id: i64) -> String {
    let out = h.sakusen(&["logs", &id.to_string()]);
    if out.code != 0 {
        fatalf!(h, "logs {id}: exit {}: {}", out.code, out.stderr);
    }
    out.stdout
}

pub fn want_contains(h: &H, label: &str, got: &str, wants: &[&str]) {
    for want in wants {
        if !got.contains(want) {
            errorf!(h, "{label} lacks {want:?}:\n{got}");
        }
    }
}

pub fn step_calls(h: &H, step: &str) -> Vec<StubCall> {
    h.stub_calls("step")
        .into_iter()
        .filter(|c| c.step == step)
        .collect()
}

pub fn exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

pub fn branch_exists(h: &H, branch: &str) -> bool {
    let reference = format!("refs/heads/{branch}");
    h.git(&["rev-parse", "--verify", "--quiet", &reference]).code == 0
}

pub fn real_path(h: &H, p: &str) -> String {
    match fs::canonicalize(p) {
        Ok(resolved) => resolved.to_string_lossy().into_owned(),
        Err(e) => {
            errorf!(h, "resolve {p:?}: {e}");
            p.to_string()
        }
    }
}

pub fn read_lines(h: &H, path: &str) -> Vec<String> {
    match fs::read_to_string(path) {
        Ok(data) => data
            .trim_end_matches('\n')
            .split('\n')
            .map(str::to_string)
            .collect(),
        Err(e) => fatalf!(h, "read {path}: {e}"),
    }
}

/// Number of elements of a JSON array or keys of a JSON object; 0 otherwise.
pub fn json_len(v: &Value) -> usize {
    match v {
        Value::Array(a) => a.len(),
        Value::Object(o) => o.len(),
        _ => 0,
    }
}

/// The `list_workflows` result, which may be a bare array or wrapped in an object.
pub fn list_workflows(h: &H, m: &Mcp) -> Vec<Value> {
    let (text, _) = m.must_call("list_workflows", json!({}));
    let decoded: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "decode list_workflows: {e}\n{text}"),
    };
    let list = if decoded.is_array() {
        &decoded
    } else {
        &decoded["workflows"]
    };
    list.as_array().cloned().unwrap_or_default()
}
