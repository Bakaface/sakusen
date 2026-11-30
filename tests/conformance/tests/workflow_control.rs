#![allow(non_snake_case)]
use conformance::prelude::*;

mod workflow_control_support;
use workflow_control_support::*;

/// Prints enough chat for a summarize_chat pass to run despite a non-empty
/// result text.
const LARGE_CHAT: &str = "head -c 6000 /dev/zero | tr '\\0' x\necho\n";

/// implement, then a two-branch group, then synthesize.
fn review(require: &str) -> String {
    fill(
        r#"  - name: w
    steps:
      - {name: implement, prompt: "Implement"}
      - name: review
        parallel:
          require: <>
          branches:
            - {name: review-a, prompt: "A as {{branch.name}} with {{branch.agent}}"}
            - {name: review-b, prompt: "B as {{branch.name}}"}
      - {name: synthesize, prompt: "Reviews: {{steps.review.context}}"}
"#,
        &[require],
    )
}

fn isolated(require: &str) -> String {
    fill(
        r#"  - name: w
    steps:
      - {name: implement, prompt: "Implement"}
      - name: explore
        parallel:
          isolation: worktree
          require: <>
          branches:
            - {name: try-a, prompt: "A"}
            - {name: try-b, prompt: "B"}
      - name: pick
        prompt: |
          A={{branches.try-a.branch}} @ {{branches.try-a.worktree}}
          B={{branches.try-b.branch}} @ {{branches.try-b.worktree}}
          X=[{{branches.nope.branch}}][{{branches.try-a.bogus}}]
"#,
        &[require],
    )
}

fn require_count_body(require: &str) -> String {
    fill(
        r#"  - name: w
    steps:
      - name: g
        parallel:
          require: <>
          branches:
            - {name: a, prompt: x}
            - {name: b, prompt: x}
            - {name: c, prompt: x}
"#,
        &[require],
    )
}

