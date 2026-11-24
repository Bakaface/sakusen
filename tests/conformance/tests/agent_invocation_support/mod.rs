#![allow(dead_code)]

use conformance::harness::setup_fail;
use conformance::prelude::*;
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::os::unix::fs::PermissionsExt;

/// Long because these tests share a machine with the whole suite.
pub const AGENT_WAIT: Duration = Duration::from_secs(60);

pub const AGENT_WF: &str = "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p}\n";

/// Assembles a project config keeping worktrees after completion, so tests can
/// read the files a spawn left in the checkout.
pub fn agent_yaml(agents: &str, workflows: &str) -> String {
    format!(
        "agents:\n{agents}poll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\n{workflows}"
    )
}

pub fn default_yaml(agent: &str, agents: &str, workflows: &str) -> String {
    format!("default_agent: {agent}\n{}", agent_yaml(agents, workflows))
}

/// One agent record line with only a command.
pub fn command_agent(name: &str, command: &str) -> String {
    format!("  {name}: {{command: {command:?}}}\n")
}

pub fn tmux_agent(name: &str, command: &str) -> String {
    format!("  {name}: {{mode: tmux, command: {command:?}}}\n")
}

/// Writes an executable bash script under the sandbox root.
pub fn agent_script(h: &H, name: &str, body: &str) -> String {
    let path = format!("{}/{name}", h.root);
    h.write_file(&path, &format!("#!/usr/bin/env bash\n{body}"));
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o755)) {
        setup_fail(&format!("chmod {name}: {e}"));
    }
    path
}

pub fn agent_create(h: &H, args: &[&str]) {
    let mut all = vec!["create", "--title", "agent task"];
    all.extend_from_slice(args);
    all.push("agent task input");
    h.must_sakusen(&all);
}

pub fn agent_wait_status(h: &H, id: i32, status: &str) {
    h.wait_status_in(id, status, AGENT_WAIT);
}

pub fn agent_field(h: &H, id: i32, key: &str) -> String {
    h.task(id)[key].as_str().unwrap_or("").to_string()
}

pub fn agent_worktree(h: &H, id: i32) -> String {
    let mut path = String::new();
    h.eventually(AGENT_WAIT, "task has a worktree", || {
        path = agent_field(h, id, "worktree_path");
        !path.is_empty()
    });
    path
}

pub fn agent_read(h: &H, path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(body) => body,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    }
}

pub fn agent_exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

pub fn agent_logs(h: &H, id: i32) -> String {
    let id = id.to_string();
    let out = h.sakusen(&["logs", &id]);
    if out.code != 0 {
        fatalf!(h, "logs {id}: exit {}: {}", out.code, out.stderr);
    }
    out.stdout
}

/// A stub invocation; a step that never ran reads as an empty call.
#[derive(Debug, Default, Clone)]
pub struct Call {
    pub step: String,
    pub cwd: String,
    pub env: HashMap<String, String>,
}

impl Call {
    pub fn var(&self, key: &str) -> &str {
        self.env.get(key).map_or("", String::as_str)
    }

    pub fn has(&self, key: &str) -> bool {
        self.env.contains_key(key)
    }
}

pub fn agent_calls(h: &H, purpose: &str) -> Vec<Call> {
    h.stub_calls(purpose)
        .into_iter()
        .map(|c| Call {
            step: c.step,
            cwd: c.cwd,
            env: c.env,
        })
        .collect()
}

#[derive(Debug)]
pub struct Calls(HashMap<String, Call>);

impl Calls {
    pub fn step(&self, name: &str) -> Call {
        self.0.get(name).cloned().unwrap_or_default()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

pub fn agent_calls_by_step(h: &H) -> Calls {
    Calls(
        agent_calls(h, "step")
            .into_iter()
            .map(|c| (c.step.clone(), c))
            .collect(),
    )
}

/// Returns get_task's step rows as an object keyed by step name.
pub fn agent_steps(h: &H, id: i32) -> Value {
    let (text, is_err) = h
        .mcp()
        .must_call("get_task", json!({"task_id": id, "include_steps": true}));
    if is_err {
        fatalf!(h, "get_task: {text}");
    }
    let resp: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode get_task: {e}\n{text}"),
    };
    let rows: serde_json::Map<String, Value> = resp["steps"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| (row["name"].as_str().unwrap_or("").to_string(), row.clone()))
                .collect()
        })
        .unwrap_or_default();
    Value::Object(rows)
}

/// One `validate` run against a fresh installation.
pub struct Case {
    name: &'static str,
    yaml: String,
    /// The user-level config.
    global: &'static str,
    /// A substring of the validate error; empty when the config is valid.
    want: String,
}

impl fmt::Debug for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

impl Case {
    pub fn new(name: &'static str, yaml: impl Into<String>) -> Case {
        Case {
            name,
            yaml: yaml.into(),
            global: "",
            want: String::new(),
        }
    }

    pub fn global(mut self, global: &'static str) -> Case {
        self.global = global;
        self
    }

    pub fn want(mut self, want: impl Into<String>) -> Case {
        self.want = want.into();
        self
    }
}

pub fn validate_case(c: &Case) {
    let h = H::new();
    if !c.global.is_empty() {
        h.write_global_config(c.global);
    }
    h.write_file(".sakusen.yml", &c.yaml);
    let got = h.sakusen(&["validate"]);
    let out = format!("{}{}", got.stdout, got.stderr);
    if c.want.is_empty() {
        if got.code != 0 {
            errorf!(h, "validate: exit {}, want valid\n{out}", got.code);
        }
        return;
    }
    if got.code == 0 || !out.contains(&c.want) {
        errorf!(
            h,
            "validate: exit {}, want failure containing {:?}\n{out}",
            got.code,
            c.want
        );
    }
}
