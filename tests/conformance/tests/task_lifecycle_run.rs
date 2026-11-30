#![allow(non_snake_case)]
use conformance::prelude::*;
use std::collections::HashMap;

mod task_lifecycle_support;
use task_lifecycle_support::*;

const THREE_WF: &str = r#"  - name: three
    steps:
      - name: a
        prompt: "first"
      - name: b
        prompt: "second"
      - name: c
        prompt: "third"
"#;

const FANOUT_WF: &str = r#"  - name: parent
    steps:
      - name: inventory
        prompt: "publish"
      - name: units
        fanout:
          from: inventory
          workflow: child
          require: any
      - name: after
        prompt: "after {{steps.units.context}}"
  - name: child
    steps:
      - name: child-work
        prompt: "unit {{task.input}}"
"#;

const GROUP_BRANCHES: &str = r#"        parallel:
          branches:
            - name: left
              prompt: "l"
            - name: right
              prompt: "r"
"#;

// Fails the right branch until pass exists, but only after the left branch has
// recorded its result, so fail-fast cannot cancel it.
const RIGHT_WAITS_FOR_LEFT: &str = r#"i=0
until "$CONF_BIN" step-context "$SAKUSEN_TASK_ID" --step left >/dev/null 2>&1 || [ "$i" -ge 1200 ]; do
  sleep 0.05
  i=$((i+1))
done
if [ ! -e "$HOME/pass" ]; then exit 1; fi
"#;

fn fail_until(file: &str) -> String {
    format!(r#"if [ ! -e "$HOME/{file}" ]; then exit 1; fi"#)
}

/// The item list lives outside the worktree so the parent stays a clean merge
/// target.
fn publish(slugs: &[&str]) -> String {
    let items: Vec<String> = slugs
        .iter()
        .map(|s| format!(r#"{{"slug":"{s}","title":"{s}","input":"{s}"}}"#))
        .collect();
    format!(
        r#"items="$HOME/items-$SAKUSEN_TASK_ID.json"
cat > "$items" <<'JSON'
[{}]
JSON
cd "$SAKUSEN_PROJECT_PATH"
"$CONF_BIN" publish-items --file "$items" >/dev/null
"#,
        items.join(",")
    )
}

fn step_calls(h: &H, step: &str) -> usize {
    h.stub_calls("step")
        .iter()
        .filter(|c| c.step == step)
        .count()
}

fn expect_calls(h: &H, want: &[(&str, usize)]) {
    for (step, n) in want {
        let got = step_calls(h, step);
        if got != *n {
            errorf!(h, "step {step} ran {got} times, want {n}");
        }
    }
}

fn await_waits_on(h: &H, id: i64) -> Vec<i64> {
    h.wait_status(id, "awaiting-children");
    let mut children = Vec::new();
    h.eventually(TASK_WAIT, "waits_on recorded", || {
        children = task_ids(&h.task(id)["waits_on"]);
        !children.is_empty()
    });
    children
}

fn group_wf(prefix_steps: &str) -> String {
    format!("  - name: w\n    steps:\n{prefix_steps}      - name: group\n{GROUP_BRANCHES}")
}

#[test]
fn TestTASK_Stop_RunningTaskFailsAndKeepsWork() {
    let h = H::new();
    task_start(&h, "", "", GATE_WF);
    h.hook(
        "holding",
        &format!("echo kept > kept.txt\n{}", task_hold("gate")),
    );
    let id = task_create(&h, &["--title", "t", "gated"]);
    task_await_started(&h, "gate");
    let dep = task_create(&h, &["--title", "d", "--not-before", FAR_FUTURE, "d"]);
    h.must_sakusen(&["depends-on", "add", &dep.to_string(), &id.to_string()]);
    h.wait_status(dep, "pending");
    let worktree = task_field(&h, id, "worktree_path");

    task_succeeds(
        &h,
        &format!("Stopped task {id}"),
        &["stop", &id.to_string()],
    );
    h.wait_status(id, "failed");
    if task_field(&h, id, "error_message").is_empty() {
        errorf!(h, "stopped task has no error message");
    }
    if !task_path_exists(&format!("{worktree}/kept.txt")) {
        errorf!(h, "worktree contents were touched by stop");
    }
    h.wait_status(dep, "failed");
}

#[test]
fn TestTASK_Stop_Errors() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "t", "--not-before", FAR_FUTURE, "x"]);
    h.wait_status(id, "pending");
    task_fails(
        &h,
        "failed to stop task: agent not found",
        &["stop", &id.to_string()],
    );
    task_fails(&h, "task id is required", &["stop", "0"]);
    task_expect(&h, id, "status", "pending");
}

#[test]
fn TestTASK_Start_IgnoresSchedulingGates() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let parked = task_create(&h, &["--title", "p", "--not-before", FAR_FUTURE, "p"]);
    let blocked = task_create(&h, &["--title", "b", "--not-before", FAR_FUTURE, "b"]);
    h.must_sakusen(&[
        "depends-on",
        "add",
        &blocked.to_string(),
        &parked.to_string(),
    ]);
    h.wait_status(blocked, "pending");

    task_succeeds(
        &h,
        &format!("Agent started for task #{blocked}"),
        &["start", &blocked.to_string()],
    );
    h.wait_status(blocked, "completed");
    task_expect(&h, parked, "status", "pending");
}

