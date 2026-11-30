#![allow(non_snake_case)]
use conformance::harness::setup_fail;
use conformance::prelude::*;
use regex::Regex;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

// Upper bound only: tmux sessions and merges slow down sharply on a busy machine.
const CTX_WAIT: Duration = Duration::from_secs(60);

const CTX_NO_SUMMARIZER: &str = "none";
const CTX_SUMMARY: &str = "the-summary";
// Streams well past the 4096-byte small-chat threshold.
const CTX_BIG_CHAT: &str = r#"for i in $(seq 1 120); do echo "chat line $i xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"; done
"#;

#[derive(Default)]
struct CtxCfg<'a> {
    steps: &'a str,
    /// Further top-level keys.
    top: &'a str,
    /// Further workflows, as list items.
    workflows: &'a str,
    /// Command of the headless agent `sum` that `summarizer.agent` names; the
    /// stub agent when empty, `CTX_NO_SUMMARIZER` for no summarizer.
    summarizer: &'a str,
}

/// Declares workflow "w" with headless agents (stub, mute, boom, result-only)
/// and tmux agents (tm, whose chat is <root>/chat.txt, and tm-nochat, which has
/// no chat_log_command).
fn ctx_config(h: &H, c: CtxCfg) -> String {
    let stub = &h.stub_path;
    let root = &h.root;
    let (sum_agent, summarizer) = match c.summarizer {
        "" => (String::new(), "summarizer:\n  agent: stub\n".to_string()),
        CTX_NO_SUMMARIZER => (String::new(), String::new()),
        command => (
            format!("  sum:\n    mode: headless\n    command: '{command}'\n"),
            "summarizer:\n  agent: sum\n".to_string(),
        ),
    };
    let (top, steps, workflows) = (c.top, c.steps, c.workflows);
    format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: '{stub}'
  mute:
    mode: headless
    command: 'true'
  boom:
    mode: headless
    command: 'exit 1'
  result-only:
    mode: headless
    command: 'printf result-only-text > "$SAKUSEN_RESULT_FILE"'
  tm:
    mode: tmux
    command: '{stub}'
    chat_log_command: 'cat {root}/chat.txt 2>/dev/null || true'
  tm-nochat:
    mode: tmux
    command: '{stub}'
{sum_agent}{summarizer}poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
{top}workflows:
  - name: w
    steps:
{steps}{workflows}"#
    )
}

fn ctx_steps(h: &H, steps: &str) -> String {
    ctx_config(
        h,
        CtxCfg {
            steps,
            ..Default::default()
        },
    )
}

/// A trailing argument that is neither a flag nor a flag's value is the input.
fn ctx_create(h: &H, args: &[&str]) {
    let mut flags = args;
    let mut input = "ctx task input";
    if let Some((last, rest)) = args.split_last()
        && !last.starts_with("--")
        && rest.last().is_none_or(|prev| !prev.starts_with("--"))
    {
        input = last;
        flags = rest;
    }
    let mut full = vec!["create", "--title", "ctx task", "--workflow", "w"];
    full.extend_from_slice(flags);
    full.push(input);
    h.must_sakusen(&full);
}

fn ctx_gate_dir(h: &H) -> String {
    format!("{}/gates", h.root)
}

/// A hook body that marks the step entered, then holds it until `ctx_open` so a
/// test can act on a live step.
fn ctx_gate(h: &H, name: &str) -> String {
    let dir = ctx_gate_dir(h);
    h.write_file(&format!("{dir}/.keep"), "");
    format!(
        "touch {:?}\nwaited=0\nuntil [ -f {:?} ]; do\n  waited=$((waited + 1))\n  [ \"$waited\" -gt 1200 ] && exit 1\n  sleep 0.05\ndone\n",
        format!("{dir}/{name}.in"),
        format!("{dir}/{name}.open"),
    )
}

fn ctx_await_gate(h: &H, name: &str) {
    let path = format!("{}/{name}.in", ctx_gate_dir(h));
    h.eventually(CTX_WAIT, &format!("step entered gate {name}"), || {
        Path::new(&path).exists()
    });
}

fn ctx_open(h: &H, name: &str) {
    h.write_file(&format!("{}/{name}.open", ctx_gate_dir(h)), "");
}

fn ctx_wait_idle(h: &H, id: u32) {
    h.wait_status_in(id, "completed", CTX_WAIT);
}

fn ctx_publish(h: &H, m: &Mcp, step: &str, value: &str) {
    let (text, is_err) = m.must_call(
        "update_step_context",
        json!({"task_id": 1, "step_name": step, "context": value}),
    );
    if is_err || text != "ok" {
        errorf!(
            h,
            "update_step_context({step}): isErr={is_err} text={text:?}"
        );
    }
}

fn ctx_all(h: &H, id: &str) -> BTreeMap<String, String> {
    let out = h.sakusen(&["step-context", id, "--all"]);
    if out.code != 0 {
        fatalf!(
            h,
            "step-context --all: exit {} stderr={}",
            out.code,
            out.stderr
        );
    }
    match serde_json::from_str(&out.stdout) {
        Ok(all) => all,
        Err(e) => fatalf!(h, "decode {:?}: {e}", out.stdout),
    }
}

fn ctx_want_context(h: &H, id: u32, step: &str, want: &str) {
    let context = h.step_context(id, step);
    let got = context.trim();
    if got != want {
        errorf!(h, "context[{step}] = {got:?}, want {want:?}");
    }
}

fn ctx_contains(h: &H, what: &str, text: &str, wants: &[&str]) {
    for want in wants {
        if !text.contains(want) {
            errorf!(h, "{what}: missing {want:?} in:\n{text}");
        }
    }
}

fn ctx_mcp_err(h: &H, m: &Mcp, tool: &str, args: Value, want: &str) {
    let shown = args.to_string();
    let (text, is_err) = m.must_call(tool, args);
    if !is_err || !text.contains(want) {
        errorf!(
            h,
            "{tool}({shown}): isErr={is_err} text={text:?}, want error containing {want:?}"
        );
    }
}

fn ctx_advance(h: &H) {
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
}

fn ctx_task_str(h: &H, id: u32, field: &str) -> String {
    h.task(id)[field].as_str().unwrap_or("").to_string()
}

fn ctx_wait_error(h: &H, id: u32, want: &str) {
    h.eventually(CTX_WAIT, &format!("task error containing {want}"), || {
        ctx_task_str(h, id, "error_message").contains(want)
    });
}

fn ctx_read(h: &H, what: &str, path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {what}: {e}"),
    }
}

#[test]
fn TestCTX_StepContextPropagation() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: planning
        prompt: "Plan the task"
      - name: implementing
        prompt: "Implement based on: {{steps.planning.context}}"
      - name: reviewing
        prompt: "Review implementation"
"#,
    ));
    for step in ["planning", "implementing", "reviewing"] {
        h.respond(step, &format!("{step}-output\n"));
    }
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    for step in ["planning", "implementing", "reviewing"] {
        ctx_want_context(&h, 1, step, &format!("{step}-output"));
    }
    let calls = h.stub_calls("step");
    if calls.len() != 3 {
        errorf!(h, "stub step calls = {}, want 3", calls.len());
    }
    ctx_contains(
        &h,
        "implementing prompt",
        &h.captured_prompt(1, "implementing"),
        &["Implement based on: planning-output"],
    );
}

#[test]
fn TestCTX_Precedence_ManualThenResultThenNone() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: manual-none
        summarization_strategy: none
        prompt: a
      - name: manual-last
        summarization_strategy: last_message
        prompt: b
      - name: manual-chat
        prompt: c
      - name: blank
        summarization_strategy: last_message
        prompt: d
      - name: stripped
        summarization_strategy: none
        prompt: e
      - name: silent
        agent: mute
        summarization_strategy: last_message
        prompt: f
      - name: final
        prompt: "stripped=[{{steps.stripped.context}}] silent=[{{steps.silent.context}}]"
"#,
    ));
    for step in [
        "manual-none",
        "manual-last",
        "manual-chat",
        "blank",
        "stripped",
    ] {
        h.respond(step, &format!("result-{step}\n"));
    }
    h.hook("manual-none", &ctx_gate(&h, "manual-none"));
    h.hook("manual-last", &ctx_gate(&h, "manual-last"));
    h.hook(
        "manual-chat",
        &format!("{CTX_BIG_CHAT}{}", ctx_gate(&h, "manual-chat")),
    );
    h.hook("blank", &ctx_gate(&h, "blank"));
    // A change in the checkout, so the silent step's blank output passes the
    // no-output check and only its context stays empty.
    h.hook("stripped", "touch stripped-change.txt\n");
    h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
    h.start_daemon();
    let m = h.mcp();
    ctx_create(&h, &[]);

    for (step, value) in [
        ("manual-none", "manual one"),
        ("manual-last", "manual two"),
        ("manual-chat", "manual three"),
        ("blank", "   "),
    ] {
        ctx_await_gate(&h, step);
        ctx_publish(&h, &m, step, value);
        ctx_open(&h, step);
    }
    ctx_wait_idle(&h, 1);

    ctx_want_context(&h, 1, "manual-none", "manual one");
    ctx_want_context(&h, 1, "manual-last", "manual two");
    ctx_want_context(&h, 1, "manual-chat", "manual three");
    ctx_want_context(&h, 1, "blank", "result-blank");
    let n = h.stub_calls("summarize_chat").len();
    if n != 0 {
        errorf!(
            h,
            "summarize_chat ran {n} times despite the manual override"
        );
    }
    let all = ctx_all(&h, "1");
    for step in ["stripped", "silent"] {
        if let Some(v) = all.get(step) {
            errorf!(h, "step {step} has context {v:?}, want none");
        }
    }
    ctx_contains(
        &h,
        "final prompt",
        &h.captured_prompt(1, "final"),
        &["stripped=[] silent=[]"],
    );
}

