#![allow(non_snake_case)]
use conformance::prelude::*;
use std::fs;

// Upper bound only: merges and summaries slow down on a busy machine.
const LOOP_WAIT: Duration = Duration::from_secs(45);

/// A config with headless `stub` and summarizer `sum` agents. `sum` copies each
/// prompt to `<root>/prompts/<purpose>.<pid>` before answering through the stub.
fn loop_config(h: &H, on_complete: &str, steps: &str) -> String {
    let root = &h.root;
    let stub = &h.stub_path;
    let wrapper = format!("{root}/sum.sh");
    h.write_file(
        &wrapper,
        &format!(
            "mkdir -p {root}/prompts\ncp \"$SAKUSEN_PROMPT_FILE\" \"{root}/prompts/$SAKUSEN_PURPOSE.$$\"\nexec {stub}\n"
        ),
    );
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: {stub:?}\n  sum:\n    mode: headless\n    command: \"sh {wrapper}\"\nsummarizer:\n  agent: sum\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: {on_complete}\nworkflows:\n  - name: w\n    steps:\n{steps}"
    )
}

/// `impl`, then `check` looping back to it under `looping`, then `after`. Each
/// step's prompt shows the latest `check` context it can see.
fn loop_steps(looping: &str) -> String {
    format!(
        r#"      - name: impl
        summarization_strategy: last_message
        prompt: "impl sees [{{{{steps.check.context}}}}]"
      - name: check
        summarization_strategy: last_message
        prompt: "check"
        loop: {looping}
      - name: after
        summarization_strategy: last_message
        prompt: "after sees [{{{{steps.check.context}}}}]"
"#
    )
}

/// An exit command that continues on its first run and exits on its second,
/// printing `gate output <n>` each time.
fn gate_on_second_run(h: &H) -> String {
    let counter = format!("{}/gate-count", h.root);
    format!(
        "{{goto: impl, max_iterations: 3, exit_condition: {{command: {:?}}}}}",
        format!(
            "n=$(( $(cat {counter} 2>/dev/null || echo 0) + 1 )); echo $n > {counter}; echo \"gate output $n\"; [ $n -ge 2 ]"
        )
    )
}

/// Makes each run of `step` answer `<step> pass <n>` and leave a file change.
fn numbered_answers(h: &H, step: &str) {
    let counter = format!("{}/count-{step}", h.root);
    // The stub picks the step's response file before the hook runs.
    h.respond(step, "unnumbered");
    h.hook(
        step,
        &format!(
            "n=$(( $(cat {counter} 2>/dev/null || echo 0) + 1 ))\necho $n > {counter}\nprintf '{step} pass %s' \"$n\" > \"$CONF_RESPONSES_DIR/step-{step}.txt\"\necho \"$n\" > change-{step}.txt\n"
        ),
    );
}

fn start(h: &H, on_complete: &str, steps: &str) {
    h.respond_default("step output");
    h.respond_purpose("summarize", "final summary");
    h.write_config(&loop_config(h, on_complete, steps));
    h.start_daemon();
}

fn create(h: &H) {
    h.must_sakusen(&["create", "--title", "Loop Task", "--slug", "loop-task", "--workflow", "w", "task input"]);
    h.wait_status_in(1, "completed", LOOP_WAIT);
}

/// Calls `get_task` with `include_step_passes`; a rejected call is an assertion
/// failure, because the parameter is the surface under test.
fn get_task_passes(h: &H) -> Value {
    let mcp = h.mcp();
    let text = match mcp.call("get_task", json!({"task_id": 1, "include_step_passes": true})) {
        Ok((text, false)) => text,
        Ok((text, true)) => fatalf!(h, "get_task with include_step_passes failed: {text}"),
        Err(e) => fatalf!(h, "get_task with include_step_passes: {e}"),
    };
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "decode get_task: {e}\n{text}"),
    }
}

/// The pass records of `step`, failing when `step_passes` lacks it.
fn passes(h: &H, result: &Value, step: &str) -> Vec<Value> {
    match result["step_passes"][step].as_array() {
        Some(records) => records.clone(),
        None => fatalf!(h, "step_passes has no records for {step:?}: {result}"),
    }
}

fn field<'a>(record: &'a Value, key: &str) -> &'a str {
    record[key].as_str().unwrap_or("")
}

