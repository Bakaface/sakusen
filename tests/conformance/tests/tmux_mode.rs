#![allow(non_snake_case)]
use conformance::harness::{StubCall, setup_fail};
use conformance::prelude::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

/// Long because these tests share a machine with the whole suite.
const TMUX_WAIT: Duration = Duration::from_secs(30);

const TMUX_HOLD: &str = "exec sleep 120";

const TMUX_WORK_THEN_DONE: &str = r#"echo from-pane > pane.txt
printf '{}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s).json"
exec sleep 120"#;

/// A config with a headless default agent and the tmux agent `tm`.
fn tmux_yaml(h: &H, on_complete: &str, steps: &[&str]) -> String {
    let stub = &h.stub_path;
    let mut b = format!(
        r#"default_agent: stub
agents:
  stub: {{mode: headless, command: "{stub}"}}
  tm: {{mode: tmux, command: "{stub}"}}
summarizer:
  agent: stub
poll_interval: 100ms
max_workers: 4
git:
  base_branch: main
on_complete: {on_complete}
workflows:
  - name: w
    steps:
"#
    );
    for s in steps {
        b.push_str(&format!("      - {s}\n"));
    }
    b
}

const TMUX_ONE: [&str; 1] = ["{name: a, agent: tm, prompt: x}"];

/// A config whose default agent is a tmux script that records each spawn.
fn tmux_direct_yaml(h: &H) -> String {
    let path = format!("{}/spawn.sh", h.root);
    h.write_file(
        &path,
        r#"#!/usr/bin/env bash
printf 'prompt=%s\n' "$(cat "$SAKUSEN_PROMPT_FILE" 2>/dev/null)" >> "$HOME/spawns"
exec sleep 120
"#,
    );
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o755)) {
        setup_fail(&format!("chmod spawn.sh: {e}"));
    }
    format!(
        "default_agent: tm\nagents:\n  tm: {{mode: tmux, command: \"{path}\"}}\n  stub: {{mode: headless, command: \"{}\"}}\nsummarizer:\n  agent: stub\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nworkflows:\n  - name: w\n    steps:\n      - {{name: a, prompt: x}}\n",
        h.stub_path
    )
}

fn tmux_spawns(h: &H) -> Vec<String> {
    fs::read_to_string(format!("{}/spawns", h.home))
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

fn tmux_create(h: &H, title: &str) {
    h.must_sakusen(&["create", "--title", title, "tmux task input"]);
}

fn tmux_str(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

fn tmux_status(h: &H, id: i32) -> String {
    tmux_str(&h.task(id), "status")
}

/// Waits for exactly `n` sessions and returns their names.
fn tmux_await_sessions(h: &H, n: usize) -> Vec<String> {
    h.eventually(TMUX_WAIT, &format!("{n} tmux sessions"), || {
        h.tmux_sessions().len() == n
    });
    h.tmux_sessions()
}

/// Returns the first pane's `#{format}` value for a session, empty if gone.
fn tmux_pane(h: &H, session: &str, format: &str) -> String {
    let target = format!("={session}:");
    let out = h.tmux(&["list-panes", "-t", &target, "-F", format]);
    if out.code != 0 {
        return String::new();
    }
    out.stdout.lines().next().unwrap_or("").to_string()
}

fn tmux_session_for(h: &H, id: i32) -> Option<String> {
    let marker = format!("-{id}-");
    h.tmux_sessions().into_iter().find(|s| s.contains(&marker))
}

fn tmux_await_call(h: &H, step: &str, n: usize) -> StubCall {
    let mut found = None;
    h.eventually(TMUX_WAIT, &format!("{n} calls of step {step}"), || {
        let calls: Vec<_> = h
            .stub_calls("step")
            .into_iter()
            .filter(|c| c.step == step)
            .collect();
        found = calls.get(n - 1).cloned();
        found.is_some()
    });
    match found {
        Some(call) => call,
        None => fatalf!(h, "step {step} call {n} missing"),
    }
}

/// Publishes a turn-end sentinel atomically.
fn tmux_sentinel(h: &H, call: &StubCall) {
    let dir = call
        .env
        .get("SAKUSEN_DONE_DIR")
        .cloned()
        .unwrap_or_default();
    let prefix = call
        .env
        .get("SAKUSEN_DONE_PREFIX")
        .cloned()
        .unwrap_or_default();
    let tmp = format!("{dir}/.tmp-test");
    h.write_file(&tmp, "{}");
    if let Err(e) = fs::rename(&tmp, format!("{dir}/{prefix}-999.json")) {
        setup_fail(&format!("publish sentinel: {e}"));
    }
}

#[test]
fn TestTmux_Session_NamedProjectIDSlug() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "Naming Check");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let sessions = tmux_await_sessions(&h, 1);
    let slug = tmux_str(&h.task(1), "slug");
    if slug.is_empty() {
        fatalf!(h, "task has no slug: {:?}", h.task(1));
    }
    let want = format!("project-1-{slug}");
    if sessions[0] != want {
        errorf!(h, "session = {:?}, want {want:?}", sessions[0]);
    }
}

