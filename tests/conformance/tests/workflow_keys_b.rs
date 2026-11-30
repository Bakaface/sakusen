#![allow(non_snake_case)]
use conformance::prelude::*;

/// One `sakusen validate` run. Steps and extra workflows are YAML flow
/// mappings; `want` is a required output fragment, or empty when the config is
/// valid.
#[derive(Default)]
struct WkeyCase {
    name: String,
    wf_keys: String,
    steps: Vec<String>,
    extra: Vec<String>,
    /// Project-tier top-level keys, written before `workflows:`.
    top: String,
    file_only: bool,
    want: String,
}

fn case<S: AsRef<str>>(name: impl Into<String>, steps: &[S]) -> WkeyCase {
    WkeyCase {
        name: name.into(),
        steps: steps.iter().map(|s| s.as_ref().to_string()).collect(),
        ..WkeyCase::default()
    }
}

impl WkeyCase {
    fn wf_keys(mut self, keys: &str) -> Self {
        self.wf_keys = keys.to_string();
        self
    }

    fn extra(mut self, workflow: &str) -> Self {
        self.extra.push(workflow.to_string());
        self
    }

    fn top(mut self, keys: &str) -> Self {
        self.top = keys.to_string();
        self
    }

    fn file_only(mut self) -> Self {
        self.file_only = true;
        self
    }

    fn want(mut self, want: impl Into<String>) -> Self {
        self.want = want.into();
        self
    }
}

const WK_P: &str = "{name: p, prompt: x}";
const WK_CHILD: &str = "{name: c, steps: [{name: cs, prompt: x}]}";
// Can be needed by another node, which requires on_complete: merge.
const WK_MERGE_CHILD: &str = "{name: c, on_complete: merge, steps: [{name: cs, prompt: x}]}";

fn wkey_yaml(c: &WkeyCase) -> String {
    let mut b = String::from(
        "default_agent: stub\nagents:\n  stub: {mode: headless, command: \"true\"}\n  tm: {mode: tmux, command: \"true\"}\n",
    );
    if !c.top.is_empty() {
        b.push_str(&format!("{}\n", c.top));
    }
    b.push_str("workflows:\n  - name: w\n");
    if !c.wf_keys.is_empty() {
        b.push_str(&format!("    {}\n", c.wf_keys));
    }
    b.push_str("    steps:\n");
    for s in &c.steps {
        b.push_str(&format!("      - {s}\n"));
    }
    for w in &c.extra {
        b.push_str(&format!("  - {w}\n"));
    }
    b
}