fn is_utc_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 20
        && s.ends_with('Z')
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[..19].iter().enumerate().all(|(i, c)| [4, 7, 10, 13, 16].contains(&i) || c.is_ascii_digit())
}

/// Checks pass numbers, statuses, contexts and time ordering of `records`.
fn want_passes(h: &H, step: &str, records: &[Value], contexts: &[&str]) {
    if records.len() != contexts.len() {
        errorf!(h, "{step}: {} pass records, want {}: {records:?}", records.len(), contexts.len());
        return;
    }
    let mut previous_end = String::new();
    for (i, (record, context)) in records.iter().zip(contexts).enumerate() {
        if record["pass"].as_i64() != Some(i as i64 + 1) {
            errorf!(h, "{step} record {i}: pass = {}, want {}", record["pass"], i + 1);
        }
        if field(record, "status") != "completed" {
            errorf!(h, "{step} pass {}: status {:?}, want completed", i + 1, record["status"]);
        }
        if field(record, "context") != *context {
            errorf!(h, "{step} pass {}: context {:?}, want {context:?}", i + 1, record["context"]);
        }
        let (start, end) = (field(record, "started_at"), field(record, "completed_at"));
        if !is_utc_rfc3339(start) || !is_utc_rfc3339(end) {
            errorf!(h, "{step} pass {}: times not RFC 3339 UTC: {start:?} {end:?}", i + 1);
            continue;
        }
        if start[..19] > end[..19] || previous_end.as_str() > &start[..19] {
            errorf!(h, "{step} pass {}: times out of order: {start} {end} after {previous_end}", i + 1);
        }
        previous_end = end[..19].to_string();
    }
}

fn want_verdicts(h: &H, step: &str, records: &[Value], want: &[&str]) {
    let got: Vec<&str> = records.iter().map(|r| r["exit_gate"]["verdict"].as_str().unwrap_or("")).collect();
    if got != want {
        errorf!(h, "{step} exit gate verdicts {got:?}, want {want:?}: {records:?}");
    }
}

#[test]
fn TestLOOP_Passes_EveryPassKeptWithExitGate() {
    let h = H::new();
    numbered_answers(&h, "impl");
    numbered_answers(&h, "check");
    start(&h, "none", &loop_steps(&gate_on_second_run(&h)));
    create(&h);

    let result = get_task_passes(&h);
    let impl_passes = passes(&h, &result, "impl");
    let check_passes = passes(&h, &result, "check");
    want_passes(&h, "impl", &impl_passes, &["impl pass 1", "impl pass 2"]);
    want_passes(&h, "check", &check_passes, &["check pass 1", "check pass 2"]);
    want_passes(&h, "after", &passes(&h, &result, "after"), &["step output"]);

    want_verdicts(&h, "check", &check_passes, &["continue", "exit"]);
    for (i, record) in check_passes.iter().enumerate() {
        let gate = &record["exit_gate"];
        if gate["condition"] != "command" {
            errorf!(h, "check pass {}: condition {}, want \"command\"", i + 1, gate["condition"]);
        }
        let want_tail = format!("gate output {}", i + 1);
        if gate["output_tail"] != want_tail.as_str() {
            errorf!(h, "check pass {}: output_tail {}, want {want_tail:?}", i + 1, gate["output_tail"]);
        }
    }
    for record in &impl_passes {
        if record.get("exit_gate").is_some() {
            errorf!(h, "impl carries no loop but has exit_gate: {record}");
        }
    }
}

#[test]
fn TestLOOP_Passes_CapRunsAtMostMaxIterationsPasses() {
    let h = H::new();
    numbered_answers(&h, "check");
    start(&h, "none", &loop_steps("{goto: impl, max_iterations: 2}"));
    create(&h);

    let result = get_task_passes(&h);
    let check_passes = passes(&h, &result, "check");
    want_passes(&h, "check", &check_passes, &["check pass 1", "check pass 2"]);
    want_passes(&h, "impl", &passes(&h, &result, "impl"), &["step output", "step output"]);
    want_verdicts(&h, "check", &check_passes, &["continue", "max_iterations"]);
    if let Some(last) = check_passes.last() {
        if last["exit_gate"].get("condition").is_some() || last["exit_gate"].get("output_tail").is_some() {
            errorf!(h, "capping pass decided by no condition, got {}", last["exit_gate"]);
        }
    }
}