#[test]
fn TestCTX_Strategy_Defaults() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: plain
        prompt: a
      - name: emptied
        summarization_strategy: ""
        prompt: b
      - name: group
        parallel:
          branches:
            - name: branch-default
              prompt: c
"#,
    ));
    h.hook("plain", CTX_BIG_CHAT);
    h.hook("emptied", CTX_BIG_CHAT);
    h.hook("branch-default", CTX_BIG_CHAT);
    h.respond("plain", "plain-result\n");
    h.respond("emptied", "emptied-result\n");
    h.respond("branch-default", "branch-result\n");
    h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    ctx_want_context(&h, 1, "plain", CTX_SUMMARY);
    ctx_want_context(&h, 1, "emptied", CTX_SUMMARY);
    ctx_want_context(&h, 1, "branch-default", "branch-result");
}

#[test]
fn TestCTX_Strategy_InvalidRejected() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        "      - name: a\n        summarization_strategy: nope\n        prompt: a\n",
    ));
    let out = h.sakusen(&["validate"]);
    if out.code == 0
        || !format!("{}{}", out.stdout, out.stderr)
            .contains(r#"invalid summarization_strategy "nope""#)
    {
        errorf!(
            h,
            "validate: exit {} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestCTX_Headless_SummaryReplacesResult() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, "      - name: chatty\n        prompt: a\n"));
    h.hook("chatty", CTX_BIG_CHAT);
    h.respond("chatty", "the-result\n");
    h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    ctx_want_context(&h, 1, "chatty", CTX_SUMMARY);
    let calls = h.stub_calls("summarize_chat");
    if calls.len() != 1 {
        fatalf!(h, "summarize_chat calls = {}, want 1", calls.len());
    }
    let got = calls[0]
        .env
        .get("SAKUSEN_PURPOSE")
        .map(String::as_str)
        .unwrap_or("");
    if got != "summarize_chat" {
        errorf!(h, "summarizer SAKUSEN_PURPOSE = {got:?}");
    }
}

#[test]
fn TestCTX_Headless_SmallChatKeepsResult() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, "      - name: quiet\n        prompt: a\n"));
    h.respond("quiet", "the-result\n");
    h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    ctx_want_context(&h, 1, "quiet", "the-result");
    let n = h.stub_calls("summarize_chat").len();
    if n != 0 {
        errorf!(h, "summarize_chat ran {n} times for a small chat");
    }
}

#[test]
fn TestCTX_Headless_ResultFileWithoutChatSkipsSummary() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        "      - name: filed\n        agent: result-only\n        prompt: \"{{task.input}}\"\n",
    ));
    h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
    h.start_daemon();
    ctx_create(&h, &[&"long prompt ".repeat(600)]);
    ctx_wait_idle(&h, 1);

    ctx_want_context(&h, 1, "filed", "result-only-text");
    let n = h.stub_calls("summarize_chat").len();
    if n != 0 {
        errorf!(h, "summarize_chat ran {n} times with no chat");
    }
}

#[test]
fn TestCTX_Headless_SummarizerFailureDegrades() {
    subtests(&[CTX_NO_SUMMARIZER, "false", "true"], |summarizer| {
        let h = H::new();
        h.write_config(&ctx_config(
            &h,
            CtxCfg {
                summarizer,
                steps: "      - name: chatty\n        require_context: true\n        prompt: a\n",
                ..Default::default()
            },
        ));
        h.hook("chatty", CTX_BIG_CHAT);
        h.respond("chatty", "kept-result\n");
        h.start_daemon();
        ctx_create(&h, &[]);
        ctx_wait_idle(&h, 1);
        ctx_want_context(&h, 1, "chatty", "kept-result");
    });
}

#[test]
fn TestCTX_Interactive_SummarizedOnAdvance() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: pane
        agent: tm
        advance: explicit
        prompt: a
      - name: after
        prompt: "got=[{{steps.pane.context}}]"
"#,
    ));
    h.write_file(&format!("{}/chat.txt", h.root), "the conversation\n");
    h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
    h.start_daemon();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "tmux", CTX_WAIT);
    ctx_advance(&h);
    ctx_wait_idle(&h, 1);

    ctx_want_context(&h, 1, "pane", CTX_SUMMARY);
    ctx_contains(
        &h,
        "after prompt",
        &h.captured_prompt(1, "after"),
        &[&format!("got=[{CTX_SUMMARY}]")],
    );
}

#[test]
fn TestCTX_Interactive_NoAutomaticContextWithoutSummary() {
    subtests(
        &[
            "agent: tm\n        summarization_strategy: last_message",
            "agent: tm\n        summarization_strategy: none",
            "agent: tm-nochat",
        ],
        |step| {
            let h = H::new();
            h.write_config(&ctx_steps(
                &h,
                &format!(
                    "      - name: pane\n        {step}\n        prompt: a\n      - name: after\n        prompt: \"got=[{{{{steps.pane.context}}}}]\"\n"
                ),
            ));
            h.write_file(&format!("{}/chat.txt", h.root), "the conversation\n");
            h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
            h.start_daemon();
            ctx_create(&h, &[]);
            ctx_wait_idle(&h, 1);

            ctx_contains(
                &h,
                "after prompt",
                &h.captured_prompt(1, "after"),
                &["got=[]"],
            );
            let all = ctx_all(&h, "1");
            if let Some(pane) = all.get("pane").filter(|v| !v.is_empty()) {
                errorf!(h, "pane context = {pane:?}, want none");
            }
        },
    );
}

#[test]
fn TestCTX_Interactive_SummaryFailureContinuesEmpty() {
    let h = H::new();
    h.write_config(&ctx_config(
        &h,
        CtxCfg {
            summarizer: "false",
            steps: r#"      - name: pane
        agent: tm
        prompt: a
      - name: after
        prompt: "got=[{{steps.pane.context}}]"
"#,
            ..Default::default()
        },
    ));
    h.write_file(&format!("{}/chat.txt", h.root), "the conversation\n");
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    ctx_contains(
        &h,
        "after prompt",
        &h.captured_prompt(1, "after"),
        &["got=[]"],
    );
}

#[test]
fn TestCTX_Interactive_ManualValueKeptAndSatisfiesRequire() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: pane
        agent: tm
        advance: explicit
        require_context: true
        prompt: a
"#,
    ));
    h.respond_purpose("summarize_chat", &format!("{CTX_SUMMARY}\n"));
    h.start_daemon();
    let m = h.mcp();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "tmux", CTX_WAIT);
    ctx_publish(&h, &m, "pane", "folded by hand");
    // The paused step's row is already completed, so the write is visible now.
    ctx_want_context(&h, 1, "pane", "folded by hand");
    h.write_file(&format!("{}/chat.txt", h.root), "the conversation\n");
    ctx_advance(&h);
    ctx_wait_idle(&h, 1);

    ctx_want_context(&h, 1, "pane", "folded by hand");
    let n = h.stub_calls("summarize_chat").len();
    if n != 0 {
        errorf!(h, "summarize_chat ran {n} times over a manual value");
    }
}

#[test]
fn TestCTX_RequireContext_BlocksAdvance() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: pane
        agent: tm-nochat
        advance: explicit
        require_context: true
        prompt: a
      - name: next
        prompt: b
"#,
    ));
    h.start_daemon();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "tmux", CTX_WAIT);
    ctx_advance(&h);

    ctx_wait_error(&h, 1, "required step context could not be captured");
    for call in h.stub_calls("step") {
        if call.step == "next" {
            errorf!(h, "next step ran after the blocked capture");
        }
    }
}

#[test]
fn TestCTX_RequireContext_BlocksFinalize() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: pane
        agent: tm-nochat
        advance: explicit
        require_context: true
        prompt: a
"#,
    ));
    h.start_daemon();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "tmux", CTX_WAIT);
    ctx_advance(&h);

    ctx_wait_error(&h, 1, "required step context could not be captured");
    if ctx_task_str(&h, 1, "status") == "completed" {
        errorf!(h, "task completed despite the blocked finalization");
    }
}

