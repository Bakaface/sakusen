#![allow(non_snake_case)]
use conformance::harness::StubCall;
use conformance::prelude::*;
use regex::Regex;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// Opts in to the desktop notifications a test asserts on.
const WF_NOTIFY_ALL: &str = "notifications:\n  enabled: true\n  on_waiting_input: true\n";

/// Bounds a single wait, generous enough for a heavily loaded machine.
const WF_WAIT: Duration = Duration::from_secs(60);
const WF_SHORT_WAIT: Duration = Duration::from_secs(15);

/// Parks a tmux step without a turn-end sentinel.
const WF_SLEEP: &str = "exec sleep 120";
/// Ends a turn with a session id, as an agent hook would.
const WF_SENTINEL_THEN_SLEEP: &str = r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '{"session_id":"sess-1"}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s).json"
touch "$CONF_LOG.sentinel-written"
exec sleep 120"#;

const WF_HIBERNATE_FAST: &str = "tmux:\n  hibernate_after: 1s";

/// Lets a failing step fail its task at once.
const WF_NO_RETRY: &str = "retry: {max_attempts: 0}";

/// A config whose default agent is headless stub. Agents tm and rtm run the
/// stub in tmux; rtm is resumable. `top` holds extra top-level keys and each
/// step or extra workflow is a YAML flow mapping.
fn wf_yaml(h: &H, top: &str, steps: &[&str]) -> String {
    wf_yaml_default(h, "stub", top, steps, &[])
}

fn wf_yaml_with(h: &H, top: &str, steps: &[&str], extra_workflows: &[&str]) -> String {
    wf_yaml_default(h, "stub", top, steps, extra_workflows)
}

fn wf_yaml_default(
    h: &H,
    default_agent: &str,
    top: &str,
    steps: &[&str],
    extra_workflows: &[&str],
) -> String {
    let stub = &h.stub_path;
    let mut b = format!(
        r#"default_agent: {default_agent}
agents:
  stub: {{mode: headless, command: "{stub}"}}
  tm: {{mode: tmux, command: "{stub}"}}
  rtm: {{mode: tmux, command: "{stub}", resume_command: "{stub}"}}
  nop: {{mode: headless, command: "true"}}
summarizer:
  agent: stub
poll_interval: 100ms
git:
  base_branch: main
"#
    );
    if !top.contains("on_complete:") {
        b.push_str("on_complete: merge\n");
    }
    if !top.is_empty() {
        b.push_str(top);
        b.push('\n');
    }
    b.push_str("workflows:\n  - name: w\n    steps:\n");
    for s in steps {
        b.push_str(&format!("      - {s}\n"));
    }
    for w in extra_workflows {
        b.push_str(&format!("  - {w}\n"));
    }
    b
}

fn wf_root(h: &H, name: &str) -> String {
    format!("{}/{name}", h.root)
}

/// Runs until the test creates `release`, recording its start in `started`.
fn wf_block_hook(h: &H, started: &str, release: &str) -> String {
    let started = wf_root(h, started);
    let release = wf_root(h, release);
    format!(
        r#"touch "{started}"
for _ in $(seq 1 600); do
  [ -e "{release}" ] && exit 0
  sleep 0.1
done
exit 1"#
    )
}

fn wf_touch_root(h: &H, name: &str) {
    h.write_file(&wf_root(h, name), "");
}

fn wf_exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

fn wf_not_exist(path: &str) -> bool {
    fs::metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

fn wf_root_exists(h: &H, name: &str) -> bool {
    wf_exists(&wf_root(h, name))
}

fn wf_wait_root(h: &H, name: &str) {
    h.eventually(WF_WAIT, &format!("{name} to appear"), || {
        wf_root_exists(h, name)
    });
}

fn wf_create(h: &H, extra: &[&str]) {
    let mut args = vec!["create", "--title", "wf task"];
    args.extend_from_slice(extra);
    args.push("wf task input");
    h.must_sakusen(&args);
}

fn wf_str(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

fn wf_num(v: &Value, key: &str) -> i64 {
    v[key].as_f64().unwrap_or(0.0) as i64
}

fn wf_env<'a>(call: &'a StubCall, key: &str) -> &'a str {
    call.env.get(key).map_or("", String::as_str)
}

/// The stub's step names in spawn order.
fn wf_steps(h: &H) -> Vec<String> {
    h.stub_calls("step").into_iter().map(|c| c.step).collect()
}

fn wf_step_count(h: &H, step: &str) -> usize {
    wf_steps(h).iter().filter(|s| *s == step).count()
}

/// Waits for the task to leave its active statuses and returns the status it
/// stopped at.
fn wf_settled(h: &H, id: i32) -> String {
    let mut status = String::new();
    h.eventually(WF_WAIT, "task to settle", || {
        status = wf_str(&h.task(id), "status");
        matches!(
            status.as_str(),
            "completed" | "failed" | "merge-failed" | "awaiting-approval" | "tmux"
        )
    });
    status
}

fn wf_wait_tmux_session(h: &H) {
    h.eventually(WF_WAIT, "tmux session", || h.tmux_sessions().len() == 1);
}

/// Waits for the stub's first spawn of `step` and returns it.
fn wf_step_call(h: &H, step: &str) -> StubCall {
    let mut call = None;
    h.eventually(WF_WAIT, &format!("stub spawn of {step}"), || {
        call = h.stub_calls("step").into_iter().find(|c| c.step == step);
        call.is_some()
    });
    match call {
        Some(call) => call,
        None => fatalf!(h, "stub spawn of {step} disappeared"),
    }
}

fn wf_sentinels(dir: &str) -> Vec<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Waits for a `WF_SENTINEL_THEN_SLEEP` sentinel to be written and then removed
/// by the daemon.
fn wf_wait_sentinel_consumed(h: &H, call: &StubCall) {
    wf_wait_root(h, "stub.log.sentinel-written");
    h.eventually(WF_SHORT_WAIT, "sentinel consumed", || {
        wf_sentinels(wf_env(call, "SAKUSEN_DONE_DIR")).is_empty()
    });
}

fn wf_get_task(h: &H, mcp: &Mcp, id: i32) -> Value {
    let (text, is_err) = mcp.must_call(
        "get_task",
        json!({"task_id": id, "include_steps": true, "include_step_contexts": true}),
    );
    if is_err {
        fatalf!(h, "get_task: {text}");
    }
    match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode get_task: {e}\n{text}"),
    }
}

fn wf_logs(h: &H, id: i32) -> String {
    h.sakusen(&["logs", &id.to_string()]).stdout
}

/// Continues a task from a second, valid project and waits for it to fail,
/// because the CLI refuses to run inside the broken project.
fn wf_continue_and_fail(h: &H, id: i32) -> Value {
    let other = h.add_project(&simple_workflow_yaml(h));
    let id = id.to_string();
    let o = h.sakusen_in(&other, &["continue", &id]);
    if o.code != 0 {
        fatalf!(h, "continue: exit {}: {}{}", o.code, o.stdout, o.stderr);
    }
    let mut task = Value::Null;
    h.eventually(WF_WAIT, "task to fail", || {
        let o = h.sakusen_in(&other, &["tasks", &id, "--json"]);
        if o.code != 0 {
            return false;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&o.stdout) else {
            return false;
        };
        task = parsed;
        wf_str(&task, "status") == "failed"
    });
    task
}

fn wf_branch(h: &H, id: i32) -> String {
    wf_str(&h.task(id), "branch")
}

fn wf_branch_exists(h: &H, branch: &str) -> bool {
    h.git(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("refs/heads/{branch}"),
    ])
    .code
        == 0
}

/// Makes the project's newest commit touch only the agent output log, so a
/// fresh worktree has nothing meaningful to report.
fn wf_noise_head(h: &H) {
    h.write_file(".sakusen-output.log", "noise\n");
    h.must_git(&["add", ".sakusen-output.log"]);
    h.must_git(&["commit", "-m", "noise"]);
}

fn wf_main_commits(h: &H) -> usize {
    h.must_git(&["log", "main", "--oneline"])
        .trim()
        .split('\n')
        .count()
}

fn wf_matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).unwrap().is_match(text)
}

/// Days since the Unix epoch for a proleptic Gregorian date.
fn wf_days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parses an RFC3339 time into Unix milliseconds.
fn wf_parse_millis(raw: &str) -> Option<i64> {
    let field = |s: &str, a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    if raw.len() < 20 || raw.as_bytes()[10] != b'T' {
        return None;
    }
    let days = wf_days_from_civil(field(raw, 0, 4)?, field(raw, 5, 7)?, field(raw, 8, 10)?);
    let secs = field(raw, 11, 13)? * 3600 + field(raw, 14, 16)? * 60 + field(raw, 17, 19)?;
    let rest = &raw[19..];
    let zone_at = rest.find(['Z', '+', '-'])?;
    let millis = match rest[..zone_at].strip_prefix('.') {
        Some(frac) => format!("{frac:0<3}").get(..3)?.parse::<i64>().ok()?,
        None => 0,
    };
    let zone = &rest[zone_at..];
    let offset = if zone == "Z" {
        0
    } else {
        let magnitude = field(zone, 1, 3)? * 3600 + field(zone, 4, 6)? * 60;
        if zone.starts_with('-') {
            -magnitude
        } else {
            magnitude
        }
    };
    Some((days * 86400 + secs - offset) * 1000 + millis)
}