#[test]
fn TestLOOP_Passes_SurviveDaemonRestart() {
    let h = H::new();
    numbered_answers(&h, "check");
    start(&h, "none", &loop_steps(&gate_on_second_run(&h)));
    create(&h);
    let before = get_task_passes(&h)["step_passes"].clone();
    if before["check"].as_array().map(Vec::len) != Some(2) {
        errorf!(h, "before restart: want 2 check passes, got {before}");
    }
    h.restart_daemon();
    let after = get_task_passes(&h)["step_passes"].clone();
    if after != before {
        errorf!(h, "pass records changed across a restart:\nbefore {before}\nafter  {after}");
    }
}

#[test]
fn TestLOOP_GetTask_PassesOnlyWhenRequested() {
    let h = H::new();
    start(&h, "none", &loop_steps("{goto: impl, max_iterations: 1}"));
    create(&h);
    let mcp = h.mcp();
    let (text, is_err) = mcp.must_call("get_task", json!({"task_id": 1, "include_steps": true}));
    if is_err {
        fatalf!(h, "plain get_task failed: {text}");
    }
    let plain: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if plain.get("step_passes").is_some() {
        errorf!(h, "step_passes present without include_step_passes: {plain}");
    }

    let result = get_task_passes(&h);
    for section in ["steps", "step_contexts", "output"] {
        if result.get(section).is_some() {
            errorf!(h, "include_step_passes alone added {section:?}: {result}");
        }
    }
    let names: Vec<&String> = result["step_passes"].as_object().map(|m| m.keys().collect()).unwrap_or_default();
    for step in ["impl", "check", "after"] {
        if !names.iter().any(|n| *n == step) {
            errorf!(h, "step_passes lacks {step:?}: {names:?}");
        }
    }
}

#[test]
fn TestLOOP_Template_StepContextIsLatestPass() {
    let h = H::new();
    numbered_answers(&h, "check");
    start(&h, "none", &loop_steps(&gate_on_second_run(&h)));
    create(&h);

    // impl's capture is from its last run, the second pass.
    let impl_prompt = h.captured_prompt(1, "impl");
    if !impl_prompt.contains("impl sees [check pass 1]") {
        errorf!(h, "impl on pass 2 should see check's pass 1 context:\n{impl_prompt}");
    }
    let after_prompt = h.captured_prompt(1, "after");
    if !after_prompt.contains("after sees [check pass 2]") {
        errorf!(h, "after should see check's latest pass:\n{after_prompt}");
    }
    let result = get_task_passes(&h);
    let latest = passes(&h, &result, "check").last().map(|r| field(r, "context").to_string());
    if latest.as_deref() != Some("check pass 2") {
        errorf!(h, "latest check pass record context {latest:?}, want \"check pass 2\"");
    }
}

#[test]
fn TestLOOP_Summary_DigestOfLoopedSteps() {
    let h = H::new();
    numbered_answers(&h, "impl");
    numbered_answers(&h, "check");
    h.hook("after", "echo after > change-after.txt\n");
    start(&h, "merge", &loop_steps(&gate_on_second_run(&h)));
    create(&h);
    h.wait_stub("summarize", 1);

    let dir = format!("{}/prompts", h.root);
    let prompts: Vec<String> = fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("summarize."))
                .filter_map(|e| fs::read_to_string(e.path()).ok())
                .collect()
        })
        .unwrap_or_default();
    let [prompt] = prompts.as_slice() else {
        fatalf!(h, "want one summarize prompt, got {}", prompts.len());
    };

    let check_digest = "### check\n\ncheck pass 2\n\nPasses of check (2):\n- pass 1: completed, exit gate continue: check pass 1\n- pass 2: completed, exit gate exit: check pass 2\n";
    let impl_digest = "Passes of impl (2):\n- pass 1: completed: impl pass 1\n- pass 2: completed: impl pass 2\n";
    for want in [check_digest, impl_digest] {
        if !prompt.contains(want) {
            errorf!(h, "summary prompt lacks digest {want:?}:\n{prompt}");
        }
    }
    if prompt.contains("Passes of after") {
        errorf!(h, "a single-pass step got a digest:\n{prompt}");
    }
}
