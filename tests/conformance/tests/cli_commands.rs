#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;

// Keeps a created task pending, so no agent runs.
const FAR_FUTURE: &str = "2099-01-02T15:04:05Z";
const NO_DAEMON: &str = "daemon not running: failed to connect to daemon: ";

fn plain_dir(h: &H) -> String {
    let dir = format!("{}/plain", h.root);
    h.write_file(&format!("{dir}/.keep"), "");
    dir
}

fn want_fail(h: &H, label: &str, out: &Output, want: &str) {
    if out.code != 1 || !out.stderr.contains(want) {
        errorf!(
            h,
            "{label}: exit {}, want 1 with {want:?}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

fn want_out(h: &H, label: &str, out: &Output, want: &str) {
    if out.code != 0 || !out.stdout.contains(want) {
        errorf!(
            h,
            "{label}: exit {}, want 0 with {want:?}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

fn start_simple(h: &H) {
    h.write_config(&simple_workflow_yaml(h));
    h.start_daemon();
}

fn id_from(output: &str) -> String {
    output
        .split_once('#')
        .map(|(_, rest)| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .unwrap_or_default()
}

fn pending(h: &H, input: &str) -> String {
    id_from(&h.must_sakusen(&["create", "--not-before", FAR_FUTURE, input]))
}

fn pending_in(h: &H, dir: &str, input: &str) -> String {
    let out = h.sakusen_in(dir, &["create", "--not-before", FAR_FUTURE, input]);
    if out.code != 0 {
        fatalf!(h, "create in {dir}: exit {}: {}", out.code, out.stderr);
    }
    id_from(&out.stdout)
}

/// Runs one task to a terminal status in the project at `dir`.
fn finished_in(h: &H, dir: &str) {
    let out = h.sakusen_in(dir, &["create", "--title", "seed", "seed"]);
    if out.code != 0 {
        fatalf!(h, "create in {dir}: exit {}: {}", out.code, out.stderr);
    }
    let id = id_from(&out.stdout);
    let out = h.sakusen_in(dir, &["wait", &id, "--timeout", "40s"]);
    if out.code != 0 {
        fatalf!(h, "wait for task {id}: exit {}: {}", out.code, out.stderr);
    }
}

fn completed_with_file(h: &H, file: &str) {
    h.hook("implementing", &format!("echo work > {file}"));
    h.must_sakusen(&["create", "--title", "do work", "do work"]);
    h.wait_status(1, "completed");
}

fn human_yaml(h: &H) -> String {
    format!(
        "{}      - name: approve\n        human: true\n        prompt: \"Review\"\n",
        simple_workflow_yaml(h)
    )
}

fn tmux_yaml(h: &H) -> String {
    simple_workflow_yaml(h).replacen("mode: headless", "mode: tmux", 1)
}

/// Starts a tmux-mode task whose agent stays in its session.
fn live_tmux_task(h: &H) {
    h.write_config(&tmux_yaml(h));
    h.hook("implementing", "sleep 110");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "live", "live task"]);
    h.eventually(Duration::from_secs(30), "tmux session exists", || {
        h.tmux_sessions().len() == 1
    });
}

fn verify_yaml(h: &H, command: &str) -> String {
    simple_workflow_yaml(h).replacen(
        "base_branch: main\n",
        &format!("base_branch: main\n  verify_command: \"{command}\"\n"),
        1,
    )
}

fn wait_json(h: &H, out: &Output) -> Value {
    match serde_json::from_str(&out.stdout) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode wait output: {e}\nraw: {}", out.stdout),
    }
}

fn json_ids(value: &Value) -> Vec<i64> {
    value
        .as_array()
        .map(|list| list.iter().filter_map(|t| t["id"].as_i64()).collect())
        .unwrap_or_default()
}

fn routines_yaml(h: &H) -> String {
    format!(
        "{}  - name: digest\n    steps:\n      - name: digesting\n        prompt: \"Digest {{{{task.input}}}}\"\nroutines:\n  - name: nightly\n    description: Nightly build\n    cadence: \"0 3 1 1 *\"\n    workflow: simple\n    priority: high\n    input: \"{}\"\n  - name: follow-up\n    after: nightly\n    workflow: simple\n    input: follow\n  - name: wiki\n    workflow: simple\n    input: wiki\n  - name: digest-now\n    workflow: digest\n",
        simple_workflow_yaml(h),
        "x".repeat(80)
    )
}

fn routine_line(output: &str, name: &str) -> String {
    output
        .lines()
        .find(|l| l.split_whitespace().next() == Some(name))
        .unwrap_or("")
        .to_string()
}

fn track_rows(h: &H, args: &[&str]) -> Value {
    let out = h.sakusen(args);
    match serde_json::from_str(&out.stdout) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode {args:?}: {e}\nraw: {}", out.stdout),
    }
}

fn track_show(h: &H, slug: &str) -> Value {
    track_rows(h, &["tracks", "show", slug, "--json"])["track"].clone()
}

fn track_context(h: &H, slug: &str) -> String {
    track_show(h, slug)["context"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn project_id(h: &H, path: &str) -> String {
    h.must_sakusen(&["projects"])
        .lines()
        .find(|l| l.split_whitespace().nth(2) == Some(path))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or("")
        .to_string()
}

#[test]
fn TestCLICmd_RetryMerge_RerunsOnlyFinalization() {
    let h = H::new();
    let marker = format!("{}/verify-ok", h.root);
    h.write_config(&verify_yaml(&h, &format!("test -f {marker}")));
    h.hook("implementing", "echo work > merged.txt");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "merge me", "merge me"]);
    h.wait_status(1, "merge-failed");

    h.write_file(&marker, "");
    let out = h.sakusen(&["retry-merge", "1"]);
    want_out(&h, "retry-merge", &out, "Task #1 retrying merge");
    h.wait_status(1, "completed");
    h.assert_merged(1);
    let steps = h.stub_calls("step").len();
    if steps != 1 {
        errorf!(h, "step spawned {steps} times, want 1");
    }
}

#[test]
fn TestCLICmd_RetryMerge_ReportsFailure() {
    let h = H::new();
    start_simple(&h);
    let id = pending(&h, "not failed");
    let out = h.sakusen(&["retry-merge", &id]);
    want_fail(
        &h,
        "pending task",
        &out,
        &format!("retry merge of task {id}: "),
    );
    let out = h.sakusen(&["retry-merge", "999"]);
    want_fail(&h, "unknown task", &out, "retry merge of task 999: ");
}

#[test]
fn TestCLICmd_Revert_UndoesTaskCommits() {
    let h = H::new();
    start_simple(&h);
    completed_with_file(&h, "reverted.txt");
    h.must_git(&["show", "main:reverted.txt"]);

    let out = h.sakusen(&["revert", "1"]);
    want_out(&h, "revert", &out, "Task #1 reverted");
    if h.git(&["show", "main:reverted.txt"]).code == 0 {
        errorf!(h, "reverted.txt is still on main");
    }
}

#[test]
fn TestCLICmd_Revert_ReportsFailure() {
    let h = H::new();
    start_simple(&h);
    let id = pending(&h, "not done");
    let out = h.sakusen(&["revert", &id]);
    want_fail(&h, "pending task", &out, &format!("revert task {id}: "));
    let out = h.sakusen(&["revert", "999"]);
    want_fail(&h, "unknown task", &out, "revert task 999: ");
}

#[test]
fn TestCLICmd_Continue_ResumesPausedTask() {
    let h = H::new();
    h.write_config(&human_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "gate", "gate"]);
    h.wait_status(1, "awaiting-approval");

    let out = h.sakusen(&["continue", "1"]);
    want_out(&h, "continue", &out, "Continue session started for task #1");
    h.wait_status(1, "completed");
}

#[test]
fn TestCLICmd_Continue_WithWorkflowAndPrompt() {
    let h = H::new();
    h.write_config(&format!(
        "{}  - name: second\n    steps:\n      - name: followup\n        prompt: \"Second: {{{{task.input}}}}\"\n",
        simple_workflow_yaml(&h)
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "first", "original input"]);
    h.wait_status(1, "completed");

    let out = h.sakusen(&[
        "continue",
        "1",
        "--workflow",
        "second",
        "--prompt",
        "follow up input",
    ]);
    want_out(
        &h,
        "--workflow",
        &out,
        "Task #1 continuing with workflow \"second\"",
    );
    h.eventually(
        Duration::from_secs(45),
        "task finishes second workflow",
        || {
            let task = h.task(1);
            task["workflow"] == "second" && task["status"] == "completed"
        },
    );
    let prompt = h.captured_prompt(1, "followup");
    if !prompt.contains("Second: follow up input") {
        errorf!(h, "follow-up prompt = {prompt:?}");
    }
}

#[test]
fn TestCLICmd_Continue_ShortWorkflowFlagKeepsInput() {
    let h = H::new();
    h.write_config(&format!(
        "{}  - name: second\n    steps:\n      - name: followup\n        prompt: \"Second: {{{{task.input}}}}\"\n",
        simple_workflow_yaml(&h)
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "first", "original input"]);
    h.wait_status(1, "completed");

    let out = h.sakusen(&["continue", "1", "-w", "second"]);
    want_out(
        &h,
        "-w",
        &out,
        "Task #1 continuing with workflow \"second\"",
    );
    h.eventually(
        Duration::from_secs(45),
        "task finishes second workflow",
        || {
            let task = h.task(1);
            task["workflow"] == "second" && task["status"] == "completed"
        },
    );
    let prompt = h.captured_prompt(1, "followup");
    if !prompt.contains("Second: original input") {
        errorf!(h, "follow-up prompt = {prompt:?}");
    }
}

#[test]
fn TestCLICmd_Continue_ReportsFailure() {
    let h = H::new();
    start_simple(&h);
    let id = pending(&h, "not paused");
    let out = h.sakusen(&["continue", &id]);
    want_fail(&h, "pending task", &out, &format!("continue task {id}: "));
    let out = h.sakusen(&["continue", "999"]);
    want_fail(&h, "unknown task", &out, "continue task 999: ");
}

#[test]
fn TestCLICmd_Logs_SnapshotAndTail() {
    let h = H::new();
    start_simple(&h);
    completed_with_file(&h, "logged.txt");

    let all = h.sakusen(&["logs", "1"]);
    let lines: Vec<&str> = all.stdout.trim_end_matches('\n').split('\n').collect();
    if all.code != 0 || all.stdout.trim().is_empty() || lines.len() < 2 {
        fatalf!(h, "logs: exit {}, stdout {:?}", all.code, all.stdout);
    }
    if all.stdout.contains("No logs available") {
        errorf!(h, "completed task reported no logs");
    }
    let zero = h.sakusen(&["logs", "1", "--tail", "0"]);
    if zero.stdout != all.stdout {
        errorf!(
            h,
            "--tail 0 = {:?}, want every line {:?}",
            zero.stdout,
            all.stdout
        );
    }
    let last = *lines.last().unwrap_or(&"");
    for args in [["logs", "1", "--tail", "1"], ["logs", "1", "-n", "1"]] {
        let out = h.sakusen(&args);
        if out.code != 0 || out.stdout.trim_end_matches('\n') != last {
            errorf!(
                h,
                "{args:?}: exit {}, stdout {:?}, want {last:?}",
                out.code,
                out.stdout
            );
        }
    }
}

#[test]
fn TestCLICmd_Logs_EmptyAndInvalid() {
    let h = H::new();
    start_simple(&h);
    let out = h.sakusen(&["logs", "999"]);
    want_out(&h, "unknown task", &out, "No logs available");
    let id = pending(&h, "no log yet");
    let out = h.sakusen(&["logs", &id]);
    want_out(&h, "pending task", &out, "No logs available");
    let out = h.sakusen(&["logs", &id, "--tail=-1"]);
    want_fail(&h, "negative tail", &out, "tail must be >= 0");
    let out = h.sakusen(&["logs", &id, "implementing"]);
    if out.code == 0 {
        errorf!(h, "logs accepted a step argument: {}", out.stdout);
    }
}

#[test]
fn TestCLICmd_StepContext_FlagValidation() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let out = h.sakusen(&["step-context", "1"]);
    want_fail(
        &h,
        "neither",
        &out,
        "either --step <name> or --all is required",
    );
    let out = h.sakusen(&["step-context", "1", "--step", "a", "--all"]);
    want_fail(&h, "both", &out, "--step and --all are mutually exclusive");
}

#[test]
fn TestCLICmd_StepContext_StepWritesRawBytes() {
    let h = H::new();
    start_simple(&h);
    h.respond("implementing", "raw bytes  no newline");
    h.must_sakusen(&["create", "--title", "ctx", "ctx"]);
    h.wait_status(1, "completed");
    let out = h.sakusen(&["step-context", "1", "--step", "implementing"]);
    if out.code != 0 || out.stdout != "raw bytes  no newline" {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestCLICmd_StepContext_StepKeepsTrailingNewline() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let started = format!("{}/step-started", h.root);
    let release = format!("{}/step-release", h.root);
    h.hook(
        "implementing",
        &format!(
            "touch {started}\nfor _ in $(seq 1 800); do [ -f {release} ] && break; sleep 0.05; done"
        ),
    );
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "ctx", "ctx"]);
    h.eventually(Duration::from_secs(30), "step started", || {
        std::path::Path::new(&started).exists()
    });
    let (text, is_err) = h.mcp().must_call(
        "update_step_context",
        json!({"task_id": 1, "step_name": "implementing", "context": "kept newline\n"}),
    );
    if is_err {
        fatalf!(h, "update_step_context: {text}");
    }
    h.write_file(&release, "");
    h.wait_status(1, "completed");
    let out = h.sakusen(&["step-context", "1", "--step", "implementing"]);
    if out.code != 0 || out.stdout != "kept newline\n" {
        errorf!(
            h,
            "exit {}, stdout {:?}, stderr {:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestCLICmd_StepContext_AllIsCompactJSON() {
    let h = H::new();
    start_simple(&h);
    h.respond("implementing", "saved");
    h.must_sakusen(&["create", "--title", "ctx", "ctx"]);
    h.wait_status(1, "completed");
    let out = h.sakusen(&["step-context", "1", "--all"]);
    if out.code != 0 || out.stdout != "{\"implementing\":\"saved\"}\n" {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }

    let id = pending(&h, "nothing saved");
    let out = h.sakusen(&["step-context", &id, "--all"]);
    if out.code != 0 || out.stdout != "{}\n" {
        errorf!(h, "no contexts: exit {}, stdout {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestCLICmd_StepContext_UnknownStepAndTask() {
    let h = H::new();
    h.write_config(&format!(
        "{}      - name: another\n        prompt: \"More\"\n",
        simple_workflow_yaml(&h)
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "ctx", "ctx"]);
    h.wait_status(1, "completed");
    let out = h.sakusen(&["step-context", "1", "--step", "nope"]);
    want_fail(
        &h,
        "unknown step",
        &out,
        "step \"nope\" not found; available steps: another, implementing",
    );
    let id = pending(&h, "nothing saved");
    let out = h.sakusen(&["step-context", &id, "--step", "nope"]);
    want_fail(
        &h,
        "no steps",
        &out,
        "step \"nope\" not found; available steps: (none)",
    );
    let out = h.sakusen(&["step-context", "999", "--all"]);
    want_fail(&h, "unknown task", &out, "task #999 not found: ");
}

#[test]
fn TestCLICmd_Cleanup_Messages() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h).replacen("workflows:\n", "retry: {max_attempts: 0}\nworkflows:\n", 1));
    h.hook("implementing", "exit 1");
    h.start_daemon();
    let out = h.sakusen(&["cleanup"]);
    if out.code != 0 || out.stdout.trim() != "Nothing to clean up" {
        errorf!(h, "no tasks: exit {}, stdout {:?}", out.code, out.stdout);
    }
    let out = h.sakusen(&["cleanup", "0"]);
    if out.code != 0 || out.stdout.trim() != "Nothing to clean up" {
        errorf!(h, "cleanup 0: exit {}, stdout {:?}", out.code, out.stdout);
    }

    for title in ["one", "two", "three"] {
        h.must_sakusen(&["create", "--title", title, title]);
    }
    for id in 1..=3 {
        h.wait_status(id, "failed");
    }
    let out = h.sakusen(&["cleanup", "1"]);
    want_out(&h, "with id", &out, "Cleaned up task #1");
    let Ok(all) = Regex::new(r"^Cleaned up \d+ task\(s\)\n$") else {
        fatalf!(h, "bad cleanup pattern");
    };
    for args in [vec!["cleanup"], vec!["cleanup", "0"]] {
        let out = h.sakusen(&args);
        if out.code != 0 || !all.is_match(&out.stdout) {
            errorf!(h, "{args:?}: exit {}, stdout {:?}", out.code, out.stdout);
        }
    }
}

#[test]
fn TestCLICmd_Cleanup_Failures() {
    let h = H::new();
    start_simple(&h);
    let out = h.sakusen(&["cleanup", "--", "-1"]);
    want_fail(&h, "negative id", &out, "task id must be >= 0");
    let out = h.sakusen(&["cleanup", "999"]);
    want_fail(&h, "unknown task", &out, "cleanup: ");
}

#[test]
fn TestCLICmd_DetachAndAttachBranch() {
    let h = H::new();
    h.write_config(&human_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "keep", "keep"]);
    h.wait_status(1, "awaiting-approval");
    let task = h.task(1);
    let (Some(worktree), Some(branch)) = (task["worktree_path"].as_str(), task["branch"].as_str())
    else {
        fatalf!(h, "task has no worktree or branch: {task}");
    };

    let out = h.sakusen(&["detach", "1"]);
    want_out(&h, "detach", &out, "Branch detached from task #1 worktree");
    if h.git_in(worktree, &["symbolic-ref", "-q", "HEAD"]).code == 0 {
        errorf!(h, "worktree HEAD is still on a branch after detach");
    }

    let out = h.sakusen(&["attach-branch", "1"]);
    want_out(
        &h,
        "attach-branch",
        &out,
        "Branch reattached to task #1 worktree",
    );
    let head = h.must_git_in(worktree, &["symbolic-ref", "--short", "HEAD"]);
    if head.trim() != branch {
        errorf!(h, "HEAD = {head:?}, want {branch:?}");
    }
}