#[test]
fn TestWFC_Parallel_Validation() {
    let h = H::new();
    let branches = "branches: [{name: a, prompt: x}]";
    let group = |keys: &str, body: &str| {
        one_workflow(&[&fill("{name: g, <> parallel: {<>}}", &[keys, body])])
    };
    let group_key = |key: &str| group(key, branches);
    wfc_validate(
        &h,
        &[
            case("valid", group("", branches)),
            case("no_branches", group("", "branches: []"))
                .want(r#"step "g": parallel.branches must have at least one branch"#),
            case("branch_is_ref", group("", "branches: [nope]"))
                .want("must be an inline mapping, not a step reference"),
            case("branch_nested", group("", "branches: [{name: a, parallel: {branches: [{name: z, prompt: x}]}}]"))
                .want("cannot itself be a parallel group (no nesting)"),
            case("branch_loop", group("", "branches: [{name: a, prompt: x, loop: {goto: g, max_iterations: 1}}]"))
                .want("cannot have a loop"),
            case("branch_human", group("", "branches: [{name: a, prompt: x, human: true}]"))
                .want("cannot have human: true"),
            case("branch_advance", group("", "branches: [{name: a, prompt: x, advance: explicit}]"))
                .want("cannot set advance"),
            case("branch_bad_strategy", group("", "branches: [{name: a, prompt: x, summarization_strategy: bogus}]"))
                .want("invalid summarization_strategy"),
            case("branch_tmux", group("", "branches: [{name: a, prompt: x, agent: tm}]"))
                .want("parallel branches cannot use a tmux-mode agent"),
            case("branch_inherits_group_tmux", group_key("agent: tm,"))
                .want("parallel branches cannot use a tmux-mode agent"),
            case(
                "duplicate_branch",
                one_workflow(&["{name: a, prompt: x}", &fill("{name: g,  parallel: {<>}}", &[branches])]),
            )
            .want(r#"duplicate step name "a" (steps and parallel branches share one namespace)"#),
            case("group_prompt", group_key("prompt: x,"))
                .want(r#"step "g": a parallel group cannot set prompt (it belongs on a branch)"#),
            case("group_loop", group_key("loop: {goto: g, max_iterations: 1},"))
                .want(r#"step "g": a parallel group cannot set loop (it belongs on a branch)"#),
            case("group_human", group_key("human: true,"))
                .want(r#"step "g": a parallel group cannot set human (it belongs on a branch)"#),
            case("group_advance", group_key("advance: explicit,"))
                .want(r#"step "g": a parallel group cannot set advance (it belongs on a branch)"#),
            case("group_strategy", group_key("summarization_strategy: none,"))
                .want(r#"step "g": a parallel group cannot set summarization_strategy (it belongs on a branch)"#),
            case("group_summary_prompt", group_key("summarization_prompt: x,"))
                .want(r#"step "g": a parallel group cannot set summarization_prompt (it belongs on a branch)"#),
            case("group_require_context", group_key("require_context: true,"))
                .want(r#"step "g": a parallel group cannot set require_context (it belongs on a branch)"#),
        ],
    );
}

#[test]
fn TestWFC_Parallel_BranchesRunConcurrently() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &review("all")));
    hold(&h, "review-a", "a");
    h.hook(
        "review-b",
        &fill("<>\ntouch \"<>\"\n", &[&hold_script(&h, "b"), &root_path(&h, "done-b")]),
    );
    wfc_create(&h, "w", &[]);
    wait_started(&h, "a");
    wait_started(&h, "b");
    release(&h, "a");
    release(&h, "b");
    h.wait_status(1, "completed");
    let calls = step_calls(&h, "review");
    if !calls.is_empty() {
        errorf!(h, "group spawned its own agent: {calls:?}");
    }
}

#[test]
fn TestWFC_Parallel_BranchPromptVariablesAndEnv() {
    let h = H::new();
    h.respond("implement", "IMPL-CONTEXT");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - {name: implement, prompt: "Implement"}
      - name: review
        agent: other
        parallel:
          branches:
            - {name: inherits, prompt: "{{branch.name}} on {{branch.agent}} saw {{steps.implement.context}}"}
            - {name: pinned, agent: stub, prompt: "{{branch.name}} on {{branch.agent}} saw {{steps.implement.context}}"}
"#,
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    want_contains(&h, "inherits prompt", &h.captured_prompt(1, "inherits"), &["inherits on other saw IMPL-CONTEXT"]);
    want_contains(&h, "pinned prompt", &h.captured_prompt(1, "pinned"), &["pinned on stub saw IMPL-CONTEXT"]);
    for branch in ["inherits", "pinned"] {
        let calls = step_calls(&h, branch);
        if calls.len() != 1 || calls[0].env.get("SAKUSEN_STEP").map(String::as_str) != Some(branch) {
            errorf!(h, "branch {branch:?} calls = {calls:?}, want one with SAKUSEN_STEP set to the branch");
        }
    }
}

#[test]
fn TestWFC_Parallel_BranchTimeoutInheritsAndOverrides() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: review
        timeout: 1s
        parallel:
          require: any
          branches:
            - {name: longer, timeout: 60s, prompt: x}
            - {name: inherits, prompt: x}
"#,
        ),
    );
    h.hook("longer", "sleep 2\n");
    h.hook("inherits", "sleep 5\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let aggregate = h.step_context(1, "review");
    want_contains(
        &h,
        "aggregate",
        &aggregate,
        &["## inherits (stub) (failed: timed out after 1s)", "## longer (stub)"],
    );
    if aggregate.contains("longer (stub) (failed") {
        errorf!(h, "the branch's own timeout did not override the group's:\n{aggregate}");
    }
}

#[test]
fn TestWFC_Parallel_BranchIdleTimeoutInheritsAndOverrides() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: review
        idle_timeout: 1s
        parallel:
          require: any
          branches:
            - {name: longer, idle_timeout: 60s, prompt: x}
            - {name: inherits, prompt: x}
"#,
        ),
    );
    h.hook("longer", "sleep 3\n");
    h.hook("inherits", "sleep 6\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let aggregate = h.step_context(1, "review");
    want_contains(
        &h,
        "aggregate",
        &aggregate,
        &["## inherits (stub) (failed: idle timeout after 1s)", "## longer (stub)"],
    );
    if aggregate.contains("longer (stub) (failed") {
        errorf!(h, "the branch's own idle_timeout did not override the group's:\n{aggregate}");
    }
}

#[test]
fn TestWFC_Parallel_DefaultStrategySkipsSummarizer() {
    let h = H::new();
    h.respond("a", "A-RESULT");
    h.respond_purpose("summarize_chat", "SUMMARY-MUST-NOT-APPEAR");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: a, prompt: x}
"#,
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let context = h.step_context(1, "a");
    let got = context.trim();
    if got != "A-RESULT" {
        errorf!(h, "branch context = {got:?}, want the result text");
    }
    let calls = h.stub_calls("summarize_chat");
    if !calls.is_empty() {
        errorf!(h, "default branch strategy ran the summarizer {} times", calls.len());
    }
}

#[test]
fn TestWFC_Parallel_RequireValidation() {
    let h = H::new();
    let group = |require: &str| {
        one_workflow(&[&fill(
            "{name: g, parallel: {require: <>, branches: [{name: a, prompt: x}, {name: b, prompt: x}]}}",
            &[require],
        )])
    };
    wfc_validate(
        &h,
        &[
            case("all", group("all")),
            case("any", group("any")),
            case("empty", group(r#""""#)),
            case("one", group("1")),
            case("upper", group("2")),
            case("word", group("some"))
                .want(r#"invalid parallel.require "some" (must be "all", "any", or an integer 1..2)"#),
            case("zero", group("0")).want("parallel.require 0 is out of range (must be 1..2, the branch count)"),
            case("above", group("3")).want("parallel.require 3 is out of range (must be 1..2, the branch count)"),
        ],
    );
}

#[test]
fn TestWFC_Parallel_RequireAll_CancelsSiblingsAndFails() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &review("all")));
    hold(&h, "review-a", "a");
    h.hook("review-b", "echo LOSER-TAIL-LINE\nexit 1\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    want_contains(
        &h,
        "error",
        &task_err(&h, 1),
        &[
            r#"parallel group "review": 0/2 branches succeeded (require all): review-a: cancelled, review-b: exit 1"#,
            "\n",
            "LOSER-TAIL-LINE",
        ],
    );
    if !step_calls(&h, "synthesize").is_empty() {
        errorf!(h, "synthesize ran after the group failed");
    }
    want_steps(&h, &m, 1, &[("review", "running"), ("review-a", "failed"), ("review-b", "failed")]);
}

#[test]
fn TestWFC_Parallel_RequireAny_WaitsForEveryBranch() {
    let h = H::new();
    h.respond("review-a", "  rename the widget  \n");
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &review("any")));
    hold(&h, "review-a", "a");
    h.hook("review-b", "exit 1\n");
    wfc_create(&h, "w", &[]);
    h.eventually(WAIT, "review-b failed", || branch_status(&h, &m, 1, "review-b") == "failed");
    wait_started(&h, "a");
    h.consistently(Duration::from_millis(500), "the join waits for the running branch", || {
        branch_status(&h, &m, 1, "review-a") == "running" && step_calls(&h, "synthesize").is_empty()
    });
    release(&h, "a");
    h.wait_status(1, "completed");
    want_steps(
        &h,
        &m,
        1,
        &[
            ("implement", "completed"),
            ("review", "completed"),
            ("review-a", "completed"),
            ("review-b", "failed"),
            ("synthesize", "completed"),
        ],
    );
    let want = "## review-a (stub)\n\nrename the widget\n\n## review-b (stub) (failed: exit 1)";
    let context = h.step_context(1, "review");
    let got = context.trim();
    if got != want {
        errorf!(h, "aggregate = {got:?}, want {want:?}");
    }
    want_contains(&h, "synthesize prompt", &h.captured_prompt(1, "synthesize"), &[want]);
    want_contains(&h, "review-a prompt", &h.captured_prompt(1, "review-a"), &["A as review-a with stub"]);
}

