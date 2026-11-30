#![allow(non_snake_case)]

use conformance::harness::setup_fail;
use conformance::prelude::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

const PROC_WAIT: Duration = Duration::from_secs(45);
/// Short ceiling for waits a pass ends early, so a failed one fits the test budget.
const SHORT_WAIT: Duration = Duration::from_secs(12);

const TWO_STEPS: [&str; 2] = ["{name: a, prompt: x}", "{name: b, prompt: y}"];
const ONE_STEP: [&str; 1] = ["{name: s, prompt: x}"];
/// Ends a turn with a session id, as an agent hook would.
const SENTINEL_THEN_SLEEP: &str = r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '{"session_id":"sess-1"}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s).json"
touch "$CONF_LOG.sentinel-written"
exec sleep 120"#;

/// A project config with headless `stub` and tmux `tm`/`rtm` agents. `rtm` is
/// resumable. `git_extra` holds extra `git:` keys, one flow-mapping fragment.
fn proc_yaml(h: &H, git_extra: &str, top: &str, on_complete: &str, steps: &[&str]) -> String {
    proc_yaml_agent(h, &h.stub_path, git_extra, top, on_complete, steps)
}

fn proc_yaml_agent(
    h: &H,
    command: &str,
    git_extra: &str,
    top: &str,
    on_complete: &str,
    steps: &[&str],
) -> String {
    let stub = &h.stub_path;
    let steps: String = steps.iter().map(|s| format!("      - {s}\n")).collect();
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: {command:?}}}\n  tm: {{mode: tmux, command: {stub:?}}}\n  rtm: {{mode: tmux, command: {stub:?}, resume_command: {stub:?}}}\npoll_interval: 100ms\ngit: {{base_branch: main{git_extra}}}\non_complete: {on_complete}\n{top}\nworkflows:\n  - name: w\n    steps:\n{steps}"
    )
}

fn proc_create(h: &H) {
    h.must_sakusen(&["create", "--title", "proc task", "proc task input"]);
}

fn proc_str(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

fn proc_status(h: &H, id: i32) -> String {
    proc_str(&h.task(id), "status")
}

fn proc_error(h: &H, id: i32) -> String {
    proc_str(&h.task(id), "error_message")
}

/// Writes an executable bash script under the sandbox root, so the teardown
/// sweep matches it by path.
fn proc_script(h: &H, name: &str, body: &str) -> String {
    let path = format!("{}/{name}", h.root);
    h.write_file(&path, &format!("#!/usr/bin/env bash\n{body}"));
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o755)) {
        setup_fail(&format!("chmod {name}: {e}"));
    }
    path
}

/// A script that runs until `$HOME/release` exists, bounded so an orphan on a
/// failing run cannot linger.
fn proc_hold_script(h: &H, name: &str) -> String {
    proc_script(
        h,
        name,
        "for _ in $(seq 1 1200); do\n  [ -e \"$HOME/release\" ] && exit 0\n  sleep 0.1\ndone\n",
    )
}

/// Scoped to this test's root: other tests run the same script concurrently.
fn proc_stubborn_path(h: &H) -> String {
    format!("{}/stubborn.sh", h.root)
}

/// A TERM-immune agent, exec'd so it is the daemon's direct child.
fn proc_stubborn_command(h: &H) -> String {
    let script = proc_script(
        h,
        "stubborn.sh",
        "trap '' TERM\ntouch \"$HOME/armed\"\nfor _ in $(seq 1 1200); do sleep 0.1; done\n",
    );
    format!("exec {script}")
}

/// Waits until the stubborn agent has installed its signal trap.
fn proc_wait_armed(h: &H) {
    h.eventually(PROC_WAIT, "stubborn agent armed", || {
        fs::metadata(format!("{}/armed", h.home)).is_ok()
    });
}

/// Holds `step` in `hold` on its `at`-th spawn; other spawns return at once.
/// The hold drops the agent's output so a stopped agent's pipe closes at once.
/// Returns the path of the hold script.
fn proc_hold_step(h: &H, step: &str, at: u32) -> String {
    let hold = proc_hold_script(h, &format!("hold-{step}.sh"));
    h.hook(
        step,
        &format!(
            "runs=\"$HOME/{step}.runs\"\nn=$(($(cat \"$runs\" 2>/dev/null || echo 0)+1))\necho \"$n\" > \"$runs\"\nif [ \"$n\" -eq {at} ]; then\n  {hold} </dev/null >/dev/null 2>&1\nfi\n"
        ),
    );
    hold
}

fn proc_running(h: &H, needle: &str) -> bool {
    !h.processes_mentioning(needle).is_empty()
}

fn proc_wait_running(h: &H, needle: &str) {
    h.eventually(PROC_WAIT, &format!("{needle} running"), || {
        proc_running(h, needle)
    });
}

fn proc_step_count(h: &H, step: &str) -> usize {
    h.stub_calls("step")
        .iter()
        .filter(|c| c.step == step)
        .count()
}

/// The steps array of `get_task`, keyed by step name.
fn proc_steps(h: &H, id: i32) -> Vec<Value> {
    let (text, is_err) = h
        .mcp()
        .must_call("get_task", json!({"task_id": id, "include_steps": true}));
    if is_err {
        fatalf!(h, "get_task: {text}");
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => v["steps"].as_array().cloned().unwrap_or_default(),
        Err(e) => fatalf!(h, "decode get_task: {e}\n{text}"),
    }
}

/// Waits for `completed`, failing as soon as the task reads `failed`.
fn proc_wait_completed(h: &H, id: i32) {
    let mut failed = None;
    h.eventually(PROC_WAIT, "task completes without failing", || {
        let task = h.task(id);
        match task["status"].as_str() {
            Some("failed") => {
                failed = Some(task["error_message"].clone());
                true
            }
            Some("completed") => true,
            _ => false,
        }
    });
    if let Some(error) = failed {
        fatalf!(h, "task {id} failed: {error}");
    }
}

/// The service line `daemon status` prints with the stub service managers.
const SERVICE_LINE: &str = "Service: not installed";