#[test]
fn TestCLICmd_DetachAndAttachBranch_ReportFailure() {
    let h = H::new();
    start_simple(&h);
    let out = h.sakusen(&["detach", "999"]);
    want_fail(&h, "detach", &out, "detach task 999: ");
    let out = h.sakusen(&["attach-branch", "999"]);
    want_fail(&h, "attach-branch", &out, "attach branch on task 999: ");
}

#[test]
fn TestCLICmd_Attach_TmuxMissing() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let empty = format!("{}/empty-bin", h.root);
    h.write_file(&format!("{empty}/.keep"), "");
    let out = h.sakusen_env([("PATH", empty.as_str())], &["attach", "1"]);
    want_fail(&h, "no tmux", &out, "tmux is not installed or not in PATH");
}

#[test]
fn TestCLICmd_Attach_NoSession() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let out = h.sakusen(&["attach", "7"]);
    want_fail(&h, "daemon down", &out, "no tmux session found for task #7");
    h.start_daemon();
    let id = pending(&h, "no session");
    let out = h.sakusen(&["attach", &id]);
    want_fail(
        &h,
        "pending task",
        &out,
        &format!("no tmux session found for task #{id}"),
    );
    let out = h.sakusen(&["attach", "999"]);
    want_fail(
        &h,
        "unknown task",
        &out,
        "no tmux session found for task #999",
    );
}

