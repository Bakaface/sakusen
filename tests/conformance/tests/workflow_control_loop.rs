#![allow(non_snake_case)]
use conformance::prelude::*;

mod workflow_control_support;
use workflow_control_support::*;

/// impl then a check step looping back to it.
fn loop_body(looping: &str) -> String {
    fill(
        r#"  - name: w
    steps:
      - {name: impl, prompt: "iter {{loop.iteration}}/{{loop.max_iterations}}"}
      - name: check
        prompt: "check {{loop.iteration}}"
        summarization_strategy: last_message
        loop: <>
      - {name: after, prompt: "after [{{loop.iteration}}]"}
"#,
        &[looping],
    )
}

fn command_loop(command: &str, extra: &str) -> String {
    loop_body(&format!(
        "{{goto: impl, max_iterations: 3, exit_condition: {{command: {command:?}{extra}}}}}"
    ))
}

/// Spaces exit command retries one second apart.
const SHORT_BACKOFF: &str = "retry: {backoff_min: 1s, backoff_max: 1s}\n";

fn exit_condition_loop(cond: &str) -> String {
    one_workflow(&[&fill(
        "{name: s, prompt: x, loop: {goto: s, max_iterations: 1, exit_condition: {<>}}}",
        &[cond],
    )])
}

#[test]
fn TestWFC_Loop_Validation() {
    let h = H::new();
    let step = |name: &str, looping: &str| fill("{name: <>, prompt: x, loop: <>}", &[name, looping]);
    let p = "{name: p, prompt: x}";
    wfc_validate(
        &h,
        &[
            case("self_loop", one_workflow(&[&step("s", "{goto: s, max_iterations: 1}")])),
            case("unknown_goto", one_workflow(&[&step("s", "{goto: x, max_iterations: 1}")]))
                .want(r#"step "s": loop goto references unknown step "x""#),
            case("forward_goto", one_workflow(&[&step("s", "{goto: p, max_iterations: 1}"), p]))
                .want(r#"step "s": loop goto must reference an earlier step or itself (got "p" at index 1, current at 0)"#),
            case(
                "goto_branch",
                one_workflow(&[
                    "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                    &step("s", "{goto: b, max_iterations: 1}"),
                ]),
            )
            .want(r#"step "s": loop goto "b" targets a branch of parallel group "g"; target the group"#),
            case("max_zero", one_workflow(&[&step("s", "{goto: s, max_iterations: 0}")]))
                .want(r#"step "s": loop max_iterations must be >= 1"#),
            case("max_missing", one_workflow(&[&step("s", "{goto: s}")]))
                .want(r#"step "s": loop max_iterations must be >= 1"#),
            case("human", one_workflow(&["{name: s, prompt: x, human: true, loop: {goto: s, max_iterations: 1}}"]))
                .want(r#"step "s": loop steps cannot have human: true"#),
            case("tmux", one_workflow(&["{name: s, agent: tm, prompt: x, loop: {goto: s, max_iterations: 1}}"]))
                .want("loop steps cannot use a tmux-mode agent"),
            case(
                "fanout_in_range",
                one_workflow(&[
                    p,
                    "{name: f, fanout: {from: p, workflow: w}}",
                    &step("s", "{goto: p, max_iterations: 1}"),
                ]),
            )
            .want(r#"step "s": loop range contains fanout step "f" (a fanout cannot sit inside a loop)"#),
            case(
                "overlap",
                one_workflow(&[
                    "{name: a, prompt: x}",
                    "{name: b, prompt: x}",
                    &step("c", "{goto: a, max_iterations: 1}"),
                    &step("d", "{goto: b, max_iterations: 1}"),
                ]),
            )
            .want(r#"step "d": loop range [1..3] overlaps with step "c" range [0..2]"#),
            case(
                "shared_boundary_allowed",
                one_workflow(&[
                    "{name: a, prompt: x}",
                    &step("b", "{goto: a, max_iterations: 1}"),
                    &step("c", "{goto: b, max_iterations: 1}"),
                ]),
            ),
            case(
                "shared_start_allowed",
                one_workflow(&[
                    "{name: a, prompt: x}",
                    &step("b", "{goto: a, max_iterations: 1}"),
                    &step("c", "{goto: a, max_iterations: 1}"),
                ]),
            ),
        ],
    );
}

#[test]
fn TestWFC_Loop_RunsToMaxAndFallsThrough() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &loop_body("{goto: impl, max_iterations: 2}")));
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "check").len();
    if n != 2 {
        errorf!(h, "check ran {n} times, want 2 (max_iterations passes)");
    }
    want_contains(&h, "impl prompt", &h.captured_prompt(1, "impl"), &["iter 1/2"]);
    want_contains(&h, "after prompt", &h.captured_prompt(1, "after"), &["after [0]"]);
    want_contains(
        &h,
        "task log",
        &task_log(&h, 1),
        &[r#"=== Loop "check" completed after 2 iteration(s) (max 2) ==="#],
    );
}

#[test]
fn TestWFC_Loop_CompletionLogCountsPasses() {
    let h = H::new();
    h.respond("check", "DONE");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &loop_body("{goto: impl, max_iterations: 5, exit_condition: {step_output_contains: check, marker: DONE}}"),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "check").len();
    if n != 1 {
        errorf!(h, "check ran {n} times, want 1 (the marker exits on the first pass)");
    }
    want_contains(
        &h,
        "task log",
        &task_log(&h, 1),
        &[r#"=== Loop "check" completed after 1 iteration(s) (max 5) ==="#],
    );
    let (text, is_err) = h.mcp().must_call("get_task", json!({"task_id": 1, "include_step_passes": true}));
    if is_err {
        fatalf!(h, "get_task with include_step_passes failed: {text}");
    }
    let result: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let condition = &result["step_passes"]["check"][0]["exit_gate"]["condition"];
    if condition != "step_output_contains" {
        errorf!(h, "check pass 1 exit_gate.condition {condition}, want \"step_output_contains\": {result}");
    }
}

#[test]
fn TestWFC_Loop_OnMaxFailAfterNthPass() {
    let h = H::new();
    h.respond("check", "not done");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &loop_body("{goto: impl, max_iterations: 2, on_max_iterations: fail, exit_condition: {step_output_contains: check, marker: DONE}}"),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    let n = step_calls(&h, "check").len();
    if n != 2 {
        errorf!(h, "check ran {n} times, want 2 (the task fails after the second pass)");
    }
    want_contains(
        &h,
        "error",
        &task_err(&h, 1),
        &[r#"loop on step "check" reached max_iterations (2) without meeting its exit condition"#],
    );
}

#[test]
fn TestWFC_Loop_JumpRerunsGroupInFullAndKeepsLaterOutput() {
    let h = H::new();
    h.hook(
        "check",
        &fill(
            r#"state="<>"
c=$(cat "$state" 2>/dev/null || echo 0); c=$((c+1)); echo $c > "$state"
if [ "$c" -ge 2 ]; then printf 'STOP' > "$CONF_RESPONSES_DIR/step-check.txt"; fi
"#,
            &[&root_path(&h, "c")],
        ),
    );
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
            - {name: a, prompt: "saw [{{steps.check.output}}]"}
      - name: check
        loop: {goto: g, max_iterations: 3, exit_condition: {step_output_contains: check, marker: STOP}}
        prompt: x
"#,
        ),
    );
    h.respond("check", "CHECK-OUTPUT");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "a").len();
    if n != 2 {
        errorf!(h, "branch ran {n} times, want 2");
    }
    want_contains(
        &h,
        "second-pass branch prompt",
        &h.captured_prompt(1, "a"),
        &["saw [CHECK-OUTPUT]"],
    );
}

#[test]
fn TestWFC_Loop_RetryResetsCounter() {
    let h = H::new();
    h.hook(
        "after",
        &fill(
            r#"m="<>"
if [ ! -f "$m" ]; then touch "$m"; exit 1; fi
"#,
            &[&root_path(&h, "after-failed")],
        ),
    );
    wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &loop_body("{goto: impl, max_iterations: 2}")));
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    let before = h.stub_calls("step").len();
    h.must_sakusen(&["retry", "1", "--from-step", "impl"]);
    h.wait_stub("step", 2 * before);
    h.wait_status(1, "completed");
    let got = h.stub_calls("step").len() - before;
    if got != before {
        errorf!(h, "retry ran {got} steps, want {before} (the same full loop as the first run)");
    }
}

#[test]
fn TestWFC_Loop_OnMaxValidation() {
    let h = H::new();
    let step = |looping: &str| one_workflow(&[&fill("{name: s, prompt: x, loop: <>}", &[looping])]);
    wfc_validate(
        &h,
        &[
            case("continue", step("{goto: s, max_iterations: 1, on_max_iterations: continue}")),
            case(
                "fail_with_condition",
                step("{goto: s, max_iterations: 1, on_max_iterations: fail, exit_condition: {step_output_empty: s}}"),
            ),
            case("bogus", step("{goto: s, max_iterations: 1, on_max_iterations: bogus}"))
                .want(r#"step "s": loop on_max_iterations must be "fail" or "continue" (got "bogus")"#),
            case("fail_without_condition", step("{goto: s, max_iterations: 1, on_max_iterations: fail}"))
                .want(r#"step "s": loop on_max_iterations "fail" requires an exit_condition"#),
        ],
    );
}

#[test]
fn TestWFC_Loop_OnMaxFailWithoutMatchFailsTask() {
    let h = H::new();
    h.respond("check", "not done");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &loop_body("{goto: impl, max_iterations: 1, on_max_iterations: fail, exit_condition: {step_output_contains: check, marker: DONE}}"),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    want_contains(
        &h,
        "error",
        &task_err(&h, 1),
        &[r#"loop on step "check" reached max_iterations (1) without meeting its exit condition"#],
    );
    want_contains(
        &h,
        "task log",
        &task_log(&h, 1),
        &[r#"=== Loop "check" reached max_iterations (1) without meeting its exit condition ==="#],
    );
    if !step_calls(&h, "after").is_empty() {
        errorf!(h, "later step ran after the loop failed");
    }
}

#[test]
fn TestWFC_Loop_OnMaxFailMatchOnCappingPassExits() {
    let h = H::new();
    h.respond("check", "not done");
    h.hook(
        "check",
        &fill(
            r#"state="<>"
c=$(cat "$state" 2>/dev/null || echo 0); c=$((c+1)); echo $c > "$state"
if [ "$c" -ge 2 ]; then printf 'DONE' > "$CONF_RESPONSES_DIR/step-check.txt"; fi
"#,
            &[&root_path(&h, "c")],
        ),
    );
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &loop_body("{goto: impl, max_iterations: 2, on_max_iterations: fail, exit_condition: {step_output_contains: check, marker: DONE}}"),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "check").len();
    if n != 2 {
        errorf!(h, "check ran {n} times, want 2 (the match on the second pass exits)");
    }
    if step_calls(&h, "after").len() != 1 {
        errorf!(h, "the step after the loop did not run once");
    }
}

#[test]
fn TestWFC_Loop_ContinueSkipsConditionOnCappingPass() {
    let h = H::new();
    h.hook("check", &fill("echo called >> \"<>\"\n", &[&root_path(&h, "calls")]));
    let gate = root_path(&h, "gate.sh");
    let gate_calls = root_path(&h, "gate-calls");
    h.write_file(&gate, &fill("#!/bin/bash\necho x >> \"<>\"\nexit 1\n", &[&gate_calls]));
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &loop_body(&fill(
                r#"{goto: impl, max_iterations: 2, exit_condition: {command: "bash <>"}}"#,
                &[&gate],
            )),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let passes = step_calls(&h, "check").len();
    let got = read_lines(&h, &gate_calls).len();
    if passes < 2 || got != passes - 1 {
        errorf!(h, "exit command ran {got} times over {passes} passes, want every pass but the capping one");
    }
}

#[test]
fn TestWFC_ExitCondition_Validation() {
    let h = H::new();
    wfc_validate(
        &h,
        &[
            case("empty_ok", exit_condition_loop("step_output_empty: s")),
            case("contains_ok", exit_condition_loop("step_output_contains: s, marker: M")),
            case("none", exit_condition_loop(r#"marker: """#))
                .want(r#"step "s": exit_condition must set step_output_empty, step_output_contains or command"#),
            case("blank_marker", exit_condition_loop(r#"step_output_contains: s, marker: " ""#))
                .want("exit_condition step_output_contains requires a non-empty marker"),
            case("marker_alone", exit_condition_loop("step_output_empty: s, marker: M"))
                .want("exit_condition marker requires step_output_contains"),
            case("unknown_empty", exit_condition_loop("step_output_empty: x"))
                .want(r#"exit_condition step_output_empty references unknown step "x""#),
            case("unknown_contains", exit_condition_loop("step_output_contains: x, marker: M"))
                .want(r#"exit_condition step_output_contains references unknown step "x""#),
            case(
                "branch_ok",
                one_workflow(&[
                    "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                    "{name: s, prompt: x, loop: {goto: s, max_iterations: 1, exit_condition: {step_output_empty: b}}}",
                ]),
            ),
        ],
    );
}

#[test]
fn TestWFC_Loop_ExitsOnEmptyOutput() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "merge",
            "",
            r#"  - name: w
    steps:
      - {name: impl, prompt: "Do the work"}
      - name: check
        prompt: "Check"
        summarization_strategy: none
        loop:
          goto: impl
          max_iterations: 5
          exit_condition: {step_output_empty: check}
"#,
        ),
    );
    h.hook("impl", "echo work >> work.txt\n");
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "check").len();
    if n != 1 {
        errorf!(h, "check ran {n} times, want 1 (an empty output exits at once)");
    }
    h.assert_merged(1);
}

#[test]
fn TestWFC_Loop_NonEmptyOutputKeepsLooping() {
    let h = H::new();
    h.respond("check", "still working");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &loop_body("{goto: impl, max_iterations: 2, exit_condition: {step_output_empty: check}}"),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "check").len();
    if n < 2 {
        errorf!(h, "check ran {n} times, want the loop to run on past the first pass");
    }
}

#[test]
fn TestWFC_Loop_ContainsMarkerIsCaseSensitive() {
    let h = H::new();
    h.respond("check", "the marker done is lowercase");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &loop_body("{goto: impl, max_iterations: 2, exit_condition: {step_output_contains: check, marker: DONE}}"),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "check").len();
    if n < 2 {
        errorf!(h, "check ran {n} times, want the loop to run on past the first pass (lowercase marker must not match)");
    }
}

#[test]
fn TestWFC_Loop_ExitConditionOnBranchOutput() {
    let h = H::new();
    h.respond("a", "BRANCH-DONE");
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
      - name: check
        prompt: x
        loop: {goto: g, max_iterations: 3, exit_condition: {step_output_contains: a, marker: BRANCH-DONE}}
"#,
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let n = step_calls(&h, "check").len();
    if n != 1 {
        errorf!(h, "check ran {n} times, want 1");
    }
}

#[test]
fn TestWFC_ExitCommand_Validation() {
    let h = H::new();
    wfc_validate(
        &h,
        &[
            case("ok", exit_condition_loop(r#"command: "true", stdin_from: s, timeout: 200ms"#)),
            case("blank", exit_condition_loop(r#"command: " ""#)).want("exit_condition command must not be blank"),
            case("stdin_without_command", exit_condition_loop("step_output_empty: s, stdin_from: s"))
                .want("exit_condition stdin_from requires command"),
            case("timeout_without_command", exit_condition_loop("step_output_empty: s, timeout: 1s"))
                .want("exit_condition timeout requires command"),
            case("unknown_stdin", exit_condition_loop(r#"command: "true", stdin_from: x"#))
                .want(r#"exit_condition stdin_from references unknown step "x""#),
            case("zero_timeout", exit_condition_loop(r#"command: "true", timeout: 0s"#))
                .want(r#"exit_condition timeout "0s" must be > 0"#),
            case("negative_timeout", exit_condition_loop(r#"command: "true", timeout: "-1s""#))
                .want(r#"exit_condition timeout "-1s" must be > 0"#),
        ],
    );
}

#[test]
fn TestWFC_ExitCommand_EnvCwdStdinAndExit() {
    let h = H::new();
    h.respond("check", "CTX-FOR-STDIN");
    let out = root_path(&h, "cmd.out");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            &command_loop(
                &fill(
                    r#"{ printf 'cwd=%s\niter=%s\npurpose=%s\nagent=[%s]\nstdin=' "$PWD" "$SAKUSEN_LOOP_ITERATION" "$SAKUSEN_PURPOSE" "${SAKUSEN_AGENT:-}"; cat; echo; } >> <>; [ "$SAKUSEN_LOOP_ITERATION" -ge 1 ]"#,
                    &[&out],
                ),
                ", stdin_from: check",
            ),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "completed");
    let worktree = task_str(&h, 1, "worktree_path");
    let body = read_lines(&h, &out).join("\n");
    want_contains(
        &h,
        "command record",
        &body,
        &[
            &format!("cwd={}", real_path(&h, &worktree)),
            "iter=0",
            "iter=1",
            "purpose=loop_exit",
            "agent=[]",
            "stdin=CTX-FOR-STDIN",
        ],
    );
    let n = step_calls(&h, "check").len();
    if n != 2 {
        errorf!(h, "check ran {n} times, want 2 (exit 1 continues, exit 0 stops)");
    }
    want_contains(
        &h,
        "task log",
        &task_log(&h, 1),
        &["exited 1, continuing loop", "exited 0, exiting loop"],
    );
}

#[test]
fn TestWFC_ExitCommand_FailuresFailTask() {
    subtests(
        &[
            (
                "other_exit",
                "echo CMD-OUT; exit 5",
                "",
                "`echo CMD-OUT; exit 5` exited 5 (want 0 to exit the loop or 1 to continue) (after 3 attempts)",
            ),
            (
                "missing_binary",
                "no-such-binary-xyz",
                "",
                "exited 127 (want 0 to exit the loop or 1 to continue) (after 3 attempts)",
            ),
            ("timeout", "sleep 10", ", timeout: 200ms", "timed out after 200ms (after 3 attempts)"),
        ],
        |&(name, command, extra, want)| {
            let h = H::new();
            wfc_run(&h, &wfc_yaml(&h, "none", SHORT_BACKOFF, &command_loop(command, extra)));
            wfc_create(&h, "w", &[]);
            h.wait_status(1, "failed");
            let msg = task_err(&h, 1);
            want_contains(&h, "error", &msg, &[r#"step "check": loop exit command "#, want]);
            if name == "other_exit" {
                want_contains(&h, "error tail", &msg, &["CMD-OUT"]);
                want_contains(
                    &h,
                    "task log",
                    &task_log(&h, 1),
                    &[
                        "Loop exit: command output (tail):",
                        "CMD-OUT",
                        "(attempt 1/3), retrying in",
                        "(attempt 2/3), retrying in",
                    ],
                );
            }
            if !step_calls(&h, "after").is_empty() {
                errorf!(h, "later step ran after the exit command failed");
            }
        },
    );
}

#[test]
fn TestWFC_ExitCommand_OutputTailTruncated() {
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            SHORT_BACKOFF,
            &command_loop(r#"for i in $(seq 1 3000); do echo "line-$i-padding-padding"; done; exit 5"#, ""),
        ),
    );
    wfc_create(&h, "w", &[]);
    h.wait_status(1, "failed");
    let msg = task_err(&h, 1);
    if msg.len() > 3000 {
        errorf!(h, "error is {} bytes, want the output tail capped at about 2 KiB", msg.len());
    }
    want_contains(&h, "error", &msg, &["line-3000-"]);
    let log = task_log(&h, 1);
    want_contains(&h, "task log", &log, &["... (truncated)", "line-3000-"]);
    if log.contains("line-1-padding") {
        errorf!(h, "task log carries the start of the output, want only the tail");
    }
}