/// Puts stub `launchctl` and `systemctl` first on the sandbox PATH, reporting
/// no loaded service, so `daemon status` never queries the real one.
fn proc_stub_service_managers(h: &H) {
    for (name, body) in [
        ("launchctl", "[ \"$1\" = print ] && exit 113\nexit 0\n"),
        ("systemctl", "[ \"$2\" = is-active ] && exit 3\nexit 0\n"),
    ] {
        let path = format!("{}/{name}", h.bin_dir);
        h.write_file(&path, &format!("#!/bin/sh\n{body}"));
        if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o755)) {
            setup_fail(&format!("chmod {name}: {e}"));
        }
    }
}

/// Runs `daemon status` and returns its first line, failing unless the
/// service line follows it.
fn proc_daemon_status(h: &H) -> String {
    proc_stub_service_managers(h);
    let out = h.must_sakusen(&["daemon", "status"]);
    let mut lines = out.lines();
    let first = lines.next().unwrap_or("").to_string();
    let rest: Vec<&str> = lines.collect();
    if rest != [SERVICE_LINE] {
        errorf!(
            h,
            "daemon status = {out:?}, want the {SERVICE_LINE:?} line after the first"
        );
    }
    first
}

fn proc_daemon_pid(h: &H) -> String {
    let line = proc_daemon_status(h);
    let pid = line
        .strip_prefix("Daemon is running (PID: ")
        .and_then(|rest| rest.strip_suffix(')'));
    match pid {
        Some(pid) => pid.to_string(),
        None => fatalf!(h, "daemon status first line = {line:?}"),
    }
}

fn proc_daemon_not_running(h: &H) -> bool {
    proc_daemon_status(h) == "Daemon is not running"
}

/// Delivers a signal through a git alias, the harness's way to run a command
/// that is neither Sakusen nor a daemon child.
fn proc_signal(h: &H, signal: &str, pid: &str) {
    let alias = format!("alias.conf-signal=!kill -{signal} {pid}");
    let out = h.git(&["-c", &alias, "conf-signal"]);
    if out.code != 0 {
        setup_fail(&format!("kill -{signal} {pid}: {}", out.stderr));
    }
}

fn proc_daemon_unreachable(h: &H) -> bool {
    h.sakusen(&["daemon", "stop"]).code != 0
}

/// Reads a file an agent wrote, waiting for it to appear.
fn proc_wait_file(h: &H, path: &str) -> String {
    h.eventually(PROC_WAIT, &format!("file {path}"), || {
        fs::metadata(path).is_ok_and(|m| m.len() > 0)
    });
    fs::read_to_string(path).unwrap_or_default()
}

/// Whether the process group recorded in `file` differs from the daemon's.
/// The daemon leads its own group, so its PID is its process group ID.
fn proc_assert_own_group(h: &H, file: &str, what: &str) {
    let daemon = proc_daemon_pid(h);
    let group = proc_wait_file(h, file);
    if group.trim() == daemon {
        errorf!(h, "{what} ran in the daemon's process group {daemon}");
    }
}

#[test]
fn TestPROC_Agent_StartDirEnvAndOutputFile() {
    let h = H::with_env([("CLAUDECODE", "1"), ("CLAUDECODEX", "kept")]);
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.hook(
        "s",
        "echo \"${CLAUDECODE-unset} ${CLAUDECODEX-unset}\" > \"$HOME/env\"\necho from-stderr >&2\necho from-stdout\n",
    );
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);

    let wt = proc_str(&h.task(1), "worktree_path");
    let calls = h.stub_calls("step");
    if calls.first().map(|c| c.cwd.as_str()) != Some(wt.as_str()) {
        errorf!(h, "agent cwd = {calls:?}, want worktree {wt}");
    }
    let env = proc_wait_file(&h, &format!("{}/env", h.home));
    if env.trim() != "unset kept" {
        errorf!(h, "CLAUDECODE CLAUDECODEX = {env:?}, want \"unset kept\"");
    }
    let output = fs::read_to_string(format!("{wt}/.sakusen-output.log")).unwrap_or_default();
    for want in ["from-stderr", "from-stdout"] {
        if !output.contains(want) {
            errorf!(h, "raw output lacks {want}: {output:?}");
        }
    }
}

#[test]
fn TestPROC_Agent_RunsInOwnProcessGroup() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.hook("s", "ps -o pgid= -p $$ | tr -d ' ' > \"$HOME/group\"\n");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    proc_assert_own_group(&h, &format!("{}/group", h.home), "agent");
}

#[test]
fn TestPROC_Result_FilePreferredOverStdout() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.respond("s", "from-result-file");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    let context = h.step_context(1, "s");
    if !context.contains("from-result-file") || context.contains("stub-stdout-decoy") {
        errorf!(h, "step context = {context:?}, want the result file only");
    }
}

#[test]
fn TestPROC_Result_EmptyFileFallsBackToStdoutTail() {
    let h = H::new();
    let agent = proc_script(
        &h,
        "tail-agent.sh",
        ": > \"$SAKUSEN_RESULT_FILE\"\nfor i in $(seq 1 60); do echo \"line-$i\"; done\n",
    );
    h.write_config(&proc_yaml_agent(&h, &agent, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    let context = h.step_context(1, "s");
    if !context.contains("line-11\n") || !context.contains("line-60") {
        errorf!(h, "context lacks the last 50 lines: {context:?}");
    }
    if context.contains("line-10\n") {
        errorf!(h, "context kept more than 50 lines: {context:?}");
    }
}

#[test]
fn TestPROC_Exit_NonZeroFailsStepWithLogTail() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "retry: {max_attempts: 0}", "none", &ONE_STEP));
    h.hook("s", "echo tail-marker\nexit 3\n");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "failed", PROC_WAIT);
    let error = proc_error(&h, 1);
    if !error.contains("step \"s\" exited with code 3") || !error.contains("tail-marker") {
        errorf!(h, "error = {error:?}");
    }
}

/// A child the agent leaves running on its inherited stdout. It records its
/// start, and `on_term` runs when it receives SIGTERM.
fn proc_straggler(h: &H, on_term: &str) -> String {
    proc_script(
        h,
        "straggler.sh",
        &format!(
            "trap '{on_term}' TERM\ntouch \"$HOME/straggler-started\"\nfor _ in $(seq 1 1200); do sleep 0.1; done\n"
        ),
    )
}