#[test]
fn TestTASK_Start_RejectsOtherStatuses() {
    let h = H::new();
    task_start(&h, "", "", &format!("{SIMPLE_WF}{GATE_WF}"));
    h.hook("holding", &task_hold("gate"));
    let done = task_create(&h, &["--title", "c", "--workflow", "simple", "c"]);
    h.wait_status(done, "completed");
    task_fails(&h, "failed to start agent: ", &["start", "999"]);
    task_fails(
        &h,
        "task is not startable (status: completed)",
        &["start", &done.to_string()],
    );
    let running = task_create(&h, &["--title", "r", "--workflow", "gated", "r"]);
    task_await_started(&h, "gate");
    task_fails(
        &h,
        "task is not startable (status: running)",
        &["start", &running.to_string()],
    );
    task_open(&h, "gate");
    h.wait_status(running, "completed");
}

#[test]
fn TestTASK_Start_AwaitingApprovalAccepted() {
    let h = H::new();
    task_start(&h, "", "", HUMAN_WF);
    let id = task_create(&h, &["--title", "t", "--workflow", "human", "x"]);
    h.wait_status(id, "awaiting-approval");
    task_succeeds(
        &h,
        &format!("Agent started for task #{id}"),
        &["start", &id.to_string()],
    );
}

#[test]
fn TestTASK_Retry_FailureThenSuccess() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h).replace("workflows:\n", "retry: {max_attempts: 0}\nworkflows:\n"));
    h.start_daemon();
    h.hook("implementing", &fail_until("pass"));
    let id = task_create(&h, &["--title", "failing task", "failing task"]);
    h.wait_status(id, "failed");
    if task_field(&h, id, "error_message").is_empty() {
        errorf!(h, "expected an error message after failure");
    }
    task_open(&h, "pass");
    task_succeeds(
        &h,
        &format!("Task #{id} reset for retry"),
        &["retry", &id.to_string()],
    );
    h.wait_status(id, "completed");
    task_expect(&h, id, "error_message", "");
}

#[test]
fn TestTASK_Retry_FullResetRerunsEverythingAndKeepsIdentity() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", THREE_WF);
    h.hook("c", &fail_until("pass"));
    let id = task_create(
        &h,
        &["--title", "t", "--workflow", "three", "original input"],
    );
    h.wait_status(id, "failed");
    h.must_sakusen(&["edit", &id.to_string(), "--context", "kept context"]);
    let branch = task_field(&h, id, "branch");
    let worktree = task_field(&h, id, "worktree_path");

    task_open(&h, "pass");
    let reset = task_decode(
        &h,
        &task_call(&h, &h.mcp(), "retry_task", json!({"task_id": id})),
    );
    let want = HashMap::from([
        ("input", "original input"),
        ("context", "kept context"),
        ("branch", branch.as_str()),
        ("worktree_path", worktree.as_str()),
        ("error_message", ""),
    ]);
    for (field, want) in want {
        let got = reset[field].as_str().unwrap_or_default();
        if got != want {
            errorf!(h, "reset task {field} = {got:?}, want {want:?}");
        }
    }
    h.wait_status(id, "completed");
    expect_calls(&h, &[("a", 2), ("b", 2), ("c", 2)]);
}

#[test]
fn TestTASK_Retry_AcceptedInAnyStatus() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "completed");
    h.must_sakusen(&["retry", &id.to_string()]);
    h.eventually(TASK_WAIT, "second run", || {
        step_calls(&h, "implementing") == 2 && task_field(&h, id, "status") == "completed"
    });

    let parked = task_create(&h, &["--title", "p", "--not-before", FAR_FUTURE, "p"]);
    h.wait_status(parked, "pending");
    task_succeeds(
        &h,
        &format!("Task #{parked} reset for retry"),
        &["retry", &parked.to_string()],
    );
}

#[test]
fn TestTASK_RetryFromStep_KeepsEarlierSteps() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", THREE_WF);
    h.respond("a", "context of a");
    h.hook("c", &fail_until("pass"));
    let id = task_create(&h, &["--title", "t", "--workflow", "three", "x"]);
    h.wait_status(id, "failed");

    task_open(&h, "pass");
    task_succeeds(
        &h,
        &format!("Task #{id} reset for retry from step \"b\""),
        &["retry", &id.to_string(), "--from-step", "b"],
    );
    h.wait_status(id, "completed");
    expect_calls(&h, &[("a", 1), ("b", 2), ("c", 2)]);
    let got = h.step_context(id, "a");
    if !got.contains("context of a") {
        errorf!(h, "earlier step context = {got:?}");
    }
}

#[test]
fn TestTASK_RetryFromStep_RejectsUnknownNames() {
    let h = H::new();
    let grouped = format!(
        "  - name: grouped\n    steps:\n      - name: first\n        prompt: \"p\"\n      - name: group\n{GROUP_BRANCHES}"
    );
    task_start(&h, "", "retry: {max_attempts: 0}\n", &format!("{SIMPLE_WF}{grouped}"));
    h.hook("first", "exit 1");
    let id = task_create(&h, &["--title", "t", "--workflow", "grouped", "x"]);
    h.wait_status(id, "failed");
    let sid = id.to_string();
    task_fails(
        &h,
        "step \"nope\" not found in workflow \"grouped\"",
        &["retry", &sid, "--from-step", "nope"],
    );
    task_fails(
        &h,
        "step \"left\" is a branch of parallel group \"group\"; retry the group",
        &["retry", &sid, "--from-step", "left"],
    );
    task_mcp_fails(
        &h,
        &h.mcp(),
        "step \"nope\" not found in workflow \"grouped\"",
        "retry_task",
        json!({"task_id": id, "step_name": "nope"}),
    );
    task_expect(&h, id, "status", "failed");
}