/// The status and completion time, in Unix milliseconds, of a step's record
/// as `get_task` reports it.
fn wf_step_end(h: &H, mcp: &Mcp, id: i32, step: &str) -> (String, i64) {
    let task = wf_get_task(h, mcp, id);
    let Some(row) = task["steps"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| wf_str(r, "name") == step))
    else {
        fatalf!(h, "get_task has no step {step}: {task}");
    };
    let raw = wf_str(row, "completed_at");
    match wf_parse_millis(&raw) {
        Some(at) => (wf_str(row, "status"), at),
        None => fatalf!(
            h,
            "step {step} completed_at = {raw:?} is not RFC3339: {row}"
        ),
    }
}

/// Gap between a gate pause and its release, long enough to tell a re-stamped
/// completion time from the launch time.
const WF_GATE_HOLD: Duration = Duration::from_secs(2);

/// Pauses task 1 at a tmux gate on step `a`, releases it with `release` after
/// `WF_GATE_HOLD`, and checks that `a`'s completion time moved to the release.
fn wf_tmux_gate_release_stamps(h: &H, step_a: &str, release: impl FnOnce(&H)) {
    h.write_config(&wf_yaml(h, "", &[step_a, "{name: b, prompt: x}"]));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    let mcp = h.mcp();
    let (status, paused) = wf_step_end(h, &mcp, 1, "a");
    if status != "completed" {
        errorf!(h, "step a status while paused = {status:?}, want completed");
    }

    std::thread::sleep(WF_GATE_HOLD);
    release(h);
    h.wait_status_in(1, "completed", WF_WAIT);
    let (status, ended) = wf_step_end(h, &mcp, 1, "a");
    if status != "completed" {
        errorf!(
            h,
            "step a status after release = {status:?}, want completed"
        );
    }
    let moved = ended - paused;
    if moved < WF_GATE_HOLD.as_millis() as i64 - 500 {
        errorf!(
            h,
            "step a completed_at moved {moved} ms on release, want about {} ms",
            WF_GATE_HOLD.as_millis()
        );
    }
}

#[test]
fn TestWF_Sequential_OrderContextAndFinalCursor() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            r#"{name: a, prompt: "first"}"#,
            r#"{name: b, prompt: "saw {{steps.a.context}}"}"#,
            r#"{name: c, prompt: "last"}"#,
        ],
    ));
    h.respond("a", "ctx-from-a\n");
    h.hook("c", "echo c > c.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let got = wf_steps(&h);
    if got != ["a", "b", "c"] {
        errorf!(h, "spawn order = {got:?}");
    }
    let got = h.captured_prompt(1, "b");
    if !got.contains("ctx-from-a") {
        errorf!(h, "step b prompt = {got:?}, want step a's context");
    }
    let task = h.task(1);
    let got = wf_num(&task, "step_index");
    if got != 2 {
        errorf!(
            h,
            "step_index after a non-pausing last step = {got}, want 2"
        );
    }
    let got = wf_str(&task, "current_step");
    if got != "c" {
        errorf!(h, "current_step = {got:?}, want c");
    }
}

#[test]
fn TestWF_Cancel_StopsBeforeNextStep() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, prompt: x}", "{name: b, prompt: x}"],
    ));
    h.hook("a", &wf_block_hook(&h, "started", "release"));
    h.start_daemon();
    wf_create(&h, &[]);
    wf_wait_root(&h, "started");

    h.must_sakusen(&["stop", "1"]);
    h.eventually(WF_SHORT_WAIT, "task to stop running", || {
        wf_str(&h.task(1), "status") != "running"
    });
    h.consistently(Duration::from_secs(1), "step b never starts", || {
        wf_step_count(&h, "b") == 0
    });
}

#[test]
fn TestWF_UnknownWorkflow_ContinueFailsRun() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, WF_NO_RETRY, &["{name: a, prompt: x}"]));
    h.hook("a", "exit 1");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let before = h.task(1);

    // A task runs its stored definition, so an unknown workflow can only come
    // from a continue, which refuses it up front.
    let out = h.sakusen(&["continue", "1", "--workflow", "nope"]);
    if out.code == 0 || !out.stderr.contains("\"nope\"") {
        errorf!(
            h,
            "continue with an unknown workflow: code={} stderr={:?}, want it refused naming \"nope\"",
            out.code,
            out.stderr
        );
    }
    h.consistently(Duration::from_secs(2), "task stays failed", || {
        wf_str(&h.task(1), "status") == "failed"
    });
    let after = h.task(1);
    for key in ["workflow", "error_message"] {
        if wf_str(&after, key) != wf_str(&before, key) {
            errorf!(
                h,
                "{key} = {:?}, want {:?} kept: the unknown workflow must not be stored",
                wf_str(&after, key),
                wf_str(&before, key)
            );
        }
    }
    let got = wf_step_count(&h, "a");
    if got != 1 {
        errorf!(
            h,
            "step a ran {got} times, want 1: the unknown workflow must not fall back to another"
        );
    }
}

#[test]
fn TestWF_StoredDefinition_ContinueSurvivesWorkflowRemoval() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, prompt: x, human: true}", "{name: b, prompt: x}"],
    ));
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &["-w", "w"]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);

    h.write_config(&wf_yaml(&h, "", &["{name: z, prompt: x}"]).replacen(
        "name: w\n",
        "name: other\n",
        1,
    ));
    h.restart_daemon();
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    h.sakusen(&["continue", "1"]);
    let got = wf_settled(&h, 1);
    if got != "completed" {
        errorf!(
            h,
            "status = {got:?} (error {:?}), want completed from the task's stored workflow",
            wf_str(&h.task(1), "error_message")
        );
    }
}

#[test]
fn TestWF_StoredDefinition_AdvanceSurvivesWorkflowRemoval() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, agent: tm, prompt: x, advance: explicit}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("a", WF_SLEEP);
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &["-w", "w"]);
    h.wait_status_in(1, "tmux", WF_WAIT);

    h.write_config(&wf_yaml(&h, "", &["{name: z, prompt: x}"]).replacen(
        "name: w\n",
        "name: other\n",
        1,
    ));
    h.restart_daemon();
    h.wait_status_in(1, "tmux", WF_WAIT);
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task failed: {text}");
    }
    let got = wf_settled(&h, 1);
    if got != "completed" {
        errorf!(
            h,
            "status = {got:?}, want completed from the task's stored workflow"
        );
    }
}

#[test]
fn TestWF_Cursor_FailedStaysOnFailedStep() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        WF_NO_RETRY,
        &[
            "{name: a, prompt: x}",
            "{name: b, prompt: x}",
            "{name: c, prompt: x}",
        ],
    ));
    h.hook("b", "exit 3");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let got = wf_num(&h.task(1), "step_index");
    if got != 1 {
        errorf!(h, "step_index = {got}, want 1");
    }
}

#[test]
fn TestWF_Cursor_HumanPauseMovesPastAndClearsName() {
    let h = H::new();
    h.write_global_config(WF_NOTIFY_ALL);
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, prompt: x, human: true}",
            "{name: b, prompt: x, human: true}",
        ],
    ));
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);

    let task = h.task(1);
    if wf_num(&task, "step_index") != 1 || !wf_str(&task, "current_step").is_empty() {
        errorf!(
            h,
            "paused cursor = ({}, {:?}), want (1, \"\")",
            task["step_index"],
            wf_str(&task, "current_step")
        );
    }
    h.consistently(
        Duration::from_secs(1),
        "no auto-advance past a human gate",
        || wf_str(&h.task(1), "status") == "awaiting-approval" && wf_step_count(&h, "b") == 0,
    );
    h.eventually(WF_SHORT_WAIT, "waiting-for-input notification", || {
        !h.notifications().is_empty()
    });

    h.must_sakusen(&["continue", "1"]);
    h.eventually(WF_WAIT, "pause on the last step", || {
        wf_step_count(&h, "b") == 1 && wf_str(&h.task(1), "status") == "awaiting-approval"
    });
    let got = wf_num(&h.task(1), "step_index");
    if got != 2 {
        errorf!(
            h,
            "step_index after pausing on the last step = {got}, want one past it (2)"
        );
    }

    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    h.assert_merged(1);
}