#[test]
fn TestCTX_Visibility_LaterStepsAndRerunClears() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: first
        summarization_strategy: last_message
        prompt: "later=[{{steps.second.context}}] loop={{loop.iteration}}/{{loop.max_iterations}}"
      - name: second
        summarization_strategy: last_message
        prompt: "iter={{loop.iteration}}/{{loop.max_iterations}}"
        loop:
          goto: first
          max_iterations: 2
          until: "false"
      - name: outside
        prompt: "out={{loop.iteration}}/{{loop.max_iterations}}"
"#,
    ));
    let snap = format!("{}/snap.txt", h.root);
    h.hook(
        "second",
        &format!(r#""$CONF_BIN" step-context "$SAKUSEN_TASK_ID" --all >> {snap:?}"#),
    );
    h.respond("first", "first-context\n");
    h.respond("second", "second-context\n");
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    ctx_contains(
        &h,
        "first prompt on the last pass",
        &h.captured_prompt(1, "first"),
        &["later=[second-context]"],
    );
    ctx_contains(&h, "looping step", &h.captured_prompt(1, "second"), &["/2"]);
    ctx_contains(
        &h,
        "outside the loop",
        &h.captured_prompt(1, "outside"),
        &["out=0/0"],
    );
    let data = ctx_read(&h, "snapshot", &snap);
    if data.contains("second-context") {
        errorf!(
            h,
            "a re-run step kept its previous context while running:\n{data}"
        );
    }
}

#[test]
fn TestCTX_Visibility_FailedStepHidden() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, "      - name: doomed\n        prompt: a\n        retry: {max_attempts: 0}\n"));
    h.hook("doomed", &format!("{}exit 1\n", ctx_gate(&h, "doomed")));
    h.start_daemon();
    let m = h.mcp();
    ctx_create(&h, &[]);
    ctx_await_gate(&h, "doomed");
    ctx_publish(&h, &m, "doomed", "never visible");
    ctx_open(&h, "doomed");
    h.wait_status_in(1, "failed", CTX_WAIT);

    let all = ctx_all(&h, "1");
    if !all.is_empty() {
        errorf!(h, "failed step context visible: {all:?}");
    }
}

#[test]
fn TestCTX_ParallelAggregate_Format() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: group
        parallel:
          isolation: worktree
          require: 1
          branches:
            - name: alpha
              prompt: a
            - name: empty
              summarization_strategy: none
              prompt: b
            - name: broken
              agent: boom
              prompt: c
      - name: synth
        prompt: "agg:{{steps.group.context}}:end"
"#,
    ));
    h.respond("alpha", "  alpha result  \n");
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let aggregate = h.step_context(1, "group");
    let want = "## alpha (stub)\n\nalpha result\n\n## empty (stub) (no context)\n\n## broken (boom) (failed: ";
    if !aggregate.starts_with(want) {
        errorf!(h, "aggregate = {aggregate:?}, want prefix {want:?}");
    }
    ctx_want_context(&h, 1, "alpha", "alpha result");
    ctx_contains(
        &h,
        "aggregate placeholder",
        &h.captured_prompt(1, "synth"),
        &[&format!("agg:{aggregate}:end")],
    );
}

#[test]
fn TestCTX_UpdateStepContext_ArgumentErrors() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, "      - name: live\n        prompt: a\n"));
    h.hook("live", &ctx_gate(&h, "live"));
    h.start_daemon();
    let m = h.mcp();

    let no_task = "task_id is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)";
    let no_step = "step_name is required (SAKUSEN_STEP env var not set; this tool must be called from a running sakusen step)";
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": -1, "step_name": "live", "context": "x"}),
        "task_id must be a positive integer",
    );
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"step_name": "live", "context": "x"}),
        no_task,
    );
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 1, "step_name": "   ", "context": "x"}),
        no_step,
    );
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 1, "step_name": "live", "context": "x", "mode": "merge"}),
        r#"invalid mode "merge": must be "replace" or "append""#,
    );
    for bad in ["abc", "0", "-3"] {
        ctx_mcp_err(
            &h,
            &h.mcp_with_env([("SAKUSEN_TASK_ID", bad)]),
            "update_step_context",
            json!({"step_name": "live", "context": "x"}),
            &format!("invalid SAKUSEN_TASK_ID={bad:?}"),
        );
    }

    ctx_create(&h, &[]);
    ctx_await_gate(&h, "live");
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 1, "step_name": "other", "context": "x"}),
        "update step context failed: ",
    );
    ctx_open(&h, "live");
    ctx_wait_idle(&h, 1);
}

#[test]
fn TestCTX_UpdateStepContext_EnvDefaultsAndModes() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: live
        summarization_strategy: none
        prompt: a
"#,
    ));
    h.hook("live", &ctx_gate(&h, "live"));
    h.start_daemon();
    let m = h.mcp_with_env([("SAKUSEN_TASK_ID", "1"), ("SAKUSEN_STEP", " live ")]);
    ctx_create(&h, &[]);
    ctx_await_gate(&h, "live");

    for args in [
        json!({"context": "replaced", "mode": ""}),
        json!({"context": ""}),
        json!({"context": "one", "mode": " APPEND "}),
        json!({"context": "two", "mode": "append"}),
    ] {
        let shown = args.to_string();
        let (text, is_err) = m.must_call("update_step_context", args);
        if is_err || text != "ok" {
            errorf!(
                h,
                "update_step_context({shown}): isErr={is_err} text={text:?}"
            );
        }
    }
    ctx_open(&h, "live");
    ctx_wait_idle(&h, 1);

    let got = h.step_context(1, "live");
    if got != "one\ntwo" {
        errorf!(h, "context = {got:?}, want {:?}", "one\ntwo");
    }
}

#[test]
fn TestCTX_ActiveStep_RunningStepRejections() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: live
        prompt: a
      - name: later
        prompt: b
"#,
    ));
    h.hook("live", &ctx_gate(&h, "live"));
    h.start_daemon();
    let m = h.mcp();

    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 99, "step_name": "live", "context": "x"}),
        "failed to get task #99:",
    );

    ctx_create(&h, &[]);
    ctx_await_gate(&h, "live");
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 1, "step_name": "later", "context": "x"}),
        r#"step "later" is not the active step (current: "live")"#,
    );
    ctx_open(&h, "live");
    ctx_wait_idle(&h, 1);

    h.must_sakusen(&[
        "create",
        "--title",
        "not yet",
        "--workflow",
        "w",
        "--not-before",
        "2099-01-02T15:04:05Z",
        "later task",
    ]);
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 2, "step_name": "live", "context": "x"}),
        "task #2 has no active step",
    );
}

#[test]
fn TestCTX_ActiveStep_ParallelGroup() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: group
        parallel:
          branches:
            - name: one
              prompt: a
      - name: other
        parallel:
          branches:
            - name: stranger
              prompt: b
"#,
    ));
    h.hook("one", &ctx_gate(&h, "one"));
    h.start_daemon();
    let m = h.mcp();
    ctx_create(&h, &[]);
    ctx_await_gate(&h, "one");

    ctx_publish(&h, &m, "one", "from the branch");
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 1, "step_name": "group", "context": "x"}),
        r#""group" is a parallel group; branches publish their own context"#,
    );
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 1, "step_name": "stranger", "context": "x"}),
        r#"step "stranger" is not the active step (current: "group")"#,
    );
    ctx_open(&h, "one");
    ctx_wait_idle(&h, 1);
    ctx_want_context(&h, 1, "one", "from the branch");
}

#[test]
fn TestCTX_ActiveStep_PausedInteractiveStep() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: pane
        agent: tm
        advance: explicit
        summarization_strategy: none
        prompt: a
      - name: next
        prompt: b
"#,
    ));
    h.start_daemon();
    let m = h.mcp();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "tmux", CTX_WAIT);

    ctx_publish(&h, &m, "pane", "paused value");
    ctx_mcp_err(
        &h,
        &m,
        "update_step_context",
        json!({"task_id": 1, "step_name": "next", "context": "x"}),
        r#"step "next" is not the active step (current: "pane")"#,
    );
    ctx_want_context(&h, 1, "pane", "paused value");
}