#[test]
fn TestTASK_RetryFromStep_RejectedNameLeavesWorkRunning() {
    let h = H::new();
    task_start(&h, "", "", GATE_WF);
    h.hook("holding", &task_hold("gate"));
    let id = task_create(&h, &["--title", "t", "--workflow", "gated", "x"]);
    task_await_started(&h, "gate");
    task_fails(
        &h,
        "step \"nope\" not found in workflow \"gated\"",
        &["retry", &id.to_string(), "--from-step", "nope"],
    );
    h.consistently(Duration::from_secs(1), "task keeps running", || {
        task_field(&h, id, "status") == "running"
    });
    task_open(&h, "gate");
    h.wait_status(id, "completed");
    expect_calls(&h, &[("holding", 1)]);
}

#[test]
fn TestTASK_RetryFromStep_LaterGroupRerunsOnlyLosers() {
    let h = H::new();
    let steps = "      - name: first\n        prompt: \"p\"\n";
    task_start(&h, "", "retry: {max_attempts: 0}\n", &group_wf(steps));
    h.respond("left", "left result");
    h.hook("right", RIGHT_WAITS_FOR_LEFT);
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "failed");
    task_open(&h, "pass");
    h.must_sakusen(&["retry", &id.to_string(), "--from-step", "group"]);
    h.wait_status(id, "completed");
    expect_calls(&h, &[("first", 1), ("left", 1), ("right", 2)]);
}

#[test]
fn TestTASK_RetryFromStep_GroupAfterNamedStepRerunsAllBranches() {
    let h = H::new();
    let steps =
        "      - name: first\n        prompt: \"p\"\n      - name: second\n        prompt: \"q\"\n";
    task_start(&h, "", "retry: {max_attempts: 0}\n", &group_wf(steps));
    h.respond("left", "left result");
    h.hook("right", RIGHT_WAITS_FOR_LEFT);
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "failed");
    task_open(&h, "pass");
    h.must_sakusen(&["retry", &id.to_string(), "--from-step", "second"]);
    h.wait_status(id, "completed");
    expect_calls(
        &h,
        &[("first", 1), ("second", 2), ("left", 2), ("right", 2)],
    );
}

#[test]
fn TestTASK_RetryFirstStep_IsFullReset() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", THREE_WF);
    h.hook("c", &fail_until("pass"));
    let id = task_create(&h, &["--title", "t", "--workflow", "three", "x"]);
    h.wait_status(id, "failed");
    task_open(&h, "pass");
    h.must_sakusen(&["retry", &id.to_string(), "--from-step", "a"]);
    h.wait_status(id, "completed");
    expect_calls(&h, &[("a", 2), ("b", 2), ("c", 2)]);
}

#[test]
fn TestTASK_RetryFirstStep_ParallelGroupKeepsCompletedBranches() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", &group_wf(""));
    h.respond("left", "left result");
    h.hook("right", RIGHT_WAITS_FOR_LEFT);
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "failed");
    task_open(&h, "pass");
    h.must_sakusen(&["retry", &id.to_string(), "--from-step", "group"]);
    h.wait_status(id, "completed");
    let got = step_calls(&h, "left");
    if got != 1 {
        errorf!(h, "completed branch ran {got} times, want 1");
    }
}

#[test]
fn TestTASK_RetryMerge_StatusEffects() {
    let h = H::new();
    task_start(
        &h,
        "  verify_command: \"test -e $HOME/verify-ok\"\n",
        "",
        SIMPLE_WF,
    );
    h.hook("implementing", "echo done > work.txt");
    let id = task_create(&h, &["--title", "t", "work"]);
    let sid = id.to_string();
    h.wait_status(id, "merge-failed");

    task_succeeds(
        &h,
        &format!("Task #{id} retrying merge"),
        &["retry-merge", &sid],
    );
    h.eventually(TASK_WAIT, "repeat failure recorded", || {
        task_field(&h, id, "status") == "merge-failed"
            && !task_field(&h, id, "error_message").is_empty()
    });

    task_open(&h, "verify-ok");
    h.must_sakusen(&["retry-merge", &sid]);
    h.wait_status(id, "completed");
    task_expect(&h, id, "error_message", "");
    expect_calls(&h, &[("implementing", 1)]);
    h.assert_merged(id);

    task_fails(
        &h,
        "task is not merge-failed (status: completed); only merge-failed tasks can retry their merge",
        &["retry-merge", &sid],
    );
}

#[test]
fn TestTASK_Continue_HumanGateResumes() {
    let h = H::new();
    task_start(&h, "", "", HUMAN_WF);
    let id = task_create(
        &h,
        &[
            "--title",
            "human gate task",
            "--workflow",
            "human",
            "human gate task",
        ],
    );
    h.wait_status(id, "awaiting-approval");
    h.must_sakusen(&["continue", &id.to_string()]);
    h.wait_status(id, "completed");
}