#[test]
fn TestWF_Workspace_SetupAndSyncRunOnEveryRun() {
    let h = H::new();
    let log = wf_root(&h, "setup.log");
    h.write_file(".env.local", "synced-value\n");
    let top = format!(
        "worktree-setup-command: \"echo run >> {log}\"\nworktree-sync-paths:\n  copy: [.env.local, does-not-exist]\non_complete: none"
    );
    h.write_config(&wf_yaml(
        &h,
        &top,
        &["{name: a, prompt: x, human: true}", "{name: b, prompt: x}"],
    ));
    let synced_path = wf_root(&h, "synced-a");
    h.hook("a", &format!(r#"cat .env.local > "{synced_path}""#));
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let data = match fs::read_to_string(&log) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "{e}"),
    };
    let got = data.matches("run").count();
    if got != 2 {
        errorf!(h, "setup ran {got} times across start and resume, want 2");
    }
    let synced = fs::read_to_string(&synced_path);
    if !synced.as_ref().is_ok_and(|s| s.contains("synced-value")) {
        errorf!(h, "synced file = {synced:?}");
    }
}

#[test]
fn TestWF_Workspace_SetupFailureFailsTask() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        r#"worktree-setup-command: "exit 4""#,
        &["{name: a, prompt: x}"],
    ));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let got = wf_str(&h.task(1), "error_message");
    if !got.starts_with("worktree setup failed:") {
        errorf!(h, "error_message = {got:?}");
    }
    let got = wf_steps(&h);
    if !got.is_empty() {
        errorf!(h, "agent spawned despite setup failure: {got:?}");
    }
}

#[test]
fn TestWF_Workspace_NoWorktreePersistsProjectRoot() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "on_complete: none", &["{name: a, prompt: x}"]));
    h.start_daemon();
    wf_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_str(&h.task(1), "worktree_path");
    if got != h.project_dir {
        errorf!(
            h,
            "worktree_path = {got:?}, want project root {:?}",
            h.project_dir
        );
    }
    let got = wf_step_call(&h, "a").cwd;
    if got != h.project_dir {
        errorf!(h, "agent cwd = {got:?}");
    }
}

#[test]
fn TestWF_AgentSelection_StepThenWorkflowThenDefault() {
    let h = H::new();
    let stub_agent = format!(r#"{{mode: headless, command: "{}"}}"#, h.stub_path);
    h.write_config(&format!(
        "default_agent: d
agents:
  d: {stub_agent}
  wa: {stub_agent}
  sa: {stub_agent}
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
workflows:
  - name: tiers
    agent: wa
    steps:
      - {{name: s1, agent: sa, prompt: x}}
      - {{name: s2, prompt: x}}
  - name: plain
    steps:
      - {{name: s3, prompt: x}}
"
    ));
    h.start_daemon();
    wf_create(&h, &["-w", "tiers"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    wf_create(&h, &["-w", "plain"]);
    h.wait_status_in(2, "completed", WF_WAIT);

    let calls = h.stub_calls("step");
    for c in &calls {
        let want = match c.step.as_str() {
            "s1" => "sa",
            "s2" => "wa",
            "s3" => "d",
            _ => "",
        };
        let got = wf_env(c, "SAKUSEN_AGENT");
        if got != want {
            errorf!(h, "step {} ran on agent {got:?}, want {want:?}", c.step);
        }
    }
    if calls.len() != 3 {
        errorf!(h, "stub calls = {}, want 3", calls.len());
    }
}

#[test]
fn TestWF_AgentSelection_AgentModeDecidesExecution() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, agent: tm, prompt: x}"]));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);
}

#[test]
fn TestWF_AgentSelection_HumanStepStillRunsAgent() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x, human: true}"]));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    let got = wf_step_count(&h, "a");
    if got != 1 {
        errorf!(h, "agent runs for the human step = {got}, want 1");
    }
}

#[test]
fn TestWF_AgentSelection_UnresolvableAgentFailsStep() {
    let h = H::new();
    h.write_config(&format!(
        "agents:
  stub: {{mode: headless, command: \"{}\"}}
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
workflows:
  - name: w
    steps:
      - {{name: a, prompt: x}}
",
        h.stub_path
    ));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let got = wf_str(&h.task(1), "error_message");
    if !got.starts_with(r#"step "a" failed:"#) || !got.contains(r#"no agent "claude" configured"#) {
        errorf!(h, "error_message = {got:?}");
    }
    let calls = h.stub_calls("");
    if !calls.is_empty() {
        errorf!(h, "agent spawned for an unresolvable record: {calls:?}");
    }
}

#[test]
fn TestWF_Headless_PromptAndResultFiles() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[r#"{name: a, prompt: "the prompt body"}"#],
    ));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let call = wf_step_call(&h, "a");
    let want = format!("{}/.sakusen/step-prompt-a.txt", call.cwd);
    let got = wf_env(&call, "SAKUSEN_PROMPT_FILE");
    if got != want {
        errorf!(h, "SAKUSEN_PROMPT_FILE = {got:?}, want {want:?}");
    }
    let want = format!("{}/.sakusen/step-result-a.txt", call.cwd);
    let got = wf_env(&call, "SAKUSEN_RESULT_FILE");
    if got != want {
        errorf!(h, "SAKUSEN_RESULT_FILE = {got:?}, want {want:?}");
    }
    let got = h.captured_prompt(1, "a");
    if !got.contains("the prompt body") {
        errorf!(h, "prompt file = {got:?}");
    }
}

#[test]
fn TestWF_Headless_StaleResultFileDeletedBeforeSpawn() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, WF_NO_RETRY, &["{name: a, prompt: x}"]));
    let seen = wf_root(&h, "stale-seen");
    let second = wf_root(&h, "second");
    h.hook(
        "a",
        &format!(
            r#"if [ -e "$SAKUSEN_RESULT_FILE" ]; then touch "{seen}"; fi
if [ ! -e "{second}" ]; then
  touch "{second}"
  echo stale > "$SAKUSEN_RESULT_FILE"
  exit 1
fi"#
        ),
    );
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    if wf_root_exists(&h, "stale-seen") {
        errorf!(
            h,
            "result file from the previous pass was visible to the retried spawn"
        );
    }
}

#[test]
fn TestWF_Headless_TimeoutFailsStep() {
    let h = H::new();
    // Retries are covered by the retries area; disable them here.
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, prompt: x, timeout: 500ms, retry: {max_attempts: 0}}"],
    ));
    h.hook("a", "exec sleep 30");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let task = h.task(1);
    let got = wf_str(&task, "error_message");
    if !got.starts_with(r#"step "a" failed: step timed out after 500ms: context deadline exceeded"#)
    {
        errorf!(h, "error_message = {got:?}");
    }
    let got = wf_step_count(&h, "a");
    if got != 1 {
        errorf!(h, "step a spawned {got} times, want 1");
    }
}

#[test]
fn TestWF_Headless_TaskLogFormat() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[r#"{name: a, prompt: "log prompt line"}"#],
    ));
    h.hook("a", "echo agent-output-line");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let got = wf_logs(&h, 1);
    for re in [
        r"(?m)^\[\d\d:\d\d:\d\d\] === Step: a \(task #1\) ===$",
        r"(?m)^\[\d\d:\d\d:\d\d\] Prompt:$",
        r"(?m)^(\[\d\d:\d\d:\d\d\]\s+)?log prompt line$",
        r"(?m)^(\[\d\d:\d\d:\d\d\]\s+)?agent-output-line$",
        r"(?m)^\[\d\d:\d\d:\d\d\] === Step a finished \(exit=0\) ===$",
    ] {
        if !wf_matches(re, &got) {
            errorf!(h, "task log missing {re}:\n{got}");
        }
    }
}

#[test]
fn TestWF_PostStep_LoopBackMovesCursorToTarget() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, prompt: x}",
            "{name: b, prompt: x, loop: {goto: a, max_iterations: 2}}",
        ],
    ));
    h.hook("a", "echo a >> a.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);

    // max_iterations 2 runs the range twice.
    let got = wf_steps(&h);
    if got != ["a", "b", "a", "b"] {
        errorf!(h, "spawn order = {got:?}, want the loop to return to a");
    }
    let got = wf_logs(&h, 1);
    if !wf_matches(r"=== Step: a \(task #1\) \[iteration 1\] ===", &got) {
        errorf!(h, "task log has no iteration marker:\n{got}");
    }
}

#[test]
fn TestWF_PostStep_AwaitingChildrenHoldsCursor() {
    let h = H::new();
    h.write_config(&wf_yaml_with(
        &h,
        "on_complete: commit",
        &[
            "{name: f, fanout: {workflow: child, nodes: [{name: n, input: i}]}}",
            "{name: after, prompt: x}",
        ],
        &["{name: child, steps: [{name: cs, prompt: x}]}"],
    ));
    h.hook("cs", &wf_block_hook(&h, "child-started", "child-release"));
    h.hook("after", "echo after > after.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-children", WF_WAIT);

    let got = wf_num(&h.task(1), "step_index");
    if got != 0 {
        errorf!(h, "step_index while awaiting children = {got}, want 0");
    }
    h.consistently(
        Duration::from_millis(500),
        "later step waits for the child",
        || wf_step_count(&h, "after") == 0,
    );
    wf_wait_root(&h, "child-started");
    wf_touch_root(&h, "child-release");
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_step_count(&h, "after");
    if got != 1 {
        errorf!(h, "step after ran {got} times, want 1");
    }
}