#[test]
fn TestCLICmd_Attach_UsesTaskProjectOutsideTmux() {
    let h = H::new();
    live_tmux_task(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    let out = h.sakusen_in(&other, &["attach", "1"]);
    // Without a terminal tmux refuses the attach, which proves the session was found.
    if out.code == 0 || !out.stderr.contains("not a terminal") {
        errorf!(h, "exit {}, stderr {:?}", out.code, out.stderr);
    }
    if out.stderr.contains("no tmux session found") {
        errorf!(
            h,
            "session not found through the task's project: {}",
            out.stderr
        );
    }
}

#[test]
fn TestCLICmd_Attach_InsideTmuxReportsSwitchFailure() {
    let h = H::new();
    live_tmux_task(&h);
    let out = h.sakusen_env([("TMUX", "/tmp/conf-absent,1,0")], &["attach", "1"]);
    want_fail(
        &h,
        "switch-client",
        &out,
        "failed to switch to tmux session for task #1: ",
    );
}

#[test]
fn TestCLICmd_Attach_PrintsNoReconnectDiagnostic() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let down = h.sakusen(&["attach", "999"]);
    if down.stderr.contains("attempting one reconnect") {
        errorf!(h, "daemon down: spurious diagnostic: {}", down.stderr);
    }
    h.start_daemon();
    let up = h.sakusen(&["attach", "999"]);
    if up.stderr.contains("attempting one reconnect") {
        errorf!(h, "daemon up: spurious diagnostic: {}", up.stderr);
    }
}

#[test]
fn TestCLICmd_DependsOn_ArgumentValidation() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    for verb in ["add", "rm"] {
        let out = h.sakusen(&["depends-on", verb, "abc", "1"]);
        want_fail(&h, "bad task", &out, "invalid task ID: abc");
        let out = h.sakusen(&["depends-on", verb, "1", "xyz"]);
        want_fail(&h, "bad blocker", &out, "invalid blocked-by ID: xyz");
        let out = h.sakusen(&["depends-on", verb, "2", "2"]);
        want_fail(&h, "self", &out, "a task cannot depend on itself");
    }
    h.start_daemon();
    let out = h.sakusen(&["depends-on", "add", "0", "1"]);
    want_fail(&h, "zero task", &out, "task id is required");
    let out = h.sakusen(&["depends-on", "add", "1", "0"]);
    want_fail(&h, "zero blocker", &out, "blocked-by id is required");
}