#[test]
fn TestWFC_Parallel_RequireCount() {
    subtests(&[("2", "completed"), ("3", "failed")], |&(require, status)| {
        let h = H::new();
        wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &require_count_body(require)));
        h.hook("b", "exit 7\n");
        wfc_create(&h, "w", &[]);
        h.wait_status(1, status);
        if status == "failed" {
            want_contains(
                &h,
                "error",
                &task_err(&h, 1),
                &[r#"parallel group "g": 2/3 branches succeeded (require 3): b: exit 7"#],
            );
        }
    });
}

#[test]
fn TestWFC_Parallel_SharedRequireCountNeverCancels() {
    subtests(
        &[
            ("2", &["b", "c"][..], "1/3 branches succeeded (require 2): b: exit 7, c: exit 7"),
            ("3", &["b"][..], "2/3 branches succeeded (require 3): b: exit 7"),
        ],
        |&(require, failing, want)| {
            let h = H::new();
            let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &require_count_body(require)));
            hold(&h, "a", "a");
            for branch in failing {
                h.hook(branch, "exit 7\n");
            }
            wfc_create(&h, "w", &[]);
            for branch in failing {
                h.eventually(WAIT, &format!("{branch} failed"), || branch_status(&h, &m, 1, branch) == "failed");
            }
            wait_started(&h, "a");
            h.consistently(Duration::from_millis(500), "the held branch keeps running", || {
                branch_status(&h, &m, 1, "a") == "running"
            });
            release(&h, "a");
            h.wait_status(1, "failed");
            want_contains(&h, "error", &task_err(&h, 1), &[&format!(r#"parallel group "g": {want}"#)]);
            want_steps(&h, &m, 1, &[("a", "completed")]);
        },
    );
}

#[test]
fn TestWFC_Parallel_StopReachesEveryBranch() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &review("any")));
    hold(&h, "review-a", "a");
    hold(&h, "review-b", "b");
    wfc_create(&h, "w", &[]);
    wait_started(&h, "a");
    wait_started(&h, "b");
    h.must_sakusen(&["stop", "1"]);
    h.eventually(WAIT, "both branches stop running", || {
        branch_status(&h, &m, 1, "review-a") != "running" && branch_status(&h, &m, 1, "review-b") != "running"
    });
    if !step_calls(&h, "synthesize").is_empty() {
        errorf!(h, "synthesize ran after stop");
    }
}

#[test]
fn TestWFC_Parallel_FailureOrderAndTailPreferNonCancelled() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            NO_RETRY,
            r#"  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: first, prompt: x}
            - {name: second, prompt: x}
"#,
        ),
    );
    hold(&h, "first", "first");
    h.hook("second", "echo SECOND-TAIL\nexit 3\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    want_contains(&h, "error", &task_err(&h, 1), &["first: cancelled, second: exit 3", "SECOND-TAIL"]);
}