#[test]
fn TestWF_NoOutput_BlankResultWithoutChangesFails() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, agent: nop, prompt: x}"]));
    wf_noise_head(&h);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let want = r#"step "a" exited successfully but produced no output or code changes"#;
    let got = wf_str(&h.task(1), "error_message");
    if !got.contains(want) {
        errorf!(h, "error_message = {got:?}, want {want:?}");
    }
}

#[test]
fn TestWF_NoOutput_OutputLogChangeDoesNotCount() {
    let h = H::new();
    let cfg = wf_yaml(&h, "", &["{name: a, agent: logger, prompt: x}"]).replacen(
        "agents:\n",
        "agents:\n  logger: {mode: headless, command: \"echo x >> .sakusen-output.log\"}\n",
        1,
    );
    h.write_config(&cfg);
    wf_noise_head(&h);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let got = wf_str(&h.task(1), "error_message");
    if !got.contains("produced no output or code changes") {
        errorf!(h, "error_message = {got:?}");
    }
}

#[test]
fn TestWF_NoOutput_CodeChangesSatisfyValidation() {
    let h = H::new();
    let cfg = wf_yaml(&h, "", &["{name: a, agent: writer, prompt: x}"]).replacen(
        "agents:\n",
        "agents:\n  writer: {mode: headless, command: \"echo x > produced.txt\"}\n",
        1,
    );
    h.write_config(&cfg);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);
}

#[test]
fn TestWF_NoOutput_HumanStepSkipsValidation() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: nop, prompt: x, human: true}"],
    ));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
}

#[test]
fn TestWF_Failure_NonZeroExitStopsAndKeepsWorktree() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        WF_NO_RETRY,
        &["{name: a, prompt: x}", "{name: b, prompt: x}"],
    ));
    h.hook("a", "echo tail-of-the-log\nexit 3");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);

    let task = h.task(1);
    let msg = wf_str(&task, "error_message");
    if !msg.starts_with("step \"a\" exited with code 3\n") || !msg.contains("tail-of-the-log") {
        errorf!(h, "error_message = {msg:?}");
    }
    let got = wf_step_count(&h, "b");
    if got != 0 {
        errorf!(h, "step b ran {got} times after the failure");
    }
    if let Err(e) = fs::metadata(wf_str(&task, "worktree_path")) {
        errorf!(h, "worktree gone after failure: {e}");
    }
    let branch = wf_str(&task, "branch");
    if !wf_branch_exists(&h, &branch) {
        errorf!(h, "branch {branch:?} gone after failure");
    }
}

#[test]
fn TestWF_Failure_BrokenPromptTemplateSpawnsNothing() {
    let h = H::new();
    let fragment = format!("{}/.sakusen/prompts/fragment.md", h.project_dir);
    h.write_file(&fragment, "included text\n");
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, prompt: x, human: true}",
            r#"{name: b, prompt: "{{prompt.fragment}}"}"#,
        ],
    ));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    if let Err(e) = fs::remove_file(Path::new(&fragment)) {
        fatalf!(h, "{e}");
    }
    let task = wf_continue_and_fail(&h, 1);
    let got = wf_str(&task, "error_message");
    if !got.starts_with(r#"step "b": prompt:"#) {
        errorf!(h, "error_message = {got:?}");
    }
    if wf_step_count(&h, "b") != 0 {
        errorf!(h, "agent spawned for an unresolved prompt");
    }
}

#[test]
fn TestWF_PauseSignal_FailureDiscardsEarlierPause() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        WF_NO_RETRY,
        &["{name: a, prompt: x, human: true}", "{name: b, prompt: x}"],
    ));
    let flag = wf_root(&h, "failed-once");
    h.hook(
        "b",
        &format!(
            r#"if [ ! -e "{flag}" ]; then touch "{flag}"; exit 2; fi
echo b > b.txt"#
        ),
    );
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    h.consistently(
        Duration::from_millis(500),
        "a genuine pause is not finalized",
        || wf_str(&h.task(1), "status") == "awaiting-approval",
    );

    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "failed", WF_WAIT);
    h.must_sakusen(&["retry", "1", "--from-step", "b"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    h.assert_merged(1);
}

#[test]
fn TestWF_ContinuePaused_TmuxGateKillsSessionAndResumes() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, agent: tm, prompt: x, human: true}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("a", WF_SLEEP);
    h.hook("b", &wf_block_hook(&h, "b-started", "b-release"));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);

    h.must_sakusen(&["continue", "1"]);
    wf_wait_root(&h, "b-started");
    let got = h.tmux_sessions();
    if !got.is_empty() {
        errorf!(h, "tmux sessions after continue = {got:?}, want none");
    }
    let got = wf_str(&h.task(1), "status");
    if got != "running" {
        errorf!(h, "status = {got:?}, want running");
    }
    wf_touch_root(&h, "b-release");
    h.wait_status_in(1, "completed", WF_WAIT);
}

#[test]
fn TestWF_ContinuePaused_NoStepsLeftFinalizes() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x, human: true}"]));
    h.hook("a", "echo a > a.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    h.assert_merged(1);
    let got = wf_step_count(&h, "a");
    if got != 1 {
        errorf!(h, "step a ran {got} times, want 1");
    }
}

#[test]
fn TestWF_ContinuePaused_RequireContextBlocks() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, agent: tm, prompt: x, human: true, summarization_strategy: summarize_chat, require_context: true}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("a", WF_SLEEP);
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);

    h.must_sakusen(&["continue", "1"]);
    let got = wf_settled(&h, 1);
    if got != "failed" {
        errorf!(
            h,
            "status = {got:?}, want failed: the paused step's required context cannot be captured"
        );
    }
    let got = wf_step_count(&h, "b");
    if got != 0 {
        errorf!(
            h,
            "step b ran {got} times despite the missing required context"
        );
    }
}

#[test]
fn TestWF_ContinueTerminal_RejectsActiveTask() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]));
    h.hook("a", &wf_block_hook(&h, "started", "release"));
    h.start_daemon();
    wf_create(&h, &[]);
    wf_wait_root(&h, "started");

    let o = h.sakusen(&["continue", "1"]);
    if o.code == 0
        || !o
            .stderr
            .contains("task is not in a continuable state (status: running)")
    {
        errorf!(
            h,
            "continue on a running task: exit {} stderr {:?}",
            o.code,
            o.stderr
        );
    }
    let (text, is_err) = h
        .mcp()
        .must_call("continue_task", json!({"task_id": 1, "workflow": "w"}));
    if !is_err || !text.contains("task is not terminal (status: running)") {
        errorf!(h, "terminal-only continue: isErr={is_err} text={text:?}");
    }
    wf_touch_root(&h, "release");
    h.wait_status_in(1, "completed", WF_WAIT);
}

#[test]
fn TestWF_ContinueTerminal_InvalidID() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]));
    h.start_daemon();
    let o = h.sakusen(&["continue", "0"]);
    if o.code == 0 || !o.stderr.contains("task id is required") {
        errorf!(h, "exit {} stderr {:?}", o.code, o.stderr);
    }
}

#[test]
fn TestWF_ContinueTerminal_WithWorkflowResets() {
    let h = H::new();
    h.write_config(&wf_yaml_with(
        &h,
        "on_complete: none\nretry: {max_attempts: 0}",
        &["{name: a, prompt: x}"],
        &[r#"{name: other, steps: [{name: o1, prompt: "{{task.input}}"}]}"#],
    ));
    h.hook("a", "exit 1");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);

    let out = h.must_sakusen(&[
        "continue",
        "1",
        "--workflow",
        "other",
        "--prompt",
        "replacement input",
    ]);
    if !out.contains(r#"Task #1 continuing with workflow "other""#) {
        errorf!(h, "continue output = {out:?}");
    }
    h.wait_status_in(1, "completed", WF_WAIT);
    let task = h.task(1);
    if wf_str(&task, "workflow") != "other"
        || wf_str(&task, "input") != "replacement input"
        || !wf_str(&task, "error_message").is_empty()
    {
        errorf!(h, "task after continue = {task}");
    }
    let got = h.captured_prompt(1, "o1");
    if !got.contains("replacement input") {
        errorf!(h, "prompt = {got:?}");
    }
}

#[test]
fn TestWF_ContinueTerminal_FailedResumesAtCursorLosingContexts() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        WF_NO_RETRY,
        &[
            "{name: a, prompt: x}",
            r#"{name: b, prompt: "ctx=[{{steps.a.context}}]"}"#,
        ],
    ));
    h.respond("a", "ctx-a\n");
    let flag = wf_root(&h, "failed-once");
    h.hook(
        "b",
        &format!(
            r#"if [ ! -e "{flag}" ]; then touch "{flag}"; exit 2; fi
echo b > b.txt"#
        ),
    );
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);

    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_steps(&h);
    if got != ["a", "b", "b"] {
        errorf!(h, "spawn order = {got:?}, want a resume at b");
    }
    let got = h.captured_prompt(1, "b");
    if !got.contains("ctx=[]") {
        errorf!(h, "resumed prompt = {got:?}, want the earlier context gone");
    }
}