/// A hook that leaves `straggler` running and returns once its trap is set.
fn proc_spawn_straggler(straggler: &str) -> String {
    format!("{straggler} &\nuntil [ -e \"$HOME/straggler-started\" ]; do sleep 0.1; done\n")
}

#[test]
fn TestPROC_Exit_TerminatesGroupLeftByAgent() {
    let h = H::new();
    let straggler = proc_straggler(&h, "touch \"$HOME/termed\"; exit 0");
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.hook("s", &proc_spawn_straggler(&straggler));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    if fs::metadata(format!("{}/straggler-started", h.home)).is_err() {
        fatalf!(h, "the agent's background child never started");
    }
    if fs::metadata(format!("{}/termed", h.home)).is_err() {
        errorf!(
            h,
            "the background child got no SIGTERM after the agent exited"
        );
    }
    if proc_running(&h, &straggler) {
        errorf!(h, "the background child outlived the step");
    }
    let logs = h.must_sakusen(&["logs", "1"]);
    if !logs.contains("=== Step s finished (exit=0) ===") {
        errorf!(h, "log lacks the step footer: {logs}");
    }
}

#[test]
fn TestPROC_Exit_KillsTermImmuneStragglerAfterGrace() {
    let h = H::new();
    let straggler = proc_straggler(&h, "");
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.hook("s", &proc_spawn_straggler(&straggler));
    h.start_daemon();
    proc_create(&h);
    h.eventually(PROC_WAIT, "background child started", || {
        fs::metadata(format!("{}/straggler-started", h.home)).is_ok()
    });
    h.consistently(
        Duration::from_secs(2),
        "the step waits out the grace period of a TERM-immune child",
        || proc_status(&h, 1) == "running" && proc_running(&h, &straggler),
    );
    h.wait_status_in(1, "completed", PROC_WAIT);
    if proc_running(&h, &straggler) {
        errorf!(h, "the TERM-immune child outlived the step");
    }
}

#[test]
fn TestPROC_Stop_ReachesAgentChildren() {
    let h = H::new();
    let child = proc_hold_script(&h, "agent-child.sh");
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.hook("s", &format!("{child} &\nwait\n"));
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &child);

    h.must_sakusen(&["stop", "1"]);
    h.eventually(SHORT_WAIT, "agent child dies with the stop", || {
        !proc_running(&h, &child)
    });
}

#[test]
fn TestPROC_Stop_EscalatesToSigkillAfterGrace() {
    let h = H::new();
    let command = proc_stubborn_command(&h);
    h.write_config(&proc_yaml_agent(&h, &command, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    proc_wait_armed(&h);

    let out = h.must_sakusen(&["stop", "1"]);
    if out.trim() != "Stopped task 1" {
        errorf!(h, "stop printed {out:?}");
    }
    h.consistently(
        Duration::from_secs(2),
        "a TERM-immune agent outlives the signal during the grace period",
        || proc_running(&h, &proc_stubborn_path(&h)),
    );
    h.eventually(PROC_WAIT, "SIGKILL after the grace period", || {
        !proc_running(&h, &proc_stubborn_path(&h))
    });
    h.wait_status_in(1, "failed", PROC_WAIT);
    let error = proc_error(&h, 1);
    if !error.contains("step \"s\" failed: context canceled") {
        errorf!(h, "error = {error:?}");
    }
}

#[test]
fn TestPROC_StepTimeout_FailsWithDeadlineExceeded() {
    let h = H::new();
    let agent = proc_hold_script(&h, "timeout-agent.sh");
    // Without retries the first timeout is final.
    h.write_config(&proc_yaml_agent(
        &h,
        &format!("exec {agent}"),
        "",
        "retry:\n  max_attempts: 0",
        "none",
        &["{name: s, prompt: x, timeout: 500ms}"],
    ));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "failed", PROC_WAIT);
    let error = proc_error(&h, 1);
    let want =
        "step \"s\" failed: step timed out after 500ms: context deadline exceeded; giving up after 1 attempts";
    if error != want {
        errorf!(h, "error = {error:?}, want {want:?}");
    }
    if proc_running(&h, &agent) {
        errorf!(h, "the timed-out agent is still running");
    }
}

#[test]
fn TestPROC_VerifyTimeout_KillsCommandGroup() {
    let h = H::new();
    let child = proc_hold_script(&h, "verify-child.sh");
    let verify = proc_script(&h, "verify.sh", &format!("{child} &\n{child}\n"));
    // The timeout leaves the children time to start under load: a group kill
    // that lands while the script is still forking can miss the new child.
    h.write_config(&proc_yaml(
        &h,
        &format!(", verify_command: {verify:?}, verify_timeout: 2s"),
        "",
        "merge",
        &ONE_STEP,
    ));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "merge-failed", PROC_WAIT);
    let error = proc_error(&h, 1);
    if !error.contains("timed out after 2s") {
        errorf!(h, "error = {error:?}");
    }
    h.eventually(PROC_WAIT, "verify children dead", || {
        !proc_running(&h, &child)
    });
}

#[test]
fn TestPROC_LoopExitTimeout_FailsTaskAndKillsGroup() {
    let h = H::new();
    let child = proc_hold_script(&h, "loop-child.sh");
    let check = proc_script(
        &h,
        "loop-check.sh",
        &format!("echo run >> \"$HOME/checks\"\n{child} &\n{child}\n"),
    );
    // Each attempt must reach its first line before the timeout, even under load.
    let step = format!(
        "{{name: s, prompt: x, loop: {{goto: s, max_iterations: 2, exit_condition: {{command: {check:?}, timeout: 5s}}}}}}"
    );
    // A short backoff keeps the in-process retries of the timed-out command quick.
    h.write_config(&proc_yaml(
        &h,
        "",
        "retry:\n  backoff_min: 100ms\n  backoff_max: 200ms",
        "none",
        &[&step],
    ));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "failed", PROC_WAIT);
    let error = proc_error(&h, 1);
    let want =
        format!("step \"s\": loop exit command `{check}` timed out after 5s (after 3 attempts)");
    if !error.starts_with(&want) {
        errorf!(h, "error = {error:?}, want it to start with {want:?}");
    }
    let runs = fs::read_to_string(format!("{}/checks", h.home)).unwrap_or_default();
    if runs.lines().count() != 3 {
        errorf!(h, "exit command ran {} times, want 3", runs.lines().count());
    }
    h.eventually(PROC_WAIT, "loop command children dead", || {
        !proc_running(&h, &child)
    });
}