#[test]
fn TestCLICmd_DependsOn_AddListRemove() {
    let h = H::new();
    start_simple(&h);
    let a = pending(&h, "blocker");
    let b = pending(&h, "blocked");

    let out = h.sakusen(&["depends-on", "add", &b, &a]);
    want_out(&h, "add", &out, &format!("Task #{b} now blocked by #{a}"));
    let out = h.sakusen(&["depends-on", "list", &b]);
    if out.code != 0 || out.stdout.trim() != a {
        errorf!(
            h,
            "list: exit {}, stdout {:?}, want {a:?}",
            out.code,
            out.stdout
        );
    }
    let out = h.sakusen(&["depends-on", "rm", &b, &a]);
    want_out(
        &h,
        "rm",
        &out,
        &format!("Task #{b} no longer blocked by #{a}"),
    );
    let out = h.sakusen(&["depends-on", "list", &b]);
    want_out(
        &h,
        "empty list",
        &out,
        &format!("Task #{b} has no dependencies"),
    );

    let out = h.sakusen(&["depends-on", "add", &b, "999"]);
    want_fail(
        &h,
        "missing blocker",
        &out,
        &format!("update dependency for task {b}: "),
    );
    let out = h.sakusen(&["depends-on", "list", "999"]);
    want_fail(&h, "missing task", &out, "failed to get task: ");
}

#[test]
fn TestCLICmd_Wait_Validation() {
    let h = H::new();
    let plain = plain_dir(&h);
    let out = h.sakusen_in(&plain, &["wait", "abc"]);
    want_fail(&h, "not a number", &out, "invalid task ID: abc");
    let out = h.sakusen_in(&plain, &["wait", "0"]);
    want_fail(&h, "zero", &out, "invalid task ID: 0");
    let out = h.sakusen_in(&plain, &["wait", "--", "-3"]);
    want_fail(&h, "negative", &out, "invalid task ID: -3");
    let out = h.sakusen_in(&plain, &["wait", "1", "--status", "bogus"]);
    want_fail(
        &h,
        "bad status",
        &out,
        "unknown status \"bogus\" (valid: pending, init, running, awaiting-approval, awaiting-children, tmux, finalizing, summarizing, summarizing_step, merge-blocked, resolving-conflicts, completed, failed, merge-failed)",
    );
    let out = h.sakusen_in(&plain, &["wait", "1", "--timeout=-1s"]);
    want_fail(
        &h,
        "negative timeout",
        &out,
        "--timeout must not be negative",
    );
}

#[test]
fn TestCLICmd_Wait_MatchedFromAnyDirectory() {
    let h = H::new();
    start_simple(&h);
    h.must_sakusen(&["create", "--title", "done", "done"]);
    h.wait_status(1, "completed");
    let pending_id = pending(&h, "still waiting");
    let pending_num: i64 = pending_id.parse().unwrap_or(0);

    let plain = plain_dir(&h);
    let out = h.sakusen_in(&plain, &["wait", &pending_id, "1", "1", "--timeout", "30s"]);
    if out.code != 0 {
        fatalf!(h, "exit {}: {}", out.code, out.stderr);
    }
    if !out.stdout.contains("\n  \"matched\"") {
        errorf!(h, "output is not two-space indented: {}", out.stdout);
    }
    let v = wait_json(&h, &out);
    if json_ids(&v["matched"]) != [1] {
        errorf!(h, "matched = {}", v["matched"]);
    }
    if json_ids(&v["tasks"]) != [pending_num, 1] {
        errorf!(
            h,
            "tasks = {}, want input order with the repeat counted once",
            v["tasks"]
        );
    }
    if v["timed_out"] != false {
        errorf!(h, "timed_out = {}", v["timed_out"]);
    }
}

#[test]
fn TestCLICmd_Wait_TimeoutExitsTwo() {
    let h = H::new();
    start_simple(&h);
    let id = pending(&h, "stays pending");
    let out = h.sakusen(&["wait", &id, "--timeout", "200ms"]);
    if out.code != 2 {
        fatalf!(h, "exit {}, want 2\nstderr: {}", out.code, out.stderr);
    }
    let v = wait_json(&h, &out);
    if v["matched"] != json!([]) || v["timed_out"] != true {
        errorf!(
            h,
            "matched = {}, timed_out = {}",
            v["matched"],
            v["timed_out"]
        );
    }
    if json_ids(&v["tasks"]).len() != 1 {
        errorf!(h, "tasks = {}", v["tasks"]);
    }
}

#[test]
fn TestCLICmd_Wait_RepeatableStatusTrimmed() {
    let h = H::new();
    start_simple(&h);
    let id = pending(&h, "stays pending");
    let out = h.sakusen(&[
        "wait",
        &id,
        "--status",
        " pending ",
        "--status",
        "pending",
        "--status",
        "failed",
        "--timeout",
        "30s",
    ]);
    if out.code != 0 {
        fatalf!(h, "exit {}: {}", out.code, out.stderr);
    }
    let v = wait_json(&h, &out);
    if v["matched"].as_array().map(Vec::len) != Some(1) || v["timed_out"] != false {
        errorf!(h, "got {v}");
    }
}

#[test]
fn TestCLICmd_Wait_UnknownTaskFailsImmediately() {
    let h = H::new();
    start_simple(&h);
    let out = h.sakusen(&["wait", "999", "--timeout", "30s"]);
    want_fail(&h, "unknown task", &out, "wait: get task #999: ");
}

#[test]
fn TestCLICmd_Wait_WakesOnStatusChange() {
    let h = H::new();
    h.write_config(&human_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "gate", "gate"]);
    h.wait_status(1, "awaiting-approval");

    let out = std::thread::scope(|s| {
        let waiter = s.spawn(|| h.sakusen(&["wait", "1", "--timeout", "40s"]));
        h.must_sakusen(&["continue", "1"]);
        waiter.join()
    });
    let Ok(out) = out else {
        fatalf!(h, "waiter thread panicked");
    };
    if out.code != 0 {
        fatalf!(h, "exit {}: {}", out.code, out.stderr);
    }
    let v = wait_json(&h, &out);
    if v["matched"][0]["status"] != "completed" {
        errorf!(h, "matched = {}", v["matched"]);
    }
}

#[test]
fn TestCLICmd_PublishItems_TargetErrors() {
    let h = H::new();
    start_simple(&h);
    let items = format!("{}/items.json", h.root);
    h.write_file(&items, "[]");
    let check = |label: &str, env: &[(&str, &str)], extra: &[&str], want: &str| {
        let mut args = vec!["publish-items", "--file", items.as_str()];
        args.extend(extra);
        let out = h.sakusen_env(env.iter().copied(), &args);
        want_fail(&h, label, &out, want);
    };
    let no_step = "--step is required (SAKUSEN_STEP not set)";
    check(
        "negative task",
        &[],
        &["--task=-1"],
        "--task must be a positive integer",
    );
    check(
        "no task",
        &[],
        &[],
        "--task is required (SAKUSEN_TASK_ID not set)",
    );
    let bad_env = [("SAKUSEN_TASK_ID", "abc")];
    check(
        "bad env task",
        &bad_env,
        &[],
        "invalid SAKUSEN_TASK_ID=\"abc\"",
    );
    let zero_env = [("SAKUSEN_TASK_ID", "0")];
    check(
        "zero env task",
        &zero_env,
        &[],
        "invalid SAKUSEN_TASK_ID=\"0\"",
    );
    check("no step", &[], &["--task", "1"], no_step);
    let blank_env = [("SAKUSEN_STEP", "  ")];
    check(
        "blank step",
        &blank_env,
        &["--task", "1", "--step", "  "],
        no_step,
    );
}