fn wkey_validate(h: &H, cases: &[WkeyCase]) {
    for (i, c) in cases.iter().enumerate() {
        h.sub(&c.name, || {
            let rel = format!("cases/{i}/.sakusen.yml");
            h.write_file(&rel, &wkey_yaml(c));
            let mut args = vec!["validate"];
            if c.file_only {
                args.push("--file-only");
            }
            args.push(&rel);
            let out = h.sakusen(&args);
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

#[test]
fn TestWKeyB_Advance_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("auto_on_headless", &["{name: a, prompt: x, advance: auto}"]),
            case(
                "explicit_on_tmux",
                &["{name: a, agent: tm, prompt: x, advance: explicit}"],
            ),
            case("invalid", &["{name: a, prompt: x, advance: sometimes}"])
                .want(r#"step "a": invalid advance "sometimes" (must be "auto" or "explicit")"#),
            case(
                "explicit_with_human",
                &["{name: a, agent: tm, prompt: x, human: true, advance: explicit}"],
            )
            .want(
                r#"step "a": advance: explicit cannot be combined with human: true (a human step never auto-advances)"#,
            ),
            case(
                "explicit_on_headless",
                &["{name: a, prompt: x, advance: explicit}"],
            )
            .want(r#"workflow "w" step "a": advance: explicit requires a tmux-mode agent"#),
            case(
                "group_rejects_auto",
                &["{name: g, advance: auto, parallel: {branches: [{name: b, prompt: x}]}}"],
            )
            .want(r#"step "g": a parallel group cannot set advance (it belongs on a branch)"#),
            case(
                "branch_rejects_auto",
                &["{name: g, parallel: {branches: [{name: b, prompt: x, advance: auto}]}}"],
            )
            .want(r#"step "g": branch "b" cannot set advance"#),
            case(
                "fanout_rejects_auto",
                &[
                    WK_P,
                    "{name: f, advance: auto, fanout: {from: p, workflow: c}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout step cannot set advance (a fanout runs no agent)"#),
        ],
    );
}

#[test]
fn TestWKeyB_Advance_ReportedByListWorkflows() {
    let h = H::new();
    h.write_config(&wkey_yaml(&case(
        "",
        &["{name: a, agent: tm, prompt: x, advance: explicit}"],
    )));
    h.start_daemon();
    let (text, is_err) = h
        .mcp()
        .must_call("list_workflows", json!({"project_path": h.project_dir}));
    if is_err
        || !text.contains(r#""advance":"explicit""#) && !text.contains(r#""advance": "explicit""#)
    {
        errorf!(h, "list_workflows: isErr={is_err} text={text:?}");
    }
}

#[test]
fn TestWKeyB_AgentModeChecks_NeedAllTiers() {
    let h = H::new();
    let child_tm = "{name: ct, steps: [{name: cs, agent: gtm, prompt: x}]}";
    let cases = [
        case(
            "advance_explicit_headless",
            &["{name: a, agent: ghl, prompt: x, advance: explicit}"],
        )
        .want(r#"workflow "w" step "a": advance: explicit requires a tmux-mode agent"#),
        case(
            "loop_on_tmux",
            &["{name: a, agent: gtm, prompt: x, loop: {goto: a, max_iterations: 1}}"],
        )
        .want(r#"workflow "w" step "a": loop steps cannot use a tmux-mode agent"#),
        case(
            "branch_on_tmux",
            &["{name: g, parallel: {branches: [{name: b, agent: gtm, prompt: x}]}}"],
        )
        .want(r#"workflow "w" step "g" branch "b": parallel branches cannot use a tmux-mode agent "gtm""#),
        case(
            "branch_inherits_group_tmux",
            &["{name: g, agent: gtm, parallel: {branches: [{name: b, prompt: x}]}}"],
        )
        .want(r#"workflow "w" step "g" branch "b": parallel branches cannot use a tmux-mode agent "gtm""#),
        case(
            "fanout_child_tmux",
            &[WK_P, "{name: f, fanout: {from: p, workflow: ct}}"],
        )
        .extra(child_tm)
        .want(r#"workflow "w" step "f": fanout workflow "ct" step "cs" resolves to a tmux-mode agent (fanout children must run headless)"#),
        case(
            "fanout_node_child_tmux",
            &["{name: f, fanout: {workflow: ct, nodes: [{name: n, input: i}]}}"],
        )
        .extra(child_tm)
        .want(r#"workflow "w" step "f": fanout node "n" workflow "ct" step "cs" resolves to a tmux-mode agent (fanout children must run headless)"#),
    ];
    h.write_global_config(
        "agents:\n  gtm: {mode: tmux, command: \"true\"}\n  ghl: {mode: headless, command: \"true\"}\n",
    );
    for (i, c) in cases.iter().enumerate() {
        h.sub(&c.name, || {
            let rel = format!("cases/{i}/.sakusen.yml");
            h.write_file(&rel, &wkey_yaml(c));
            let file_only = h.sakusen(&["validate", "--file-only", &rel]);
            if file_only.code != 0 {
                errorf!(
                    h,
                    "--file-only: exit {}: {}{}",
                    file_only.code,
                    file_only.stdout,
                    file_only.stderr
                );
            }
            let out = h.sakusen(&["validate", &rel]);
            let output = format!("{}{}", out.stdout, out.stderr);
            if out.code == 0 || !output.contains(&c.want) {
                errorf!(
                    h,
                    "merged: exit {}, output {output:?}, want {:?}",
                    out.code,
                    c.want
                );
            }
        });
    }
}

#[test]
fn TestWKeyB_SummarizationStrategy_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "last_message",
                &["{name: a, prompt: x, summarization_strategy: last_message}"],
            ),
            case(
                "summarize_chat",
                &["{name: a, prompt: x, summarization_strategy: summarize_chat}"],
            ),
            case(
                "none",
                &["{name: a, prompt: x, summarization_strategy: none}"],
            ),
            case(
                "last_message_on_tmux_loads",
                &["{name: a, agent: tm, prompt: x, summarization_strategy: last_message}"],
            ),
            case(
                "invalid",
                &["{name: a, prompt: x, summarization_strategy: z}"],
            )
            .want(r#"step "a": invalid summarization_strategy "z" (must be "last_message", "summarize_chat", or "none")"#),
            case(
                "invalid_on_branch",
                &["{name: g, parallel: {branches: [{name: b, prompt: x, summarization_strategy: z}]}}"],
            )
            .want(r#"step "g": branch "b": invalid summarization_strategy "z""#),
            case(
                "group_rejects",
                &["{name: g, summarization_strategy: none, parallel: {branches: [{name: b, prompt: x}]}}"],
            )
            .want(r#"step "g": a parallel group cannot set summarization_strategy (it belongs on a branch)"#),
            case(
                "fanout_rejects",
                &[
                    WK_P,
                    "{name: f, summarization_strategy: none, fanout: {from: p, workflow: c}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout step cannot set summarization_strategy (a fanout runs no agent)"#),
        ],
    );
}

#[test]
fn TestWKeyB_SummarizationStrategy_Defaults() {
    let h = H::new();
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: stub
agents:
  stub: {{mode: headless, command: "{stub}"}}
summarizer:
  agent: stub
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: w
    steps:
      - {{name: plain, prompt: x}}
      - name: g
        parallel:
          branches:
            - {{name: branch, prompt: x}}
"#
    ));
    h.respond("plain", "RAW-PLAIN\n");
    h.respond("branch", "RAW-BRANCH\n");
    h.respond_purpose("summarize_chat", "SUMMARISED\n");
    // A summary replaces a non-blank result only when the chat reaches 4096 bytes.
    let long_chat = r"head -c 5000 /dev/zero | tr '\0' a; echo";
    h.hook("plain", long_chat);
    h.hook("branch", long_chat);
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "w", "input"]);
    h.wait_status(1, "completed");

    let got = h.step_context(1, "plain");
    if !got.contains("SUMMARISED") {
        errorf!(
            h,
            "ordinary step context = {got:?}, want the summarizer's text"
        );
    }
    let got = h.step_context(1, "branch");
    if !got.contains("RAW-BRANCH") {
        errorf!(
            h,
            "branch context = {got:?}, want the branch's last message"
        );
    }
}

#[test]
fn TestWKeyB_SummarizationPrompt_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "literal",
                &[r#"{name: a, prompt: x, summarization_prompt: "digest {{chat}}"}"#],
            ),
            case(
                "missing_include",
                &[r#"{name: a, prompt: x, summarization_prompt: "{{prompt.nope}}"}"#],
            )
            .want(r#"workflow "w": step "a": summarization_prompt: "#),
            case(
                "missing_include_on_branch",
                &[r#"{name: g, parallel: {branches: [{name: b, prompt: x, summarization_prompt: "{{prompt.nope}}"}]}}"#],
            )
            .want(r#"workflow "w": step "g": branch "b": summarization_prompt: "#),
            case(
                "group_rejects",
                &["{name: g, summarization_prompt: d, parallel: {branches: [{name: b, prompt: x}]}}"],
            )
            .want(r#"step "g": a parallel group cannot set summarization_prompt (it belongs on a branch)"#),
            case(
                "fanout_rejects",
                &[
                    WK_P,
                    "{name: f, summarization_prompt: d, fanout: {from: p, workflow: c}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout step cannot set summarization_prompt (a fanout runs no agent)"#),
        ],
    );
}

#[test]
fn TestWKeyB_RequireContext_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "on_step",
                &["{name: a, agent: tm, prompt: x, require_context: true}"],
            ),
            case(
                "ignored_on_headless",
                &["{name: a, prompt: x, require_context: true}"],
            ),
            case(
                "group_rejects",
                &["{name: g, require_context: true, parallel: {branches: [{name: b, prompt: x}]}}"],
            )
            .want(
                r#"step "g": a parallel group cannot set require_context (it belongs on a branch)"#,
            ),
            case(
                "fanout_rejects",
                &[
                    WK_P,
                    "{name: f, require_context: true, fanout: {from: p, workflow: c}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout step cannot set require_context (a fanout runs no agent)"#),
        ],
    );
}

const WK_REMOVED_TMUX: &str = "field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"tmux\" or \"headless\"";
const WK_REMOVED_PRINT: &str = "field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"headless\" (print) or \"tmux\"";

#[test]
fn TestWKeyB_RemovedKeys_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("workflow_tmux", &[WK_P])
                .wf_keys("tmux: true")
                .want(format!("workflow {WK_REMOVED_TMUX}")),
            case("workflow_print", &[WK_P])
                .wf_keys("print: true")
                .want(format!("workflow {WK_REMOVED_PRINT}")),
            case("step_tmux", &["{name: a, prompt: x, tmux: true}"])
                .want(format!("step {WK_REMOVED_TMUX}")),
            case("step_print", &["{name: a, prompt: x, print: true}"])
                .want(format!("step {WK_REMOVED_PRINT}")),
            case(
                "step_allowed_summarization_models",
                &["{name: a, prompt: x, allowed_summarization_models: [m]}"],
            )
            .want("step field `allowed_summarization_models` was removed: summarization now runs the top-level `summarizer:` command; pick the model inside that command"),
        ],
    );
}

#[test]
fn TestWKeyB_RemovedKeys_RejectedAtLoad() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.write_config(&wkey_yaml(&case("", &[WK_P]).wf_keys("tmux: true")));
    let out = h.sakusen(&["create", "--title", "t", "--workflow", "w", "input"]);
    let output = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !output.contains(&format!("workflow {WK_REMOVED_TMUX}")) {
        errorf!(h, "create: exit {}, output {output:?}", out.code);
    }
}

#[test]
fn TestWKeyB_LoopGoto_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "earlier_step",
                &[WK_P, "{name: a, prompt: x, loop: {goto: p, max_iterations: 2}}"],
            ),
            case(
                "self",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 2}}"],
            ),
            case(
                "shared_endpoint",
                &[
                    WK_P,
                    "{name: a, prompt: x, loop: {goto: p, max_iterations: 2}}",
                    "{name: b, prompt: x, loop: {goto: a, max_iterations: 2}}",
                ],
            ),
            case(
                "separate_self_loops",
                &[
                    "{name: a, prompt: x, loop: {goto: a, max_iterations: 2}}",
                    "{name: b, prompt: x, loop: {goto: b, max_iterations: 2}}",
                ],
            ),
            case(
                "unknown",
                &["{name: a, prompt: x, loop: {goto: nope, max_iterations: 2}}"],
            )
            .want(r#"step "a": loop goto references unknown step "nope""#),
            case(
                "branch_target",
                &[
                    "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                    "{name: a, prompt: x, loop: {goto: b, max_iterations: 2}}",
                ],
            )
            .want(r#"step "a": loop goto "b" targets a branch of parallel group "g"; target the group"#),
            case(
                "forward",
                &[
                    "{name: a, prompt: x, loop: {goto: z, max_iterations: 2}}",
                    "{name: z, prompt: x}",
                ],
            )
            .want(r#"step "a": loop goto must reference an earlier step or itself (got "z" at index 1, current at 0)"#),
            case(
                "range_contains_fanout",
                &[
                    WK_P,
                    "{name: f, fanout: {from: p, workflow: c}}",
                    "{name: a, prompt: x, loop: {goto: p, max_iterations: 2}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "a": loop range contains fanout step "f" (a fanout cannot sit inside a loop)"#),
            case(
                "tmux_step",
                &["{name: a, agent: tm, prompt: x, loop: {goto: a, max_iterations: 2}}"],
            )
            .want(r#"workflow "w" step "a": loop steps cannot use a tmux-mode agent"#),
            case(
                "partial_overlap",
                &[
                    WK_P,
                    "{name: q, prompt: x}",
                    "{name: a, prompt: x, loop: {goto: p, max_iterations: 2}}",
                    "{name: b, prompt: x, loop: {goto: q, max_iterations: 2}}",
                ],
            )
            .want(r#"step "b": loop range [1..3] overlaps with step "a" range [0..2]"#),
            case(
                "contains_self_loop",
                &[
                    WK_P,
                    "{name: s, prompt: x, loop: {goto: s, max_iterations: 2}}",
                    "{name: a, prompt: x, loop: {goto: p, max_iterations: 2}}",
                ],
            )
            .want(r#"step "a": loop range [0..2] overlaps with step "s" range [1..1]"#),
        ],
    );
}

#[test]
fn TestWKeyB_LoopMaxIterations_Validation() {
    let h = H::new();
    let want = r#"step "a": loop max_iterations must be >= 1"#;
    wkey_validate(
        &h,
        &[
            case(
                "one",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 1}}"],
            ),
            case("missing", &["{name: a, prompt: x, loop: {goto: a}}"]).want(want),
            case(
                "zero",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 0}}"],
            )
            .want(want),
            case(
                "negative",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: -1}}"],
            )
            .want(want),
        ],
    );
}

#[test]
fn TestWKeyB_LoopOnMaxIterations_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "continue",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 1, on_max_iterations: continue}}"],
            ),
            case(
                "fail_with_exit_condition",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 1, on_max_iterations: fail, exit_condition: {step_context_empty: a}}}"],
            ),
            case(
                "invalid",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 1, on_max_iterations: stop}}"],
            )
            .want(r#"step "a": loop on_max_iterations must be "fail" or "continue" (got "stop")"#),
            case(
                "fail_without_exit_condition",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 1, on_max_iterations: fail}}"],
            )
            .want(r#"step "a": loop on_max_iterations "fail" requires an exit_condition"#),
        ],
    );
}