#[test]
fn TestTmux_Launch_KillsLegacySession() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    let out = h.tmux(&["new-session", "-d", "-s", "project-1", "sleep 120"]);
    if out.code != 0 {
        setup_fail(&format!("new-session project-1: {}", out.stderr));
    }
    tmux_create(&h, "legacy sweep");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    tmux_await_call(&h, "a", 1);
    let slug = tmux_str(&h.task(1), "slug");
    if slug.is_empty() {
        fatalf!(h, "task has no slug: {:?}", h.task(1));
    }
    let sessions = h.tmux_sessions();
    if sessions != vec![format!("project-1-{slug}")] {
        errorf!(h, "sessions = {sessions:?}, want only project-1-{slug}");
    }
}

#[test]
fn TestTmux_Pane_StartsInTaskWorktree() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "pane dir");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let sessions = tmux_await_sessions(&h, 1);
    let worktree = tmux_str(&h.task(1), "worktree_path");
    if worktree.is_empty() || worktree == h.project_dir {
        fatalf!(h, "task did not get its own worktree: {worktree:?}");
    }
    let session_path = tmux_pane(&h, &sessions[0], "#{session_path}");
    if session_path != worktree {
        errorf!(h, "session path = {session_path:?}, want {worktree:?}");
    }
    let call = tmux_await_call(&h, "a", 1);
    if call.cwd != worktree {
        errorf!(h, "agent cwd = {:?}, want {worktree:?}", call.cwd);
    }
}

#[test]
fn TestTmux_ConsecutiveSteps_ReplaceThePane() {
    let h = H::new();
    h.write_config(&tmux_yaml(
        &h,
        "none",
        &[
            "{name: a, agent: tm, prompt: x}",
            "{name: b, agent: tm, prompt: x}",
        ],
    ));
    h.hook("a", TMUX_HOLD);
    h.hook("b", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "two steps");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let first = tmux_await_sessions(&h, 1)[0].clone();
    let first_pane = tmux_pane(&h, &first, "#{pane_pid}");
    if first_pane.is_empty() {
        fatalf!(h, "no pane in session {first:?}");
    }
    let call = tmux_await_call(&h, "a", 1);
    tmux_sentinel(&h, &call);

    tmux_await_call(&h, "b", 1);
    let sessions = tmux_await_sessions(&h, 1);
    if sessions[0] != first {
        errorf!(
            h,
            "session after advance = {:?}, want {first:?}",
            sessions[0]
        );
    }
    let second_pane = tmux_pane(&h, &sessions[0], "#{pane_pid}");
    if second_pane == first_pane {
        errorf!(h, "step b reused step a's pane {first_pane}");
    }
}

