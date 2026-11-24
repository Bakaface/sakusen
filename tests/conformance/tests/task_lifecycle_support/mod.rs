#![allow(dead_code)]
use conformance::harness::setup_fail;
use conformance::prelude::*;
use std::fmt::Display;
use std::fs;
use std::os::unix::fs::PermissionsExt;

pub const TASK_WAIT: Duration = Duration::from_secs(45);
// Keeps a task pending for the length of a test.
pub const FAR_FUTURE: &str = "2099-01-02T15:04:05Z";

pub const SIMPLE_WF: &str = r#"  - name: simple
    steps:
      - name: implementing
        prompt: "Implement the task"
"#;

pub const GATE_WF: &str = r#"  - name: gated
    steps:
      - name: holding
        prompt: "Hold"
"#;

pub const HUMAN_WF: &str = r#"  - name: human
    steps:
      - name: implementing
        prompt: "Implement the task"
      - name: approve
        human: true
        prompt: "Human review step"
"#;

pub const TMUX_WF: &str = r#"  - name: tmuxy
    steps:
      - name: pane
        agent: tm
        prompt: "Pane step"
"#;

/// A config whose default agent is the stub. `git` extends the git block, `top`
/// adds top-level keys and `workflows` follows `workflows:`.
pub fn task_yaml(h: &H, git: &str, top: &str, workflows: &str) -> String {
    let stub = &h.stub_path;
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: \"{stub}\"\n  tm:\n    mode: tmux\n    command: \"{stub}\"\n  claude-tmux:\n    mode: tmux\n    command: \"{stub}\"\npoll_interval: 100ms\ngit:\n  base_branch: main\n{git}on_complete: merge\n{top}workflows:\n{workflows}"
    )
}

pub fn task_start(h: &H, git: &str, top: &str, workflows: &str) {
    h.write_config(&task_yaml(h, git, top, workflows));
    h.start_daemon();
}

/// Like `task_start`, plus the headless agent `sum` running `script`, for a
/// `summarizer:` block in `top` to name.
pub fn task_start_with_sum_agent(h: &H, script: &str, top: &str, workflows: &str) {
    h.write_config(&task_yaml(h, "", top, workflows).replacen(
        "agents:\n",
        &format!("agents:\n  sum:\n    mode: headless\n    command: {script:?}\n"),
        1,
    ));
    h.start_daemon();
}

/// A hook body that marks the step as started and waits, bounded, for the gate.
pub fn task_hold(gate: &str) -> String {
    format!(
        r#"touch "$HOME/started-{gate}"
i=0
while [ ! -e "$HOME/{gate}" ] && [ "$i" -lt 1200 ]; do
  sleep 0.05
  i=$((i+1))
done
"#
    )
}

pub fn task_await_started(h: &H, gate: &str) {
    let path = format!("{}/started-{gate}", h.home);
    h.eventually(TASK_WAIT, &format!("step holding on {gate}"), || {
        task_path_exists(&path)
    });
}

pub fn task_open(h: &H, gate: &str) {
    h.write_file(&format!("{}/{gate}", h.home), "");
}

pub fn task_path_exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

/// Writes an executable script under the test root and returns its path.
pub fn task_script(h: &H, name: &str, body: &str) -> String {
    let path = format!("{}/{name}", h.root);
    h.write_file(&path, &format!("#!/usr/bin/env bash\n{body}"));
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o755)) {
        setup_fail(&format!("chmod {name}: {e}"));
    }
    path
}

/// A summarizer that blocks until the gate opens and then runs `body`.
pub fn task_slow_summarizer(h: &H, gate: &str, body: &str) -> String {
    task_script(
        h,
        "slow-summarizer.sh",
        &format!("{}{body}", task_hold(gate)),
    )
}

pub fn task_id_from(h: &H, stdout: &str) -> i64 {
    let digits: String = stdout
        .split_once('#')
        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect())
        .unwrap_or_default();
    match digits.parse() {
        Ok(id) => id,
        Err(_) => fatalf!(h, "no task id in create output: {stdout:?}"),
    }
}

pub fn task_create(h: &H, args: &[&str]) -> i64 {
    let mut all = vec!["create"];
    all.extend_from_slice(args);
    task_id_from(h, &h.must_sakusen(&all))
}

pub fn task_decode(h: &H, text: &str) -> Value {
    match serde_json::from_str(text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "decode {text:?}: {e}"),
    }
}

pub fn task_call(h: &H, mcp: &Mcp, tool: &str, args: Value) -> String {
    let (text, is_err) = mcp.must_call(tool, args.clone());
    if is_err {
        fatalf!(h, "{tool} {args}: {text}");
    }
    text
}

pub fn task_mcp_create(h: &H, mcp: &Mcp, args: Value) -> Value {
    task_decode(h, &task_call(h, mcp, "create_task", args))
}

pub fn task_value_id(h: &H, task: &Value) -> i64 {
    match task["id"].as_i64() {
        Some(id) => id,
        None => fatalf!(h, "no id in {task}"),
    }
}

pub fn task_fails(h: &H, want: &str, args: &[&str]) {
    let out = h.sakusen(args);
    if out.code == 0 || !out.stderr.contains(want) {
        errorf!(
            h,
            "sakusen {args:?}: code={} stdout={:?} stderr={:?}, want failure containing {want:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

pub fn task_succeeds(h: &H, want: &str, args: &[&str]) {
    let out = h.sakusen(args);
    if out.code != 0 || !out.stdout.contains(want) {
        errorf!(
            h,
            "sakusen {args:?}: code={} stdout={:?} stderr={:?}, want success containing {want:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

pub fn task_mcp_fails(h: &H, mcp: &Mcp, want: &str, tool: &str, args: Value) {
    let (text, is_err) = mcp.must_call(tool, args.clone());
    if !is_err || !text.contains(want) {
        errorf!(
            h,
            "{tool} {args}: isErr={is_err} text={text:?}, want error containing {want:?}"
        );
    }
}

/// A missing or null field reads as the empty string.
pub fn task_field(h: &H, id: impl Display, field: &str) -> String {
    match &h.task(id)[field] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn task_expect(h: &H, id: impl Display + Copy, field: &str, want: &str) {
    let got = task_field(h, id, field);
    if got != want {
        errorf!(h, "task {id}: {field} = {got:?}, want {want:?}");
    }
}

/// Waits until identity refinement has moved the task out of init.
pub fn task_await_refined(h: &H, id: impl Display + Copy) {
    h.eventually(TASK_WAIT, "task leaves init", || {
        task_field(h, id, "status") != "init"
    });
}

pub fn task_ids(value: &Value) -> Vec<i64> {
    value
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

pub fn task_count(h: &H) -> usize {
    h.sakusen_json(&["tasks"]).as_array().map_or(0, Vec::len)
}