fn wk_loop_exit(body: &str) -> Vec<String> {
    vec![
        [
            "{name: a, prompt: x, loop: {goto: a, max_iterations: 1, exit_condition: {",
            body,
            "}}}",
        ]
        .concat(),
    ]
}

#[test]
fn TestWKeyB_LoopExitCondition_Validation() {
    let h = H::new();
    let branch_group = "{name: g, parallel: {branches: [{name: b, prompt: x}]}}";
    wkey_validate(
        &h,
        &[
            case("empty_names_step", &wk_loop_exit("step_context_empty: a")),
            case(
                "empty_names_branch",
                &[
                    branch_group,
                    "{name: a, prompt: x, loop: {goto: a, max_iterations: 1, exit_condition: {step_context_empty: b}}}",
                ],
            ),
            case(
                "all_forms_combined",
                &wk_loop_exit(r#"step_context_empty: a, step_context_contains: a, marker: m, command: "true""#),
            ),
            case(
                "none_set",
                &["{name: a, prompt: x, loop: {goto: a, max_iterations: 1, exit_condition: {}}}"],
            )
            .want(r#"step "a": exit_condition must set step_context_empty, step_context_contains or command"#),
            case("empty_unknown", &wk_loop_exit("step_context_empty: nope"))
                .want(r#"step "a": exit_condition step_context_empty references unknown step "nope""#),
        ],
    );
}

#[test]
fn TestWKeyB_LoopExitMarker_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "valid",
                &wk_loop_exit("step_context_contains: a, marker: DONE"),
            ),
            case(
                "unknown_step",
                &wk_loop_exit("step_context_contains: nope, marker: DONE"),
            )
            .want(
                r#"step "a": exit_condition step_context_contains references unknown step "nope""#,
            ),
            case("missing_marker", &wk_loop_exit("step_context_contains: a")).want(
                r#"step "a": exit_condition step_context_contains requires a non-empty marker"#,
            ),
            case(
                "blank_marker",
                &wk_loop_exit(r#"step_context_contains: a, marker: "  ""#),
            )
            .want(r#"step "a": exit_condition step_context_contains requires a non-empty marker"#),
            case(
                "marker_alone",
                &wk_loop_exit("step_context_empty: a, marker: DONE"),
            )
            .want(r#"step "a": exit_condition marker requires step_context_contains"#),
        ],
    );
}

#[test]
fn TestWKeyB_LoopExitCommand_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "command_with_stdin_and_timeout",
                &wk_loop_exit(r#"command: "true", stdin_from: a, timeout: 5s"#),
            ),
            case("blank_command", &wk_loop_exit(r#"command: "   ""#))
                .want(r#"step "a": exit_condition command must not be blank"#),
            case(
                "stdin_without_command",
                &wk_loop_exit("step_context_empty: a, stdin_from: a"),
            )
            .want(r#"step "a": exit_condition stdin_from requires command"#),
            case(
                "stdin_unknown",
                &wk_loop_exit(r#"command: "true", stdin_from: nope"#),
            )
            .want(r#"step "a": exit_condition stdin_from references unknown step "nope""#),
            case(
                "timeout_without_command",
                &wk_loop_exit("step_context_empty: a, timeout: 5s"),
            )
            .want(r#"step "a": exit_condition timeout requires command"#),
            case(
                "timeout_unparseable",
                &wk_loop_exit(r#"command: "true", timeout: soon"#),
            )
            .want(r#"step "a": exit_condition timeout "soon": "#),
            case(
                "timeout_zero",
                &wk_loop_exit(r#"command: "true", timeout: 0s"#),
            )
            .want(r#"step "a": exit_condition timeout "0s" must be > 0"#),
            case(
                "timeout_negative",
                &wk_loop_exit(r#"command: "true", timeout: -1s"#),
            )
            .want(r#"step "a": exit_condition timeout "-1s" must be > 0"#),
        ],
    );
}

fn wk_group(key: &str) -> Vec<String> {
    vec![
        [
            "{name: g, ",
            key,
            ", parallel: {branches: [{name: b, prompt: x}]}}",
        ]
        .concat(),
    ]
}

#[test]
fn TestWKeyB_ParallelGroup_KeepsSharedKeys() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "name_only",
                &["{name: g, parallel: {branches: [{name: b, prompt: x}]}}"],
            ),
            case(
                "shared_keys",
                &[
                    "{name: g, description: d, agent: stub, timeout: 5m, mode: headless, parallel: {branches: [{name: b, prompt: x}]}}",
                ],
            ),
        ],
    );
}

#[test]
fn TestWKeyB_ParallelGroup_RejectedKeys() {
    let h = H::new();
    let cases: Vec<WkeyCase> = [
        ("prompt", "prompt: x"),
        ("loop", "loop: {goto: g, max_iterations: 1}"),
        ("human", "human: true"),
        ("advance", "advance: auto"),
        ("summarization_strategy", "summarization_strategy: none"),
        ("summarization_prompt", "summarization_prompt: d"),
        ("require_context", "require_context: true"),
    ]
    .iter()
    .map(|(key, yaml)| {
        case(*key, &wk_group(yaml)).want(format!(
            r#"step "g": a parallel group cannot set {key} (it belongs on a branch)"#
        ))
    })
    .collect();
    wkey_validate(&h, &cases);
}

fn wk_require(value: &str) -> Vec<String> {
    vec![
        [
            "{name: g, parallel: {require: ",
            value,
            ", branches: [{name: b1, prompt: x}, {name: b2, prompt: x}]}}",
        ]
        .concat(),
    ]
}

#[test]
fn TestWKeyB_ParallelRequire_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("all", &wk_require("all")),
            case("any", &wk_require("any")),
            case("lowest", &wk_require("1")),
            case("highest", &wk_require("2")),
            case("not_integer", &wk_require("most")).want(
                r#"step "g": invalid parallel.require "most" (must be "all", "any", or an integer 1..2)"#,
            ),
            case("zero", &wk_require("0")).want(
                r#"step "g": parallel.require 0 is out of range (must be 1..2, the branch count)"#,
            ),
            case("above_count", &wk_require("3")).want(
                r#"step "g": parallel.require 3 is out of range (must be 1..2, the branch count)"#,
            ),
        ],
    );
}

#[test]
fn TestWKeyB_ParallelIsolation_Validation() {
    let h = H::new();
    let isolated = |v: &str| {
        vec![
            [
                "{name: g, parallel: {isolation: ",
                v,
                ", branches: [{name: b, prompt: x}]}}",
            ]
            .concat(),
        ]
    };
    wkey_validate(
        &h,
        &[
            case("shared", &isolated("shared")),
            case("worktree", &isolated("worktree")),
            case("invalid", &isolated("container")).want(
                r#"step "g": invalid parallel.isolation "container" (must be "shared" or "worktree")"#,
            ),
            case("worktree_false_workflow", &isolated("worktree"))
                .wf_keys("worktree: false")
                .want(r#"parallel group "g" sets isolation: worktree but the workflow pins worktree: false"#),
        ],
    );
}

fn wk_branches(body: &str) -> Vec<String> {
    vec![["{name: g, parallel: {branches: [", body, "]}}"].concat()]
}

#[test]
fn TestWKeyB_ParallelBranches_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case(
                "ordinary_keys",
                &wk_branches("{name: b, description: d, agent: stub, prompt: x, timeout: 1m, summarization_strategy: none, summarization_prompt: d}"),
            ),
            case("empty", &wk_branches(""))
                .want(r#"step "g": parallel.branches must have at least one branch"#),
            case("missing_name", &wk_branches("{prompt: x}"))
                .want(r#"step "g": branch 0 is missing a name"#),
            case(
                "duplicate_of_step",
                &[
                    "{name: b, prompt: x}",
                    "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                ],
            )
            .want(r#""b""#),
            case("bare_string", &wk_branches("b"))
                .want(r#"step "g": branch "b" must be an inline mapping, not a step reference"#),
            case(
                "nested_group",
                &wk_branches("{name: b, parallel: {branches: [{name: i, prompt: x}]}}"),
            )
            .want(r#"step "g": branch "b" cannot itself be a parallel group (no nesting)"#),
            case(
                "loop",
                &wk_branches("{name: b, prompt: x, loop: {goto: g, max_iterations: 1}}"),
            )
            .want(r#"step "g": branch "b" cannot have a loop"#),
            case("human", &wk_branches("{name: b, prompt: x, human: true}"))
                .want(r#"step "g": branch "b" cannot have human: true"#),
            case("advance", &wk_branches("{name: b, prompt: x, advance: auto}"))
                .want(r#"step "g": branch "b" cannot set advance"#),
            case(
                "unknown_agent",
                &wk_branches("{name: b, agent: nope, prompt: x}"),
            )
            .want(r#"workflow "w" step "g" branch "b": unknown agent "nope" (no such slug under `agents:`)"#),
            case("tmux_agent", &wk_branches("{name: b, agent: tm, prompt: x}"))
                .want(r#"workflow "w" step "g" branch "b": parallel branches cannot use a tmux-mode agent "tm""#),
        ],
    );
}

#[test]
fn TestWKeyB_ParallelBranch_InheritsGroupTimeout() {
    let h = H::new();
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: stub
agents:
  stub: {{mode: headless, command: "{stub}"}}
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: w
    steps:
      - name: g
        timeout: 1s
        retry: {{max_attempts: 0}}
        parallel:
          branches:
            - {{name: slow, prompt: x}}
"#
    ));
    h.hook("slow", "exec sleep 60");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "w", "input"]);
    h.wait_status_in(1, "failed", Duration::from_secs(15));
}

const WK_NODE_A: &str = "{name: n1, input: i}";

#[test]
fn TestWKeyB_FanoutShapeAndFrom_Validation() {
    let h = H::new();
    let mut cases: Vec<WkeyCase> = [
        ("prompt", "prompt: x"),
        ("agent", "agent: stub"),
        ("loop", "loop: {goto: p, max_iterations: 1}"),
        ("human", "human: true"),
        ("advance", "advance: auto"),
        ("parallel", "parallel: {branches: [{name: b, prompt: x}]}"),
        ("summarization_strategy", "summarization_strategy: none"),
        ("summarization_prompt", "summarization_prompt: d"),
        ("require_context", "require_context: true"),
    ]
    .iter()
    .map(|(key, yaml)| {
        let step = ["{name: f, ", yaml, ", fanout: {from: p, workflow: c}}"].concat();
        case(format!("rejects_{key}"), &[WK_P, &step])
            .extra(WK_CHILD)
            .want(format!(
                r#"step "f": fanout step cannot set {key} (a fanout runs no agent)"#
            ))
    })
    .collect();
    let with_nodes = ["{name: f, fanout: {workflow: c, nodes: [", WK_NODE_A, "]}}"].concat();
    let both_sources = [
        "{name: f, fanout: {from: p, workflow: c, nodes: [",
        WK_NODE_A,
        "]}}",
    ]
    .concat();
    cases.extend([
        case(
            "valid_from",
            &[WK_P, "{name: f, fanout: {from: p, workflow: c}}"],
        )
        .extra(WK_CHILD),
        case("valid_nodes", &[with_nodes.as_str()]).extra(WK_CHILD),
        case("no_source", &["{name: f, fanout: {workflow: c}}"])
            .extra(WK_CHILD)
            .want(r#"step "f": fanout needs `from:` (the earlier step whose items it fans out) or `nodes:` (a declared child graph)"#),
        case("both_sources", &[WK_P, both_sources.as_str()])
            .extra(WK_CHILD)
            .want(r#"step "f": fanout sets both `from:` ("p") and `nodes:`; use one item source"#),
        case("from_unknown", &["{name: f, fanout: {from: nope, workflow: c}}"])
            .extra(WK_CHILD)
            .want(r#"step "f": fanout from references unknown step "nope""#),
        case(
            "from_later",
            &["{name: f, fanout: {from: z, workflow: c}}", "{name: z, prompt: x}"],
        )
        .extra(WK_CHILD)
        .want(r#"step "f": fanout from "z" must name an earlier step"#),
        case(
            "from_branch",
            &[
                "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                "{name: f, fanout: {from: b, workflow: c}}",
            ],
        )
        .extra(WK_CHILD)
        .want(r#"step "f": fanout from "b" names a parallel branch; name an ordinary top-level step"#),
        case(
            "from_group",
            &[
                "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                "{name: f, fanout: {from: g, workflow: c}}",
            ],
        )
        .extra(WK_CHILD)
        .want(r#"step "f": fanout from "g" names a parallel group; name an ordinary step"#),
        case(
            "from_fanout",
            &[
                WK_P,
                "{name: f1, fanout: {from: p, workflow: c}}",
                "{name: f2, fanout: {from: f1, workflow: c}}",
            ],
        )
        .extra(WK_CHILD)
        .want(r#"step "f2": fanout from "f1" names another fanout step"#),
    ]);
    wkey_validate(&h, &cases);
}

#[test]
fn TestWKeyB_FanoutWorkflow_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("missing_with_from", &[WK_P, "{name: f, fanout: {from: p}}"])
                .want(r#"step "f": fanout needs `workflow:` (the workflow each child runs)"#),
            case(
                "not_defined",
                &[WK_P, "{name: f, fanout: {from: p, workflow: nope}}"],
            )
            .want(r#"workflow "w" step "f": fanout workflow "nope" is not defined"#),
            case(
                "child_human",
                &[WK_P, "{name: f, fanout: {from: p, workflow: ch}}"],
            )
            .extra("{name: ch, steps: [{name: cs, prompt: x, human: true}]}")
            .want(r#"workflow "w" step "f": fanout workflow "ch" step "cs" has human: true (fanout children cannot wait on a human gate)"#),
            case(
                "child_tmux",
                &[WK_P, "{name: f, fanout: {from: p, workflow: ct}}"],
            )
            .extra("{name: ct, steps: [{name: cs, agent: tm, prompt: x}]}")
            .want(r#"workflow "w" step "f": fanout workflow "ct" step "cs" resolves to a tmux-mode agent (fanout children must run headless)"#),
        ],
    );
}

fn wk_fanout_run_yaml(h: &H, fanout_body: &str) -> String {
    let stub = &h.stub_path;
    format!(
        r#"default_agent: stub
agents:
  stub: {{mode: headless, command: "{stub}"}}
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: parent
    steps:
      - {{name: inventory, prompt: x}}
      - name: units
        fanout:
          {fanout_body}
  - name: child
    steps:
      - {{name: child-work, prompt: "Unit: {{{{task.input}}}}"}}
"#
    )
}

// Publishes one item from outside the worktree, keeping the parent a clean
// merge target.
const WK_PUBLISH_HOOK: &str = r#"items="$(mktemp)"
printf '[{"slug":"alpha","title":"unit alpha","input":"build alpha"}]' > "$items"
cd "$SAKUSEN_PROJECT_PATH"
"$CONF_BIN" publish-items --file "$items" >/dev/null
"#;

#[test]
fn TestWKeyB_FanoutInput_DefaultsToItemInput() {
    let h = H::new();
    h.write_config(&wk_fanout_run_yaml(
        &h,
        "{from: inventory, workflow: child}",
    ));
    h.hook("inventory", WK_PUBLISH_HOOK);
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "parent", "input"]);
    h.wait_status(1, "completed");
    let got = h.captured_prompt(2, "child-work");
    if !got.contains("Unit: build alpha") {
        errorf!(h, "child prompt = {got:?}, want the item's input");
    }
}

#[test]
fn TestWKeyB_FanoutInput_RejectedWithNodes() {
    let h = H::new();
    let nodes_reject = [
        "{name: f, fanout: {workflow: c, input: t, nodes: [",
        WK_NODE_A,
        "]}}",
    ]
    .concat();
    wkey_validate(
        &h,
        &[
            case(
                "from_accepts",
                &[
                    WK_P,
                    r#"{name: f, fanout: {from: p, workflow: c, input: "{{item.title}}"}}"#,
                ],
            )
            .extra(WK_CHILD),
            case("nodes_reject", &[nodes_reject.as_str()])
                .extra(WK_CHILD)
                .want(r#"step "f": fanout input "t" cannot be set with `nodes:` (set input on each node)"#),
        ],
    );
}

fn wk_fanout(body: &str) -> Vec<String> {
    vec![
        WK_P.to_string(),
        ["{name: f, fanout: {from: p, workflow: c, ", body, "}}"].concat(),
    ]
}

#[test]
fn TestWKeyB_FanoutMerge_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("base", &wk_fanout("merge: base")).extra(WK_CHILD),
            case("parent", &wk_fanout("merge: parent")).extra(WK_CHILD),
            case("invalid", &wk_fanout("merge: main"))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout merge "main" is invalid (must be "parent" or "base")"#),
        ],
    );
}

fn wk_nodes(fanout_keys: &str, nodes: &str) -> Vec<String> {
    vec![
        [
            "{name: f, fanout: {workflow: c, ",
            fanout_keys,
            "nodes: [",
            nodes,
            "]}}",
        ]
        .concat(),
    ]
}

#[test]
fn TestWKeyB_FanoutRequire_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("all", &wk_fanout("require: all")).extra(WK_CHILD),
            case("any", &wk_fanout("require: any")).extra(WK_CHILD),
            case("integer", &wk_fanout("require: 1")).extra(WK_CHILD),
            case("from_above_item_count_unknown", &wk_fanout("require: 99")).extra(WK_CHILD),
            case("nodes_at_count", &wk_nodes("require: 1, ", WK_NODE_A)).extra(WK_CHILD),
            case("not_integer", &wk_fanout("require: most"))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout require "most" is invalid (must be "all", "any", or an integer >= 1)"#),
            case("zero", &wk_fanout("require: 0"))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout require "0" is invalid (must be "all", "any", or an integer >= 1)"#),
            case("nodes_above_count", &wk_nodes("require: 2, ", WK_NODE_A))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout require 2 exceeds the node count (1)"#),
        ],
    );
}

#[test]
fn TestWKeyB_FanoutRetries_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("step_value", &wk_fanout("retries: 2")).extra(WK_CHILD),
            case(
                "node_value",
                &wk_nodes("", "{name: n1, input: i, retries: 0}"),
            )
            .extra(WK_CHILD),
            case("step_negative", &wk_fanout("retries: -1"))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout retries must be >= 0 (got -1)"#),
            case(
                "node_negative",
                &wk_nodes("", "{name: n1, input: i, retries: -2}"),
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout node "n1" retries must be >= 0 (got -2)"#),
        ],
    );
}

#[test]
fn TestWKeyB_FanoutNodeRetries_InheritAndOverride() {
    let h = H::new();
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: stub
agents:
  stub: {{mode: headless, command: "{stub}"}}
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: parent
    steps:
      - name: units
        fanout:
          workflow: inherit
          require: any
          retries: 1
          nodes:
            - {{name: n1, input: a}}
            - {{name: n2, input: b, workflow: override, retries: 0}}
  - name: inherit
    retry: {{max_attempts: 0}}
    steps:
      - {{name: inherit-work, prompt: x}}
  - name: override
    retry: {{max_attempts: 0}}
    steps:
      - {{name: override-work, prompt: x}}
"#
    ));
    h.hook("inherit-work", "exit 1");
    h.hook("override-work", "exit 1");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--workflow", "parent", "input"]);
    h.wait_status(1, "failed");

    let count = |step: &str| {
        h.stub_calls("step")
            .iter()
            .filter(|c| c.step == step)
            .count()
    };
    let got = count("inherit-work");
    if got != 2 {
        errorf!(
            h,
            "node without retries ran {got} times, want 2 (the step's retries)"
        );
    }
    let got = count("override-work");
    if got != 1 {
        errorf!(h, "node with retries: 0 ran {got} times, want 1");
    }
}

#[test]
fn TestWKeyB_FanoutAllowEmpty_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("with_from", &wk_fanout("allow_empty: true")).extra(WK_CHILD),
            case("with_nodes", &wk_nodes("allow_empty: true, ", WK_NODE_A))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout allow_empty cannot be set with `nodes:` (declared nodes are never empty)"#),
        ],
    );
}

#[test]
fn TestWKeyB_FanoutNodes_EmptyCountsAsUnset() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("empty_nodes", &["{name: f, fanout: {workflow: c, nodes: []}}"])
                .extra(WK_CHILD)
                .want(r#"step "f": fanout needs `from:` (the earlier step whose items it fans out) or `nodes:` (a declared child graph)"#),
            case(
                "graph",
                &wk_nodes("", "{name: n1, input: i}, {name: n2, input: i, needs: [n1]}"),
            )
            .extra(WK_MERGE_CHILD),
        ],
    );
}

#[test]
fn TestWKeyB_FanoutNodeName_Validation() {
    let h = H::new();
    let long = "a".repeat(65);
    let pattern = "^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$";
    wkey_validate(
        &h,
        &[
            case(
                "allowed_punctuation",
                &wk_nodes("", "{name: A1._-z, input: i}"),
            )
            .extra(WK_CHILD),
            case(
                "longest",
                &wk_nodes("", &format!("{{name: {}, input: i}}", &long[..64])),
            )
            .extra(WK_CHILD),
            case("missing", &wk_nodes("", "{input: i}"))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout node 0 is missing a name"#),
            case("leading_dash", &wk_nodes("", "{name: -bad, input: i}"))
                .extra(WK_CHILD)
                .want(format!(
                    r#"step "f": fanout node name "-bad" is invalid (must match {pattern})"#
                )),
            case(
                "too_long",
                &wk_nodes("", &format!("{{name: {long}, input: i}}")),
            )
            .extra(WK_CHILD)
            .want(format!(
                r#"step "f": fanout node name "{long}" is invalid (must match {pattern})"#
            )),
            case(
                "repeat",
                &wk_nodes("", &format!("{WK_NODE_A}, {WK_NODE_A}")),
            )
            .extra(WK_CHILD)
            .want(r#"step "f": duplicate fanout node "n1""#),
            case(
                "collides_with_step",
                &[
                    "{name: s, prompt: x}",
                    "{name: f, fanout: {workflow: c, nodes: [{name: s, input: i}]}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout node "s" duplicates another step name (steps, parallel branches and fanout nodes share one namespace)"#),
            case(
                "collides_with_branch",
                &[
                    "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                    "{name: f, fanout: {workflow: c, nodes: [{name: b, input: i}]}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout node "b" duplicates another step name (steps, parallel branches and fanout nodes share one namespace)"#),
            case(
                "collides_with_other_fanout_node",
                &[
                    "{name: f1, fanout: {workflow: c, nodes: [{name: n, input: i}]}}",
                    "{name: f2, fanout: {workflow: c, nodes: [{name: n, input: i}]}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f2": fanout node "n" duplicates another step name (steps, parallel branches and fanout nodes share one namespace)"#),
        ],
    );
}

#[test]
fn TestWKeyB_FanoutNodeInput_Validation() {
    let h = H::new();
    let unknown_ref = |r: &str| {
        [
            r#"step "f": fanout node "n2" input references {{steps."#,
            r,
            "}}, which is neither a transitive need of the node nor an earlier step",
        ]
        .concat()
    };
    wkey_validate(
        &h,
        &[
            case(
                "refers_transitive_need",
                &wk_nodes(
                    "",
                    r#"{name: n0, input: i}, {name: n1, input: i, needs: [n0]}, {name: n2, input: "{{steps.n0.context}}", needs: [n1]}"#,
                ),
            )
            .extra(WK_MERGE_CHILD),
            case(
                "refers_earlier_step",
                &[
                    WK_P,
                    r#"{name: f, fanout: {workflow: c, nodes: [{name: n2, input: "{{steps.p}}"}]}}"#,
                ],
            )
            .extra(WK_CHILD),
            case(
                "refers_earlier_branch",
                &[
                    "{name: g, parallel: {branches: [{name: b, prompt: x}]}}",
                    r#"{name: f, fanout: {workflow: c, nodes: [{name: n2, input: "{{steps.b.context}}"}]}}"#,
                ],
            )
            .extra(WK_CHILD),
            case(
                "refers_earlier_fanout_node",
                &[
                    "{name: f0, fanout: {workflow: c, nodes: [{name: n0, input: i}]}}",
                    r#"{name: f, fanout: {workflow: c, nodes: [{name: n2, input: "{{steps.n0}}"}]}}"#,
                ],
            )
            .extra(WK_CHILD),
            case("missing", &wk_nodes("", "{name: n1}"))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout node "n1" needs `input:`"#),
            case("blank", &wk_nodes("", r#"{name: n1, input: "  "}"#))
                .extra(WK_CHILD)
                .want(r#"step "f": fanout node "n1" needs `input:`"#),
            case(
                "unrelated_sibling",
                &wk_nodes("", r#"{name: n1, input: i}, {name: n2, input: "{{steps.n1}}"}"#),
            )
            .extra(WK_CHILD)
            .want(unknown_ref("n1")),
            case(
                "later_step",
                &[
                    r#"{name: f, fanout: {workflow: c, nodes: [{name: n2, input: "{{steps.z.context}}"}]}}"#,
                    "{name: z, prompt: x}",
                ],
            )
            .extra(WK_CHILD)
            .want(unknown_ref("z.context")),
        ],
    );
}

#[test]
fn TestWKeyB_FanoutNodeNeeds_Validation() {
    let h = H::new();
    let commit = "{name: cc, on_complete: commit, steps: [{name: cs, prompt: x}]}";
    wkey_validate(
        &h,
        &[
            case(
                "valid",
                &wk_nodes("", "{name: n1, input: i}, {name: n2, input: i, needs: [n1]}"),
            )
            .extra(WK_MERGE_CHILD),
            case(
                "unknown_node",
                &wk_nodes("", "{name: n1, input: i, needs: [nope]}"),
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout node "n1" needs unknown node "nope" (needs may only name nodes of this fanout)"#),
            case(
                "top_level_step",
                &[
                    WK_P,
                    "{name: f, fanout: {workflow: c, nodes: [{name: n1, input: i, needs: [p]}]}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout node "n1" needs unknown node "p" (needs may only name nodes of this fanout)"#),
            case(
                "self_need",
                &wk_nodes("", "{name: n1, input: i, needs: [n1]}"),
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout node "n1" is on a needs cycle: n1 -> n1"#),
            case(
                "cycle",
                &wk_nodes(
                    "",
                    "{name: n1, input: i, needs: [n2]}, {name: n2, input: i, needs: [n1]}",
                ),
            )
            .extra(WK_CHILD)
            .want(r#"step "f": fanout node "n1" is on a needs cycle: n1 -> n2 -> n1"#),
            case(
                "needed_node_must_merge",
                &["{name: f, fanout: {nodes: [{name: n1, input: i, workflow: cc}, {name: n2, input: i, workflow: cc, needs: [n1]}]}}"],
            )
            .extra(commit)
            .want(r#"workflow "w" step "f": fanout node "n1" is needed by another node, so its workflow "cc" must have on_complete: merge (got "commit")"#),
        ],
    );
}

#[test]
fn TestWKeyB_FanoutNodeNeeds_UnresolvedTierPassesFileOnly() {
    let h = H::new();
    h.write_file(
        ".sakusen.yml",
        &wkey_yaml(
            &case(
                "",
                &wk_nodes(
                    "",
                    "{name: n1, input: i}, {name: n2, input: i, needs: [n1]}",
                ),
            )
            .extra(WK_CHILD),
        ),
    );
    let file_only = h.sakusen(&["validate", "--file-only", ".sakusen.yml"]);
    if file_only.code != 0 {
        errorf!(
            h,
            "--file-only: exit {}: {}{}",
            file_only.code,
            file_only.stdout,
            file_only.stderr
        );
    }
    let out = h.sakusen(&["validate", ".sakusen.yml"]);
    let output = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !output.contains("must have on_complete: merge") {
        errorf!(h, "merged: exit {}, output {output:?}", out.code);
    }
}

#[test]
fn TestWKeyB_FanoutNodeWorkflow_Validation() {
    let h = H::new();
    let node = |wf: &str| {
        vec![
            [
                "{name: f, fanout: {nodes: [{name: n, input: i, workflow: ",
                wf,
                "}]}}",
            ]
            .concat(),
        ]
    };
    wkey_validate(
        &h,
        &[
            case("node_workflow", &node("c")).extra(WK_CHILD),
            case(
                "step_workflow_fallback",
                &wk_nodes("", "{name: n, input: i}"),
            )
            .extra(WK_CHILD),
            case("neither", &["{name: f, fanout: {nodes: [{name: n, input: i}]}}"])
                .want(r#"workflow "w" step "f": fanout node "n" has no workflow: set it on the node or the fanout step"#),
            case("not_defined", &node("nope"))
                .want(r#"workflow "w" step "f": fanout node "n" workflow "nope" is not defined"#),
            case("child_human", &node("ch"))
                .extra("{name: ch, steps: [{name: cs, prompt: x, human: true}]}")
                .want(r#"workflow "w" step "f": fanout node "n" workflow "ch" step "cs" has human: true (fanout children cannot wait on a human gate)"#),
            case("child_tmux", &node("ct"))
                .extra("{name: ct, steps: [{name: cs, agent: tm, prompt: x}]}")
                .want(r#"workflow "w" step "f": fanout node "n" workflow "ct" step "cs" resolves to a tmux-mode agent (fanout children must run headless)"#),
        ],
    );
}

const WK_A: &str = "{name: a, prompt: x}";

fn wk_retry(block: &str) -> WkeyCase {
    case("", &[WK_A]).wf_keys(&format!("retry: {block}"))
}

fn wk_named(name: &str, c: WkeyCase) -> WkeyCase {
    WkeyCase {
        name: name.to_string(),
        ..c
    }
}

const RETRY_KEYS: &str =
    "(valid: max_attempts, backoff_min, backoff_max, quota_wait, max_resumes)";

#[test]
fn TestWKeyB_RetryBlock_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            wk_named(
                "all_fields",
                wk_retry("{max_attempts: 2, backoff_min: 1s, backoff_max: 2s, quota_wait: 1m, max_resumes: 1}"),
            ),
            wk_named("empty", wk_retry("{}")),
            wk_named("null", wk_retry("null")),
            wk_named("unknown_key", wk_retry("{max_attempt: 2}"))
                .want(format!(r#"retry: unknown field "max_attempt" {RETRY_KEYS}"#)),
            wk_named("scalar", wk_retry("5")).want("cannot unmarshal"),
            wk_named("field_error_prefix", wk_retry("{max_attempts: -3}"))
                .want(r#"workflow "w": invalid retry.max_attempts -3: must not be negative"#),
            wk_named(
                "first_field_reported",
                wk_retry("{max_attempts: 2, max_resumes: -1, backoff_min: -1s}"),
            )
            .want(r#"workflow "w": invalid retry.max_resumes -1: must not be negative"#),
            wk_named("cross_field", wk_retry("{backoff_min: 2m, backoff_max: 1m}"))
                .want(r#"workflow "w": invalid retry: backoff_max (1m0s) is less than backoff_min (2m0s)"#),
            wk_named(
                "cross_field_uses_project_tier",
                wk_retry("{backoff_max: 1m}").top("retry: {backoff_min: 2m}"),
            )
            .want(r#"workflow "w": invalid retry: backoff_max (1m0s) is less than backoff_min (2m0s)"#),
            wk_named(
                "unset_field_inherits_project",
                wk_retry("{backoff_min: 3m}").top("retry: {backoff_min: 1m, backoff_max: 2m}"),
            )
            .want(r#"workflow "w": invalid retry: backoff_max (2m0s) is less than backoff_min (3m0s)"#),
            wk_named(
                "workflow_overrides_project_field",
                wk_retry("{backoff_min: 3m, backoff_max: 4m}")
                    .top("retry: {backoff_min: 1m, backoff_max: 2m}"),
            ),
            wk_named(
                "file_only_skips_cross_field",
                wk_retry("{backoff_min: 2m, backoff_max: 1m}").file_only(),
            ),
            wk_named("file_only_checks_fields", wk_retry("{max_attempts: -3}").file_only())
                .want(r#"workflow "w": invalid retry.max_attempts -3: must not be negative"#),
        ],
    );
}

#[test]
fn TestWKeyB_RetryMaxAttempts_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            wk_named("one", wk_retry("{max_attempts: 1}")),
            wk_named("zero", wk_retry("{max_attempts: 0}")),
            wk_named(
                "zero_overrides_project",
                wk_retry("{max_attempts: 0}").top("retry: {max_attempts: 5}"),
            ),
            wk_named("negative", wk_retry("{max_attempts: -3}"))
                .want("invalid retry.max_attempts -3: must not be negative"),
            wk_named("quoted_digits", wk_retry(r#"{max_attempts: "3"}"#))
                .want("cannot unmarshal !!str `3` into int"),
        ],
    );
}

#[test]
fn TestWKeyB_RetryBackoff_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            wk_named("zero_both", wk_retry("{backoff_min: 0s, backoff_max: 0s}")),
            wk_named("bad_unit", wk_retry("{backoff_min: 2x}"))
                .want(r#"invalid retry.backoff_min "2x": time: unknown unit "x" in duration "2x""#),
            wk_named("bare_number", wk_retry("{backoff_max: 30}"))
                .want(r#"invalid retry.backoff_max "30": time: missing unit in duration "30""#),
            wk_named("negative_min", wk_retry("{backoff_min: -1s}"))
                .want(r#"invalid retry.backoff_min "-1s": must not be negative"#),
            wk_named("negative_max", wk_retry("{backoff_max: -1s}"))
                .want(r#"invalid retry.backoff_max "-1s": must not be negative"#),
            // The other bound comes from the default.
            wk_named("min_above_default_max", wk_retry("{backoff_min: 20m}"))
                .want("invalid retry: backoff_max (15m0s) is less than backoff_min (20m0s)"),
            wk_named("max_below_default_min", wk_retry("{backoff_max: 29s}"))
                .want("invalid retry: backoff_max (29s) is less than backoff_min (30s)"),
            wk_named("max_at_default_min", wk_retry("{backoff_max: 30s}")),
            wk_named("min_at_default_max", wk_retry("{backoff_min: 15m}")),
        ],
    );
}

#[test]
fn TestWKeyB_RetryQuotaWait_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            wk_named("zero", wk_retry(r#"{quota_wait: "0"}"#)),
            wk_named("hours", wk_retry("{quota_wait: 2h}")),
            wk_named("bad", wk_retry("{quota_wait: soon}"))
                .want(r#"invalid retry.quota_wait "soon": time: invalid duration "soon""#),
            wk_named("bare_number", wk_retry("{quota_wait: 30}"))
                .want(r#"invalid retry.quota_wait "30": time: missing unit in duration "30""#),
            wk_named("negative", wk_retry("{quota_wait: -5m}"))
                .want(r#"invalid retry.quota_wait "-5m": must not be negative"#),
        ],
    );
}

#[test]
fn TestWKeyB_RetryMaxResumes_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            wk_named("zero", wk_retry("{max_resumes: 0}")),
            wk_named(
                "zero_overrides_project",
                wk_retry("{max_resumes: 0}").top("retry: {max_resumes: 5}"),
            ),
            wk_named("negative", wk_retry("{max_resumes: -1}"))
                .want("invalid retry.max_resumes -1: must not be negative"),
            wk_named("quoted_digits", wk_retry(r#"{max_resumes: "1"}"#))
                .want("cannot unmarshal !!str `1` into int"),
        ],
    );
}

#[test]
fn TestWKeyB_RetryMaxTimeouts_Rejected() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            wk_named("workflow", wk_retry("{max_timeouts: 0}"))
                .want(format!(r#"retry: unknown field "max_timeouts" {RETRY_KEYS}"#)),
            case("step", &["{name: a, prompt: x, retry: {max_timeouts: 1}}"])
                .want(format!(r#"retry: unknown field "max_timeouts" {RETRY_KEYS}"#)),
        ],
    );
}

#[test]
fn TestWKeyB_StepRetry_Validation() {
    let h = H::new();
    let group = |group_keys: &str, branch_keys: &str| {
        format!(
            "{{name: g, {group_keys}parallel: {{branches: [{{name: b, prompt: x{branch_keys}}}]}}}}"
        )
    };
    wkey_validate(
        &h,
        &[
            case("valid", &["{name: a, prompt: x, retry: {max_attempts: 1, quota_wait: \"0\"}}"]),
            case("zero_max_attempts", &[
                "{name: a, prompt: x, retry: {max_attempts: 0}}",
                group("retry: {max_attempts: 0}, ", ", retry: {max_attempts: 0}").as_str(),
            ])
            .wf_keys("retry: {max_attempts: 0}"),
            case("unknown_key", &["{name: a, prompt: x, retry: {bogus: 1}}"])
                .want(format!(r#"retry: unknown field "bogus" {RETRY_KEYS}"#)),
            case("field_error", &["{name: a, prompt: x, retry: {max_resumes: -1}}"])
                .want(r#"workflow "w": step "a": invalid retry.max_resumes -1: must not be negative"#),
            case("overlays_workflow", &["{name: a, prompt: x, retry: {backoff_min: 5s}}"])
                .wf_keys("retry: {backoff_min: 1s, backoff_max: 2s}")
                .want(r#"workflow "w" step "a": invalid retry: backoff_max (2s) is less than backoff_min (5s)"#),
            case("step_overrides_workflow", &["{name: a, prompt: x, retry: {backoff_max: 1m}}"])
                .wf_keys("retry: {backoff_min: 1m, backoff_max: 5m}"),
            case("group_field_error", &[group("retry: {max_attempts: -3}, ", "")])
                .want(r#"workflow "w": step "g": invalid retry.max_attempts -3: must not be negative"#),
            case("branch_field_error", &[group("", ", retry: {max_attempts: -3}")])
                .want(r#"workflow "w": step "b": invalid retry.max_attempts -3: must not be negative"#),
            case(
                "branch_replaces_group_block",
                &[group("retry: {backoff_max: 1m}, ", ", retry: {backoff_min: 2m}")],
            ),
            case(
                "fanout_field_error",
                &[
                    WK_P,
                    "{name: f, retry: {max_attempts: -3}, fanout: {from: p, workflow: c}}",
                ],
            )
            .extra(WK_CHILD)
            .want(r#"workflow "w": step "f": invalid retry.max_attempts -3: must not be negative"#),
            case("workflow_retry_reported_first", &["{name: a, prompt: x, idle_timeout: bad}"])
                .wf_keys("retry: {max_attempts: -3}")
                .want(r#"workflow "w": invalid retry.max_attempts -3: must not be negative"#),
            case(
                "idle_timeout_reported_before_step_retry",
                &[
                    "{name: a, prompt: x, retry: {max_attempts: 0}}",
                    "{name: b, prompt: x, idle_timeout: bad}",
                ],
            )
            .want(r#"workflow "w": step "b": invalid idle_timeout "bad""#),
        ],
    );
}

#[test]
fn TestWKeyB_IdleTimeout_Validation() {
    let h = H::new();
    wkey_validate(
        &h,
        &[
            case("valid_everywhere", &[
                "{name: a, prompt: x, idle_timeout: 90s}",
                "{name: g, idle_timeout: 2m, parallel: {branches: [{name: b, prompt: x, idle_timeout: 1h}]}}",
            ])
            .wf_keys("idle_timeout: 10m"),
            case("bare_zero_disables", &["{name: a, prompt: x, idle_timeout: 0s}"])
                .wf_keys("idle_timeout: 0"),
            case("workflow_bad_unit", &[WK_A])
                .wf_keys("idle_timeout: 5q")
                .want(r#"workflow "w": invalid idle_timeout "5q": time: unknown unit "q" in duration "5q""#),
            case("workflow_bare_number", &[WK_A])
                .wf_keys("idle_timeout: 5")
                .want(r#"workflow "w": invalid idle_timeout "5": time: missing unit in duration "5""#),
            case("step_negative", &["{name: a, prompt: x, idle_timeout: -1s}"])
                .want(r#"workflow "w": step "a": invalid idle_timeout "-1s": must not be negative"#),
            case("group_bad", &["{name: g, idle_timeout: bad, parallel: {branches: [{name: b, prompt: x}]}}"])
                .want(r#"workflow "w": step "g": invalid idle_timeout "bad": time: invalid duration "bad""#),
            case("branch_bad", &["{name: g, parallel: {branches: [{name: b, prompt: x, idle_timeout: zz}]}}"])
                .want(r#"workflow "w": step "g" branch "b": invalid idle_timeout "zz": time: invalid duration "zz""#),
            case(
                "fanout_bad",
                &[WK_P, "{name: f, idle_timeout: bad, fanout: {from: p, workflow: c}}"],
            )
            .extra(WK_CHILD)
            .want(r#"workflow "w": step "f": invalid idle_timeout "bad": time: invalid duration "bad""#),
        ],
    );
}