#[test]
fn TestWFC_Parallel_AggregateRendersEveryBranchShape() {
    let h = H::new();
    h.respond("ok", "\n  OK-CONTEXT\n\n");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          require: any
          branches:
            - {name: ok, prompt: x}
            - {name: bad, prompt: x}
            - {name: empty, summarization_strategy: none, prompt: x}
      - {name: after, prompt: "ok={{steps.ok.context}}"}
"#,
        ),
    );
    h.hook("bad", "exit 1\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let want = "## ok (stub)\n\nOK-CONTEXT\n\n## bad (stub) (failed: exit 1)\n\n## empty (stub) (no context)";
    let context = h.step_context(1, "g");
    let got = context.trim();
    if got != want {
        errorf!(h, "aggregate = {got:?}, want {want:?}");
    }
    want_contains(&h, "after prompt", &h.captured_prompt(1, "after"), &["OK-CONTEXT"]);
}

#[test]
fn TestWFC_Parallel_ManualBranchContextWins() {
    let h = H::new();
    h.respond("a", "RESULT-TEXT");
    h.respond_purpose("summarize_chat", "SUMMARY-TEXT");
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: a, summarization_strategy: summarize_chat, prompt: x}
            - {name: b, prompt: x}
"#,
        ),
    );
    hold(&h, "a", "a");
    wfc_create(&h, "w", &[]);
    wait_started(&h, "a");
    let (text, is_err) = m.must_call(
        "update_step_context",
        json!({"task_id": 1, "step_name": "a", "context": "MANUAL-CONTEXT"}),
    );
    if is_err {
        fatalf!(h, "update_step_context on a running branch: {text}");
    }
    release(&h, "a");
    h.wait_status(1, "completed");
    let context = h.step_context(1, "a");
    let got = context.trim();
    if got != "MANUAL-CONTEXT" {
        errorf!(h, "branch context = {got:?}, want the published context");
    }
}

#[test]
fn TestWFC_Parallel_UpdateStepContextRejections() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: a, prompt: x}
      - name: later
        parallel:
          branches:
            - {name: z, prompt: x}
"#,
        ),
    );
    hold(&h, "a", "a");
    wfc_create(&h, "w", &[]);
    wait_started(&h, "a");
    let (text, is_err) = m.must_call("update_step_context", json!({"task_id": 1, "step_name": "g", "context": "x"}));
    if !is_err || !text.contains(r#""g" is a parallel group; branches publish their own context"#) {
        errorf!(h, "group name: isErr={is_err} text={text:?}");
    }
    let (text, is_err) = m.must_call("update_step_context", json!({"task_id": 1, "step_name": "z", "context": "x"}));
    if !is_err || !text.contains(r#"step "z" is not the active step (current: "g")"#) {
        errorf!(h, "inactive branch: isErr={is_err} text={text:?}");
    }
    release(&h, "a");
    h.wait_status(1, "completed");
}

#[test]
fn TestWFC_Parallel_SummarizeChatRunsAfterJoin() {
    let h = H::new();
    h.hook("slow", LARGE_CHAT);
    h.hook("fast", LARGE_CHAT);
    h.respond("slow", "SLOW-RESULT");
    h.respond("fast", "FAST-RESULT");
    h.respond_purpose("summarize_chat", "SUMMARY-TEXT");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: fast, summarization_strategy: summarize_chat, prompt: x}
            - {name: slow, summarization_strategy: summarize_chat, prompt: x}
"#,
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let calls = h.stub_calls("summarize_chat");
    if calls.len() != 2 {
        fatalf!(h, "summarize_chat ran {} times, want one per branch", calls.len());
    }
    for branch in ["fast", "slow"] {
        let context = h.step_context(1, branch);
        let got = context.trim();
        if got != "SUMMARY-TEXT" {
            errorf!(h, "branch {branch:?} context = {got:?}, want the summary");
        }
    }
    want_contains(&h, "aggregate", &h.step_context(1, "g"), &["SUMMARY-TEXT"]);
}

#[test]
fn TestWFC_Parallel_EmptySummaryKeepsBranchContext() {
    let h = H::new();
    h.hook("a", LARGE_CHAT);
    h.respond("a", "A-RESULT");
    h.respond_purpose("summarize_chat", "");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: a, summarization_strategy: summarize_chat, prompt: x}
"#,
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let context = h.step_context(1, "a");
    let got = context.trim();
    if got != "A-RESULT" {
        errorf!(h, "branch context = {got:?}, want the result text kept");
    }
    let calls = h.stub_calls("summarize_chat");
    if calls.len() != 1 {
        errorf!(h, "summarize_chat ran {} times, want 1", calls.len());
    }
}

#[test]
fn TestWFC_Parallel_LogsSplitPerBranch() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &review("any")));
    h.hook("review-b", "exit 1\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let log = task_log(&h, 1);
    want_contains(
        &h,
        "task log",
        &log,
        &["=== parallel review: started 2 branches ===", "=== parallel review: 1/2 succeeded ==="],
    );
    let n = log.matches("stub-stdout-decoy").count();
    if n != 2 {
        errorf!(h, "task log has {n} decoy lines, want 2 (implement and synthesize only):\n{log}");
    }
    let worktree = task_str(&h, 1, "worktree_path");
    for branch in ["review-a", "review-b"] {
        let path = format!("{}/.sakusen/logs/1/branch-{branch}.log", h.project_dir);
        if !exists(&path) {
            errorf!(h, "branch log missing: {path}");
        }
        let path = format!("{worktree}/.sakusen/output-{branch}.log");
        if !exists(&path) {
            errorf!(h, "raw output capture missing: {path}");
        }
    }
    let path = format!("{}/.sakusen/logs/1/branch-review-a.log", h.project_dir);
    let decoy = match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    };
    want_contains(&h, "branch log", &decoy, &["stub-stdout-decoy"]);

    // A group retry reports the completed branch as skipped.
    let before = h.stub_calls("step").len();
    h.must_sakusen(&["retry", "1", "--from-step", "review"]);
    h.wait_stub("step", before + 2);
    h.wait_status(1, "completed");
    want_contains(
        &h,
        "task log after retry",
        &task_log(&h, 1),
        &["=== parallel review: started 1 branches (1 previously completed, skipped) ==="],
    );
}