#[test]
fn TestPROC_CommitMessageTimeout_FallsBackAndKillsGroup() {
    let h = H::new();
    let child = proc_hold_script(&h, "commit-child.sh");
    let command = proc_script(&h, "commit-msg.sh", &format!("{child} &\n{child}\n"));
    h.write_config(&proc_yaml(
        &h,
        &format!(", commit_message_command: {command:?}, commit_message_timeout: 500ms"),
        "",
        "merge",
        &ONE_STEP,
    ));
    h.hook("s", "echo change > task-file\n");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    let log = h.must_git(&["log", "main", "--format=%s"]);
    if !log.contains("proc task") {
        errorf!(h, "main log lacks the title-derived message: {log}");
    }
    h.eventually(PROC_WAIT, "commit command children dead", || {
        !proc_running(&h, &child)
    });
}

#[test]
fn TestPROC_Helper_RunsInOwnProcessGroup() {
    let h = H::new();
    let setup = proc_script(
        &h,
        "setup.sh",
        "ps -o pgid= -p $$ | tr -d ' ' > \"$HOME/group\"\n",
    );
    h.write_config(&proc_yaml(
        &h,
        "",
        &format!("worktree-setup-command: {setup:?}"),
        "none",
        &ONE_STEP,
    ));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    proc_assert_own_group(&h, &format!("{}/group", h.home), "worktree setup command");
}

#[test]
fn TestPROC_Summarizer_RunsInOwnProcessGroup() {
    let h = H::new();
    let summarizer = proc_script(
        &h,
        "summarizer.sh",
        "ps -o pgid= -p $$ | tr -d ' ' > \"$HOME/group\"\necho 'Generated Title' > \"$SAKUSEN_RESULT_FILE\"\n",
    );
    let yaml = proc_yaml(&h, "", "summarizer: {agent: sum}", "none", &ONE_STEP).replacen(
        "agents:\n",
        &format!("agents:\n  sum: {{mode: headless, command: {summarizer:?}}}\n"),
        1,
    );
    h.write_config(&yaml);
    h.start_daemon();
    h.must_sakusen(&["create", "--workflow", "w", "needs a generated title"]);
    h.wait_status_in(1, "completed", PROC_WAIT);
    proc_assert_own_group(&h, &format!("{}/group", h.home), "summarizer agent");
}

#[test]
fn TestPROC_Tracking_CapQueuesUntilSlotFrees() {
    let h = H::new();
    let hold = proc_hold_step(&h, "s", 1);
    h.write_global_config("max_workers: 1\n");
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);
    proc_create(&h);
    h.consistently(
        Duration::from_secs(1),
        "second agent waits for the slot",
        || proc_step_count(&h, "s") == 1,
    );

    h.write_file(&format!("{}/release", h.home), "");
    h.wait_status_in(1, "completed", PROC_WAIT);
    h.wait_status_in(2, "completed", PROC_WAIT);
    let tasks: Vec<String> = h
        .stub_calls("step")
        .iter()
        .map(|c| c.env.get("SAKUSEN_TASK_ID").cloned().unwrap_or_default())
        .collect();
    if tasks != ["1", "2"] {
        errorf!(h, "spawn order = {tasks:?}, want first in, first out");
    }
}

#[test]
fn TestPROC_Stop_HeadlessKeepsWorktreeAndBranch() {
    let h = H::new();
    let hold = proc_hold_step(&h, "s", 1);
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);
    let (text, is_err) = h.mcp().must_call("stop_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "stop_task: {text}");
    }

    h.wait_status_in(1, "failed", PROC_WAIT);
    let task = h.task(1);
    let wt = proc_str(&task, "worktree_path");
    if wt.is_empty() || fs::metadata(&wt).is_err() {
        errorf!(h, "worktree gone after stop: {task}");
    }
    let branch = format!("refs/heads/{}", proc_str(&task, "branch"));
    if h.git(&["rev-parse", "--verify", "--quiet", &branch]).code != 0 {
        errorf!(h, "branch {branch} gone after stop");
    }
}

#[test]
fn TestPROC_Stop_NoTrackedAgentAndInvalidID() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    if h.sakusen(&["stop", "1"]).code != 0 {
        errorf!(h, "stopping an already finished agent should succeed");
    }

    h.restart_daemon();
    let out = h.sakusen(&["stop", "1"]);
    if out.code == 0 || !out.stderr.contains("failed to stop task: agent not found") {
        errorf!(h, "stop without agent: exit {} {:?}", out.code, out.stderr);
    }
    let (text, is_err) = h.mcp().must_call("stop_task", json!({"task_id": 0}));
    if !is_err || !text.contains("task_id must be a positive integer") {
        errorf!(h, "stop_task 0: isErr={is_err} text={text:?}");
    }
}

#[test]
fn TestPROC_Stop_TmuxSessionSurvives() {
    let h = H::new();
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, agent: tm, prompt: x, human: true}"],
    ));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);

    let _ = h.sakusen(&["stop", "1"]);
    h.consistently(Duration::from_secs(1), "stop leaves the session", || {
        h.tmux_sessions().len() == 1
    });
}

#[test]
fn TestPROC_StopTask_DescriptionDropsStaleStatusClaim() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let tools = h.mcp().list_tool_details();
    let Some(tool) = tools.iter().find(|t| t.name == "stop_task") else {
        fatalf!(h, "stop_task not listed");
    };
    if tool.description.contains("typically") {
        errorf!(
            h,
            "stop_task still says the task typically keeps its status: {}",
            tool.description
        );
    }
}