#[test]
fn TestTmux_TwoTasks_SentinelAdvancesOnlyItsOwn() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "first task");
    tmux_create(&h, "second task");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    h.wait_status_in(2, "tmux", TMUX_WAIT);
    let sessions = tmux_await_sessions(&h, 2);
    if sessions[0] == sessions[1] {
        errorf!(h, "tasks share a session: {sessions:?}");
    }
    let calls = {
        tmux_await_call(&h, "a", 2);
        h.stub_calls("step")
    };
    let Some(call) = calls
        .iter()
        .find(|c| c.env.get("SAKUSEN_TASK_ID").map(String::as_str) == Some("1"))
    else {
        fatalf!(h, "no spawn for task 1: {calls:?}");
    };
    tmux_sentinel(&h, call);

    h.wait_status_in(1, "completed", TMUX_WAIT);
    h.consistently(Duration::from_secs(2), "task 2 stays paused", || {
        tmux_status(&h, 2) == "tmux" && tmux_session_for(&h, 2).is_some()
    });
    if tmux_session_for(&h, 1).is_some() {
        errorf!(
            h,
            "task 1 session survived completion: {:?}",
            h.tmux_sessions()
        );
    }
}

#[test]
fn TestTmux_PaneWork_MergesAndEndsSession() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "merge", &TMUX_ONE));
    h.hook("a", TMUX_WORK_THEN_DONE);
    h.start_daemon();
    tmux_create(&h, "pane work");
    h.wait_status_in(1, "completed", TMUX_WAIT);
    h.assert_merged(1);
    let shown = h.must_git(&["show", "main:pane.txt"]);
    if shown.trim() != "from-pane" {
        errorf!(h, "pane.txt on main = {shown:?}");
    }
    h.eventually(TMUX_WAIT, "session ends with the task", || {
        h.tmux_sessions().is_empty()
    });
}

#[test]
fn TestTmux_DaemonKill_LiveSessionLeftAlone() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "survivor");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let session = tmux_await_sessions(&h, 1)[0].clone();
    let pane = tmux_pane(&h, &session, "#{pane_pid}");
    tmux_await_call(&h, "a", 1);

    h.kill_daemon();
    h.start_daemon();
    h.consistently(Duration::from_secs(2), "restart leaves the pane", || {
        tmux_status(&h, 1) == "tmux" && tmux_pane(&h, &session, "#{pane_pid}") == pane
    });
    let spawns = h.stub_calls("step").len();
    if spawns != 1 {
        errorf!(h, "agent spawned {spawns} times, want 1");
    }
}

#[test]
fn TestTmux_SentinelWrittenWhileDaemonDown_StillCounts() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "offline sentinel");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    tmux_await_sessions(&h, 1);
    let call = tmux_await_call(&h, "a", 1);

    h.kill_daemon();
    tmux_sentinel(&h, &call);
    h.start_daemon();
    h.wait_status_in(1, "completed", TMUX_WAIT);
}

#[test]
fn TestTmux_Shutdown_SparesForeignSessions() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "foreign check");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    tmux_await_sessions(&h, 1);
    for name in ["project-em", "unrelated"] {
        let out = h.tmux(&["new-session", "-d", "-s", name, "sleep 120"]);
        if out.code != 0 {
            setup_fail(&format!("new-session {name}: {}", out.stderr));
        }
    }
    h.stop_daemon();
    let mut got = h.tmux_sessions();
    got.sort();
    if got != ["project-em", "unrelated"] {
        errorf!(h, "sessions after shutdown = {got:?}");
    }
}

#[test]
fn TestTmux_Retry_ReplacesThePane() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "retry me");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let session = tmux_await_sessions(&h, 1)[0].clone();
    let pane = tmux_pane(&h, &session, "#{pane_pid}");
    tmux_await_call(&h, "a", 1);

    h.must_sakusen(&["retry", "1"]);
    tmux_await_call(&h, "a", 2);
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let sessions = tmux_await_sessions(&h, 1);
    let after = tmux_pane(&h, &sessions[0], "#{pane_pid}");
    if after.is_empty() || after == pane {
        errorf!(h, "pane after retry = {after:?}, was {pane:?}");
    }
}