#[test]
fn TestWFC_Parallel_LiveOutputTagsBranchLines() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: tagged, prompt: x}
"#,
        ),
    );
    h.hook("tagged", &format!("echo LIVE-BRANCH-LINE\n{}", hold_script(&h, "tagged")));
    wfc_create(&h, "w", &[]);
    wait_started(&h, "tagged");
    h.eventually(WAIT, "tagged live line", || {
        let (text, _) = m.must_call("get_task", json!({"task_id": 1, "tail_output": 50}));
        text.contains("[tagged]") && text.contains("LIVE-BRANCH-LINE")
    });
    release(&h, "tagged");
    h.wait_status(1, "completed");
}

#[test]
fn TestWFC_Parallel_IsolationValidation() {
    let h = H::new();
    let group = |iso: &str| {
        one_workflow(&[&fill(
            "{name: g, parallel: {isolation: <>, branches: [{name: a, prompt: x}]}}",
            &[iso],
        )])
    };
    wfc_validate(
        &h,
        &[
            case("shared", group("shared")),
            case("worktree", group("worktree")),
            case("empty", group(r#""""#)),
            case("unknown", group("container"))
                .want(r#"invalid parallel.isolation "container" (must be "shared" or "worktree")"#),
        ],
    );
}

#[test]
fn TestWFC_Parallel_SharedBranchesShareWorktreeWithoutSlots() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "max_workers: 1\n",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          isolation: shared
          branches:
            - {name: a, prompt: x}
            - {name: b, prompt: x}
"#,
        ),
    );
    hold(&h, "a", "a");
    hold(&h, "b", "b");
    wfc_create(&h, "w", &[]);
    // Both running at once under max_workers: 1 means neither took a slot.
    wait_started(&h, "a");
    wait_started(&h, "b");
    release(&h, "a");
    release(&h, "b");
    h.wait_status(1, "completed");
    let worktree = real_path(&h, &task_str(&h, 1, "worktree_path"));
    for branch in ["a", "b"] {
        let calls = step_calls(&h, branch);
        if calls.len() != 1 || real_path(&h, &calls[0].cwd) != worktree {
            errorf!(h, "branch {branch:?} calls {calls:?}, want cwd {worktree:?}");
        }
    }
}

#[test]
fn TestWFC_Isolated_RunsCommitsCleansUp() {
    let h = H::new();
    h.hook("implement", "echo dirty > uncommitted.txt\n");
    h.hook("try-a", "[ ! -e uncommitted.txt ] || exit 9\necho A > try-a.txt\n");
    h.hook("try-b", "[ ! -e uncommitted.txt ] || exit 9\necho B > try-b.txt\n");
    // Checkpoint commits would commit implement's file before the fork.
    let yaml = wfc_yaml(&h, "none", "max_workers: 1\n", &isolated("1"))
        .replace("  base_branch: main\n", "  base_branch: main\n  checkpoint_commits: false\n");
    let m = wfc_run(&h, &yaml);
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");

    let wt = task_str(&h, 1, "worktree_path");
    let br = task_str(&h, 1, "branch");
    if wt.is_empty() || br.is_empty() {
        fatalf!(h, "worktree_path={wt:?} branch={br:?}");
    }
    for name in ["try-a", "try-b"] {
        let bwt = format!("{wt}-{name}");
        let bbr = format!("{br}-{name}");
        let file = format!("{name}.txt");
        if !exists(&format!("{bwt}/{file}")) {
            errorf!(h, "branch {name:?} worktree lacks {file}");
        }
        if exists(&format!("{wt}/{file}")) {
            errorf!(h, "shared worktree contains {file}");
        }
        let calls = step_calls(&h, name);
        if calls.len() != 1 || real_path(&h, &calls[0].cwd) != real_path(&h, &bwt) {
            errorf!(h, "branch {name:?} calls {calls:?}, want cwd {bwt:?}");
        }
        let log = h.must_git(&["log", "-1", "--format=%s", &bbr]);
        let subject = log.trim();
        let want = format!("sakusen: task #1 branch {name}");
        if subject != want {
            errorf!(h, "branch {name:?} commit subject = {subject:?}, want {want:?}");
        }
    }
    want_steps(
        &h,
        &m,
        1,
        &[("explore", "completed"), ("try-a", "completed"), ("try-b", "completed"), ("pick", "completed")],
    );
    want_contains(
        &h,
        "pick prompt",
        &h.captured_prompt(1, "pick"),
        &[
            &format!("A={br}-try-a @ {wt}-try-a"),
            &format!("B={br}-try-b @ {wt}-try-b"),
            "X=[][]",
        ],
    );

    h.must_sakusen(&["cleanup", "1"]);
    for path in [wt.clone(), format!("{wt}-try-a"), format!("{wt}-try-b")] {
        h.eventually(WAIT, &format!("worktree removed {path}"), || !exists(&path));
    }
    for branch in [format!("{br}-try-a"), format!("{br}-try-b")] {
        if branch_exists(&h, &branch) {
            errorf!(h, "git branch {branch} survived cleanup");
        }
    }
}