#[test]
fn TestTASK_Continue_PausedIgnoresWorkflowAndPrompt() {
    let h = H::new();
    task_start(&h, "", "", &format!("{SIMPLE_WF}{HUMAN_WF}"));
    let id = task_create(&h, &["--title", "t", "--workflow", "human", "original"]);
    h.wait_status(id, "awaiting-approval");
    h.must_sakusen(&[
        "continue",
        &id.to_string(),
        "--workflow",
        "simple",
        "--prompt",
        "replaced",
    ]);
    h.wait_status(id, "completed");
    task_expect(&h, id, "workflow", "human");
    task_expect(&h, id, "input", "original");
}

#[test]
fn TestTASK_Continue_RejectsNonPausedNonTerminal() {
    let h = H::new();
    task_start(&h, "", "", GATE_WF);
    h.hook("holding", &task_hold("gate"));
    let id = task_create(&h, &["--title", "t", "x"]);
    task_await_started(&h, "gate");
    task_fails(
        &h,
        "task is not in a continuable state (status: running)",
        &["continue", &id.to_string()],
    );
    task_mcp_fails(
        &h,
        &h.mcp(),
        "task is not terminal (status: running); only completed, failed or merge-failed tasks can be continued this way",
        "continue_task",
        json!({"task_id": id, "workflow": "gated"}),
    );
    task_open(&h, "gate");
    h.wait_status(id, "completed");
}

#[test]
fn TestTASK_Continue_TerminalWithWorkflowRestarts() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", &format!("{THREE_WF}{SIMPLE_WF}"));
    h.hook("b", "exit 1");
    let id = task_create(&h, &["--title", "t", "--workflow", "three", "first input"]);
    h.wait_status(id, "failed");

    task_succeeds(
        &h,
        &format!("Task #{id} continuing with workflow \"simple\""),
        &[
            "continue",
            &id.to_string(),
            "--workflow",
            "simple",
            "--prompt",
            "second input",
        ],
    );
    h.wait_status(id, "completed");
    task_expect(&h, id, "workflow", "simple");
    task_expect(&h, id, "input", "second input");
    task_expect(&h, id, "error_message", "");
    expect_calls(&h, &[("implementing", 1)]);
}

#[test]
fn TestTASK_Continue_FailedWithoutWorkflowKeepsStepPosition() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", THREE_WF);
    h.hook("b", &fail_until("pass"));
    let id = task_create(&h, &["--title", "t", "--workflow", "three", "kept input"]);
    h.wait_status(id, "failed");

    task_open(&h, "pass");
    h.must_sakusen(&["continue", &id.to_string(), "--prompt", "ignored"]);
    h.wait_status(id, "completed");
    expect_calls(&h, &[("a", 1), ("b", 2), ("c", 1)]);
    task_expect(&h, id, "input", "kept input");
}

#[test]
fn TestTASK_Continue_UnknownWorkflowRejected() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", SIMPLE_WF);
    h.hook("implementing", "exit 1");
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "failed");
    let out = h.sakusen(&["continue", &id.to_string(), "--workflow", "nope"]);
    if out.code == 0 || !out.stderr.contains("\"nope\"") {
        errorf!(
            h,
            "continue with an unknown workflow: code={} stderr={:?}",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestTASK_Continue_CompletedOpensInteractiveSession() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "Named task", "the original input"]);
    h.wait_status(id, "completed");
    h.must_sakusen(&["edit", &id.to_string(), "--context", "earlier notes"]);

    task_succeeds(
        &h,
        &format!("Continue session started for task #{id}"),
        &["continue", &id.to_string()],
    );
    h.wait_status(id, "tmux");
    if h.tmux_sessions().is_empty() {
        errorf!(h, "no tmux session after continue");
    }
    let prompt = h.captured_prompt(id, "continue");
    for want in [
        format!("# Continue Task #{id}: Named task"),
        "You are continuing work on a previously completed task.".to_string(),
        "## Task Description".to_string(),
        "the original input".to_string(),
        "## Previous Context".to_string(),
        "earlier notes".to_string(),
        "The user wants to continue working on this task. Help them with whatever they need."
            .to_string(),
    ] {
        if !prompt.contains(&want) {
            errorf!(h, "continue prompt lacks {want:?}:\n{prompt}");
        }
    }
}

#[test]
fn TestTASK_Continue_MergeFailedWithoutContextOmitsSection() {
    let h = H::new();
    task_start(&h, "  verify_command: \"false\"\n", "", SIMPLE_WF);
    h.hook("implementing", "echo done > work.txt");
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "merge-failed");
    h.must_sakusen(&["continue", &id.to_string()]);
    h.wait_status(id, "tmux");
    let prompt = h.captured_prompt(id, "continue");
    if prompt.contains("## Previous Context") {
        errorf!(
            h,
            "prompt has a context section for a task with none:\n{prompt}"
        );
    }
}