#[test]
fn TestCLICmd_PublishItems_InputErrors() {
    let h = H::new();
    start_simple(&h);
    let target = ["publish-items", "--task", "1", "--step", "s"];
    let cases = [
        (
            "object",
            "{\"input\":\"x\"}",
            "items must be a JSON array of objects",
        ),
        ("empty", "   ", "items must be a JSON array of objects"),
        ("malformed", "[{", "invalid items JSON: "),
    ];
    for (label, stdin, want) in cases {
        let out = h.sakusen_stdin(stdin, &target);
        want_fail(&h, label, &out, want);
    }
    let mut empty_file = target.to_vec();
    empty_file.extend(["--file", ""]);
    let out = h.sakusen_stdin("not json", &empty_file);
    want_fail(
        &h,
        "empty --file reads stdin",
        &out,
        "items must be a JSON array of objects",
    );

    let mut dash = target.to_vec();
    dash.extend(["-f", "-"]);
    let out = h.sakusen_stdin("not json", &dash);
    want_fail(
        &h,
        "-f - reads stdin",
        &out,
        "items must be a JSON array of objects",
    );

    let missing = format!("{}/absent.json", h.root);
    let mut absent = target.to_vec();
    absent.extend(["--file", missing.as_str()]);
    let out = h.sakusen(&absent);
    want_fail(&h, "missing file", &out, "no such file or directory");

    let out = h.sakusen(&["publish-items", "extra", "--task", "1", "--step", "s"]);
    if out.code == 0 {
        errorf!(h, "publish-items accepted a positional argument");
    }
}

#[test]
fn TestCLICmd_PublishItems_SuccessFromStep() {
    let h = H::new();
    h.write_config(&format!(
        "{}  - name: parent\n    steps:\n      - {{name: inventory, prompt: \"Publish\"}}\n      - name: units\n        fanout: {{from: inventory, workflow: child}}\n  - name: child\n    steps:\n      - {{name: child-work, prompt: \"Unit\"}}\n",
        simple_workflow_yaml(&h)
    ));
    let output = format!("{}/publish-out", h.root);
    h.hook(
        "inventory",
        &format!(
            "cd \"$SAKUSEN_PROJECT_PATH\"\nprintf '  %s' '[{{\"slug\":\"alpha\",\"input\":\"a\"}},{{\"slug\":\"beta\",\"input\":\"b\"}}]' | \"$CONF_BIN\" publish-items --step ' inventory ' > {output}\n"
        ),
    );
    h.start_daemon();
    h.must_sakusen(&["create", "--workflow", "parent", "--title", "fan", "fan"]);
    let want = "published 2 items for step \"inventory\" of task #1: alpha, beta\n";
    h.eventually(Duration::from_secs(30), "publish output written", || {
        std::fs::read_to_string(&output).is_ok_and(|s| !s.is_empty())
    });
    let got = std::fs::read_to_string(&output).unwrap_or_default();
    if got != want {
        errorf!(h, "publish output = {got:?}, want {want:?}");
    }
}

#[test]
fn TestCLICmd_Routines_ListEmptyAndArgs() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let out = h.sakusen(&["routines"]);
    want_fail(&h, "daemon down", &out, NO_DAEMON);
    h.start_daemon();
    let want = "No routines. Add them under the top-level routines: section of .sakusen.yml.";
    want_out(&h, "bare", &h.sakusen(&["routines"]), want);
    want_out(&h, "list", &h.sakusen(&["routines", "list"]), want);
    want_out(
        &h,
        "bare ignores args",
        &h.sakusen(&["routines", "extra"]),
        want,
    );
    if h.sakusen(&["routines", "list", "extra"]).code == 0 {
        errorf!(h, "routines list accepted a positional argument");
    }
}

#[test]
fn TestCLICmd_Routines_Table() {
    let h = H::new();
    h.write_config(&routines_yaml(&h));
    h.start_daemon();
    let out = h.must_sakusen(&["routines", "list"]);
    let lines: Vec<&str> = out.lines().collect();
    if lines.len() < 2 {
        fatalf!(h, "table too short: {out}");
    }
    let header: Vec<&str> = lines[0].split_whitespace().collect();
    if header
        != [
            "NAME", "CADENCE", "WORKFLOW", "NEXT", "FIRE", "LAST", "FIRE", "STATUS",
        ]
    {
        errorf!(h, "header = {:?}", lines[0]);
    }
    if !lines[1].contains("---") || lines[1].chars().any(|c| c != '-' && c != ' ') {
        errorf!(h, "no dashes row: {:?}", lines[1]);
    }
    let Ok(time) = Regex::new(r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}") else {
        fatalf!(h, "bad time pattern");
    };
    let nightly = routine_line(&out, "nightly");
    if !nightly.contains("0 3 1 1 *")
        || !time.is_match(&nightly)
        || !nightly.trim_end().ends_with("active")
    {
        errorf!(h, "nightly row = {nightly:?}");
    }
    let follow = routine_line(&out, "follow-up");
    if !follow.contains("after nightly") || !follow.trim_end().ends_with("active") {
        errorf!(h, "follow-up row = {follow:?}");
    }
    let wiki = routine_line(&out, "wiki");
    let cols: Vec<&str> = wiki.split_whitespace().collect();
    if cols != ["wiki", "-", "simple", "-", "-", "on-demand"] {
        errorf!(h, "wiki row = {wiki:?}");
    }
}

#[test]
fn TestCLICmd_Routines_ShowFields() {
    let h = H::new();
    h.write_config(&routines_yaml(&h));
    h.start_daemon();
    let out = h.must_sakusen(&["routines", "show", "nightly"]);
    let labels = [
        "Name:",
        "Description:",
        "Workflow:",
        "Cadence:",
        "Input:",
        "Requires input:",
        "Priority:",
        "Status:",
        "Next fire:",
        "Last fire:",
    ];
    let mut at = 0;
    for label in labels {
        match out[at..].find(label) {
            Some(pos) => at += pos + label.len(),
            None => errorf!(h, "label {label:?} missing or out of order:\n{out}"),
        }
    }
    for want in ["Nightly build", "0 3 1 1 *", "no", "high", "active"] {
        if !out.contains(want) {
            errorf!(h, "show is missing {want:?}:\n{out}");
        }
    }
    if out.contains(&"x".repeat(61)) || !out.contains(&"x".repeat(50)) {
        errorf!(h, "input not truncated to 60 bytes:\n{out}");
    }

    let after = h.must_sakusen(&["routines", "show", "follow-up"]);
    if !after.contains("After:") || after.contains("Cadence:") || after.contains("Description:") {
        errorf!(h, "after routine:\n{after}");
    }
    let wiki = h.must_sakusen(&["routines", "show", "wiki"]);
    if !wiki.contains("(project default)") {
        errorf!(h, "empty priority:\n{wiki}");
    }
    let digest = h.must_sakusen(&["routines", "show", "digest-now"]);
    let Ok(requires) = Regex::new(r"Requires input:\s+yes") else {
        fatalf!(h, "bad requires pattern");
    };
    if !requires.is_match(&digest) || digest.contains("Input:  ") {
        errorf!(h, "digest routine:\n{digest}");
    }
    if h.sakusen(&["routines", "show", "absent"]).code == 0 {
        errorf!(h, "unknown routine succeeded");
    }
}