#[test]
fn TestPROC_Retry_IgnoresPreviousRunsLateCancellation() {
    let h = H::new();
    let agent = proc_script(
        &h,
        "retry-agent.sh",
        "runs=\"$HOME/runs\"\nn=$(($(cat \"$runs\" 2>/dev/null || echo 0)+1))\necho \"$n\" > \"$runs\"\nif [ \"$n\" -eq 1 ]; then\n  trap '' TERM\n  echo $$ > \"$HOME/first.pid\"\n  for _ in $(seq 1 1200); do sleep 0.1; done\nfi\nfirst=$(cat \"$HOME/first.pid\")\nwhile kill -0 \"$first\" 2>/dev/null; do sleep 0.1; done\nsleep 1\nprintf done > \"${SAKUSEN_RESULT_FILE:-/dev/stdout}\"\n",
    );
    h.write_config(&proc_yaml_agent(
        &h,
        &format!("exec {agent}"),
        "",
        "",
        "none",
        &ONE_STEP,
    ));
    h.start_daemon();
    proc_create(&h);
    proc_wait_file(&h, &format!("{}/first.pid", h.home));

    h.must_sakusen(&["retry", "1"]);
    proc_wait_completed(&h, 1);
}

#[test]
fn TestPROC_Start_RejectsNonStartableAndNoAutoRestart() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "retry: {max_attempts: 0}", "none", &ONE_STEP));
    h.hook("s", "exit 1\n");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "failed", PROC_WAIT);

    let out = h.sakusen(&["start", "1"]);
    if out.code == 0
        || !out
            .stderr
            .contains("task is not startable (status: failed)")
    {
        errorf!(h, "start: exit {} {:?}", out.code, out.stderr);
    }
    h.consistently(Duration::from_secs(1), "failed task stays failed", || {
        proc_status(&h, 1) == "failed" && proc_step_count(&h, "s") == 1
    });
}

#[test]
fn TestPROC_Daemon_StartRunsInForegroundUntilStopped() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let pid = proc_daemon_pid(&h);
    let running: Vec<String> = h.processes_mentioning("daemon start");
    if !running.iter().any(|c| c.contains(&h.root)) {
        errorf!(h, "no foreground daemon process for pid {pid}: {running:?}");
    }
    h.stop_daemon();
    if !proc_daemon_not_running(&h) {
        errorf!(h, "status after stop still reports a running daemon");
    }
}

#[test]
fn TestPROC_Start_RefusesWhileDaemonLive() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let first = proc_daemon_pid(&h);
    // A second start that never returns is bounded and killed.
    let attempt = proc_script(
        &h,
        "second-start.sh",
        "sakusen daemon start >\"$HOME/second.out\" 2>&1 &\npid=$!\nfor _ in $(seq 1 60); do\n  kill -0 \"$pid\" 2>/dev/null || { wait \"$pid\"; echo \"exit=$?\"; exit 0; }\n  sleep 0.1\ndone\nkill -9 \"$pid\"\necho still-running\n",
    );
    let alias = format!("alias.conf-second=!{attempt}");
    let out = h.git(&["-c", &alias, "conf-second"]);
    let result = out.stdout.trim();
    if !result.starts_with("exit=") || result == "exit=0" {
        errorf!(h, "second daemon start = {result:?}, want a refusal");
    }
    let output = fs::read_to_string(format!("{}/second.out", h.home)).unwrap_or_default();
    let want = format!("daemon already running (PID {first}, socket ");
    if !output.contains(&want) {
        errorf!(h, "second start output = {output:?}, want {want:?}");
    }
    if proc_daemon_pid(&h) != first {
        errorf!(h, "second start replaced the live daemon");
    }
    h.must_sakusen(&["tasks"]);
}

#[test]
fn TestPROC_Start_ClearsStaleSocketAfterCrash() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.kill_daemon();
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
}

#[test]
fn TestPROC_Signal_TermAndIntShutDownCleanly() {
    subtests(&["TERM", "INT"], |signal| {
        let h = H::new();
        h.write_config(&simple_workflow_yaml(&h));
        h.start_daemon();
        proc_signal(&h, signal, &proc_daemon_pid(&h));
        h.eventually(PROC_WAIT, "daemon reports stopped", || {
            proc_daemon_not_running(&h)
        });
        h.start_daemon();
    });
}

#[test]
fn TestPROC_Signal_HangupEndsWithoutCleanupAndRecovers() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    proc_signal(&h, "HUP", &proc_daemon_pid(&h));
    h.eventually(PROC_WAIT, "daemon stops answering", || {
        proc_daemon_unreachable(&h)
    });
    // Reaps the zombie, which would otherwise still answer signal 0.
    h.kill_daemon();
    if !proc_daemon_not_running(&h) {
        errorf!(h, "status after SIGHUP still reports a running daemon");
    }
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
}

#[test]
fn TestPROC_DaemonStop_NoReplyAndConnectFailure() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let out = h.sakusen(&["daemon", "stop"]);
    if out.code != 0 || !out.stdout.is_empty() {
        errorf!(
            h,
            "daemon stop: exit {} stdout {:?} stderr {:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    h.eventually(PROC_WAIT, "daemon reports stopped", || {
        proc_daemon_not_running(&h)
    });
    let out = h.sakusen(&["daemon", "stop"]);
    if out.code == 0
        || !out
            .stderr
            .contains("daemon not running or cannot connect: ")
    {
        errorf!(h, "second stop: exit {} {:?}", out.code, out.stderr);
    }
}

#[test]
fn TestPROC_Shutdown_WaitsForAgentToDie() {
    let h = H::new();
    let command = proc_stubborn_command(&h);
    h.write_config(&proc_yaml_agent(&h, &command, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    proc_wait_armed(&h);
    h.stop_daemon();
    if proc_running(&h, &proc_stubborn_path(&h)) {
        errorf!(h, "daemon exited while its agent was still alive");
    }
}

#[test]
fn TestPROC_Shutdown_KillsTaskTmuxSession() {
    let h = H::new();
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, agent: tm, prompt: x, human: true}"],
    ));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);
    h.stop_daemon();
    let sessions = h.tmux_sessions();
    if !sessions.is_empty() {
        errorf!(h, "task sessions survived shutdown: {sessions:?}");
    }
}