#[test]
fn TestTASK_Attach_Errors() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "completed");
    let sid = id.to_string();
    task_fails(
        &h,
        &format!("no tmux session found for task #{id}"),
        &["attach", &sid],
    );

    let out = h.sakusen_env([("PATH", h.home.clone())], &["attach", &sid]);
    if out.code == 0 || !out.stderr.contains("tmux is not installed or not in PATH") {
        errorf!(
            h,
            "attach without tmux: code={} stderr={:?}",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestTASK_Attach_WakesTmuxTaskWithoutSession() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "completed");
    h.must_sakusen(&["continue", &id.to_string()]);
    h.wait_status(id, "tmux");
    let sessions = h.tmux_sessions();
    if sessions.len() != 1 {
        fatalf!(h, "sessions = {sessions:?}, want one");
    }
    h.tmux(&["kill-session", "-t", &sessions[0]]);
    h.eventually(TASK_WAIT, "session gone", || h.tmux_sessions().is_empty());

    // The attach itself cannot succeed without a terminal; the wake happens first.
    h.sakusen(&["attach", &id.to_string()]);
    h.eventually(TASK_WAIT, "session restored by attach", || {
        h.tmux_sessions().len() == 1
    });
    task_expect(&h, id, "status", "tmux");
}

#[test]
fn TestTASK_Detach_RoundTrip() {
    let h = H::new();
    task_start(&h, "", "", HUMAN_WF);
    let id = task_create(&h, &["--title", "t", "--workflow", "human", "x"]);
    let sid = id.to_string();
    h.wait_status(id, "awaiting-approval");
    let worktree = task_field(&h, id, "worktree_path");
    let branch = task_field(&h, id, "branch");

    task_fails(
        &h,
        "worktree branch is not detached",
        &["attach-branch", &sid],
    );

    task_succeeds(
        &h,
        &format!("Branch detached from task #{id} worktree"),
        &["detach", &sid],
    );
    task_expect(&h, id, "worktree_detached", "true");
    task_expect(&h, id, "status", "awaiting-approval");
    if h.git_in(&worktree, &["symbolic-ref", "-q", "HEAD"]).code == 0 {
        errorf!(h, "worktree HEAD is still on a branch after detach");
    }
    h.must_git(&["checkout", &branch]);
    task_fails(&h, "worktree branch is already detached", &["detach", &sid]);

    task_succeeds(
        &h,
        &format!("Branch reattached to task #{id} worktree"),
        &["attach-branch", &sid],
    );
    task_expect(&h, id, "worktree_detached", "");
    task_expect(&h, id, "status", "awaiting-approval");
    let head = h.must_git_in(&worktree, &["symbolic-ref", "--short", "HEAD"]);
    if head.trim() != branch {
        errorf!(h, "worktree HEAD = {head:?}, want {branch:?}");
    }
    let root_head = h.must_git(&["symbolic-ref", "--short", "HEAD"]);
    if root_head.trim() != "main" {
        errorf!(h, "project root HEAD = {root_head:?}, want main");
    }
}

#[test]
fn TestTASK_Detach_Refusals() {
    let h = H::new();
    task_start(&h, "", "", &format!("{GATE_WF}{HUMAN_WF}"));
    h.hook("holding", &task_hold("gate"));

    let no_wt = task_create(
        &h,
        &["--title", "n", "--workflow", "human", "--no-worktree", "n"],
    );
    h.wait_status(no_wt, "awaiting-approval");
    task_fails(
        &h,
        "task does not have a worktree",
        &["detach", &no_wt.to_string()],
    );
    task_fails(
        &h,
        "task does not have a worktree",
        &["attach-branch", &no_wt.to_string()],
    );

    let running = task_create(&h, &["--title", "r", "--workflow", "gated", "r"]);
    task_await_started(&h, "gate");
    h.eventually(TASK_WAIT, "worktree recorded", || {
        !task_field(&h, running, "worktree_path").is_empty()
    });
    task_fails(
        &h,
        "cannot detach while agent is active (status: running)",
        &["detach", &running.to_string()],
    );
}

#[test]
fn TestTASK_Revert_NewestFirstAndKeepsTask() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    // Two runs rewrite one file: reverting oldest first would conflict.
    h.hook("implementing", r#"echo "run-$RANDOM-$RANDOM" > work.txt"#);
    let id = task_create(&h, &["--title", "t", "x"]);
    let sid = id.to_string();
    h.wait_status(id, "completed");
    h.must_sakusen(&["retry", &sid]);
    h.eventually(TASK_WAIT, "second run lands", || {
        step_calls(&h, "implementing") == 2 && task_field(&h, id, "status") == "completed"
    });
    let work = format!("{}/work.txt", h.project_dir);
    if !task_path_exists(&work) {
        fatalf!(h, "task's work did not land on main");
    }
    let commits = h.task(id)["commits"].clone();
    if commits.as_array().map_or(0, Vec::len) != 2 {
        fatalf!(h, "commits = {commits}, want one per run");
    }

    task_succeeds(&h, &format!("Task #{id} reverted"), &["revert", &sid]);
    if task_path_exists(&work) {
        errorf!(h, "work.txt still present after revert");
    }
    task_expect(&h, id, "status", "completed");
    let after = h.task(id)["commits"].clone();
    if after != commits {
        errorf!(h, "commits changed by revert: {commits} -> {after}");
    }
}

#[test]
fn TestTASK_Revert_Failures() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", &format!("{SIMPLE_WF}{GATE_WF}"));
    h.hook("implementing", "echo v1 > work.txt");
    h.hook("holding", "exit 1");

    let failed = task_create(&h, &["--title", "f", "--workflow", "gated", "f"]);
    h.wait_status(failed, "failed");
    task_fails(
        &h,
        "no commits found for this task",
        &["revert", &failed.to_string()],
    );

    let id = task_create(&h, &["--title", "t", "--workflow", "simple", "x"]);
    h.wait_status(id, "completed");
    h.write_file("work.txt", "conflicting\n");
    h.must_git(&["add", "work.txt"]);
    h.must_git(&["commit", "-m", "conflicting edit"]);
    task_fails(
        &h,
        "failed to revert commits: failed to revert commit ",
        &["revert", &id.to_string()],
    );
}