#[test]
fn TestWF_ContinueTerminal_CompletedStartsSessionAndNeverAutoAdvances() {
    let h = H::new();
    h.write_config(&wf_yaml_default(
        &h,
        "tm",
        "",
        &["{name: a, agent: stub, prompt: x}"],
        &[],
    ));
    h.respond("a", "task context\n");
    h.hook("a", "echo a > a.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let out = h.must_sakusen(&["continue", "1"]);
    if !out.contains("Continue session started for task #1") {
        errorf!(h, "continue output = {out:?}");
    }
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);

    let prompt = h.captured_prompt(1, "continue");
    for want in [
        "# Continue Task #1: wf task",
        "You are continuing work on a previously completed task.",
        "## Task Description",
        "wf task input",
        "The user wants to continue working on this task. Help them with whatever they need.",
    ] {
        if !prompt.contains(want) {
            errorf!(h, "continue prompt lacks {want:?}:\n{prompt}");
        }
    }

    let call = wf_step_call(&h, "continue");
    h.eventually(WF_SHORT_WAIT, "continue sentinel consumed", || {
        wf_sentinels(wf_env(&call, "SAKUSEN_DONE_DIR")).is_empty()
    });
    h.consistently(
        Duration::from_secs(2),
        "continue session never auto-advances",
        || wf_str(&h.task(1), "status") == "tmux",
    );
}

#[test]
fn TestWF_AdvanceContinueSession_FinalizesWithoutRerun() {
    let h = H::new();
    h.write_config(&wf_yaml_default(
        &h,
        "tm",
        "",
        &["{name: a, agent: stub, prompt: x}"],
        &[],
    ));
    h.hook("a", "echo a > a.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WF_WAIT);

    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    let got = wf_settled(&h, 1);
    if got != "completed" {
        errorf!(h, "status = {got:?}, want completed");
    }
    let got = wf_step_count(&h, "a");
    if got != 1 {
        errorf!(
            h,
            "last step ran {got} times, want 1: advancing a continue session must finalize"
        );
    }
}

#[test]
fn TestWF_Advance_LastStepPauseFinalizes() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: tm, prompt: x, advance: explicit}"],
    ));
    h.hook("a", "echo a > a.txt\nexec sleep 120");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    h.eventually(WF_SHORT_WAIT, "agent change on disk", || {
        wf_exists(&format!("{}/a.txt", wf_str(&h.task(1), "worktree_path")))
    });

    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err || !text.contains("task #1 finalizing") {
        errorf!(h, "advance_task: isErr={is_err} text={text:?}");
    }
    h.wait_status_in(1, "completed", WF_WAIT);
    h.assert_merged(1);
    let got = wf_step_count(&h, "a");
    if got != 1 {
        errorf!(h, "step a ran {got} times, want 1");
    }
}

#[test]
fn TestWF_TmuxLaunch_SessionFilesAndLog() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[r#"{name: a, agent: tm, prompt: "tmux prompt", timeout: 500ms}"#],
    ));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);

    let session = h.tmux_sessions()[0].clone();
    let project = Path::new(&h.project_dir)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !session.starts_with(&format!("{project}-1-")) {
        errorf!(h, "session name = {session:?}, want {project}-1-<slug>");
    }
    let call = wf_step_call(&h, "a");
    let want = format!("{}/.sakusen/step-done", call.cwd);
    let got = wf_env(&call, "SAKUSEN_DONE_DIR");
    if got != want {
        errorf!(h, "SAKUSEN_DONE_DIR = {got:?}, want {want:?}");
    }
    let got = wf_env(&call, "SAKUSEN_DONE_PREFIX");
    if got != "a" {
        errorf!(h, "SAKUSEN_DONE_PREFIX = {got:?}");
    }
    let worktree = wf_str(&h.task(1), "worktree_path");
    if call.cwd != worktree {
        errorf!(h, "agent cwd = {:?}, want {worktree:?}", call.cwd);
    }
    for name in ["step-prompt-a.txt", "run-step-a.sh"] {
        if let Err(e) = fs::metadata(format!("{worktree}/.sakusen/{name}")) {
            errorf!(h, "{name}: {e}");
        }
    }

    let logged = wf_logs(&h, 1);
    for re in [
        r"(?m)^\[\d\d:\d\d:\d\d\] === Step: a \(task #1\) ===$".to_string(),
        format!(
            r#"(?m)^\[\d\d:\d\d:\d\d\] Tmux session "{}" initiated$"#,
            regex::escape(&session)
        ),
        r"(?m)^\[\d\d:\d\d:\d\d\] Attach with: sakusen attach 1$".to_string(),
    ] {
        if !wf_matches(&re, &logged) {
            errorf!(h, "task log missing {re}:\n{logged}");
        }
    }
    h.consistently(
        Duration::from_millis(1500),
        "step timeout does not apply to tmux",
        || wf_str(&h.task(1), "status") == "tmux" && h.tmux_sessions().len() == 1,
    );
}

#[test]
fn TestWF_TmuxLaunch_SetupCommandPlacesAgent() {
    let h = H::new();
    let vars = wf_root(&h, "setup-vars");
    let top = r#"tmux-setup-command: "echo '{{session_name}}|{{worktree_path}}' > VARS; tmux send-keys -t '{{session_name}}' 'bash {{run_agent}}' Enter""#
        .replace("VARS", &vars);
    h.write_config(&wf_yaml(&h, &top, &["{name: a, agent: tm, prompt: x}"]));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_step_call(&h, "a");

    wf_wait_root(&h, "setup-vars");
    let data = match fs::read_to_string(&vars) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "{e}"),
    };
    let want = format!(
        "{}|{}",
        h.tmux_sessions()[0],
        wf_str(&h.task(1), "worktree_path")
    );
    let got = data.trim();
    if got != want {
        errorf!(h, "setup vars = {got:?}, want {want:?}");
    }
}

#[test]
fn TestWF_TmuxLaunch_SetupFailureIsOnlyAWarning() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        r#"tmux-setup-command: "exit 7""#,
        &["{name: a, agent: tm, prompt: x}"],
    ));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);
    wf_step_call(&h, "a");
}

#[test]
fn TestWF_Sentinel_MatchingRules() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: reviewing, agent: tm, prompt: x}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("reviewing", WF_SLEEP);
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    let call = wf_step_call(&h, "reviewing");
    let dir = wf_env(&call, "SAKUSEN_DONE_DIR");

    for name in [
        "reviewing-tests-123.json", // a sibling step's prefix
        ".reviewing-123.json",      // dotfile
        "reviewing-abc.json",       // rest must start with a digit
        "reviewing-123-4.json",     // rest must not contain a dash
        "other-123.json",           // foreign step
    ] {
        h.write_file(&format!("{dir}/{name}"), "{}");
    }
    for _ in 0..2 {
        h.consistently(
            Duration::from_secs(2),
            "non-matching sentinels do not advance",
            || wf_str(&h.task(1), "status") == "tmux",
        );
    }

    // BSD date leaves a literal N; the unparseable payload still counts.
    h.write_file(&format!("{dir}/reviewing-1700000000N.json"), "not json");
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_step_count(&h, "b");
    if got != 1 {
        errorf!(h, "step b ran {got} times, want 1");
    }
}

#[test]
fn TestWF_Sentinel_PrefixSanitizedAndForeignSentinelsKept() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            r#"{name: "re.view me", agent: tm, prompt: x}"#,
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("re.view me", WF_SLEEP);
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    let call = wf_step_call(&h, "re.view me");
    let got = wf_env(&call, "SAKUSEN_DONE_PREFIX");
    if got != "re_view_me" {
        fatalf!(h, "SAKUSEN_DONE_PREFIX = {got:?}");
    }
    let dir = wf_env(&call, "SAKUSEN_DONE_DIR");
    h.write_file(&format!("{dir}/other-123.json"), "{}");
    h.write_file(&format!("{dir}/re_view_me-123.json"), "");
    h.wait_status_in(1, "completed", WF_WAIT);
}

#[test]
fn TestWF_AutoAdvance_HumanTmuxStepConsumesSentinelAndStays() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, agent: tm, prompt: x, human: true}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("a", WF_SENTINEL_THEN_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_sentinel_consumed(&h, &wf_step_call(&h, "a"));
    h.consistently(
        Duration::from_secs(2),
        "human tmux step stays paused",
        || wf_str(&h.task(1), "status") == "tmux" && wf_step_count(&h, "b") == 0,
    );
}

#[test]
fn TestWF_AutoAdvance_ExplicitStepStaysUntilAdvanced() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, agent: tm, prompt: x, advance: explicit}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("a", WF_SENTINEL_THEN_SLEEP);
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_sentinel_consumed(&h, &wf_step_call(&h, "a"));
    h.consistently(Duration::from_secs(2), "explicit step stays paused", || {
        wf_str(&h.task(1), "status") == "tmux"
    });

    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err || !text.contains("task #1 advancing to next step") {
        errorf!(h, "advance_task: isErr={is_err} text={text:?}");
    }
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = h.tmux_sessions();
    if !got.is_empty() {
        errorf!(h, "tmux sessions after advance = {got:?}");
    }
}