#[test]
fn TestPROC_CleanStop_RestoresInterruptedStep() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &TWO_STEPS));
    h.respond("a", "context-of-a");
    let hold = proc_hold_step(&h, "b", 1);
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);

    h.stop_daemon();
    h.start_daemon();
    proc_wait_completed(&h, 1);
    let n = proc_step_count(&h, "a");
    if n != 1 {
        errorf!(h, "completed step a ran {n} times, want 1");
    }
    let context = h.step_context(1, "a");
    if !context.contains("context-of-a") {
        errorf!(h, "completed step's context lost: {context:?}");
    }
}

#[test]
fn TestPROC_CleanStop_LeavesMainCheckoutEditsAlone() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    let hold = proc_hold_step(&h, "s", 1);
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);
    h.write_file("uncommitted.txt", "edit in progress");
    h.stop_daemon();
    let body = fs::read_to_string(format!("{}/uncommitted.txt", h.project_dir));
    if body.as_deref().ok() != Some("edit in progress") {
        errorf!(h, "main checkout edit changed: {body:?}");
    }
}

#[test]
fn TestPROC_Restart_AwaitingApprovalLeftAsIs() {
    let h = H::new();
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, prompt: x, human: true}"],
    ));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "awaiting-approval", PROC_WAIT);

    h.restart_daemon();
    h.consistently(Duration::from_secs(1), "stays awaiting approval", || {
        proc_status(&h, 1) == "awaiting-approval"
    });
    let n = proc_step_count(&h, "s");
    if n != 1 {
        errorf!(h, "step ran {n} times across the restart, want 1");
    }
}

#[test]
fn TestPROC_Shutdown_TearsDownRegisteredProjectSessions() {
    let h = H::new();
    let other = h.add_project(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.start_daemon();
    let out = h.sakusen_in(&other, &["create", "--title", "other", "other input"]);
    if out.code != 0 {
        fatalf!(h, "create in other project: {}", out.stderr);
    }
    h.wait_status_in(1, "completed", PROC_WAIT);
    // No task of the project is live, so the fresh daemon has only its registration.
    h.restart_daemon();
    let session = "p1-1";
    h.tmux(&["new-session", "-d", "-s", session, "sleep 120"]);
    h.eventually(PROC_WAIT, "session up", || {
        h.tmux_sessions().iter().any(|s| s == session)
    });
    h.stop_daemon();
    if h.tmux_sessions().iter().any(|s| s == session) {
        errorf!(h, "session of a registered project survived");
    }
}

#[test]
fn TestPROC_Shutdown_SparesForeignSessions() {
    let h = H::new();
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, agent: tm, prompt: x, human: true}"],
    ));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);
    let task_session = h.tmux_sessions().remove(0);
    let prefix = task_session.rsplit_once('-').map_or("", |(p, _)| p);
    let foreign = format!("{prefix}-em");
    h.tmux(&["new-session", "-d", "-s", &foreign, "sleep 120"]);
    h.stop_daemon();
    let sessions = h.tmux_sessions();
    if sessions != [foreign.clone()] {
        errorf!(
            h,
            "after shutdown sessions = {sessions:?}, want only {foreign}"
        );
    }
}

#[test]
fn TestPROC_Crash_RestoresInterruptedStep() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &TWO_STEPS));
    h.respond("a", "context-of-a");
    h.hook("a", "echo kept > a-file\n");
    let hold = proc_hold_step(&h, "b", 1);
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);
    let wt = proc_str(&h.task(1), "worktree_path");

    h.kill_daemon();
    h.start_daemon();
    proc_wait_completed(&h, 1);
    let n = proc_step_count(&h, "a");
    if n != 1 {
        errorf!(h, "completed step a ran {n} times, want 1");
    }
    let n = proc_step_count(&h, "b");
    if n != 2 {
        errorf!(h, "interrupted step b ran {n} times, want 2");
    }
    let context = h.step_context(1, "a");
    if !context.contains("context-of-a") {
        errorf!(h, "completed step's context lost: {context:?}");
    }
    let rows = proc_steps(&h, 1);
    if rows.len() < 2 {
        errorf!(h, "step rows lost: {rows:?}");
    }
    if fs::metadata(format!("{wt}/a-file")).is_err() {
        errorf!(h, "worktree changes from completed step lost");
    }
}

#[test]
fn TestPROC_Crash_KeepsLoopIteration() {
    let h = H::new();
    let step = "{name: s, prompt: 'iter-{{loop.iteration}}', loop: {goto: s, max_iterations: 2, exit_condition: {step_context_empty: s}}}";
    h.write_config(&proc_yaml(&h, "", "", "none", &[step]));
    h.respond("s", "keep looping");
    let hold = proc_hold_script(&h, "hold-s.sh");
    // Records each spawn's iteration and holds the second spawn (iteration 1).
    h.hook(
        "s",
        &format!(
            "grep -o 'iter-[0-9]*' \"$SAKUSEN_PROMPT_FILE\" | head -n 1 >> \"$HOME/iterations\"\nif [ $(($(wc -l < \"$HOME/iterations\"))) -eq 2 ]; then\n  {hold} </dev/null >/dev/null 2>&1\nfi\n"
        ),
    );
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);

    h.kill_daemon();
    h.start_daemon();
    proc_wait_completed(&h, 1);
    let seen = fs::read_to_string(format!("{}/iterations", h.home)).unwrap_or_default();
    let seen: Vec<&str> = seen.lines().collect();
    // max_iterations 2 runs iterations 0 and 1; only the
    // interrupted 1 reruns.
    if seen != ["iter-0", "iter-1", "iter-1"] {
        errorf!(
            h,
            "iterations spawned = {seen:?}, want the interrupted iteration rerun only"
        );
    }
}