#[test]
fn TestWFC_Isolated_ForkCarriesCheckpointedWork() {
    let h = H::new();
    h.hook("implement", "echo done > implemented.txt\n");
    h.hook("try-a", "[ -e implemented.txt ] || exit 9\n");
    h.hook("try-b", "[ -e implemented.txt ] || exit 9\n");
    wfc_run(&h, &wfc_yaml(&h, "none", "", &isolated("all")));
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
}

#[test]
fn TestWFC_Isolated_MergeRemovesBranchWorktrees() {
    let h = H::new();
    h.hook("implement", "echo work > work.txt\n");
    wfc_run(&h, &wfc_yaml(&h, "merge", "", &isolated("1")));
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    h.assert_merged(1);
    let wt = task_str(&h, 1, "worktree_path");
    let br = task_str(&h, 1, "branch");
    for name in ["try-a", "try-b"] {
        let path = format!("{wt}-{name}");
        h.eventually(WAIT, &format!("branch worktree removed {path}"), || !exists(&path));
        let branch = format!("{br}-{name}");
        if branch_exists(&h, &branch) {
            errorf!(h, "git branch {branch} survived the merge");
        }
    }
}

#[test]
fn TestWFC_Isolated_CleanupKeepsBranchesOfCheckoutTask() {
    let h = H::new();
    h.must_git(&["branch", "user-branch"]);
    wfc_run(&h, &wfc_yaml(&h, "none", "", &isolated("1")));
    h.must_sakusen(&["create", "--title", "t", "--workflow", "w", "--checkout", "user-branch", "task input"]);
    h.wait_status(1, "completed");
    let wt = task_str(&h, 1, "worktree_path");
    let br = task_str(&h, 1, "branch");
    h.must_sakusen(&["cleanup", "1"]);
    h.eventually(WAIT, "branch worktree removed", || !exists(&format!("{wt}-try-a")));
    if !branch_exists(&h, &format!("{br}-try-a")) {
        errorf!(h, "git branch {br}-try-a was deleted for a checkout task");
    }
}

#[test]
fn TestWFC_Isolated_FailedBranchNotCommittedCleanTreeNoCommit() {
    let h = H::new();
    h.hook("try-a", "echo A > a.txt\nexit 1\n");
    wfc_run(&h, &wfc_yaml(&h, "none", "", &isolated("1")));
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let br = task_str(&h, 1, "branch");
    let base = h.must_git(&["rev-parse", &br]);
    for name in ["try-a", "try-b"] {
        let got = h.must_git(&["rev-parse", &format!("{br}-{name}")]);
        if got.trim() != base.trim() {
            errorf!(h, "branch {name} moved to {}, want {}", got.trim(), base.trim());
        }
    }
}

#[test]
fn TestWFC_Isolated_ThresholdSemantics() {
    subtests(&["met_still_runs_remaining", "unreachable_cancels"], |&name| {
        let h = H::new();
        if name == "met_still_runs_remaining" {
            let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &isolated("1")));
            hold(&h, "try-b", "b");
            wfc_create(&h, "w", &[]);
            h.eventually(WAIT, "try-a completed", || branch_status(&h, &m, 1, "try-a") == "completed");
            wait_started(&h, "b");
            h.consistently(Duration::from_millis(500), "remaining branch keeps running", || {
                branch_status(&h, &m, 1, "try-b") == "running"
            });
            release(&h, "b");
            h.wait_status(1, "completed");
            want_steps(&h, &m, 1, &[("try-b", "completed")]);
        } else {
            wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &isolated("2")));
            hold(&h, "try-a", "a");
            h.hook("try-b", "exit 1\n");
            wfc_create(&h, "w", &[]);
            h.wait_status(1, "failed");
            want_contains(&h, "error", &task_err(&h, 1), &["try-a: cancelled", "try-b: exit 1"]);
        }
    });
}

#[test]
fn TestWFC_Isolated_PopulationFailureFailsBranch() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    worktree-setup-commands:
      - 'case "{{worktree_path}}" in *-try-a) exit 4;; esac'
    steps:
      - name: g
        parallel:
          isolation: worktree
          require: 1
          branches:
            - {name: try-a, prompt: x}
            - {name: try-b, prompt: x}
"#,
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    want_contains(
        &h,
        "aggregate",
        &h.step_context(1, "g"),
        &["## try-a (stub) (failed: worktree setup failed", "## try-b (stub)"],
    );
    let calls = step_calls(&h, "try-a");
    if !calls.is_empty() {
        errorf!(h, "branch with a failed population spawned an agent: {calls:?}");
    }
}