#[test]
fn TestTmux_Continue_OpensSessionInKeptWorktree() {
    let h = H::new();
    h.write_config(
        &tmux_direct_yaml(&h)
            .replacen(
                "- {name: a, prompt: x}",
                "- {name: a, agent: head, prompt: x}",
                1,
            )
            .replacen(
                "agents:\n",
                &format!(
                    "agents:\n  head: {{mode: headless, command: \"{}\"}}\n",
                    h.stub_path
                ),
                1,
            ),
    );
    h.respond("a", "done");
    h.start_daemon();
    tmux_create(&h, "continue me");
    h.wait_status_in(1, "completed", TMUX_WAIT);
    let worktree = tmux_str(&h.task(1), "worktree_path");
    if !h.tmux_sessions().is_empty() {
        errorf!(h, "headless task left sessions: {:?}", h.tmux_sessions());
    }

    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let sessions = tmux_await_sessions(&h, 1);
    let got = tmux_pane(&h, &sessions[0], "#{session_path}");
    if got != worktree {
        errorf!(h, "continue session path = {got:?}, want {worktree:?}");
    }
    h.eventually(TMUX_WAIT, "continue agent spawned", || {
        tmux_spawns(&h)
            .iter()
            .any(|l| l.contains("# Continue Task #1: "))
    });
}

#[test]
fn TestTmux_Delete_KillsSessionOnly() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "delete me");
    tmux_create(&h, "keep me");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    h.wait_status_in(2, "tmux", TMUX_WAIT);
    tmux_await_sessions(&h, 2);

    h.must_sakusen(&["delete", "1", "-y"]);
    h.eventually(TMUX_WAIT, "deleted task's session ends", || {
        tmux_session_for(&h, 1).is_none()
    });
    h.consistently(Duration::from_secs(1), "other session survives", || {
        tmux_session_for(&h, 2).is_some()
    });
}

#[test]
fn TestTmux_Direct_LostSessionRestoredFreshOnRestart() {
    let h = H::new();
    h.write_config(&tmux_direct_yaml(&h));
    h.start_daemon();
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "direct prompt", "title": "direct", "tmux_direct": true}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let session = tmux_await_sessions(&h, 1)[0].clone();
    h.eventually(TMUX_WAIT, "direct agent spawned", || {
        tmux_spawns(&h).len() == 1
    });
    let first = tmux_spawns(&h)[0].clone();
    if first != "prompt=direct prompt" {
        errorf!(h, "initial spawn = {first:?}");
    }

    h.kill_daemon();
    h.tmux(&["kill-session", "-t", &format!("={session}")]);
    h.start_daemon();
    h.eventually(TMUX_WAIT, "session restored", || {
        h.tmux_sessions() == [session.clone()]
    });
    h.eventually(TMUX_WAIT, "restored agent spawned", || {
        tmux_spawns(&h).len() == 2
    });
    let second = tmux_spawns(&h)[1].clone();
    if second != "prompt=" {
        errorf!(h, "restored spawn = {second:?}, want an empty prompt");
    }
    if tmux_status(&h, 1) != "tmux" {
        errorf!(h, "status after restore = {:?}", h.task(1));
    }
}

#[test]
fn TestTmux_TwoProjects_SessionsCarryOwnProjectAndBothEnd() {
    let h = H::new();
    h.write_config(&tmux_yaml(&h, "none", &TMUX_ONE));
    let other = h.add_project(&tmux_yaml(&h, "none", &TMUX_ONE));
    h.hook("a", TMUX_HOLD);
    h.start_daemon();
    tmux_create(&h, "in main project");
    h.wait_status_in(1, "tmux", TMUX_WAIT);
    let out = h.sakusen_in(&other, &["create", "--title", "in other", "other input"]);
    if out.code != 0 {
        fatalf!(h, "create in other project: {}", out.stderr);
    }
    h.wait_status_in(2, "tmux", TMUX_WAIT);
    let mut sessions = tmux_await_sessions(&h, 2);
    sessions.sort();
    if !sessions[0].starts_with("p1-2-") || !sessions[1].starts_with("project-1-") {
        errorf!(h, "sessions = {sessions:?}");
    }

    h.stop_daemon();
    let left = h.tmux_sessions();
    if !left.is_empty() {
        errorf!(h, "sessions after shutdown = {left:?}");
    }
}