#[test]
fn TestPROC_Crash_ParallelRerunsOnlyUnfinishedBranches() {
    let h = H::new();
    let group =
        "{name: g, parallel: {branches: [{name: fast, prompt: x}, {name: slow, prompt: y}]}}";
    h.write_config(&proc_yaml(&h, "", "", "none", &[group]));
    let hold = proc_hold_step(&h, "slow", 1);
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);
    h.wait_stub("step", 2);
    h.eventually(PROC_WAIT, "fast branch finished", || {
        proc_steps(&h, 1).iter().any(|s| {
            s["name"].as_str().is_some_and(|n| n.ends_with("fast")) && s["status"] == "completed"
        })
    });

    h.kill_daemon();
    h.start_daemon();
    proc_wait_completed(&h, 1);
    let n = proc_step_count(&h, "fast");
    if n != 1 {
        errorf!(h, "finished branch ran {n} times, want 1");
    }
}

#[test]
fn TestPROC_Restart_KillsSurvivingAgentBeforeRecovery() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    let hold = proc_hold_script(&h, "hold-s.sh");
    // The first spawn holds under its own PID; the rerun records whether that
    // process is still alive when it starts.
    h.hook(
        "s",
        &format!(
            "if [ ! -e \"$HOME/first.pid\" ]; then\n  echo $$ > \"$HOME/first.pid\"\n  exec {hold} </dev/null >/dev/null 2>&1\nfi\nif kill -0 \"$(cat \"$HOME/first.pid\")\" 2>/dev/null; then\n  touch \"$HOME/overlap\"\nfi\n"
        ),
    );
    h.start_daemon();
    proc_create(&h);
    proc_wait_running(&h, &hold);

    h.kill_daemon();
    h.start_daemon();
    h.eventually(SHORT_WAIT, "previous agent killed on recovery", || {
        !proc_running(&h, &hold)
    });
    proc_wait_completed(&h, 1);
    if fs::metadata(format!("{}/overlap", h.home)).is_ok() {
        errorf!(
            h,
            "the resumed step started while the previous agent was alive"
        );
    }
}

#[test]
fn TestPROC_Restart_MergeBlockedRetriesAndKeepsDirtyMain() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "merge", &TWO_STEPS));
    h.hook("b", "echo change > task-file\n");
    h.write_file(".gitignore", ".sakusen/\n# dirty\n");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "merge-blocked", PROC_WAIT);

    h.kill_daemon();
    h.start_daemon();
    h.wait_status_in(1, "merge-blocked", PROC_WAIT);
    let body = fs::read_to_string(format!("{}/.gitignore", h.project_dir)).unwrap_or_default();
    if !body.contains("# dirty") {
        errorf!(h, "main checkout edit changed: {body:?}");
    }

    h.must_git(&["checkout", "--", ".gitignore"]);
    h.wait_status_in(1, "completed", PROC_WAIT);
    h.assert_merged(1);
    let n = proc_step_count(&h, "a");
    if n != 1 {
        errorf!(h, "merge recovery reran earlier step a {n} times, want 1");
    }
}

#[test]
fn TestPROC_Restart_TerminalTasksUntouched() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    h.kill_daemon();
    h.start_daemon();
    h.consistently(Duration::from_secs(1), "completed task untouched", || {
        proc_status(&h, 1) == "completed" && proc_step_count(&h, "s") == 1
    });
}

#[test]
fn TestPROC_Restart_RestoresLostTmuxSession() {
    let h = H::new();
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, agent: tm, prompt: x, human: true}"],
    ));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);

    h.kill_daemon();
    for session in h.tmux_sessions() {
        h.tmux(&["kill-session", "-t", &session]);
    }
    h.start_daemon();
    h.eventually(PROC_WAIT, "session restored", || {
        h.tmux_sessions().len() == 1
    });
    if proc_status(&h, 1) != "tmux" {
        errorf!(h, "status after restore = {:?}", proc_status(&h, 1));
    }
}

#[test]
fn TestPROC_DaemonStatus_ReportsLiveness() {
    let h = H::new();
    proc_stub_service_managers(&h);
    let not_running = format!("Daemon is not running\n{SERVICE_LINE}\n");
    let out = h.sakusen(&["daemon", "status"]);
    if out.code != 0 || out.stdout != not_running {
        errorf!(h, "status before start: exit {} {:?}", out.code, out.stdout);
    }
    h.start_daemon();
    let pid = proc_daemon_pid(&h);
    if pid.parse::<u32>().is_err() {
        errorf!(h, "status pid = {pid:?}");
    }
    h.kill_daemon();
    let out = h.sakusen(&["daemon", "status"]);
    if out.code != 0 || out.stdout != not_running {
        errorf!(h, "status after crash: exit {} {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestPROC_Client_ReportsMissingDaemonAndDoesNotStartOne() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let out = h.sakusen(&["stop", "1"]);
    if out.code == 0 || !out.stderr.contains("failed to connect to daemon: ") {
        errorf!(h, "stop: exit {} {:?}", out.code, out.stderr);
    }
    if !proc_daemon_not_running(&h) {
        errorf!(h, "a client started the daemon");
    }
}

#[test]
fn TestPROC_Client_ReconnectsAfterDaemonRestart() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let mcp = h.mcp();
    let (text, is_err) = mcp.must_call("list_tasks", json!({}));
    if is_err {
        fatalf!(h, "list_tasks: {text}");
    }
    h.restart_daemon();
    let (text, is_err) = mcp.must_call("list_tasks", json!({}));
    if is_err {
        errorf!(h, "list_tasks after restart: {text}");
    }
}

#[test]
fn TestPROC_Monitor_MissingSessionNeitherFailsNorAdvances() {
    let h = H::new();
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &[
            "{name: s, agent: tm, prompt: x, human: true}",
            "{name: t, prompt: y}",
        ],
    ));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);
    for session in h.tmux_sessions() {
        h.tmux(&["kill-session", "-t", &session]);
    }
    h.consistently(Duration::from_secs(2), "task stays in tmux", || {
        proc_status(&h, 1) == "tmux" && proc_step_count(&h, "t") == 0
    });
}