#[test]
fn TestWFC_Isolated_WorktreeRequirement() {
    subtests(&["validate", "no_worktree_task"], |&name| {
        let h = H::new();
        let group = "{name: g, parallel: {isolation: worktree, branches: [{name: a, prompt: x}]}}";
        if name == "validate" {
            wfc_validate(
                &h,
                &[
                    case("workflow_pin", format!("  - name: w\n    worktree: false\n    steps:\n      - {group}\n"))
                        .want(r#"parallel group "g" sets isolation: worktree but the workflow pins worktree: false"#),
                    case("routine_pin", one_workflow(&[group]))
                        .top("routines:\n  - {name: r, schedule: \"@daily\", input: x, workflow: w, worktree: false}\n")
                        .want(r#"routine "r": workflow "w" parallel group "g" sets isolation: worktree but the routine pins worktree: false"#),
                ],
            );
        } else {
            wfc_run(&h, &wfc_yaml(&h, "none", "", &one_workflow(&[group])));
            wfc_create(&h, "w", &["--no-worktree"]);
            h.wait_status(1, "failed");
            want_contains(
                &h,
                "error",
                &task_err(&h, 1),
                &[r#"parallel group "g": isolation: worktree requires a worktree"#],
            );
        }
    });
}

#[test]
fn TestWFC_Isolated_SlotLimitServesBranchesBeforePendingTasks() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "max_workers: 1\n",
            r#"  - name: w
    steps:
      - name: g
        parallel:
          isolation: worktree
          branches:
            - {name: a, prompt: x}
            - {name: b, prompt: x}
  - name: solo
    steps:
      - {name: solo-step, prompt: x}
"#,
        ),
    );
    hold(&h, "a", "a");
    hold(&h, "b", "b");
    wfc_create(&h, "w", &[]);
    let (mut first, mut second) = ("", "");
    h.eventually(WAIT, "one branch holding the slot", || {
        if started(&h, "a") {
            (first, second) = ("a", "b");
        } else if started(&h, "b") {
            (first, second) = ("b", "a");
        }
        !first.is_empty()
    });
    h.consistently(Duration::from_millis(700), "the limit holds the other branch", || !started(&h, second));
    wfc_create(&h, "solo", &[]);
    release(&h, first);
    wait_started(&h, second);
    let calls = step_calls(&h, "solo-step");
    if !calls.is_empty() {
        errorf!(h, "pending task ran before the waiting branch: {calls:?}");
    }
    release(&h, second);
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");
}

#[test]
fn TestWFC_Isolated_ZeroLimitIsUnlimited() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "max_workers: 0\n", &isolated("all")));
    hold(&h, "try-a", "a");
    hold(&h, "try-b", "b");
    wfc_create(&h, "w", &[]);
    wait_started(&h, "a");
    wait_started(&h, "b");
    release(&h, "a");
    release(&h, "b");
    h.wait_status(1, "completed");
}

#[test]
fn TestWFC_Isolated_CancelWhileWaitingForSlot() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "max_workers: 1\n", &isolated("all")));
    hold(&h, "try-a", "a");
    hold(&h, "try-b", "b");
    wfc_create(&h, "w", &[]);
    h.eventually(WAIT, "a branch running", || started(&h, "a") || started(&h, "b"));
    h.must_sakusen(&["stop", "1"]);
    h.eventually(WAIT, "both branches leave running", || {
        branch_status(&h, &m, 1, "try-a") != "running" && branch_status(&h, &m, 1, "try-b") != "running"
    });
    if started(&h, "a") && started(&h, "b") {
        errorf!(h, "the waiting branch started despite the slot limit");
    }
}

#[test]
fn TestWFC_Retry_GroupRerunsOnlyNonCompleted() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &review("any")));
    h.respond("review-a", "A-KEPT");
    h.hook(
        "review-b",
        &fill(
            r#"marker="<>"
if [ ! -f "$marker" ]; then touch "$marker"; exit 1; fi
"#,
            &[&root_path(&h, "b-failed")],
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let before = h.stub_calls("step").len();
    h.must_sakusen(&["retry", "1", "--from-step", "review"]);
    h.wait_stub("step", before + 2);
    h.wait_status(1, "completed");
    let reran: Vec<String> = h.stub_calls("step").into_iter().skip(before).map(|c| c.step).collect();
    if reran.join(",") != "review-b,synthesize" {
        errorf!(h, "re-run steps = {reran:?}, want review-b then synthesize");
    }
    want_steps(&h, &m, 1, &[("review-a", "completed"), ("review-b", "completed")]);
    let context = h.step_context(1, "review-a");
    let got = context.trim();
    if got != "A-KEPT" {
        errorf!(h, "reused branch context = {got:?}");
    }
}

#[test]
fn TestWFC_Retry_BranchNameRejected() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &review("all")));
    h.hook("review-b", "exit 1\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    let out = h.sakusen(&["retry", "1", "--from-step", "review-b"]);
    let output = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !output.contains(r#"step "review-b" is a branch of parallel group "review"; retry the group"#) {
        errorf!(h, "exit {}, output {output:?}", out.code);
    }
}