#[test]
fn TestCLICmd_Routines_PauseResume() {
    let h = H::new();
    h.write_config(&routines_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["routines", "list"]);
    let out = h.sakusen(&["routines", "pause", "nightly"]);
    want_out(&h, "pause", &out, "Routine nightly is now paused");
    let list = h.must_sakusen(&["routines"]);
    if !routine_line(&list, "nightly")
        .trim_end()
        .ends_with("paused")
    {
        errorf!(h, "list after pause:\n{list}");
    }
    let out = h.sakusen(&["routines", "resume", "nightly"]);
    want_out(&h, "resume", &out, "Routine nightly is now active");
    if h.sakusen(&["routines", "pause", "absent"]).code == 0 {
        errorf!(h, "unknown routine paused");
    }
}

#[test]
fn TestCLICmd_Routines_Runs() {
    let h = H::new();
    h.write_config(&routines_yaml(&h));
    h.start_daemon();
    let out = h.sakusen(&["routines", "runs", "wiki"]);
    want_out(&h, "no runs", &out, "No runs yet for this routine.");
    let ran = h.must_sakusen(&["routines", "run", "wiki"]);
    let id = id_from(&ran);
    h.wait_status(&id, "completed");
    let out = h.must_sakusen(&["routines", "runs", "wiki"]);
    if out.contains("No runs yet")
        || !out
            .lines()
            .any(|l| l.split_whitespace().next() == Some(format!("#{id}").as_str()))
    {
        errorf!(h, "runs table has no row for task {id}:\n{out}");
    }
    if h.sakusen(&["routines", "runs", "absent"]).code == 0 {
        errorf!(h, "unknown routine listed runs");
    }
}

#[test]
fn TestCLICmd_Routines_RunNow() {
    let h = H::new();
    h.write_config(&routines_yaml(&h));
    h.start_daemon();
    let before = h.must_sakusen(&["routines", "show", "nightly"]);
    let fire = |text: &str| {
        text.lines()
            .find(|l| l.starts_with("Next fire:"))
            .unwrap_or("")
            .to_string()
    };
    let out = h.must_sakusen(&["routines", "run", "nightly", "override"]);
    let Ok(ran) = Regex::new(r"^Ran routine nightly → task #(\d+) \(.+\)\n$") else {
        fatalf!(h, "bad run pattern");
    };
    let Some(caps) = ran.captures(&out) else {
        fatalf!(h, "run output = {out:?}");
    };
    let id = caps[1].to_string();
    h.wait_status(&id, "completed");
    let after = h.must_sakusen(&["routines", "show", "nightly"]);
    if fire(&before) != fire(&after) || fire(&after).is_empty() {
        errorf!(
            h,
            "run advanced the schedule: {} -> {}",
            fire(&before),
            fire(&after)
        );
    }
    let task = h.task(&id);
    if task["input"] != "override" {
        errorf!(h, "input = {}", task["input"]);
    }

    let missing = h.sakusen(&["routines", "run", "digest-now"]);
    if missing.code == 0 {
        errorf!(h, "required input was not enforced: {}", missing.stdout);
    }
    let out = h.must_sakusen(&["routines", "run", "digest-now", "topic"]);
    let id = id_from(&out);
    h.wait_status(&id, "completed");
    let prompt = h.captured_prompt(&id, "digesting");
    if !prompt.contains("Digest topic") {
        errorf!(h, "prompt = {prompt:?}");
    }
    if h.sakusen(&["routines", "run", "absent"]).code == 0 {
        errorf!(h, "unknown routine ran");
    }
}

#[test]
fn TestCLICmd_Tracks_CreateFlags() {
    let h = H::new();
    start_simple(&h);
    let out = h.sakusen(&[
        "tracks",
        "create",
        "Sprint 12",
        "--global",
        "-c",
        "seed",
        "--description",
        "desc",
    ]);
    if out.code != 0 || out.stdout.trim() != "Created track #1 (sprint-12)" {
        errorf!(
            h,
            "create: exit {}, stdout {:?}, stderr {:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    let out = h.sakusen(&[
        "tracks",
        "create",
        "Child",
        "--parent",
        "sprint-12",
        "-w",
        "simple",
    ]);
    want_out(&h, "child", &out, "Created track #2 (child)");

    let root = track_show(&h, "sprint-12");
    if root["global"] != true || root["context"] != "seed" || root["description"] != "desc" {
        errorf!(h, "root track = {root}");
    }
    let child = track_show(&h, "child");
    if child["workflow"] != "simple" || child["parent_id"] != 1 {
        errorf!(h, "child track = {child}");
    }
    let out = h.sakusen(&["tracks", "create", "Orphan", "--parent", "missing"]);
    want_fail(&h, "unknown parent", &out, "failed to create track: ");
    if h.sakusen(&["tracks", "create"]).code == 0 {
        errorf!(h, "tracks create accepted no name");
    }
}

#[test]
fn TestCLICmd_Tracks_List() {
    let h = H::new();
    start_simple(&h);
    let out = h.sakusen(&["tracks", "list"]);
    want_out(
        &h,
        "empty",
        &out,
        "No tracks found. Create one with 'sakusen tracks create <name>'.",
    );

    let long = format!("spaced   {}", "d".repeat(60));
    h.must_sakusen(&[
        "tracks",
        "create",
        "Global One",
        "--global",
        "--description",
        &long,
        "-c",
        "12345",
    ]);
    h.must_sakusen(&[
        "tracks",
        "create",
        "Local",
        "--parent",
        "global-one",
        "-w",
        "simple",
    ]);

    let table = h.must_sakusen(&["tracks", "list"]);
    let lines: Vec<&str> = table.lines().collect();
    if lines.len() != 4 {
        fatalf!(h, "table:\n{table}");
    }
    let header: Vec<&str> = lines[0].split_whitespace().collect();
    if header
        != [
            "ID",
            "SLUG",
            "SCOPE",
            "PARENT",
            "WORKFLOW",
            "DESCRIPTION",
            "SIZE",
        ]
    {
        errorf!(h, "header = {:?}", lines[0]);
    }
    if !lines[1].contains("---") {
        errorf!(h, "no dashes row: {:?}", lines[1]);
    }
    let row = |slug: &str| -> Vec<&str> {
        lines[2..]
            .iter()
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .find(|cols| cols.get(1) == Some(&slug))
            .unwrap_or_default()
    };
    let global = row("global-one");
    if global.len() != 8
        || global[..5] != ["1", "global-one", "global", "-", "-"]
        || global[7] != "5"
    {
        errorf!(h, "global row = {global:?}");
    } else {
        let description = global[5..7].join(" ");
        if !description.starts_with("spaced d") || description.len() > 40 {
            errorf!(h, "description column = {description:?}");
        }
    }
    let local = row("local");
    if local != ["2", "local", "project", "global-one", "simple", "-", "0"] {
        errorf!(h, "local row = {local:?}");
    }

    let out = h.must_sakusen(&["tracks", "list", "--json"]);
    if !out.contains("\n  ") {
        errorf!(h, "--json is not indented: {out}");
    }
    for args in [["tracks", "list", "--json"], ["tracks", "list", "-j"]] {
        let rows = track_rows(&h, &args);
        if rows.as_array().map(Vec::len) != Some(2) {
            errorf!(h, "{args:?} = {rows}");
        }
    }
    if h.sakusen(&["tracks", "list", "extra"]).code == 0 {
        errorf!(h, "tracks list accepted a positional argument");
    }
}

