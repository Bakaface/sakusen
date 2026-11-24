#![allow(non_snake_case)]
use conformance::harness::{ASSERTION_MARKER, PANIC_MARKER, SETUP_MARKER};
use conformance::prelude::*;

fn tmux_workflow_yaml(h: &H) -> String {
    simple_workflow_yaml(h).replacen("mode: headless", "mode: tmux", 1)
}

#[test]
fn TestHarness_HeadlessTaskCompletesAndMerges() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.respond("implementing", "smoke result\n");
    h.hook("implementing", "echo done > smoke.txt");
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "smoke", "smoke task"]);
    h.wait_status(1, "completed");
    h.assert_merged(1);

    let got = h.step_context(1, "implementing");
    if !got.contains("smoke result") {
        errorf!(h, "step context = {got:?}, want the result file's text");
    }
    if h.captured_prompt(1, "implementing").is_empty() {
        errorf!(h, "no prompt captured");
    }
    let calls = h.stub_calls("step");
    if calls.len() != 1 || calls[0].env.get("SAKUSEN_TASK_ID").map(String::as_str) != Some("1") {
        errorf!(h, "stub step calls = {calls:?}, want one for task 1");
    }
    let out = h.must_git(&["show", "main:smoke.txt"]);
    if !out.contains("done") {
        errorf!(h, "merged file = {out:?}");
    }
}

#[test]
fn TestHarness_EnvironmentIsScrubbed() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.hook(
        "implementing",
        r#"env > "$HOME/agent.env"; command -v claude > "$HOME/claude.path""#,
    );
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "env", "env task"]);
    h.wait_status(1, "completed");

    let env_file = format!("{}/agent.env", h.home);
    let Ok(data) = std::fs::read_to_string(&env_file) else {
        fatalf!(h, "read {env_file}");
    };
    for line in data.lines() {
        let key = line.split('=').next().unwrap_or("");
        if key == "TMUX" || key == "TMUX_PANE" {
            errorf!(h, "leaked {line}");
        }
        if key == "SAKUSEN_TASK_ID" && line != "SAKUSEN_TASK_ID=1" {
            errorf!(h, "outer session id leaked: {line}");
        }
    }
    let path_file = format!("{}/claude.path", h.home);
    let Ok(path) = std::fs::read_to_string(&path_file) else {
        fatalf!(h, "read {path_file}");
    };
    let want = format!("{}/claude", h.bin_dir);
    if path.trim() != want {
        errorf!(h, "claude resolves to {:?}, want {want:?}", path.trim());
    }
}

#[test]
fn TestHarness_TmuxTaskCompletesFromSentinel() {
    let h = H::new();
    h.write_config(&tmux_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "tmux", "tmux task"]);

    h.wait_status(1, "completed");
    let calls = h.stub_calls("step");
    if calls.len() != 1
        || calls[0]
            .env
            .get("SAKUSEN_DONE_DIR")
            .is_none_or(String::is_empty)
    {
        errorf!(h, "stub did not run in tmux mode: {calls:?}");
    }
}

#[test]
fn TestHarness_TmuxSessionIsOnPrivateServer() {
    let h = H::new();
    h.write_config(&tmux_workflow_yaml(&h));
    h.hook("implementing", r#"touch "$HOME/hook-ran"; exec sleep 120"#);
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "tmux", "tmux task"]);

    h.eventually(Duration::from_secs(30), "session on private server", || {
        h.tmux_sessions().len() == 1
    });
    h.consistently(
        Duration::from_millis(500),
        "task unfinished without a sentinel",
        || h.task(1)["status"].as_str() != Some("completed") && h.tmux_sessions().len() == 1,
    );
}

#[test]
fn TestHarness_MCPListsTools() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let mcp = h.mcp();

    let tools = mcp.must_list_tools();
    if tools.is_empty() {
        fatalf!(h, "no tools advertised");
    }
    let details = mcp.list_tool_details();
    if details.len() != tools.len() || details[0].input_schema.is_null() {
        errorf!(h, "tool details = {details:?}");
    }
    let (text, is_err) = mcp.must_call("retry_task", json!({"task_id": -1}));
    if !is_err || text.is_empty() {
        errorf!(h, "retry_task(-1): is_err={is_err} text={text:?}");
    }
    if mcp.call("no_such_tool", Value::Null).is_ok() {
        errorf!(h, "unknown tool returned no protocol error");
    }
}