#[test]
fn TestCTX_StepContextCommand_Errors() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        "      - name: stripped\n        summarization_strategy: none\n        prompt: a\n",
    ));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let cases: [(&[&str], &str); 5] = [
        (
            &["step-context", "1"],
            "either --step <name> or --all is required",
        ),
        (
            &["step-context", "1", "--step", "a", "--all"],
            "--step and --all are mutually exclusive",
        ),
        (&["step-context", "nope", "--all"], "invalid task ID: nope"),
        (&["step-context", "99", "--all"], "task #99 not found: "),
        (
            &["step-context", "1", "--step", "ghost"],
            r#"step "ghost" not found; available steps: (none)"#,
        ),
    ];
    for (args, want) in cases {
        let out = h.sakusen(args);
        if out.code == 0 || !out.stderr.contains(want) {
            errorf!(
                h,
                "{args:?}: exit {} stdout={:?} stderr={:?}, want {want:?}",
                out.code,
                out.stdout,
                out.stderr
            );
        }
    }
    let out = h.sakusen(&["step-context", "1", "--all"]);
    if out.code != 0 || out.stdout != "{}\n" {
        errorf!(
            h,
            "--all with nothing saved: exit {} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestCTX_StepContextCommand_RawAndAll() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: beta
        prompt: a
      - name: alpha
        summarization_strategy: last_message
        prompt: b
      - name: blank
        summarization_strategy: none
        prompt: c
"#,
    ));
    h.hook("beta", &ctx_gate(&h, "beta"));
    h.respond("alpha", "alpha context\n");
    h.start_daemon();
    let m = h.mcp();
    ctx_create(&h, &[]);
    ctx_await_gate(&h, "beta");
    let raw = "exact \n\ntext\n\n";
    ctx_publish(&h, &m, "beta", raw);
    ctx_open(&h, "beta");
    ctx_wait_idle(&h, 1);

    let got = h.step_context(1, "beta");
    if got != raw {
        errorf!(h, "--step = {got:?}, want raw {raw:?}");
    }
    let out = h.sakusen(&["step-context", "1", "--all"]);
    let want_all = format!("{}\n", json!({"alpha": "alpha context", "beta": raw}));
    if out.code != 0 || out.stdout != want_all {
        errorf!(h, "--all = {:?}, want {want_all:?}", out.stdout);
    }
    let out = h.sakusen(&["step-context", "1", "--step", "blank"]);
    if out.code == 0
        || !out
            .stderr
            .contains(r#"step "blank" not found; available steps: alpha, beta"#)
    {
        errorf!(h, "--step blank: exit {} stderr={:?}", out.code, out.stderr);
    }

    let (text, is_err) = m.must_call(
        "get_task",
        json!({"task_id": 1, "include_step_contexts": true}),
    );
    if is_err {
        fatalf!(h, "get_task: {text}");
    }
    let got: Value = match serde_json::from_str(&text) {
        Ok(got) => got,
        Err(e) => fatalf!(h, "decode get_task: {e}\n{text}"),
    };
    let contexts = &got["step_contexts"];
    if contexts.as_object().map(|o| o.len()) != Some(2)
        || contexts["beta"] != raw
        || contexts["alpha"] != "alpha context"
    {
        errorf!(h, "step_contexts = {contexts}");
    }
}

#[test]
fn TestCTX_Template_PlaceholdersResolve() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: first-step
        summarization_strategy: last_message
        prompt: "go"
        retry: {max_attempts: 0}
      - name: render
        prompt: |
          id={{task.id}} title={{task.title}} input={{task.input}} slug={{task.slug}} branch={{task.branch}}
          context={{task.context}}
          base={{git.base_branch}} target={{git.target_branch}} root={{git.repo_root}}
          now={{now}}
          spaced={{ task.id }}
          unknown={{no.such.thing}}
          kebab={{steps.first-step.context}} bare={{steps.first-step}}
          missing=[{{steps.ghost.context}}] future=[{{steps.later.context}}]
          branchname=[{{branch.name}}] item=[{{item.slug}}][{{item.index}}]
          images=[{{task.images}}] track=[{{track.context}}] conflict=[{{conflict.files}}]
      - name: later
        prompt: x
"#,
    ));
    // Task context set by edit only reaches a run started after the edit.
    let failed_once = format!("{}/failed-once", h.root);
    h.hook(
        "first-step",
        &format!("if [ ! -f {failed_once:?} ]; then touch {failed_once:?}; exit 1; fi\n"),
    );
    h.respond("first-step", "first output\n");
    h.start_daemon();
    ctx_create(
        &h,
        &[
            "--slug",
            "my-slug",
            "literal {{task.id}} and {{prompt.nope}}",
        ],
    );
    h.wait_status_in(1, "failed", CTX_WAIT);
    h.must_sakusen(&["edit", "1", "--context", "the task context"]);
    h.must_sakusen(&["retry", "1"]);
    ctx_wait_idle(&h, 1);

    let branch = ctx_task_str(&h, 1, "branch");
    let slug = ctx_task_str(&h, 1, "slug");
    let got = h.captured_prompt(1, "render");
    ctx_contains(
        &h,
        "render prompt",
        &got,
        &[
            &format!(
                "id=1 title=ctx task input=literal {{{{task.id}}}} and {{{{prompt.nope}}}} slug={slug} branch={branch}\n"
            ),
            "context=the task context\n",
            &format!("base=main target=main root={}\n", h.project_dir),
            "spaced={{ task.id }}\n",
            "unknown={{no.such.thing}}\n",
            "kebab=first output bare=first output\n",
            "missing=[] future=[]\n",
            "branchname=[] item=[][]\n",
            "images=[] track=[] conflict=[]\n",
        ],
    );
    let now = Regex::new(r"now=\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(Z|[+-]\d{2}:\d{2})\n").unwrap();
    if !now.is_match(&got) {
        errorf!(h, "{{{{now}}}} is not RFC 3339:\n{got}");
    }
}

#[test]
fn TestCTX_Template_NowFreshOnRetry() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        "      - name: timed\n        prompt: \"now={{now}}\"\n        retry: {max_attempts: 0}\n",
    ));
    let first = format!("{}/first-prompt.txt", h.root);
    h.hook(
        "timed",
        &format!(
            "if [ ! -f {first:?} ]; then cp \"$SAKUSEN_PROMPT_FILE\" {first:?}; sleep 1.2; exit 1; fi\n"
        ),
    );
    h.start_daemon();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "failed", CTX_WAIT);
    h.must_sakusen(&["retry", "1"]);
    ctx_wait_idle(&h, 1);

    let data = ctx_read(&h, "first prompt", &first);
    let retried = h.captured_prompt(1, "timed");
    if retried == data {
        errorf!(h, "retry reused the first {{{{now}}}}: {retried:?}");
    }
}

#[test]
fn TestCTX_TaskRefs_RenderAndSinglePass() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: use
        prompt: |
          title={{tasks.1.title}} input={{tasks.1.input}}
          malformed={{tasks.abc.title}} zero={{tasks.0.title}} nofield={{tasks.1}}
          unsupported=[{{tasks.1.status}}] missing=[{{tasks.99.title}}] extra=[{{tasks.1.title.x}}]
          self={{tasks.2.title}}
          inlined={{task.input}}
"#,
    ));
    h.start_daemon();
    h.must_sakusen(&[
        "create",
        "--title",
        "source title",
        "--workflow",
        "w",
        "source",
    ]);
    ctx_wait_idle(&h, 1);
    h.must_sakusen(&["edit", "1", "--input", "source {{tasks.1.title}} input"]);
    h.must_sakusen(&[
        "create",
        "--title",
        "reader",
        "--workflow",
        "w",
        "from {{tasks.1.input}}",
    ]);
    ctx_wait_idle(&h, 2);

    ctx_contains(
        &h,
        "use prompt",
        &h.captured_prompt(2, "use"),
        &[
            "title=source title input=source {{tasks.1.title}} input\n",
            "malformed={{tasks.abc.title}} zero={{tasks.0.title}} nofield={{tasks.1}}\n",
            "unsupported=[] missing=[] extra=[]\n",
            "self=reader\n",
            "inlined=from source {{tasks.1.title}} input\n",
        ],
    );
}

#[test]
fn TestCTX_TaskRefs_ValidationErrors() {
    let h = H::new();
    let cfg = ctx_steps(
        &h,
        "      - name: only\n        prompt: a\n      - name: boom-step\n        agent: boom\n        prompt: b\n        retry: {max_attempts: 0}\n",
    );
    h.write_config(&cfg);
    let other = h.add_project(&cfg);
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "doomed", "--workflow", "w", "doomed"]);
    h.wait_status_in(1, "failed", CTX_WAIT);
    let out = h.sakusen_in(
        &other,
        &[
            "create",
            "--title",
            "elsewhere",
            "--workflow",
            "w",
            "elsewhere",
        ],
    );
    if out.code != 0 {
        setup_fail(&format!("create in other project: {}", out.stderr));
    }

    for (input, want) in [
        (
            "{{tasks.1.status}}",
            r#"unsupported task ref field "status" in {{tasks.1.status}} (supported: title, branch, input, context)"#,
        ),
        ("{{tasks.99.title}}", "task #99 referenced in "),
        ("{{tasks.1.title}}", "is failed"),
        ("{{tasks.2.title}}", "belongs to another project"),
    ] {
        let out = h.sakusen(&["create", "--title", "bad", "--workflow", "w", input]);
        if out.code == 0 || !out.stderr.contains(want) {
            errorf!(
                h,
                "create {input:?}: exit {} stdout={:?} stderr={:?}, want {want:?}",
                out.code,
                out.stdout,
                out.stderr
            );
        }
    }
    let out = h.sakusen(&["edit", "1", "--input", "{{tasks.1.status}}"]);
    if out.code == 0 || !out.stderr.contains("unsupported task ref field") {
        errorf!(h, "edit --input: exit {} stderr={:?}", out.code, out.stderr);
    }
    let got = ctx_task_str(&h, 1, "input");
    if got != "doomed" {
        errorf!(h, "rejected edit changed input to {got:?}");
    }
}