#[test]
fn TestPROC_Hibernate_IdleSessionGoesDownKeepingTask() {
    let h = H::new();
    h.write_global_config("tmux:\n  hibernate_after: 1s\n");
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, agent: rtm, prompt: x, human: true}"],
    ));
    h.hook("s", SENTINEL_THEN_SLEEP);
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "idle session hibernated", || {
        h.tmux_sessions().is_empty()
    });
    let task = h.task(1);
    if proc_str(&task, "status") != "tmux" {
        errorf!(h, "hibernation changed the task: {task}");
    }
}

#[test]
fn TestPROC_Wake_RestoresMissingSessionOnAttach() {
    let h = H::new();
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, agent: tm, prompt: x, human: true}"],
    ));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);
    for session in h.tmux_sessions() {
        h.tmux(&["kill-session", "-t", &session]);
    }
    // No terminal in the harness, so attach fails after the wake it triggers.
    h.sakusen(&["attach", "1"]);
    h.eventually(PROC_WAIT, "session woken", || h.tmux_sessions().len() == 1);
}

#[test]
fn TestPROC_Wake_RejectsNonTmuxTask() {
    let h = H::new();
    h.write_config(&proc_yaml(&h, "", "", "none", &ONE_STEP));
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "completed", PROC_WAIT);
    let out = h.sakusen(&["attach", "1"]);
    if out.code == 0 || !h.tmux_sessions().is_empty() {
        errorf!(
            h,
            "attach on a completed task: exit {} {:?}",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestPROC_Hibernate_NoResumeCommandIsIneligible() {
    let h = H::new();
    h.write_global_config("tmux:\n  hibernate_after: 1s\n");
    h.write_config(&proc_yaml(
        &h,
        "",
        "",
        "none",
        &["{name: s, agent: tm, prompt: x, human: true}"],
    ));
    h.hook("s", SENTINEL_THEN_SLEEP);
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "activity idle", || {
        proc_str(&h.task(1), "tmux_activity") == "idle"
    });
    h.consistently(Duration::from_secs(2), "session stays live", || {
        h.tmux_sessions().len() == 1
    });
}

/// A non-human tmux step, so the daemon supervises its session. `retry`
/// holds extra `retry:` keys.
fn proc_autonomous_tmux_yaml(h: &H, retry: &str, step_extra: &str) -> String {
    proc_yaml(
        h,
        "",
        &format!("retry:\n  backoff_min: 100ms\n  backoff_max: 200ms\n{retry}"),
        "none",
        &[&format!("{{name: s, agent: tm, prompt: x{step_extra}}}")],
    )
}

fn proc_kill_sessions(h: &H) {
    for session in h.tmux_sessions() {
        h.tmux(&["kill-session", "-t", &session]);
    }
}

#[test]
fn TestPROC_TmuxAuto_RestoresVanishedSession() {
    let h = H::new();
    h.write_config(&proc_autonomous_tmux_yaml(&h, "", ""));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);

    proc_kill_sessions(&h);
    h.eventually(PROC_WAIT, "session restored", || {
        h.tmux_sessions().len() == 1 && proc_step_count(&h, "s") == 2
    });
    if proc_status(&h, 1) != "tmux" {
        errorf!(h, "status after restore = {:?}", proc_status(&h, 1));
    }
    let logs = h.must_sakusen(&["logs", "1"]);
    if !logs.contains("tmux session for step \"s\" vanished; restoring (attempt 1/3)") {
        errorf!(h, "log lacks the restore line: {logs}");
    }
}

#[test]
fn TestPROC_TmuxAuto_GivesUpAtMaxAttempts() {
    let h = H::new();
    h.write_config(&proc_autonomous_tmux_yaml(&h, "  max_attempts: 1\n", ""));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);

    proc_kill_sessions(&h);
    h.eventually(PROC_WAIT, "session restored once", || {
        h.tmux_sessions().len() == 1 && proc_step_count(&h, "s") == 2
    });
    proc_kill_sessions(&h);
    h.wait_status_in(1, "failed", PROC_WAIT);
    let error = proc_error(&h, 1);
    let want = "tmux session for step \"s\" vanished; giving up after 2 attempts";
    if error != want {
        errorf!(h, "error = {error:?}, want {want:?}");
    }
    if proc_step_count(&h, "s") != 2 || !h.tmux_sessions().is_empty() {
        errorf!(
            h,
            "after giving up: {} spawns, sessions {:?}",
            proc_step_count(&h, "s"),
            h.tmux_sessions()
        );
    }
}

#[test]
fn TestPROC_TmuxAuto_ZeroMaxAttemptsFailsOnFirstLoss() {
    let h = H::new();
    h.write_config(&proc_autonomous_tmux_yaml(&h, "  max_attempts: 0\n", ""));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    h.eventually(PROC_WAIT, "session up", || h.tmux_sessions().len() == 1);

    proc_kill_sessions(&h);
    h.wait_status_in(1, "failed", PROC_WAIT);
    let error = proc_error(&h, 1);
    let want = "tmux session for step \"s\" vanished; giving up after 1 attempts";
    if error != want {
        errorf!(h, "error = {error:?}, want {want:?}");
    }
    if proc_step_count(&h, "s") != 1 {
        errorf!(h, "step spawned {} time(s), want 1", proc_step_count(&h, "s"));
    }
}

#[test]
fn TestPROC_TmuxIdle_WithoutResumableSessionLeftRunning() {
    let h = H::new();
    h.write_config(&proc_autonomous_tmux_yaml(&h, "", ", idle_timeout: 1s"));
    h.hook("s", "exec sleep 120");
    h.start_daemon();
    proc_create(&h);
    h.wait_status_in(1, "tmux", PROC_WAIT);
    let line = "idle timeout reached for step \"s\" but no resumable session; leaving it running";
    h.eventually(PROC_WAIT, "idle timeout logged", || {
        h.must_sakusen(&["logs", "1"]).contains(line)
    });
    h.consistently(
        Duration::from_secs(2),
        "the idle session is left running and logged once",
        || {
            h.tmux_sessions().len() == 1
                && proc_step_count(&h, "s") == 1
                && h.must_sakusen(&["logs", "1"]).matches(line).count() == 1
        },
    );
    if proc_status(&h, 1) != "tmux" {
        errorf!(h, "status = {:?}", proc_status(&h, 1));
    }
}