#[test]
fn TestCLICmd_Tracks_ShowTimesInLocalZone() {
    let h = H::new();
    start_simple(&h);
    h.must_sakusen(&["tracks", "create", "Zoned"]);
    let out = h.sakusen_env([("TZ", "Asia/Tokyo")], &["tracks", "show", "zoned"]);
    for label in ["Created:", "Updated:"] {
        let pattern =
            format!(r"(?m)^  {label}\s+\d{{4}}-\d{{2}}-\d{{2}}T\d{{2}}:\d{{2}}:\d{{2}}\+09:00$");
        if out.code != 0 || !regex::Regex::new(&pattern).unwrap().is_match(&out.stdout) {
            errorf!(
                h,
                "{label} not in the local zone: exit {}\nstdout: {}\nstderr: {}",
                out.code,
                out.stdout,
                out.stderr
            );
        }
    }
}

#[test]
fn TestCLICmd_Tracks_Show() {
    let h = H::new();
    start_simple(&h);
    h.must_sakusen(&[
        "tracks",
        "create",
        "Root Track",
        "--global",
        "-c",
        "root ctx",
    ]);
    h.must_sakusen(&[
        "tracks",
        "create",
        "Leaf",
        "--parent",
        "root-track",
        "-c",
        "leaf ctx",
        "-w",
        "simple",
        "--description",
        "about leaf",
    ]);
    let out = h.must_sakusen(&["tracks", "show", "leaf"]);
    if !out.starts_with("Track #2") {
        errorf!(h, "first line:\n{out}");
    }
    let labels = [
        "Name:",
        "Slug:",
        "Scope:",
        "Description:",
        "Parent:",
        "Workflow:",
        "Size:",
        "Created:",
        "Updated:",
    ];
    let mut at = 0;
    for label in labels {
        match out[at..].find(&format!("  {label}")) {
            Some(pos) => at += pos + label.len(),
            None => errorf!(h, "label {label:?} missing or out of order:\n{out}"),
        }
    }
    if !out.contains("8 bytes") {
        errorf!(h, "size line:\n{out}");
    }
    let Ok(stamp) = Regex::new(r"Created:\s+\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}") else {
        fatalf!(h, "bad timestamp pattern");
    };
    if !stamp.is_match(&out) {
        errorf!(h, "created is not RFC3339:\n{out}");
    }
    let chain = out.split_once("\n\n").map(|(_, c)| c).unwrap_or("");
    let (root, leaf) = (chain.find("root ctx"), chain.find("leaf ctx"));
    if !matches!((root, leaf), (Some(r), Some(l)) if r < l) {
        errorf!(h, "context chain after blank line:\n{out}");
    }

    let by_id = h.must_sakusen(&["tracks", "show", "2"]);
    if !by_id.starts_with("Track #2") {
        errorf!(h, "show by id:\n{by_id}");
    }
    let json_out = h.must_sakusen(&["tracks", "show", "leaf", "-j"]);
    if !json_out.contains("\n  ") {
        errorf!(h, "-j is not indented: {json_out}");
    }
    if track_show(&h, "leaf")["slug"] != "leaf" {
        errorf!(h, "--json slug");
    }
    h.must_sakusen(&["tracks", "create", "Bare"]);
    let out = h.must_sakusen(&["tracks", "show", "bare"]);
    for absent in ["Description:", "Parent:", "Workflow:", "\n\n"] {
        if out.trim_end().contains(absent) {
            errorf!(h, "bare track shows {absent:?}:\n{out}");
        }
    }
    let out = h.sakusen(&["tracks", "show", "absent"]);
    want_fail(&h, "unknown track", &out, "failed to get track: ");
}

#[test]
fn TestCLICmd_Tracks_SetContext() {
    let h = H::new();
    start_simple(&h);
    h.must_sakusen(&["tracks", "create", "T1"]);
    let out = h.sakusen(&["tracks", "set-context", "t1", "first"]);
    want_out(&h, "replace", &out, "Track t1 context updated (replace)");
    let out = h.sakusen(&["tracks", "set-context", "t1", "second", "--append"]);
    want_out(&h, "append", &out, "Track t1 context updated (append)");
    let got = track_context(&h, "t1");
    if got != "first\n\nsecond" {
        errorf!(h, "appended context = {got:?}");
    }
    h.must_sakusen(&["tracks", "set-context", "t1", "replaced"]);
    if track_context(&h, "t1") != "replaced" {
        errorf!(h, "replace kept old context");
    }

    let out = h.sakusen_stdin("  piped text\n", &["tracks", "set-context", "t1"]);
    want_out(&h, "stdin", &out, "Track t1 context updated (replace)");
    let got = track_context(&h, "t1");
    if !got.contains("  piped text") {
        errorf!(h, "stdin was trimmed: {got:?}");
    }

    h.must_sakusen(&["tracks", "set-context", "t1", ""]);
    if !track_context(&h, "t1").is_empty() {
        errorf!(h, "empty value did not clear");
    }
    let out = h.sakusen(&["tracks", "set-context", "t1", "  ", "--append"]);
    want_fail(
        &h,
        "blank append",
        &out,
        "context is required (provide as argument or via stdin)",
    );
    let out = h.sakusen(&["tracks", "set-context", "absent", "x"]);
    want_fail(&h, "unknown track", &out, "failed to set track context: ");
}

#[test]
fn TestCLICmd_Tracks_SetDescription() {
    let h = H::new();
    start_simple(&h);
    h.must_sakusen(&["tracks", "create", "T1", "--description", "old"]);
    let out = h.sakusen(&["tracks", "set-description", "1", "new"]);
    want_out(&h, "update", &out, "Track 1 description updated");
    if track_show(&h, "t1")["description"] != "new" {
        errorf!(h, "description was not replaced");
    }
    let out = h.sakusen_stdin("from stdin", &["tracks", "set-description", "t1"]);
    want_out(&h, "stdin", &out, "Track t1 description updated");
    if track_show(&h, "t1")["description"] != "from stdin" {
        errorf!(h, "description from stdin was not stored");
    }
    h.must_sakusen(&["tracks", "set-description", "t1", ""]);
    let cleared = track_show(&h, "t1");
    if !cleared["description"].as_str().unwrap_or("").is_empty() {
        errorf!(h, "empty value did not clear: {cleared}");
    }
    let out = h.sakusen(&["tracks", "set-description", "absent", "x"]);
    want_fail(
        &h,
        "unknown track",
        &out,
        "failed to set track description: ",
    );
}

#[test]
fn TestCLICmd_Projects_ListEmptyAndArgs() {
    let h = H::new();
    let plain = plain_dir(&h);
    let out = h.sakusen_in(&plain, &["projects"]);
    want_fail(&h, "daemon down", &out, NO_DAEMON);
    h.start_daemon();
    want_out(
        &h,
        "bare",
        &h.sakusen_in(&plain, &["projects"]),
        "No registered projects.",
    );
    want_out(
        &h,
        "list",
        &h.sakusen_in(&plain, &["projects", "list"]),
        "No registered projects.",
    );
    let out = h.sakusen_in(&plain, &["projects", "extra"]);
    want_fail(
        &h,
        "bare extra",
        &out,
        "unknown command \"extra\" for \"sakusen projects\"",
    );
    let out = h.sakusen_in(&plain, &["projects", "list", "extra"]);
    want_fail(
        &h,
        "list extra",
        &out,
        "unknown command \"extra\" for \"sakusen projects",
    );
}