#[test]
fn TestTASK_Delete_PromptAndConfirm() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "t", "--not-before", FAR_FUTURE, "x"]);
    let sid = id.to_string();
    h.wait_status(id, "pending");

    let out = h.sakusen_stdin("n\n", &["delete", &sid]);
    if out.code != 0 || !out.stdout.contains("Cancelled") {
        errorf!(
            h,
            "declined delete: code={} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    let prompt = format!(
        "Delete task #{id}? This will stop any running agent, remove the worktree, and delete the branch. [y/N] "
    );
    if !out.stdout.contains(&prompt) && !out.stderr.contains(&prompt) {
        errorf!(
            h,
            "prompt missing: stdout={:?} stderr={:?}",
            out.stdout,
            out.stderr
        );
    }
    task_expect(&h, id, "status", "pending");

    let out = h.sakusen_stdin("YES\n", &["delete", &sid]);
    if out.code != 0 || !out.stdout.contains(&format!("Task #{id} deleted")) {
        errorf!(
            h,
            "confirmed delete: code={} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    if h.sakusen(&["tasks", &sid, "--json"]).code == 0 {
        errorf!(h, "deleted task still visible");
    }
    task_fails(&h, "failed to get task: ", &["delete", &sid, "--yes"]);
}

#[test]
fn TestTASK_Delete_RemovesResourcesButKeepsUserBranch() {
    let h = H::new();
    h.must_git(&["branch", "users"]);
    task_start(&h, "", "", HUMAN_WF);
    let branch_exists = |branch: &str| {
        let branch_ref = format!("refs/heads/{branch}");
        h.git(&["rev-parse", "--verify", "--quiet", &branch_ref])
            .code
            == 0
    };

    let own = task_create(&h, &["--title", "own", "--workflow", "human", "own"]);
    h.wait_status(own, "awaiting-approval");
    let worktree = task_field(&h, own, "worktree_path");
    let branch = task_field(&h, own, "branch");
    h.must_sakusen(&["delete", &own.to_string(), "--yes"]);
    h.eventually(TASK_WAIT, "worktree and branch removed", || {
        !task_path_exists(&worktree) && !branch_exists(&branch)
    });

    let checkout = task_create(
        &h,
        &[
            "--title",
            "co",
            "--workflow",
            "human",
            "--checkout",
            "users",
            "co",
        ],
    );
    h.wait_status(checkout, "awaiting-approval");
    let worktree = task_field(&h, checkout, "worktree_path");
    h.must_sakusen(&["delete", &checkout.to_string(), "--yes"]);
    h.eventually(TASK_WAIT, "worktree removed", || {
        !task_path_exists(&worktree)
    });
    h.consistently(Duration::from_millis(500), "user branch kept", || {
        branch_exists("users")
    });
}

#[test]
fn TestTASK_Delete_ClearsDependencyForWaitingTask() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let blocker = task_create(&h, &["--title", "b", "--not-before", FAR_FUTURE, "b"]);
    h.wait_status(blocker, "pending");
    let created = task_mcp_create(
        &h,
        &h.mcp(),
        json!({"input": "d", "workflow": "simple", "blocked_by": [blocker], "project_path": h.project_dir}),
    );
    let dep = task_value_id(&h, &created);
    h.wait_status(dep, "pending");
    h.consistently(Duration::from_millis(300), "dependent waits", || {
        task_field(&h, dep, "status") == "pending"
    });
    h.must_sakusen(&["delete", &blocker.to_string(), "--yes"]);
    h.wait_status(dep, "completed");
}

#[test]
fn TestTASK_Delete_OnlyChildReleasesParent() {
    let h = H::new();
    task_start(&h, "", "", FANOUT_WF);
    h.hook("inventory", &publish(&["alpha"]));
    h.hook("child-work", &task_hold("gate"));
    let parent = task_create(&h, &["--title", "p", "--workflow", "parent", "p"]);
    let children = await_waits_on(&h, parent);
    task_await_started(&h, "gate");
    h.must_sakusen(&["delete", &children[0].to_string(), "--yes"]);
    // The resumed fanout step respawns the missing item, so release shows as
    // the deleted child leaving waits_on.
    h.eventually(TASK_WAIT, "parent released from the deleted child", || {
        !task_ids(&h.task(parent)["waits_on"]).contains(&children[0])
    });
}

#[test]
fn TestTASK_Delete_FanoutParentLeavesChildren() {
    let h = H::new();
    task_start(&h, "", "", FANOUT_WF);
    h.hook("inventory", &publish(&["alpha"]));
    h.hook("child-work", &task_hold("gate"));
    let parent = task_create(&h, &["--title", "p", "--workflow", "parent", "p"]);
    let children = await_waits_on(&h, parent);
    h.must_sakusen(&["delete", &parent.to_string(), "--yes"]);
    h.consistently(Duration::from_millis(300), "child survives", || {
        h.sakusen(&["tasks", &children[0].to_string(), "--json"])
            .code
            == 0
    });
}