#[test]
fn TestCTX_TaskRefs_AutoBlockersAndSelf() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, "      - name: only\n        prompt: a\n"));
    h.hook("only", &ctx_gate(&h, "only"));
    h.start_daemon();
    h.must_sakusen(&[
        "create",
        "--title",
        "active",
        "--workflow",
        "w",
        "extra {{tasks.99.title.x}}",
    ]);
    ctx_await_gate(&h, "only");
    h.must_sakusen(&["edit", "1", "--input", "self {{tasks.1.title}}"]);

    h.must_sakusen(&[
        "create",
        "--title",
        "reader",
        "--workflow",
        "w",
        "uses {{tasks.1.title}}",
    ]);
    let blocked = h.task(2)["blocked_by"].clone();
    let got = blocked.as_array().map(Vec::as_slice).unwrap_or(&[]);
    if got.len() != 1 || got[0].as_f64() != Some(1.0) {
        errorf!(h, "blocked_by = {blocked}, want [1]");
    }
    let got = h.task(1)["blocked_by"].clone();
    if !got.is_null() {
        errorf!(h, "self-reference became a blocker: {got}");
    }
    ctx_open(&h, "only");
    ctx_wait_idle(&h, 2);

    h.must_sakusen(&[
        "create",
        "--title",
        "late",
        "--workflow",
        "w",
        "uses {{tasks.1.title}}",
    ]);
    let got = h.task(3)["blocked_by"].clone();
    if !got.is_null() {
        errorf!(h, "completed reference added a blocker: {got}");
    }
}

#[test]
fn TestCTX_Track_ChainAndLiveUpdates() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: first
        prompt: "name={{track.name}} own=[{{track.own_context}}]"
      - name: second
        prompt: "chain=[{{track.context}}]"
"#,
    ));
    h.hook("first", &ctx_gate(&h, "first"));
    h.start_daemon();
    h.must_sakusen(&["tracks", "create", "root-track", "--context", "root ctx"]);
    h.must_sakusen(&["tracks", "create", "blank-track", "--parent", "root-track"]);
    h.must_sakusen(&[
        "tracks",
        "create",
        "leaf-track",
        "--parent",
        "blank-track",
        "--context",
        "leaf ctx",
    ]);
    ctx_create(&h, &["--track", "leaf-track"]);
    ctx_await_gate(&h, "first");
    h.must_sakusen(&["tracks", "set-context", "leaf-track", "leaf updated"]);
    ctx_open(&h, "first");
    ctx_wait_idle(&h, 1);

    ctx_contains(
        &h,
        "first prompt",
        &h.captured_prompt(1, "first"),
        &["name=leaf-track own=[leaf ctx]"],
    );
    ctx_contains(
        &h,
        "second prompt",
        &h.captured_prompt(1, "second"),
        &["chain=[## Track: root-track\n\nroot ctx\n\n## Track: leaf-track\n\nleaf updated]"],
    );
}

#[test]
fn TestCTX_Track_TracklessRendersEmpty() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        "      - name: only\n        prompt: \"[{{track.id}}][{{track.name}}][{{track.own_context}}][{{track.context}}]\"\n",
    ));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);
    ctx_contains(&h, "prompt", &h.captured_prompt(1, "only"), &["[][][][]"]);
}

#[test]
fn TestCTX_Branch_PlaceholdersIsolated() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: group
        parallel:
          isolation: worktree
          branches:
            - name: try-a
              prompt: "self={{branch.name}} agent={{branch.agent}}"
            - name: v1.2
              prompt: "dotted"
      - name: shared
        parallel:
          branches:
            - name: inplace
              prompt: "x"
      - name: pick
        prompt: |
          branch={{branches.try-a.branch}}
          dotted={{branches.v1.2.branch}}
          wt={{branches.try-a.worktree}}
          ctx={{steps.try-a.context}}
          unknown=[{{branches.ghost.branch}}] badfield=[{{branches.try-a.nope}}] sharedwt=[{{branches.inplace.worktree}}]
"#,
    ));
    h.respond("try-a", "branch context\n");
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    ctx_contains(
        &h,
        "branch prompt",
        &h.captured_prompt(1, "try-a"),
        &["self=try-a agent=stub"],
    );
    let task_branch = ctx_task_str(&h, 1, "branch");
    let got = h.captured_prompt(1, "pick");
    ctx_contains(
        &h,
        "pick prompt",
        &got,
        &[
            &format!("branch={task_branch}-try-a\n"),
            &format!("dotted={task_branch}-v1.2\n"),
            "ctx=branch context\n",
            "unknown=[] badfield=[] sharedwt=[]\n",
        ],
    );
    if !Regex::new(r"wt=/\S+-try-a\n").unwrap().is_match(&got) {
        errorf!(h, "worktree placeholder:\n{got}");
    }
}

/// Publishes items to the fanout that follows the step.
fn ctx_publish_hook(h: &H, items: &str) -> String {
    let file = format!("{}/items.json", h.root);
    h.write_file(&file, items);
    format!("\"$CONF_BIN\" publish-items --file {file:?} > /dev/null\n")
}

const CTX_ITEMS: &str = r#"[
  {"slug": "one", "title": "Item One", "input": "input one"},
  {"slug": "two", "title": "Item Two", "input": "input two"}
]"#;

const CTX_CHILD_WORKFLOW: &str = "  - name: child\n    steps:\n      - name: child-work\n        prompt: \"Do: {{task.input}}\"\n";

#[test]
fn TestCTX_Fanout_ItemPlaceholders() {
    let h = H::new();
    h.write_config(&ctx_config(
        &h,
        CtxCfg {
            workflows: CTX_CHILD_WORKFLOW,
            steps: r#"      - name: inventory
        prompt: go
      - name: units
        fanout:
          from: inventory
          workflow: child
          input: "slug={{item.slug}} title={{item.title}} idx={{item.index}} in={{item.input}}"
"#,
            ..Default::default()
        },
    ));
    h.hook("inventory", &ctx_publish_hook(&h, CTX_ITEMS));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let mut inputs = vec![ctx_task_str(&h, 2, "input"), ctx_task_str(&h, 3, "input")];
    inputs.sort();
    let want = [
        "slug=one title=Item One idx=1 in=input one",
        "slug=two title=Item Two idx=2 in=input two",
    ];
    if inputs != want {
        errorf!(h, "child inputs = {inputs:?}, want {want:?}");
    }
}

#[test]
fn TestCTX_Fanout_NodePlaceholders() {
    let h = H::new();
    h.write_config(&ctx_config(
        &h,
        CtxCfg {
            workflows: CTX_CHILD_WORKFLOW,
            steps: r#"      - name: build
        fanout:
          nodes:
            - name: first
              workflow: child
              input: "plain"
            - name: second
              workflow: child
              needs: [first]
              input: "slug={{item.slug}} title={{item.title}} in=[{{item.input}}] sib=[{{steps.first.context}}]"
"#,
            ..Default::default()
        },
    ));
    h.respond("child-work", "node output\n");
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let input = ctx_task_str(&h, 3, "input");
    let want = "slug=second title=second in=[] sib=[";
    if !input.starts_with(want) || input.ends_with("sib=[]") {
        errorf!(
            h,
            "node input = {input:?}, want prefix {want:?} and a non-empty sibling context"
        );
    }
}

#[test]
fn TestCTX_Fanout_InputResolutionFails() {
    let h = H::new();
    h.write_config(&ctx_config(
        &h,
        CtxCfg {
            workflows: CTX_CHILD_WORKFLOW,
            steps: r#"      - name: inventory
        prompt: go
      - name: units
        fanout:
          from: inventory
          workflow: child
          input: "{{prompt.absent}}"
"#,
            ..Default::default()
        },
    ));
    h.hook("inventory", &ctx_publish_hook(&h, CTX_ITEMS));
    h.start_daemon();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "failed", CTX_WAIT);

    let got = ctx_task_str(&h, 1, "error_message");
    ctx_contains(
        &h,
        "error_message",
        &got,
        &[
            r#"fanout "units": input for item ""#,
            "prompt include {{prompt.absent}} not found",
        ],
    );
}

/// Makes the task's commit collide with a commit on main.
const CTX_CONFLICT_HOOK: &str = r#"git -C "$SAKUSEN_PROJECT_PATH" config user.email c@example.invalid
git -C "$SAKUSEN_PROJECT_PATH" config user.name c
printf 'main side\n' > "$SAKUSEN_PROJECT_PATH/conflict.txt"
git -C "$SAKUSEN_PROJECT_PATH" add conflict.txt
git -C "$SAKUSEN_PROJECT_PATH" commit -qm 'main side'
printf 'task side\n' > conflict.txt
"#;