#[test]
fn TestCLICmd_Projects_Table() {
    let h = H::new();
    start_simple(&h);
    pending(&h, "one");
    pending(&h, "two");
    let plain = plain_dir(&h);
    let out = h.sakusen_in(&plain, &["projects", "list"]);
    if out.code != 0 {
        fatalf!(h, "exit {}: {}", out.code, out.stderr);
    }
    let lines: Vec<&str> = out.stdout.lines().collect();
    if lines.len() != 3 {
        fatalf!(h, "table:\n{}", out.stdout);
    }
    let header: Vec<&str> = lines[0].split_whitespace().collect();
    if header != ["ID", "NAME", "PATH", "EXISTS", "TASKS", "ACTIVE"] {
        errorf!(h, "header = {:?}", lines[0]);
    }
    if !lines[1].contains("---") {
        errorf!(h, "no dashes row: {:?}", lines[1]);
    }
    let row: Vec<&str> = lines[2].split_whitespace().collect();
    if row.len() != 6
        || row[2] != h.project_dir
        || row[3] != "yes"
        || row[4] != "2"
        || row[5] != "2"
    {
        errorf!(h, "row = {:?}", lines[2]);
    }
}

#[test]
fn TestCLICmd_Projects_RemoveConfirmation() {
    let h = H::new();
    h.start_daemon();
    let path = h.add_project(&simple_workflow_yaml(&h));
    finished_in(&h, &path);
    let pid = project_id(&h, &path);
    let name = path.rsplit('/').next().unwrap_or("");
    let prompt = format!(
        "Remove project #{pid} {name} ({path}, 1 task(s))? This deletes its tasks and their history. [y/N] "
    );

    let out = h.sakusen_stdin("n\n", &["projects", "remove", &path]);
    if out.code != 0 || !out.stdout.contains(&prompt) || !out.stdout.contains("Cancelled") {
        errorf!(h, "decline: exit {}, stdout {:?}", out.code, out.stdout);
    }
    if project_id(&h, &path) != pid {
        errorf!(h, "declined removal changed the registry");
    }

    let out = h.sakusen_stdin("YES\n", &["projects", "remove", &path]);
    want_out(
        &h,
        "yes",
        &out,
        &format!("Removed project #{pid} {name} ({path}), 1 task(s) deleted"),
    );
    if !project_id(&h, &path).is_empty() {
        errorf!(h, "project still registered");
    }
}

#[test]
fn TestCLICmd_Projects_RemoveResolution() {
    let h = H::new();
    h.start_daemon();
    let by_id = h.add_project(&simple_workflow_yaml(&h));
    let by_link = h.add_project(&simple_workflow_yaml(&h));
    let deleted = h.add_project(&simple_workflow_yaml(&h));
    for path in [&by_id, &by_link, &deleted] {
        finished_in(&h, path);
    }

    let pid = project_id(&h, &by_id);
    let out = h.sakusen(&["projects", "remove", &pid, "--yes"]);
    want_out(&h, "by id", &out, &format!("Removed project #{pid} "));

    let link = format!("{}/link", h.root);
    if let Err(e) = std::os::unix::fs::symlink(&by_link, &link) {
        fatalf!(h, "symlink: {e}");
    }
    let out = h.sakusen(&["projects", "remove", &link, "-y"]);
    want_out(&h, "symlink", &out, "Removed project #");

    if let Err(e) = std::fs::remove_dir_all(&deleted) {
        fatalf!(h, "remove dir: {e}");
    }
    let out = h.sakusen(&["projects", "remove", &deleted, "--yes"]);
    want_out(&h, "deleted dir", &out, "Removed project #");

    let out = h.sakusen(&["projects", "remove", "424242", "--yes"]);
    want_fail(
        &h,
        "unknown id",
        &out,
        "no registered project with id 424242",
    );
    let absent = format!("{}/nowhere", h.root);
    let out = h.sakusen(&["projects", "remove", &absent, "--yes"]);
    want_fail(
        &h,
        "unknown path",
        &out,
        &format!("no registered project at {absent}"),
    );
    if h.sakusen(&["projects", "remove"]).code == 0 {
        errorf!(h, "remove without an argument succeeded");
    }
}

#[test]
fn TestCLICmd_Projects_RemovePromptMarksMissingAndActive() {
    let h = H::new();
    h.start_daemon();
    let path = h.add_project(&simple_workflow_yaml(&h));
    pending_in(&h, &path, "active");
    if let Err(e) = std::fs::remove_dir_all(&path) {
        fatalf!(h, "remove dir: {e}");
    }
    let out = h.sakusen_stdin("no\n", &["projects", "remove", &path]);
    if out.code != 0
        || !out
            .stdout
            .contains(", 1 task(s), 1 active, directory missing)?")
        || !out.stdout.contains("Cancelled")
    {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestCLICmd_Projects_RemoveMissing_NoneAndArgs() {
    let h = H::new();
    h.start_daemon();
    let out = h.sakusen(&["projects", "remove", "--missing", "extra"]);
    want_fail(
        &h,
        "positional",
        &out,
        "unknown command \"extra\" for \"sakusen projects remove\"",
    );
    let out = h.sakusen(&["projects", "remove", "--missing"]);
    want_out(
        &h,
        "none",
        &out,
        "No registered project has a missing directory.",
    );
}

#[test]
fn TestCLICmd_Projects_RemoveMissing_PromptAndYes() {
    let h = H::new();
    h.start_daemon();
    let gone = h.add_project(&simple_workflow_yaml(&h));
    finished_in(&h, &gone);
    let pid = project_id(&h, &gone);
    let name = gone.rsplit('/').next().unwrap_or("");
    if let Err(e) = std::fs::remove_dir_all(&gone) {
        fatalf!(h, "remove dir: {e}");
    }

    let out = h.sakusen_stdin("n\n", &["projects", "remove", "--missing"]);
    let listing = format!("Projects whose directory no longer exists:\n  #{pid} {name} ({gone}, ");
    if out.code != 0
        || !out.stdout.contains(&listing)
        || !out.stdout.contains(
            "Remove these 1 project(s)? This deletes their tasks and their history. [y/N] ",
        )
        || !out.stdout.contains("Cancelled")
    {
        errorf!(h, "decline: exit {}, stdout {:?}", out.code, out.stdout);
    }

    let out = h.sakusen(&["projects", "remove", "--missing", "--yes"]);
    if out.code != 0 || out.stdout.contains("[y/N]") {
        errorf!(
            h,
            "--yes: exit {}, stdout {:?}, stderr {:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    if !project_id(&h, &gone).is_empty() {
        errorf!(h, "missing project still registered");
    }
}

#[test]
fn TestCLICmd_Projects_RemoveMissing_ReportsFailures() {
    let h = H::new();
    h.start_daemon();
    let active = h.add_project(&simple_workflow_yaml(&h));
    pending_in(&h, &active, "still active");
    if let Err(e) = std::fs::remove_dir_all(&active) {
        fatalf!(h, "remove dir: {e}");
    }
    let out = h.sakusen(&["projects", "remove", "--missing", "--yes"]);
    if out.code != 1
        || !out.stderr.contains("Error: ")
        || !out.stderr.contains("1 of 1 project(s) not removed")
    {
        errorf!(
            h,
            "exit {}, stdout {:?}, stderr {:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}