#[test]
fn TestWF_AutoAdvance_NoSentinelStaysPaused() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, agent: tm, prompt: x}"]));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);
    for _ in 0..2 {
        h.consistently(Duration::from_secs(2), "no sentinel, no advance", || {
            wf_str(&h.task(1), "status") == "tmux"
        });
    }
}

#[test]
fn TestWF_Advance_RejectsNonTmuxStatus() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x, human: true}"]));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if !is_err || !text.contains("task is not in tmux state (status: awaiting-approval)") {
        errorf!(h, "isErr={is_err} text={text:?}");
    }
}

#[test]
fn TestWF_Advance_LastStepNoChangesFastTracks() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: tm, prompt: x, advance: explicit}"],
    ));
    wf_noise_head(&h);
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    let before = wf_main_commits(&h);
    let worktree = wf_str(&h.task(1), "worktree_path");

    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err || !text.contains("task #1 fast-tracked to completed (no changes)") {
        errorf!(h, "advance_task: isErr={is_err} text={text:?}");
    }
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_main_commits(&h);
    if got != before {
        errorf!(
            h,
            "main moved from {before} to {got} commits on a fast-track"
        );
    }
    if !wf_not_exist(&worktree) {
        errorf!(h, "worktree still present after fast-track: {worktree}");
    }
}

#[test]
fn TestWF_Advance_RequireContextFailureFailsTask() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, agent: tm, prompt: x, advance: explicit, summarization_strategy: summarize_chat, require_context: true}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    h.wait_status_in(1, "failed", WF_WAIT);
    let got = wf_str(&h.task(1), "error_message");
    if !got.contains("required step context could not be captured") {
        errorf!(h, "error_message = {got:?}");
    }
    let got = wf_step_count(&h, "b");
    if got != 0 {
        errorf!(h, "step b ran {got} times");
    }
}

#[test]
fn TestWF_TmuxActivity_ReportsWipThenIdle() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, agent: tm, prompt: x}"]));
    let release = wf_root(&h, "quiet");
    h.hook(
        "a",
        &format!(
            r#"for i in $(seq 1 600); do
  [ -e "{release}" ] && break
  echo "tick $i"
  sleep 0.2
done
exec sleep 120"#
        ),
    );
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);

    h.eventually(Duration::from_secs(10), "activity wip", || {
        wf_str(&h.task(1), "tmux_activity") == "wip"
    });
    wf_touch_root(&h, "quiet");
    h.eventually(WF_WAIT, "activity idle", || {
        wf_str(&h.task(1), "tmux_activity") == "idle"
    });
}

/// Pauses task 1 on a resumable human tmux step with a recorded session id, so
/// the idle pass may reclaim it once the pane has settled.
fn wf_hibernatable(h: &H) {
    h.write_config(&wf_yaml(
        h,
        "",
        &["{name: a, agent: rtm, prompt: x, human: true}"],
    ));
    h.hook("a", WF_SENTINEL_THEN_SLEEP);
    h.start_daemon();
    wf_create(h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    let call = wf_step_call(h, "a");
    wf_wait_sentinel_consumed(h, &call);
}

fn wf_wait_hibernated(h: &H) {
    h.eventually(WF_WAIT, "idle session hibernated", || {
        h.tmux_sessions().is_empty()
    });
}

/// Waits for the pane to read idle and then requires the session to survive at
/// least two monitor ticks.
fn wf_stays_live_when_idle(h: &H) {
    h.eventually(WF_WAIT, "activity idle", || {
        wf_str(&h.task(1), "tmux_activity") == "idle"
    });
    for _ in 0..2 {
        h.consistently(Duration::from_secs(2), "session stays live", || {
            h.tmux_sessions().len() == 1
        });
    }
}

#[test]
fn TestWF_Hibernate_IdleSessionThenWakeResumes() {
    let h = H::new();
    h.write_global_config(&format!("{WF_HIBERNATE_FAST}\n"));
    wf_hibernatable(&h);
    let branch = wf_branch(&h, 1);
    let before = h.task(1);

    wf_wait_hibernated(&h);
    let after = h.task(1);
    if wf_str(&after, "status") != "tmux"
        || wf_num(&after, "step_index") != wf_num(&before, "step_index")
    {
        errorf!(
            h,
            "hibernation changed the task: before {before} after {after}"
        );
    }
    let worktree = fs::metadata(wf_str(&after, "worktree_path"));
    if worktree.is_err() || !wf_branch_exists(&h, &branch) {
        errorf!(
            h,
            "worktree or branch gone after hibernation: {:?}",
            worktree.err()
        );
    }

    h.restart_daemon();
    h.consistently(
        Duration::from_secs(1),
        "hibernated task stays down across restart",
        || h.tmux_sessions().is_empty(),
    );

    // No terminal in the harness, so attach fails after the wake it triggers.
    h.sakusen(&["attach", "1"]);
    h.eventually(WF_SHORT_WAIT, "agent respawned on wake", || {
        wf_step_count(&h, "a") == 2
    });
    let calls = h.stub_calls("step");
    let got = wf_env(&calls[calls.len() - 1], "SAKUSEN_SESSION_ID");
    if got != "sess-1" {
        errorf!(h, "woken session id = {got:?}, want the recorded sess-1");
    }
}

#[test]
fn TestWF_Hibernate_ZeroDisablesIdlePass() {
    let h = H::new();
    h.write_global_config("tmux:\n  hibernate_after: \"0\"\n");
    wf_hibernatable(&h);
    wf_stays_live_when_idle(&h);
}

#[test]
fn TestWF_Hibernate_ProjectConfigHasNoEffect() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]));
    let other = h.add_project(&wf_yaml(
        &h,
        WF_HIBERNATE_FAST,
        &["{name: a, agent: rtm, prompt: x, human: true}"],
    ));
    h.hook("a", WF_SENTINEL_THEN_SLEEP);
    h.start_daemon();
    let o = h.sakusen_in(&other, &["create", "--title", "wf task", "wf task input"]);
    if o.code != 0 {
        fatalf!(
            h,
            "create in second project: exit {}: {}{}",
            o.code,
            o.stdout,
            o.stderr
        );
    }
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_stays_live_when_idle(&h);
}

#[test]
fn TestWF_Hibernate_CapSparesRecentlyIdleAndNeverBlocks() {
    let h = H::new();
    h.write_global_config("tmux:\n  hibernate_after: \"0\"\n  max_live_sessions: 1\n");
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: rtm, prompt: x, human: true}"],
    ));
    h.hook("a", WF_SENTINEL_THEN_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    h.wait_status_in(2, "tmux", WF_WAIT);
    h.eventually(WF_WAIT, "both sessions live above the soft cap", || {
        h.tmux_sessions().len() == 2
    });
    h.eventually(WF_WAIT, "activity idle", || {
        wf_str(&h.task(1), "tmux_activity") == "idle"
            && wf_str(&h.task(2), "tmux_activity") == "idle"
    });
    for _ in 0..2 {
        h.consistently(
            Duration::from_secs(2),
            "recently idle sessions are spared",
            || h.tmux_sessions().len() == 2,
        );
    }
}

#[test]
fn TestWF_Hibernate_NoResumeCommandIsIneligible() {
    let h = H::new();
    h.write_global_config(&format!("{WF_HIBERNATE_FAST}\n"));
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: tm, prompt: x, human: true}"],
    ));
    h.hook("a", WF_SENTINEL_THEN_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_stays_live_when_idle(&h);
}

#[test]
fn TestWF_Hibernate_NoSentinelIsIneligible() {
    let h = H::new();
    h.write_global_config(&format!("{WF_HIBERNATE_FAST}\n"));
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: rtm, prompt: x, human: true}"],
    ));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_stays_live_when_idle(&h);
}

#[test]
fn TestWF_Hibernate_RetryClearsHibernation() {
    let h = H::new();
    h.write_global_config(&format!("{WF_HIBERNATE_FAST}\n"));
    wf_hibernatable(&h);
    wf_wait_hibernated(&h);

    h.must_sakusen(&["retry", "1"]);
    h.eventually(WF_WAIT, "fresh session after retry", || {
        h.tmux_sessions().len() == 1 && wf_step_count(&h, "a") == 2
    });
    let calls = h.stub_calls("step");
    let got = wf_env(&calls[calls.len() - 1], "SAKUSEN_SESSION_ID");
    if !got.is_empty() {
        errorf!(h, "retried run resumed session {got:?}, want a fresh start");
    }
}

#[test]
fn TestWF_Wake_RejectsNonTmuxTask() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x, human: true}"]));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    let o = h.sakusen(&["attach", "1"]);
    if o.code == 0 || !o.stderr.contains("no tmux session found for task #1") {
        errorf!(h, "attach: exit {} stderr {:?}", o.code, o.stderr);
    }
}