#[test]
fn TestTASK_Suspend_ParentHoldsNoWorkerSlot() {
    let h = H::new();
    task_start(&h, "", "max_workers: 1\n", FANOUT_WF);
    h.hook("inventory", &publish(&["alpha"]));
    h.hook("child-work", &task_hold("gate"));
    let parent = task_create(&h, &["--title", "p", "--workflow", "parent", "p"]);
    let children = await_waits_on(&h, parent);
    task_await_started(&h, "gate");
    h.wait_status(children[0], "running");
    h.consistently(
        Duration::from_millis(300),
        "parent stays suspended at its step",
        || {
            task_field(&h, parent, "status") == "awaiting-children"
                && task_field(&h, parent, "current_step") == "units"
        },
    );
    let calls = step_calls(&h, "after");
    if calls != 0 {
        errorf!(
            h,
            "parent advanced past the suspended step: after ran {calls} times"
        );
    }
    task_open(&h, "gate");
    h.wait_status(parent, "completed");
    expect_calls(&h, &[("inventory", 1), ("after", 1)]);
    let got = task_ids(&h.task(parent)["waits_on"]);
    if !got.is_empty() {
        errorf!(h, "waits_on after resume = {got:?}");
    }
}

#[test]
fn TestTASK_Resume_WaitsForEveryChildThenAdvances() {
    let h = H::new();
    task_start(
        &h,
        "",
        "",
        &FANOUT_WF.replacen("          require: any\n", "", 1),
    );
    h.hook("inventory", &publish(&["alpha", "beta"]));
    h.hook(
        "child-work",
        &format!(
            "if [ \"$SAKUSEN_TASK_ID\" != \"2\" ]; then\n{}fi\n",
            task_hold("gate")
        ),
    );
    let parent = task_create(&h, &["--title", "p", "--workflow", "parent", "p"]);
    await_waits_on(&h, parent);
    h.wait_status(2, "completed");
    h.consistently(
        Duration::from_millis(500),
        "parent waits for the last child",
        || task_field(&h, parent, "status") == "awaiting-children",
    );
    task_open(&h, "gate");
    h.wait_status(parent, "completed");
}

#[test]
fn TestTASK_Resume_FailedChildStillResumesParent() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", FANOUT_WF);
    h.hook("inventory", &publish(&["alpha", "beta"]));
    h.hook(
        "child-work",
        "if [ \"$SAKUSEN_TASK_ID\" = \"2\" ]; then exit 1; fi\n",
    );
    let parent = task_create(&h, &["--title", "p", "--workflow", "parent", "p"]);
    h.wait_status(parent, "completed");
    task_expect(&h, 2, "status", "failed");
    expect_calls(&h, &[("after", 1)]);
}

#[test]
fn TestTASK_Recovery_RunningTaskRerunsAfterCrash() {
    let h = H::new();
    task_start(&h, "", "", GATE_WF);
    h.hook("holding", &task_hold("gate"));
    let id = task_create(&h, &["--title", "t", "x"]);
    task_await_started(&h, "gate");
    h.kill_daemon();
    task_open(&h, "gate");
    h.start_daemon();
    h.wait_status(id, "completed");
    let got = step_calls(&h, "holding");
    if got != 2 {
        errorf!(h, "step ran {got} times, want a re-run after the crash");
    }
    task_expect(&h, id, "error_message", "");
}

#[test]
fn TestTASK_Recovery_CrashResumesAtInterruptedStep() {
    let h = H::new();
    task_start(&h, "", "", THREE_WF);
    h.hook("b", &task_hold("gate"));
    let id = task_create(&h, &["--title", "t", "--workflow", "three", "x"]);
    task_await_started(&h, "gate");
    h.kill_daemon();
    task_open(&h, "gate");
    h.start_daemon();
    h.wait_status(id, "completed");
    expect_calls(&h, &[("a", 1), ("b", 2), ("c", 1)]);
    task_expect(&h, id, "error_message", "");
}

#[test]
fn TestTASK_Recovery_InitKeepsProvisionalIdentity() {
    let h = H::new();
    let script = task_slow_summarizer(&h, "gate", "cat >/dev/null\necho 'Refined Title'\n");
    task_start_with_sum_agent(&h, &script, "summarizer: {agent: sum}\n", SIMPLE_WF);
    let id = task_create(&h, &["--workflow", "simple", "provisional words"]);
    task_await_started(&h, "gate");
    h.kill_daemon();
    h.start_daemon();
    h.wait_status(id, "completed");
    task_expect(&h, id, "title", "provisional words");
    task_expect(&h, id, "slug", "provisional-words");
}

#[test]
fn TestTASK_Recovery_LeavesSettledTasksAlone() {
    let h = H::new();
    task_start(&h, "", "", &format!("{SIMPLE_WF}{HUMAN_WF}"));
    let done = task_create(&h, &["--title", "c", "--workflow", "simple", "c"]);
    h.wait_status(done, "completed");
    let human = task_create(&h, &["--title", "h", "--workflow", "human", "h"]);
    h.wait_status(human, "awaiting-approval");
    let parked = task_create(
        &h,
        &[
            "--title",
            "p",
            "--workflow",
            "simple",
            "--not-before",
            FAR_FUTURE,
            "p",
        ],
    );
    h.wait_status(parked, "pending");

    h.kill_daemon();
    h.start_daemon();
    h.consistently(
        Duration::from_secs(1),
        "statuses unchanged across restart",
        || {
            task_field(&h, done, "status") == "completed"
                && task_field(&h, human, "status") == "awaiting-approval"
                && task_field(&h, parked, "status") == "pending"
        },
    );
    expect_calls(&h, &[("implementing", 2)]);
    h.must_sakusen(&["continue", &human.to_string()]);
    h.wait_status(human, "completed");
}