#[test]
fn TestHarness_KillAndRestart() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "before", "before kill"]);
    h.wait_status(1, "completed");

    h.kill_daemon();
    let out = h.sakusen(&["daemon", "status"]);
    if out.stdout.contains("Daemon is running") {
        errorf!(h, "status after SIGKILL: {:?}", out.stdout);
    }
    h.start_daemon();
    h.wait_status(1, "completed");

    h.restart_daemon();
    h.must_sakusen(&["create", "--title", "after", "after restart"]);
    h.wait_status(2, "completed");
}

#[test]
fn TestHarness_ParallelInstancesDoNotInterfere() {
    let a = H::new();
    let b = H::new();
    for h in [&a, &b] {
        h.write_config(&simple_workflow_yaml(h));
        h.start_daemon();
    }
    a.must_sakusen(&["create", "--title", "only-a", "task in a"]);
    a.wait_status(1, "completed");

    if b.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(b, "task from instance a is visible in instance b");
    }
    let calls = b.stub_calls("");
    if !calls.is_empty() {
        errorf!(b, "instance b ran the stub: {calls:?}");
    }
}

#[test]
fn TestHarness_NormalizeMasksRunSpecificText() {
    let h = H::new();
    let input = format!(
        "{}/a #42 at 2026-01-02T03:04:05Z took 1m30s {} {}/x",
        h.project_dir, h.home, h.root
    );
    let want = "<PROJECT>/a #<ID> at <TIME> took <DURATION> <HOME> <ROOT>/x";
    let got = h.normalize(&input);
    if got != want {
        errorf!(h, "normalize = {got:?}, want {want:?}");
    }
}

#[test]
fn TestHarness_PanicLeavesNoDaemon() {
    let h = H::new();
    let mut fixture = h.crash_fixture("panic");
    if fixture.root.is_empty() {
        fatalf!(h, "fixture printed no root");
    }
    let root = fixture.root.clone();
    let (code, _, stderr) = fixture.wait();
    if code == 0 {
        errorf!(h, "fixture exited 0 after panicking");
    }
    if !stderr.contains(PANIC_MARKER) {
        errorf!(h, "no panic marker in stderr: {stderr}");
    }
    h.eventually(
        Duration::from_secs(30),
        "no process mentions the root",
        || h.processes_mentioning(&root).is_empty(),
    );
    h.eventually(Duration::from_secs(30), "root removed", || {
        !std::path::Path::new(&root).exists()
    });
}

#[test]
fn TestHarness_KilledTestLeavesNoDaemon() {
    let h = H::new();
    let mut fixture = h.crash_fixture("wait-for-kill");
    if fixture.root.is_empty() {
        fatalf!(h, "fixture printed no root");
    }
    let root = fixture.root.clone();
    if h.processes_mentioning(&root).is_empty() {
        fatalf!(h, "no process mentions {root} before the kill");
    }
    fixture.kill();
    fixture.wait();
    h.eventually(
        Duration::from_secs(30),
        "no process mentions the root",
        || h.processes_mentioning(&root).is_empty(),
    );
    h.eventually(Duration::from_secs(30), "root removed", || {
        !std::path::Path::new(&root).exists()
    });
}

#[test]
fn TestHarness_FailureMarkers() {
    let h = H::new();
    let cases = [
        ("setup", SETUP_MARKER),
        ("setup-direct", SETUP_MARKER),
        ("assertion", ASSERTION_MARKER),
        ("fatal", ASSERTION_MARKER),
    ];
    for (mode, marker) in cases {
        let (code, _, stderr) = h.crash_fixture(mode).wait();
        if code == 0 {
            errorf!(h, "{mode}: fixture exited 0");
        }
        if !stderr.contains(marker) {
            errorf!(h, "{mode}: missing {marker} in stderr: {stderr}");
        }
        if stderr.contains(PANIC_MARKER) {
            errorf!(h, "{mode}: unexpected panic marker in stderr: {stderr}");
        }
    }
}