#[test]
fn TestCTX_MergeConflictPrompt_Placeholders() {
    let h = H::new();
    h.write_config(&ctx_config(
        &h,
        CtxCfg {
            top: r#"merge_conflicts:
  agent: stub
  prompt: |
    files={{conflict.files}}
    id={{task.id}} base={{git.base_branch}}
    step=[{{steps.work.context}}] loop={{loop.iteration}} track=[{{track.context}}]
    ref=[{{tasks.1.title}}] input={{task.input}}
    wt={{task.worktree}} fin={{task.finalize}} vc=[{{git.verify_command}}] va={{git.verify_applies}}
"#,
            steps: "      - name: work\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.hook(
        "work",
        &format!("if [ \"$SAKUSEN_TASK_ID\" = 2 ]; then\n{CTX_CONFLICT_HOOK}fi\n"),
    );
    h.respond("work", "step output\n");
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);
    ctx_create(&h, &["raw {{tasks.1.title}}"]);

    ctx_contains(
        &h,
        "merge-conflict prompt",
        &h.captured_prompt(2, "resolve-conflicts"),
        &[
            "files=- `conflict.txt`\n",
            "id=2 base=main\n",
            "step=[] loop=0 track=[]\n",
            "ref=[] input=raw {{tasks.1.title}}\n",
            "wt=true fin=commit and merge into main vc=[] va=false\n",
        ],
    );
}

fn ctx_capture_summarizer(capture: &str) -> String {
    format!(
        r#"bash -c "[ \"\$SAKUSEN_PURPOSE\" = summarize_chat ] && cat \"\$SAKUSEN_PROMPT_FILE\" > {capture}; echo summarized""#
    )
}

#[test]
fn TestCTX_SummarizationPrompt_Placeholders() {
    let h = H::new();
    let capture = format!("{}/summarize-prompt.txt", h.root);
    h.write_config(&ctx_config(
        &h,
        CtxCfg {
            summarizer: &ctx_capture_summarizer(&capture),
            steps: r#"      - name: earlier
        prompt: go
      - name: chatty
        summarization_prompt: "id={{task.id}} fin=[{{task.finalize}}] wt={{task.worktree}} step=[{{steps.earlier.context}}] loop={{loop.iteration}} track=[{{track.context}}] A:{{chat}} B:{{chat}}"
        prompt: go
"#,
            ..Default::default()
        },
    ));
    h.respond("earlier", "earlier context\n");
    h.hook("chatty", CTX_BIG_CHAT);
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let got = ctx_read(&h, "captured summarizer prompt", &capture);
    ctx_contains(
        &h,
        "summarization prompt",
        &got,
        &[
            "id=1 fin=[commit and merge into main] wt=true step=[] loop=0 track=[] A:",
            " B:",
            "chat line 1 ",
        ],
    );
    if got.contains("--- CONVERSATION LOG ---") {
        let head: String = got.chars().take(300).collect();
        errorf!(h, "chat appended despite {{{{chat}}}}:\n{head}");
    }
    let n = got.matches("chat line 120 ").count();
    if n != 2 {
        errorf!(h, "{{{{chat}}}} expanded {n} times, want 2");
    }
}

#[test]
fn TestCTX_SummarizationPrompt_AppendsChatWithoutPlaceholder() {
    let h = H::new();
    let capture = format!("{}/summarize-prompt.txt", h.root);
    h.write_config(&ctx_config(
        &h,
        CtxCfg {
            summarizer: &ctx_capture_summarizer(&capture),
            steps: "      - name: chatty\n        summarization_prompt: \"custom instruction\"\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.hook("chatty", CTX_BIG_CHAT);
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let data = ctx_read(&h, "captured summarizer prompt", &capture);
    ctx_contains(
        &h,
        "summarization prompt",
        &data,
        &[
            "custom instruction",
            "--- CONVERSATION LOG ---",
            "chat line 1 ",
        ],
    );
}

#[test]
fn TestCTX_PromptInclude_PrecedenceAndNewline() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: use
        prompt: "[{{prompt.shared}}][{{prompt.home-only}}][{{prompt.spaced}}]"
"#,
    ));
    h.write_file(".sakusen/prompts/shared.md", "project {{task.id}}\n");
    h.write_file(
        &format!("{}/.sakusen/prompts/shared.md", h.home),
        "home version\n",
    );
    h.write_file(
        &format!("{}/.sakusen/prompts/home-only.md", h.home),
        "home only",
    );
    h.write_file(".sakusen/prompts/spaced.md", "  spaced\n\n");
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    ctx_contains(
        &h,
        "use prompt",
        &h.captured_prompt(1, "use"),
        &["[project 1][home only][  spaced\n]"],
    );
}

#[test]
fn TestCTX_PromptInclude_FrozenAtCreation() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: edit
        prompt: go
      - name: use
        prompt: "included=[{{prompt.part}}]"
"#,
    ));
    let part = format!("{}/.sakusen/prompts/part.md", h.project_dir);
    h.write_file(&part, "original");
    h.hook("edit", &format!("printf changed > {part:?}\n"));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let got = h.captured_prompt(1, "use");
    if !got.contains("included=[original]") {
        errorf!(h, "include not frozen at creation: {got:?}");
    }
}

#[test]
fn TestCTX_PromptInclude_LoadErrors() {
    // (case, steps, top-level keys, wanted error)
    subtests(
        &[
            (
                "bad-name",
                r#"{name: a, prompt: "{{prompt.a.b}}"}"#,
                "",
                r#"invalid prompt include name "a.b" in {{prompt.a.b}} (letters, digits, dashes and underscores only)"#,
            ),
            (
                "not-found",
                r#"{name: a, prompt: "{{prompt.gone}}"}"#,
                "",
                r#"workflow "w": step "a": prompt: prompt include {{prompt.gone}} not found (searched: "#,
            ),
            (
                "nested",
                r#"{name: a, prompt: "{{prompt.outer}}"}"#,
                "",
                r#"prompt include "outer": included files must not contain {{prompt.*}} placeholders (includes are one level deep)"#,
            ),
            (
                "malformed",
                r#"{name: a, prompt: "{{prompt.bad"}"#,
                "",
                r#"malformed prompt include near "{{prompt.""#,
            ),
            (
                "summarization",
                r#"{name: a, prompt: x, summarization_prompt: "{{prompt.gone}}"}"#,
                "",
                r#"workflow "w": step "a": summarization_prompt: prompt include {{prompt.gone}} not found"#,
            ),
            (
                "branch",
                r#"{name: g, parallel: {branches: [{name: b, prompt: "{{prompt.gone}}"}]}}"#,
                "",
                r#"workflow "w": step "g": branch "b": prompt: prompt include {{prompt.gone}} not found"#,
            ),
            (
                "merge-conflict",
                "{name: a, prompt: x}",
                "merge_conflicts:\n  agent: stub\n  prompt: \"{{prompt.gone}}\"\n",
                "prompt include {{prompt.gone}} not found",
            ),
        ],
        |(_, steps, top, want)| {
            let h = H::new();
            h.write_file(".sakusen/prompts/outer.md", "{{prompt.inner}}");
            h.write_config(&ctx_config(
                &h,
                CtxCfg {
                    top,
                    steps: &format!("      - {steps}\n"),
                    ..Default::default()
                },
            ));
            let out = h.sakusen(&["validate"]);
            if out.code == 0 || !format!("{}{}", out.stdout, out.stderr).contains(want) {
                errorf!(
                    h,
                    "validate: exit {} stdout={:?} stderr={:?}, want {want:?}",
                    out.code,
                    out.stdout,
                    out.stderr
                );
            }
        },
    );
}

// Includes are expanded at creation, so the run succeeds with the
// original text. A step that fails on the missing include is also accepted;
// either outcome is checked in full.
#[test]
fn TestCTX_PromptInclude_RemovedMidRun() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: remove
        prompt: go
      - name: use
        prompt: "[{{prompt.part}}]"
"#,
    ));
    let part = format!("{}/.sakusen/prompts/part.md", h.project_dir);
    h.write_file(&part, "original");
    h.hook("remove", &format!("rm {part:?}\n"));
    h.start_daemon();
    ctx_create(&h, &[]);

    // The CLI cannot load the project once the include is gone, so poll over MCP.
    let m = h.mcp();
    let mut task = Value::Null;
    h.eventually(CTX_WAIT, "task finished", || {
        let (text, is_err) = m.must_call("get_task", json!({"task_id": 1}));
        if is_err {
            return false;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
            return false;
        };
        task = parsed["task"].clone();
        task["status"] == "failed" || task["status"] == "completed"
    });
    if task["status"] == "completed" {
        ctx_contains(
            &h,
            "use prompt",
            &h.captured_prompt(1, "use"),
            &["[original]"],
        );
        return;
    }
    let got = task["error_message"].as_str().unwrap_or("");
    ctx_contains(
        &h,
        "error_message",
        got,
        &[r#"step "use": prompt: prompt include {{prompt.part}} not found (searched: "#],
    );
    for call in h.stub_calls("step") {
        if call.step == "use" {
            errorf!(h, "an agent started for the failed prompt");
        }
    }
}