#[test]
fn TestWFC_Retry_EarlierAndFirstStepRerunGroupInFull() {
    subtests(&["two", "one"], |&from| {
        let h = H::new();
        wfc_run(
            &h,
            &wfc_yaml(
                &h,
                "none",
                "",
                r#"  - name: w
    steps:
      - {name: one, prompt: x}
      - {name: two, prompt: x}
      - name: g
        parallel:
          branches:
            - {name: a, prompt: x}
            - {name: b, prompt: x}
"#,
            ),
        );
        wfc_create(&h, "w", &[]);
        h.wait_status(1, "completed");
        let before = h.stub_calls("step").len();
        let want = if from == "one" { 4 } else { 3 };
        h.must_sakusen(&["retry", "1", "--from-step", from]);
        h.wait_stub("step", before + want);
        h.wait_status(1, "completed");
        let got = h.stub_calls("step").len() - before;
        if got != want {
            errorf!(h, "re-ran {got} steps from {from:?}, want {want}");
        }
    });
}

#[test]
fn TestWFC_Retry_IsolatedWorktreeReuseAndRecreate() {
    let h = H::new();
    h.hook(
        "try-a",
        &fill(
            r#"marker="<>"
if [ ! -f "$marker" ]; then touch "$marker"; echo keep > uncommitted.txt; exit 1; fi
[ -f uncommitted.txt ] || exit 8
"#,
            &[&root_path(&h, "a-first")],
        ),
    );
    h.hook(
        "try-b",
        &fill(
            r#"marker="<>"
if [ ! -f "$marker" ]; then touch "$marker"; echo base > base.txt; exit 1; fi
"#,
            &[&root_path(&h, "b-first")],
        ),
    );
    let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &isolated("any")));
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    let wt = task_str(&h, 1, "worktree_path");
    let try_b = format!("{wt}-try-b");
    h.must_git(&["worktree", "remove", "--force", &try_b]);
    let before = h.stub_calls("step").len();
    h.must_sakusen(&["retry", "1", "--from-step", "explore"]);
    h.wait_stub("step", before + 2);
    h.wait_status(1, "completed");
    if !exists(&try_b) {
        errorf!(h, "missing branch worktree was not re-created");
    }
    // try-a exits 8 unless the uncommitted file survived in its reused worktree.
    want_steps(&h, &m, 1, &[("try-a", "completed"), ("try-b", "completed")]);
}

#[test]
fn TestWFC_Visibility_GetTaskAndListWorkflows() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: w
    steps:
      - name: g
        agent: other
        parallel:
          require: any
          isolation: worktree
          branches:
            - {name: a, description: branch a, prompt: x}
            - {name: b, agent: stub, prompt: x}
  - name: plain
    steps:
      - {name: only, prompt: x}
"#,
        ),
    );
    h.hook("b", "exit 1\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");

    let task = get_task(&h, &m, 1);
    let rows: Vec<String> = task["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|r| {
            let field = |key: &str| r[key].as_str().unwrap_or("").to_string();
            format!("{}/{}/{}/{}", field("name"), field("parent"), field("agent"), field("status"))
        })
        .collect();
    let got = rows.join(" ");
    let want = "g///completed a/g/other/completed b/g/stub/failed";
    if got != want {
        errorf!(h, "step rows = {got:?}, want {want:?}");
    }
    let info = task_info(&h, &m, 1);
    let statuses = &info["branch_status"];
    if statuses["a"] != "completed" || statuses["b"] != "failed" {
        errorf!(h, "branch_status = {statuses:?}");
    }
    let worktrees = &info["branch_worktrees"];
    if json_len(worktrees) != 2 {
        errorf!(h, "branch_worktrees = {worktrees:?}, want both branches");
    }

    wfc_create(&h, "plain", &[]);
    h.wait_status(2, "completed");
    let plain = task_info(&h, &m, 2);
    if !plain["branch_status"].is_null() || !plain["branch_worktrees"].is_null() {
        errorf!(h, "group-less task carries branch maps: {:?} / {:?}", plain["branch_status"], plain["branch_worktrees"]);
    }

    let workflows = list_workflows(&h, &m);
    let Some(group) = workflows.iter().find(|w| w["name"] == "w").map(|w| &w["steps"][0]).filter(|g| !g.is_null())
    else {
        fatalf!(h, "workflow w not listed: {workflows:?}");
    };
    let agent = group["agent"].as_str().unwrap_or("");
    if !agent.is_empty() {
        errorf!(h, "group agent = {agent:?}, want none");
    }
    let par = &group["parallel"];
    if par["require"] != "any" {
        errorf!(h, "parallel summary = {par:?}");
    }
    let branches = &par["branches"];
    if json_len(branches) != 2 {
        fatalf!(h, "branches = {branches:?}");
    }
    let first = &branches[0];
    if first["name"] != "a" || first["description"] != "branch a" || first["agent"] != "other" {
        errorf!(h, "first branch summary = {first:?}");
    }
}