#[test]
fn TestWF_Wake_RecoversLostSessionFresh() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: tm, prompt: x, advance: explicit}"],
    ));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);
    let session = h.tmux_sessions()[0].clone();
    let o = h.tmux(&["kill-session", "-t", &format!("={session}")]);
    if o.code != 0 {
        fatalf!(h, "kill-session: {}", o.stderr);
    }

    h.sakusen(&["attach", "1"]);
    h.eventually(WF_SHORT_WAIT, "lost session recovered", || {
        h.tmux_sessions().len() == 1 && wf_step_count(&h, "a") == 2
    });
    let got = h.tmux_sessions()[0].clone();
    if got != session {
        errorf!(h, "recovered session = {got:?}, want {session:?}");
    }
}

#[test]
fn TestWF_Restore_DaemonStartupRestoresTmuxTask() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &[
            "{name: a, agent: rtm, prompt: x, human: true}",
            "{name: b, prompt: x}",
        ],
    ));
    h.hook("a", WF_SENTINEL_THEN_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_sentinel_consumed(&h, &wf_step_call(&h, "a"));
    wf_wait_tmux_session(&h);
    let session = h.tmux_sessions()[0].clone();

    h.stop_daemon();
    h.tmux(&["kill-session", "-t", &format!("={session}")]);
    h.start_daemon();
    wf_wait_tmux_session(&h);
    let got = h.tmux_sessions()[0].clone();
    if got != session {
        errorf!(h, "restored session = {got:?}, want {session:?}");
    }
    let got = wf_str(&h.task(1), "status");
    if got != "tmux" {
        errorf!(h, "status after restore = {got:?}");
    }
    h.eventually(WF_SHORT_WAIT, "restored agent resumed", || {
        let calls = h.stub_calls("step");
        calls.len() == 2 && wf_env(&calls[1], "SAKUSEN_SESSION_ID") == "sess-1"
    });
}

#[test]
fn TestWF_Restore_AwaitingApprovalStaysPaused() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x, human: true}"]));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    h.restart_daemon();
    h.consistently(
        Duration::from_secs(1),
        "paused task is untouched by restart",
        || wf_str(&h.task(1), "status") == "awaiting-approval" && wf_step_count(&h, "a") == 1,
    );
}

#[test]
fn TestWF_Retry_ResetsToStepZeroKeepingWorktree() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        WF_NO_RETRY,
        &["{name: a, prompt: x}", "{name: b, prompt: x}"],
    ));
    let flag = wf_root(&h, "failed-once");
    h.hook(
        "b",
        &format!(
            r#"echo b >> keep.txt
if [ ! -e "{flag}" ]; then touch "{flag}"; exit 2; fi"#
        ),
    );
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "failed", WF_WAIT);

    let out = h.must_sakusen(&["retry", "1"]);
    if !out.contains("Task #1 reset for retry") {
        errorf!(h, "retry output = {out:?}");
    }
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_steps(&h);
    if got != ["a", "b", "a", "b"] {
        errorf!(h, "spawn order = {got:?}");
    }
    let got = wf_str(&h.task(1), "error_message");
    if !got.is_empty() {
        errorf!(h, "error_message after a clean retry = {got:?}");
    }
    let out = h.must_git(&["show", "main:keep.txt"]);
    if out.matches('b').count() != 2 {
        errorf!(
            h,
            "keep.txt = {out:?}, want the failed attempt's edit kept in the worktree"
        );
    }
}

#[test]
fn TestWF_Retry_AnyStatusAndKillsSession() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: tm, prompt: x, advance: explicit}"],
    ));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);

    h.must_sakusen(&["retry", "1"]);
    h.eventually(WF_WAIT, "step re-run in a new session", || {
        wf_step_count(&h, "a") == 2
            && h.tmux_sessions().len() == 1
            && wf_str(&h.task(1), "status") == "tmux"
    });
}

#[test]
fn TestWF_Retry_InvalidID() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]));
    h.start_daemon();
    let o = h.sakusen(&["retry", "0"]);
    if o.code == 0 || !o.stderr.contains("task id is required") {
        errorf!(h, "exit {} stderr {:?}", o.code, o.stderr);
    }
}

#[test]
fn TestWF_Retry_NamingFirstStepIsFullRetry() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "on_complete: none",
        &["{name: a, prompt: x}", "{name: b, prompt: x}"],
    ));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);
    h.must_sakusen(&["retry", "1", "--from-step", "a"]);
    h.wait_stub("step", 4);
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_steps(&h);
    if got != ["a", "b", "a", "b"] {
        errorf!(h, "spawn order = {got:?}");
    }
}

#[test]
fn TestWF_RetryFromStep_KeepsEarlierContexts() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "on_complete: none",
        &[
            "{name: a, prompt: x}",
            r#"{name: b, prompt: "ctx=[{{steps.a.context}}]"}"#,
            "{name: c, prompt: x}",
        ],
    ));
    h.respond("a", "ctx-a\n");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let out = h.must_sakusen(&["retry", "1", "--from-step", "b"]);
    if !out.contains(r#"Task #1 reset for retry from step "b""#) {
        errorf!(h, "retry output = {out:?}");
    }
    h.wait_stub("step", 5);
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_steps(&h);
    if got != ["a", "b", "c", "b", "c"] {
        errorf!(h, "spawn order = {got:?}");
    }
    let got = h.captured_prompt(1, "b");
    if !got.contains("ctx=[ctx-a") {
        errorf!(h, "retried prompt = {got:?}, want step a's context kept");
    }
}

#[test]
fn TestWF_RetryFromStep_RejectsUnknownAndBranchNames() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "on_complete: none",
        &[
            "{name: a, prompt: x}",
            "{name: g, parallel: {branches: [{name: br, prompt: x}]}}",
        ],
    ));
    h.start_daemon();
    wf_create(&h, &["-w", "w"]);
    h.wait_status_in(1, "completed", WF_WAIT);

    for (step, want) in [
        ("nope", r#"step "nope" not found in workflow "w""#),
        (
            "br",
            r#"step "br" is a branch of parallel group "g"; retry the group"#,
        ),
    ] {
        let o = h.sakusen(&["retry", "1", "--from-step", step]);
        if o.code == 0 || !o.stderr.contains(want) {
            errorf!(
                h,
                "retry --from-step {step}: exit {} stderr {:?}",
                o.code,
                o.stderr
            );
        }
    }
    let got = wf_str(&h.task(1), "status");
    if got != "completed" {
        errorf!(h, "status after rejected retries = {got:?}");
    }
}

#[test]
fn TestWF_RetryFromStep_GroupKeepsCompletedBranches() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "on_complete: none\nretry: {max_attempts: 0}",
        &[
            "{name: first, prompt: x}",
            "{name: g, parallel: {branches: [{name: ok, prompt: x}, {name: bad, prompt: x}]}}",
            "{name: z, prompt: x}",
        ],
    ));
    let flag = wf_root(&h, "failed-once");
    let release = wf_root(&h, "release");
    h.hook(
        "bad",
        &format!(
            r#"if [ ! -e "{flag}" ]; then
  touch "{flag}"
  for _ in $(seq 1 600); do [ -e "{release}" ] && exit 2; sleep 0.1; done
fi"#
        ),
    );
    h.start_daemon();
    wf_create(&h, &[]);
    let mcp = h.mcp();
    h.eventually(WF_WAIT, "branch ok recorded complete", || {
        wf_get_task(&h, &mcp, 1)["steps"]
            .as_array()
            .is_some_and(|steps| {
                steps
                    .iter()
                    .any(|s| wf_str(s, "name") == "ok" && wf_str(s, "status") == "completed")
            })
    });
    wf_touch_root(&h, "release");
    h.wait_status_in(1, "failed", WF_WAIT);

    h.must_sakusen(&["retry", "1", "--from-step", "g"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    let (ok, bad) = (wf_step_count(&h, "ok"), wf_step_count(&h, "bad"));
    if ok != 1 || bad != 2 {
        errorf!(
            h,
            "runs ok={ok} bad={bad}, want the completed branch kept and the failed one re-run"
        );
    }
}

#[test]
fn TestWF_RetryFromStep_RejectionLeavesRunningTaskAlone() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "on_complete: none", &["{name: a, prompt: x}"]));
    h.hook("a", &wf_block_hook(&h, "started", "release"));
    h.start_daemon();
    wf_create(&h, &[]);
    wf_wait_root(&h, "started");

    if h.sakusen(&["retry", "1", "--from-step", "nope"]).code == 0 {
        errorf!(h, "retry with an unknown step exited 0");
    }
    wf_touch_root(&h, "release");
    let got = wf_settled(&h, 1);
    if got != "completed" {
        errorf!(
            h,
            "status = {got:?}, want the running agent untouched by the rejected retry"
        );
    }
}