fn ctx_image_paths(h: &H, names: &[&str]) -> Vec<Value> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let path = format!("{}/attachments/d{i}/{name}", h.root);
            h.write_file(&path, &format!("image-{i}"));
            json!(path)
        })
        .collect()
}

fn ctx_create_with_images(h: &H, images: &[Value], workdir: Option<&str>) {
    let mut args =
        json!({"input": "images task", "title": "images", "workflow": "w", "images": images});
    if let Some(workdir) = workdir {
        args["workdir"] = json!(workdir);
    }
    let (text, is_err) = h.mcp().must_call("create_task", args);
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
}

#[test]
fn TestCTX_Images_CopiedAndListedInPrompt() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: look
        prompt: "images=[{{task.images}}]"
      - name: plain
        prompt: "second"
"#,
    ));
    let listing = format!("{}/images.txt", h.root);
    h.hook(
        "look",
        &format!("for f in .sakusen/images/*; do echo \"$f:$(cat \"$f\")\"; done > {listing:?}\n"),
    );
    h.start_daemon();
    let images = ctx_image_paths(&h, &["b.png", "a.png", "b.png"]);
    ctx_create_with_images(&h, &images, None);
    ctx_wait_idle(&h, 1);

    let got_images = h.task(1)["images"].as_array().cloned().unwrap_or_default();
    if got_images != images {
        errorf!(h, "task images = {got_images:?}, want {images:?}");
    }
    let got = ctx_read(&h, "listing", &listing);
    let want = ".sakusen/images/a.png:image-1\n.sakusen/images/b.png:image-2\n";
    if got != want {
        errorf!(h, "copied images = {got:?}, want {want:?}");
    }
    let section = "\n\n## Attached Images\n\nThe following images were attached to this task. Use your file reading tool to view them:\n\n- `.sakusen/images/b.png`\n- `.sakusen/images/a.png`\n- `.sakusen/images/b.png`";
    let prompt = h.captured_prompt(1, "look");
    ctx_contains(
        &h,
        "look prompt",
        &prompt,
        &[
            "images=[.sakusen/images/b.png\n.sakusen/images/a.png\n.sakusen/images/b.png]",
            section,
        ],
    );
    ctx_contains(
        &h,
        "plain prompt",
        &h.captured_prompt(1, "plain"),
        &[&format!("second{section}")],
    );
}

#[test]
fn TestCTX_Images_AbsentMeansNoSection() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        "      - name: only\n        prompt: \"images=[{{task.images}}]\"\n",
    ));
    h.start_daemon();
    ctx_create_with_images(&h, &[], None);
    ctx_wait_idle(&h, 1);

    let prompt = h.captured_prompt(1, "only");
    ctx_contains(&h, "prompt", &prompt, &["images=[]"]);
    if prompt.contains("Attached Images") {
        errorf!(h, "section present without images:\n{prompt}");
    }
}

#[test]
fn TestCTX_Images_CreateTasksAndWaitRemoved() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let tools = h.mcp().must_list_tools();
    if tools.iter().any(|t| t == "create_tasks_and_wait") {
        errorf!(h, "create_tasks_and_wait still advertised: {tools:?}");
    }
}

#[test]
fn TestCTX_Images_RelativeToWorkdirAndBranchCopy() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: group
        parallel:
          isolation: worktree
          branches:
            - name: isolated
              prompt: "go"
"#,
    ));
    h.write_file("sub/.keep", "");
    h.must_git(&["add", "sub/.keep"]);
    h.must_git(&["commit", "-m", "add sub"]);
    let seen = format!("{}/seen.txt", h.root);
    h.hook(
        "isolated",
        &format!("pwd > {seen:?}; cat ../.sakusen/images/pic.png >> {seen:?}\n"),
    );
    h.start_daemon();
    let images = ctx_image_paths(&h, &["pic.png"]);
    ctx_create_with_images(&h, &images, Some("sub"));
    ctx_wait_idle(&h, 1);

    ctx_contains(
        &h,
        "branch prompt",
        &h.captured_prompt(1, "isolated"),
        &["- `../.sakusen/images/pic.png`"],
    );
    let data = ctx_read(&h, "seen", &seen);
    let lines: Vec<&str> = data.trim().split('\n').collect();
    if lines.len() != 2 || !lines[0].ends_with("-isolated/sub") || lines[1] != "image-0" {
        errorf!(h, "isolated branch saw {lines:?}");
    }
}

#[test]
fn TestCTX_Images_CopyFailureDropsSection() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, "      - name: only\n        prompt: go\n"));
    h.start_daemon();
    let mut images = ctx_image_paths(&h, &["ok.png"]);
    images.push(json!(format!("{}/no-such.png", h.root)));
    ctx_create_with_images(&h, &images, None);
    ctx_wait_idle(&h, 1);

    let prompt = h.captured_prompt(1, "only");
    if prompt.contains("Attached Images") {
        errorf!(h, "section present after a failed copy:\n{prompt}");
    }
}

#[test]
fn TestCTX_Logs_WorktreeDirAndTaskLog() {
    let h = H::new();
    h.write_config(&ctx_steps(
        &h,
        r#"      - name: first
        prompt: go
      - name: second
        prompt: go
"#,
    ));
    h.start_daemon();
    ctx_create(&h, &[]);
    ctx_wait_idle(&h, 1);

    let out = h.sakusen(&["logs", "1"]);
    if out.code != 0 {
        fatalf!(h, "logs: exit {} stderr={}", out.code, out.stderr);
    }
    let stdout = &out.stdout;
    let events = Regex::new(r"(?m)^\[\d{2}:\d{2}:\d{2}\] ").unwrap();
    if !events.is_match(stdout) {
        errorf!(h, "logs carry no engine event lines:\n{stdout}");
    }
    let in_order = match (stdout.find("first"), stdout.rfind("second")) {
        (Some(first), Some(second)) => second >= first,
        _ => false,
    };
    if !in_order {
        errorf!(
            h,
            "unified log does not hold both steps in order:\n{stdout}"
        );
    }
}

/// Writes a turn-end sentinel with `payload`, then stays alive.
fn ctx_sentinel_hook(payload: &str) -> String {
    format!(
        r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '%s' '{payload}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-123456.json"
exec sleep 120"#
    )
}

const CTX_SENTINEL_STEPS: &str = "      - name: pane\n        agent: tm\n        advance: explicit\n        summarization_strategy: none\n        prompt: a\n";