#[test]
fn TestTASK_Recovery_FinalizingResumesWithoutRepeatingSteps() {
    let h = H::new();
    task_start(
        &h,
        "  verify_command: \"touch $HOME/started-verify; while [ ! -e $HOME/verify ]; do sleep 0.05; done\"\n",
        "",
        THREE_WF,
    );
    h.hook("c", "echo done > work.txt");
    let id = task_create(&h, &["--title", "t", "x"]);
    task_await_started(&h, "verify");
    h.wait_status(id, "finalizing");
    h.kill_daemon();
    task_open(&h, "verify");
    h.start_daemon();
    h.wait_status(id, "completed");
    expect_calls(&h, &[("a", 1), ("b", 1)]);
    h.assert_merged(id);
}

#[test]
fn TestTASK_Recovery_AwaitingChildrenSurvivesRestart() {
    let h = H::new();
    task_start(&h, "", "", FANOUT_WF);
    h.hook("inventory", &publish(&["alpha"]));
    h.hook("child-work", &task_hold("gate"));
    let parent = task_create(&h, &["--title", "p", "--workflow", "parent", "p"]);
    let children = await_waits_on(&h, parent);
    task_await_started(&h, "gate");
    h.kill_daemon();
    task_open(&h, "gate");
    h.start_daemon();
    let task = h.task(parent);
    let got = task_ids(&task["waits_on"]);
    if task["status"] == "awaiting-children" && got.len() != children.len() {
        errorf!(h, "waits_on after restart = {got:?}, want {children:?}");
    }
    h.wait_status(parent, "completed");
    expect_calls(&h, &[("inventory", 1), ("after", 1)]);
}

#[test]
fn TestTASK_Recovery_TmuxSessionRestored() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "t", "x"]);
    h.wait_status(id, "completed");
    h.must_sakusen(&["continue", &id.to_string()]);
    h.wait_status(id, "tmux");
    let sessions = h.tmux_sessions();
    if sessions.len() != 1 {
        fatalf!(h, "sessions = {sessions:?}, want one");
    }
    h.kill_daemon();
    h.tmux(&["kill-session", "-t", &sessions[0]]);
    h.start_daemon();
    h.eventually(TASK_WAIT, "session restored", || {
        h.tmux_sessions().len() == 1
    });
    h.wait_status(id, "tmux");
}

#[test]
fn TestTASK_Shutdown_LeavesOtherStatusesAlone() {
    let h = H::new();
    task_start(&h, "", "", &format!("{HUMAN_WF}{GATE_WF}"));
    h.hook("holding", &task_hold("gate"));
    let human = task_create(&h, &["--title", "h", "--workflow", "human", "h"]);
    h.wait_status(human, "awaiting-approval");
    let parked = task_create(
        &h,
        &[
            "--title",
            "p",
            "--workflow",
            "human",
            "--not-before",
            FAR_FUTURE,
            "p",
        ],
    );
    h.wait_status(parked, "pending");
    task_create(&h, &["--title", "r", "--workflow", "gated", "r"]);
    task_await_started(&h, "gate");

    h.stop_daemon();
    task_open(&h, "gate");
    h.start_daemon();
    task_expect(&h, human, "status", "awaiting-approval");
    task_expect(&h, parked, "status", "pending");
}

#[test]
fn TestTASK_Shutdown_RunningRestoredWithoutCascade() {
    let h = H::new();
    task_start(&h, "", "", &format!("{HUMAN_WF}{GATE_WF}"));
    h.hook("holding", &task_hold("gate"));
    let running = task_create(&h, &["--title", "r", "--workflow", "gated", "r"]);
    task_await_started(&h, "gate");
    let dep = task_create(
        &h,
        &[
            "--title",
            "d",
            "--workflow",
            "human",
            "--not-before",
            FAR_FUTURE,
            "d",
        ],
    );
    h.must_sakusen(&["depends-on", "add", &dep.to_string(), &running.to_string()]);
    h.wait_status(dep, "pending");

    h.stop_daemon();
    task_open(&h, "gate");
    h.start_daemon();
    h.eventually(TASK_WAIT, "restored task settles", || {
        matches!(
            task_field(&h, running, "status").as_str(),
            "completed" | "failed"
        )
    });
    task_expect(&h, running, "status", "completed");
    task_expect(&h, running, "error_message", "");
    task_expect(&h, dep, "status", "pending");
    expect_calls(&h, &[("holding", 2)]);
}

#[test]
fn TestTASK_Shutdown_ResumesAtInterruptedStep() {
    let h = H::new();
    task_start(&h, "", "", THREE_WF);
    h.hook("b", &task_hold("gate"));
    let id = task_create(&h, &["--title", "t", "--workflow", "three", "x"]);
    task_await_started(&h, "gate");
    h.stop_daemon();
    task_open(&h, "gate");
    h.start_daemon();
    h.wait_status(id, "completed");
    expect_calls(&h, &[("a", 1), ("b", 2), ("c", 1)]);
    task_expect(&h, id, "error_message", "");
}