#[test]
fn TestWF_RetryFromStep_RejectionKeepsTmuxSession() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: tm, prompt: x, advance: explicit}"],
    ));
    h.hook("a", WF_SLEEP);
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    wf_wait_tmux_session(&h);

    if h.sakusen(&["retry", "1", "--from-step", "nope"]).code == 0 {
        errorf!(h, "retry with an unknown step exited 0");
    }
    let got = h.tmux_sessions();
    if got.len() != 1 {
        errorf!(
            h,
            "sessions after the rejected retry = {got:?}, want the task's session alive"
        );
    }
}

#[test]
fn TestWF_RetryFromStep_RejectionDoesNotResetRecord() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        WF_NO_RETRY,
        &["{name: a, prompt: x}", "{name: b, prompt: x}"],
    ));
    h.hook("b", "exit 2");
    h.start_daemon();
    wf_create(&h, &["-w", "w"]);
    h.wait_status_in(1, "failed", WF_WAIT);
    let msg = wf_str(&h.task(1), "error_message");

    let o = h.sakusen(&["retry", "1", "--from-step", "nope"]);
    if o.code == 0
        || !o
            .stderr
            .contains(r#"step "nope" not found in workflow "w""#)
    {
        errorf!(h, "exit {} stderr {:?}", o.code, o.stderr);
    }
    let task = h.task(1);
    if wf_str(&task, "status") != "failed"
        || wf_num(&task, "step_index") != 1
        || wf_str(&task, "error_message") != msg
    {
        errorf!(h, "record changed by a rejected retry: {task}");
    }
}

#[test]
fn TestWF_TmuxStepEnd_AdvanceStampsRelease() {
    let h = H::new();
    wf_tmux_gate_release_stamps(
        &h,
        "{name: a, agent: tm, prompt: x, advance: explicit}",
        |h| {
            let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
            if is_err {
                fatalf!(h, "advance_task: {text}");
            }
        },
    );
}

#[test]
fn TestWF_TmuxStepEnd_ContinueStampsRelease() {
    let h = H::new();
    wf_tmux_gate_release_stamps(&h, "{name: a, agent: tm, prompt: x, human: true}", |h| {
        h.must_sakusen(&["continue", "1"]);
    });
}

#[test]
fn TestWF_TmuxStepEnd_StartStampsRelease() {
    let h = H::new();
    wf_tmux_gate_release_stamps(
        &h,
        "{name: a, agent: tm, prompt: x, advance: explicit}",
        |h| {
            h.must_sakusen(&["start", "1"]);
        },
    );
}

#[test]
fn TestWF_TmuxStepEnd_HeadlessHumanKeepsItsEnd() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, prompt: x, human: true}", "{name: b, prompt: x}"],
    ));
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "awaiting-approval", WF_WAIT);
    let mcp = h.mcp();
    let (_, paused) = wf_step_end(&h, &mcp, 1, "a");

    std::thread::sleep(WF_GATE_HOLD);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    let (status, ended) = wf_step_end(&h, &mcp, 1, "a");
    if status != "completed" || ended != paused {
        errorf!(
            h,
            "step a after continue: status {status:?}, completed_at moved {} ms, want unchanged",
            ended - paused
        );
    }
}

#[test]
fn TestWF_FastTrack_NoChangesSkipsFinalization() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]));
    wf_noise_head(&h);
    h.start_daemon();
    let before = wf_main_commits(&h);
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let got = wf_main_commits(&h);
    if got != before {
        errorf!(h, "main moved from {before} to {got} commits");
    }
    let branch = wf_str(&h.task(1), "branch");
    if !branch.is_empty() && wf_branch_exists(&h, &branch) {
        errorf!(h, "branch {branch:?} kept after fast-track");
    }
    let logs = wf_logs(&h, 1);
    if logs.contains("Running on_complete action") {
        errorf!(h, "on_complete ran on a fast-track:\n{logs}");
    }
}

#[test]
fn TestWF_FastTrack_OutputLogIsNotAChange() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]));
    h.hook("a", "echo noise >> .sakusen-output.log");
    wf_noise_head(&h);
    h.start_daemon();
    let before = wf_main_commits(&h);
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);
    let got = wf_main_commits(&h);
    if got != before {
        errorf!(h, "main moved from {before} to {got} commits");
    }
}

#[test]
fn TestWF_FastTrack_NonWorktreeTaskFinalizes() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "on_complete: none", &["{name: a, prompt: x}"]));
    h.start_daemon();
    wf_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WF_WAIT);
    let logs = wf_logs(&h, 1);
    if !logs.contains("Running on_complete action") {
        errorf!(h, "non-worktree task skipped finalization:\n{logs}");
    }
}

#[test]
fn TestWF_Finalize_LogMarkersAndMergeCleanup() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]));
    h.hook("a", "echo a > a.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);
    h.assert_merged(1);

    let logs = wf_logs(&h, 1);
    let mut last: Option<usize> = None;
    for m in [
        "=== Finalization started for task #1: wf task ===",
        "Running on_complete action: merge",
        "=== Finalization completed ===",
    ] {
        let i = logs.find(m);
        if i.is_none() || i <= last {
            errorf!(h, "marker {m:?} missing or out of order:\n{logs}");
        }
        last = i;
    }
    let path = wf_str(&h.task(1), "worktree_path");
    if !path.is_empty() && !wf_not_exist(&path) {
        errorf!(h, "worktree kept after merge: {path}");
    }
}

#[test]
fn TestWF_Finalize_WorkflowOnCompleteOverridesProject() {
    let h = H::new();
    h.write_config(&wf_yaml_with(
        &h,
        "on_complete: merge",
        &["{name: unused, prompt: x}"],
        &["{name: kept, on_complete: none, steps: [{name: a, prompt: x}]}"],
    ));
    h.hook("a", "echo a > a.txt");
    h.start_daemon();
    let before = wf_main_commits(&h);
    wf_create(&h, &["-w", "kept"]);
    h.wait_status_in(1, "completed", WF_WAIT);

    let got = wf_main_commits(&h);
    if got != before {
        errorf!(
            h,
            "main moved from {before} to {got} commits with on_complete: none"
        );
    }
    let task = h.task(1);
    if let Err(e) = fs::metadata(wf_str(&task, "worktree_path")) {
        errorf!(h, "worktree removed although the action was not merge: {e}");
    }
    if !wf_branch_exists(&h, &wf_str(&task, "branch")) {
        errorf!(h, "branch removed although the action was not merge");
    }
}

#[test]
fn TestWF_Finalize_MergeFailureKeepsWorktree() {
    let h = H::new();
    h.write_config(&wf_yaml(&h, "", &["{name: a, prompt: x}"]).replacen(
        "  base_branch: main\n",
        "  base_branch: main\n  verify_command: \"exit 9\"\n",
        1,
    ));
    h.hook("a", "echo a > a.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "merge-failed", WF_WAIT);

    let task = h.task(1);
    if wf_str(&task, "error_message").is_empty() {
        errorf!(h, "merge-failed with no error recorded");
    }
    if let Err(e) = fs::metadata(wf_str(&task, "worktree_path")) {
        errorf!(h, "worktree gone after merge failure: {e}");
    }
    if !wf_branch_exists(&h, &wf_str(&task, "branch")) {
        errorf!(h, "branch gone after merge failure");
    }
}

#[test]
fn TestWF_Finalize_RequireContextFailureBlocksOnComplete() {
    let h = H::new();
    h.write_config(&wf_yaml(
        &h,
        "",
        &["{name: a, agent: tm, prompt: x, advance: explicit, summarization_strategy: summarize_chat, require_context: true}"],
    ));
    h.hook("a", "echo a > a.txt\nexec sleep 120");
    h.start_daemon();
    let before = wf_main_commits(&h);
    wf_create(&h, &[]);
    h.wait_status_in(1, "tmux", WF_WAIT);
    h.eventually(WF_SHORT_WAIT, "agent change on disk", || {
        wf_exists(&format!("{}/a.txt", wf_str(&h.task(1), "worktree_path")))
    });

    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    h.wait_status_in(1, "failed", WF_WAIT);
    let got = wf_main_commits(&h);
    if got != before {
        errorf!(
            h,
            "main moved from {before} to {got} commits before on_complete should run"
        );
    }
    if let Err(e) = fs::metadata(wf_str(&h.task(1), "worktree_path")) {
        errorf!(h, "worktree gone: {e}");
    }
}

#[test]
fn TestWF_Finalize_SummarizerFailureIsOnlyAWarning() {
    let h = H::new();
    let cfg = wf_yaml(&h, "", &["{name: a, prompt: x}", "{name: b, prompt: x}"]).replacen(
        "summarizer:\n  agent: stub\n",
        "  fail: {mode: headless, command: \"exit 5\"}\nsummarizer:\n  agent: fail\n",
        1,
    );
    h.write_config(&cfg);
    h.hook("b", "echo b > b.txt");
    h.start_daemon();
    wf_create(&h, &[]);
    h.wait_status_in(1, "completed", WF_WAIT);
    h.assert_merged(1);
}