#[test]
fn TestCTX_Sentinel_RecordsSession() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, CTX_SENTINEL_STEPS));
    h.hook("pane", &ctx_sentinel_hook(r#"{"session_id":"sess-9"}"#));
    h.start_daemon();
    ctx_create(&h, &[]);
    h.eventually(CTX_WAIT, "session recorded", || {
        h.task(1)["latest_chat"]["session_id"] == "sess-9"
    });
}

#[test]
fn TestCTX_Sentinel_WithoutSessionRecordsNothing() {
    let h = H::new();
    h.write_config(&ctx_steps(&h, CTX_SENTINEL_STEPS));
    h.hook(
        "pane",
        &ctx_sentinel_hook(r#"{"transcript_path":"/tmp/x.jsonl"}"#),
    );
    h.start_daemon();
    ctx_create(&h, &[]);
    h.wait_status_in(1, "tmux", CTX_WAIT);
    h.consistently(Duration::from_secs(1), "no session recorded", || {
        h.task(1)["latest_chat"].is_null()
    });
}

const CTX_FIN_PROMPT: &str = "wt={{task.worktree}} fin={{task.finalize}} vc=[{{git.verify_command}}] va={{git.verify_applies}}";

const CTX_SKIPPED_MERGE_NOTE: &str = "Finalization note: on_complete: merge was skipped — no-worktree mode; nothing was committed or merged, and the changes are left uncommitted in the working tree.";

/// Workflows m (inherits on_complete: merge), c (commit), n (none), owner
/// (commit, keeps its worktree) and child (merge); every step but owner's
/// renders CTX_FIN_PROMPT. `git` holds extra keys under `git:`.
fn ctx_fin_config(h: &H, git: &str) -> String {
    let stub = &h.stub_path;
    let step = |name: &str| {
        format!("    steps:\n      - name: {name}\n        prompt: |\n          {CTX_FIN_PROMPT}\n")
    };
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: '{stub}'\nsummarizer:\n  agent: stub\npoll_interval: 100ms\ngit:\n  base_branch: main\n{git}on_complete: merge\nworkflows:\n  - name: m\n{}  - name: c\n    on_complete: commit\n{}  - name: n\n    on_complete: none\n{}  - name: owner\n    on_complete: commit\n    steps:\n      - name: own-step\n        prompt: own\n  - name: child\n{}",
        step("fin-m"),
        step("fin-c"),
        step("fin-n"),
        step("fin-child"),
    )
}

/// Creates a task of `workflow`, waits for it to complete and returns its id.
fn ctx_fin_run(h: &H, id: u32, workflow: &str, flags: &[&str]) -> u32 {
    let mut args = vec!["create", "--title", "fin task", "--workflow", workflow];
    args.extend_from_slice(flags);
    args.push("fin input");
    h.must_sakusen(&args);
    ctx_wait_idle(h, id);
    id
}

fn ctx_want_fin(h: &H, id: u32, step: &str, want: &str) {
    let got = h.captured_prompt(id, step);
    if got.trim_end() != want {
        errorf!(h, "task {id} {step} prompt = {got:?}, want {want:?}");
    }
}

/// Owner keeps its worktree on its branch, so a child targeting that branch
/// is a parent-branch merge.
fn ctx_fin_parent_child(h: &H) -> String {
    h.hook("own-step", "echo own > own.txt\n");
    ctx_fin_run(h, 1, "owner", &[]);
    let branch = ctx_task_str(h, 1, "branch");
    h.hook("fin-child", "echo child > child.txt\n");
    ctx_fin_run(h, 2, "child", &["--target", &branch]);
    branch
}

#[test]
fn TestCTX_FinalizeVars_ByOnCompleteAndWorktree() {
    let h = H::new();
    h.write_config(&ctx_fin_config(&h, ""));
    h.start_daemon();
    // Worktree tasks run first: no-worktree tasks share the main checkout.
    ctx_fin_run(&h, 1, "m", &[]);
    ctx_fin_run(&h, 2, "c", &[]);
    ctx_fin_run(&h, 3, "n", &[]);
    ctx_fin_run(&h, 4, "m", &["--no-worktree"]);
    ctx_fin_run(&h, 5, "c", &["--no-worktree"]);
    ctx_fin_run(&h, 6, "n", &["--no-worktree"]);

    let branch = ctx_task_str(&h, 2, "branch");
    if branch.is_empty() {
        errorf!(h, "commit task has no branch: {}", h.task(2));
    }
    ctx_want_fin(
        &h,
        1,
        "fin-m",
        "wt=true fin=commit and merge into main vc=[] va=false",
    );
    ctx_want_fin(
        &h,
        2,
        "fin-c",
        &format!("wt=true fin=commit to the task branch {branch} (no merge) vc=[] va=false"),
    );
    ctx_want_fin(
        &h,
        3,
        "fin-n",
        "wt=true fin=nothing (on_complete: none) vc=[] va=false",
    );
    let no_wt = "wt=false fin=nothing (no-worktree mode: changes are left uncommitted in the working tree) vc=[] va=false";
    ctx_want_fin(&h, 4, "fin-m", no_wt);
    ctx_want_fin(&h, 5, "fin-c", no_wt);
    ctx_want_fin(
        &h,
        6,
        "fin-n",
        "wt=false fin=nothing (on_complete: none) vc=[] va=false",
    );

    let context = ctx_task_str(&h, 4, "context");
    if !context.ends_with(&format!("\n\n{CTX_SKIPPED_MERGE_NOTE}")) {
        errorf!(
            h,
            "no-worktree merge task context lacks the skipped-merge note after a blank line: {context:?}"
        );
    }
    if context.matches(CTX_SKIPPED_MERGE_NOTE).count() != 1 {
        errorf!(h, "skipped-merge note not added exactly once: {context:?}");
    }
    for id in [1, 2, 3, 5, 6] {
        let context = ctx_task_str(&h, id, "context");
        if context.contains("Finalization note") {
            errorf!(h, "task {id} context has a skipped-merge note: {context:?}");
        }
    }
}

#[test]
fn TestCTX_FinalizeVars_VerifyAppliesAndParentMerge() {
    let h = H::new();
    h.write_config(&ctx_fin_config(&h, "  verify_command: 'true'\n"));
    h.start_daemon();
    let owner_branch = ctx_fin_parent_child(&h);
    ctx_fin_run(&h, 3, "m", &[]);
    ctx_fin_run(&h, 4, "c", &[]);
    ctx_fin_run(&h, 5, "m", &["--no-worktree"]);

    ctx_want_fin(
        &h,
        2,
        "fin-child",
        &format!(
            "wt=true fin=commit and merge into the parent task's branch {owner_branch} vc=[true] va=true"
        ),
    );
    ctx_want_fin(
        &h,
        3,
        "fin-m",
        "wt=true fin=commit and merge into main vc=[true] va=true",
    );
    let branch = ctx_task_str(&h, 4, "branch");
    ctx_want_fin(
        &h,
        4,
        "fin-c",
        &format!("wt=true fin=commit to the task branch {branch} (no merge) vc=[true] va=false"),
    );
    ctx_want_fin(
        &h,
        5,
        "fin-m",
        "wt=false fin=nothing (no-worktree mode: changes are left uncommitted in the working tree) vc=[true] va=false",
    );
}

#[test]
fn TestCTX_FinalizeVars_VerifyParentMergesFalse() {
    let h = H::new();
    h.write_config(&ctx_fin_config(
        &h,
        "  verify_command: 'true'\n  verify_parent_merges: false\n",
    ));
    h.start_daemon();
    let owner_branch = ctx_fin_parent_child(&h);
    ctx_fin_run(&h, 3, "m", &[]);

    ctx_want_fin(
        &h,
        2,
        "fin-child",
        &format!(
            "wt=true fin=commit and merge into the parent task's branch {owner_branch} vc=[true] va=false"
        ),
    );
    ctx_want_fin(
        &h,
        3,
        "fin-m",
        "wt=true fin=commit and merge into main vc=[true] va=true",
    );
}

const CTX_PIN_WARNING_TAIL: &str = "pins worktree: false";

fn ctx_validate(h: &H, args: &[&str]) -> String {
    let out = h.sakusen(args);
    if out.code != 0 || !out.stdout.contains(" is valid") {
        fatalf!(
            h,
            "{args:?}: exit {} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    out.stdout
}

#[test]
fn TestCTX_Validate_WarnsOnMergeWithNoWorktreePin() {
    let h = H::new();
    let global = format!("{}/.sakusen.yml", h.home);
    h.write_file(
        &global,
        "workflows:\n  - name: glob-pinned\n    worktree: false\n    on_complete: merge\n    steps:\n      - name: g\n        prompt: x\n",
    );
    let stub = &h.stub_path;
    let step = "    steps:\n      - name: a\n        prompt: x\n";
    h.write_config(&format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: '{stub}'\non_complete: merge\nworkflows:\n  - name: pinned\n    worktree: false\n{step}  - name: pinned-none\n    worktree: false\n    on_complete: none\n{step}  - name: open\n    worktree: true\n{step}  - name: plain\n{step}  - glob-pinned\nroutines:\n  - name: r-plain\n    workflow: plain\n    worktree: false\n  - name: r-pinned\n    workflow: pinned\n    worktree: false\n  - name: r-open\n    workflow: open\n    worktree: true\n  - name: r-none\n    workflow: pinned-none\n    worktree: false\n  - name: r-glob\n    workflow: glob-pinned\n    worktree: false\n"
    ));
    let project_file = format!("{}/.sakusen.yml", h.project_dir);

    let out = ctx_validate(&h, &["validate"]);
    let wants = [
        format!(
            "{project_file}: warning: workflow \"pinned\": on_complete: merge never runs because the workflow pins worktree: false — no-worktree tasks are left uncommitted and nothing is merged\n"
        ),
        format!(
            "{project_file}: warning: routine \"r-plain\": workflow \"plain\" has on_complete: merge but the routine pins worktree: false — the merge is skipped and changes are left uncommitted\n"
        ),
        format!(
            "{project_file}: warning: routine \"r-glob\": workflow \"glob-pinned\" has on_complete: merge but the routine pins worktree: false — the merge is skipped and changes are left uncommitted\n"
        ),
    ];
    for want in &wants {
        if !out.contains(want.as_str()) {
            errorf!(h, "validate: missing {want:?} in:\n{out}");
        }
    }
    let n = out.matches(CTX_PIN_WARNING_TAIL).count();
    if n != wants.len() {
        errorf!(
            h,
            "validate: {n} pin warnings, want {}:\n{out}",
            wants.len()
        );
    }

    let out = ctx_validate(&h, &["validate", "--file-only"]);
    if out.contains(CTX_PIN_WARNING_TAIL) {
        errorf!(h, "validate --file-only warned about a pin:\n{out}");
    }

    let out = ctx_validate(&h, &["validate", &global]);
    let want = format!(
        "{global}: warning: workflow \"glob-pinned\": on_complete: merge never runs because the workflow pins worktree: false — no-worktree tasks are left uncommitted and nothing is merged\n"
    );
    if !out.contains(&want) || out.matches(CTX_PIN_WARNING_TAIL).count() != 1 {
        errorf!(h, "validate global: want only {want:?} in:\n{out}");
    }
}
