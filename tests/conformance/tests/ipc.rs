#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;
use std::thread;

const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";
const MB: usize = 1024 * 1024;

fn setup(h: &H) {
    h.write_config(&simple_workflow_yaml(h));
    h.start_daemon();
}

/// A stub-agent project with the given `workflows:` list body.
fn workflows_yaml(h: &H, workflows: &str) -> String {
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: {:?}}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nworkflows:\n{workflows}",
        h.stub_path
    )
}

fn setup_workflows(h: &H, workflows: &str) {
    h.write_config(&workflows_yaml(h, workflows));
    h.start_daemon();
}

/// [`setup_workflows`] where a failed step fails its task at once.
fn setup_workflows_no_retry(h: &H, workflows: &str) {
    h.write_config(&format!("retry: {{max_attempts: 0}}\n{}", workflows_yaml(h, workflows)));
    h.start_daemon();
}

const TWO_STEPS: &str = "  - name: simple\n    steps:\n      - {name: first, prompt: p}\n      - {name: second, prompt: p}\n";

const PARALLEL: &str = "  - name: par\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: x, prompt: p}\n            - {name: y, prompt: p}\n  - name: plain\n    steps:\n      - {name: s, prompt: p}\n";

const FANOUT: &str = "  - name: parent\n    steps:\n      - {name: inventory, prompt: p}\n      - name: units\n        fanout: {from: inventory, workflow: child}\n  - name: child\n    steps:\n      - {name: child-work, prompt: p}\n";

fn create(h: &H, extra: &[&str]) -> i64 {
    let mut args = vec!["create", "--title", "t"];
    args.extend_from_slice(extra);
    args.push("input");
    let out = h.must_sakusen(&args);
    let re = Regex::new(r"Task #(\d+) created").unwrap();
    match re.captures(&out).and_then(|c| c[1].parse().ok()) {
        Some(id) => id,
        None => fatalf!(h, "no task id in create output {out:?}"),
    }
}

fn create_parked(h: &H) -> i64 {
    let id = create(h, &["--not-before", FAR_FUTURE]);
    h.wait_status(id, "pending");
    id
}

fn create_completed(h: &H) -> i64 {
    let id = create(h, &[]);
    h.wait_status(id, "completed");
    id
}

/// Keeps `step` running until `release` is called.
fn hold(h: &H, step: &str) {
    h.hook(
        step,
        &format!(
            "n=0; while [ ! -f '{root}/release-{step}' ] && [ \"$n\" -lt 1200 ]; do sleep 0.05; n=$((n+1)); done",
            root = h.root
        ),
    );
}

fn release(h: &H, step: &str) {
    h.write_file(&format!("{}/release-{step}", h.root), "");
}

fn wait_step_running(h: &H, step: &str) {
    h.eventually(Duration::from_secs(30), &format!("{step} started"), || {
        h.stub_calls("step").iter().any(|c| c.step == step)
    });
}

fn want_err(h: &H, label: &str, out: &Output, needle: &str) {
    let text = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !text.contains(needle) {
        errorf!(
            h,
            "{label}: want failure containing {needle:?}, got code={} output={text:?}",
            out.code
        );
    }
}

fn want_tool_err(h: &H, label: &str, (text, is_err): (String, bool), needle: &str) {
    if !is_err || !text.contains(needle) {
        errorf!(
            h,
            "{label}: want tool error containing {needle:?}, got isErr={is_err} text={text:?}"
        );
    }
}

fn tool_json(h: &H, mcp: &Mcp, tool: &str, args: Value) -> Value {
    let (text, is_err) = mcp.must_call(tool, args);
    if is_err {
        fatalf!(h, "{tool}: unexpected tool error {text:?}");
    }
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "{tool}: bad JSON ({e}): {text:?}"),
    }
}

fn get_task(h: &H, mcp: &Mcp, id: i64, extra: Value) -> Value {
    let mut args = json!({"task_id": id});
    if let (Some(base), Some(more)) = (args.as_object_mut(), extra.as_object()) {
        base.extend(more.clone());
    }
    tool_json(h, mcp, "get_task", args)
}

fn step_rows(result: &Value) -> Vec<Value> {
    result["steps"].as_array().cloned().unwrap_or_default()
}

fn row_summary(rows: &[Value]) -> Vec<(String, String, String)> {
    rows.iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap_or("").to_string(),
                r["status"].as_str().unwrap_or("").to_string(),
                r["parent"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn daemon_running(h: &H) -> bool {
    h.sakusen(&["daemon", "status"])
        .stdout
        .contains("Daemon is running")
}

#[test]
fn TestIPC_Client_NoDaemon_FailsAndDoesNotStartOne() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let out = h.sakusen(&["stop", "1"]);
    want_err(
        &h,
        "stop without daemon",
        &out,
        "failed to connect to daemon",
    );
    if daemon_running(&h) {
        errorf!(h, "a client started the daemon");
    }
}

#[test]
fn TestIPC_Daemon_StartsAfterCrashLeftStaleEndpoint() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    h.kill_daemon();
    h.start_daemon();
    if h.task(id)["id"] != json!(id) {
        errorf!(
            h,
            "task {id} unreadable after restart over a stale endpoint"
        );
    }
}

#[test]
fn TestIPC_ConcurrentClients_EachGetTheirOwnReply() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let ids: Vec<i64> = (0..8)
        .map(|i| {
            let title = format!("title-{i}");
            create(&h, &["--not-before", FAR_FUTURE, "--slug", &title])
        })
        .collect();
    thread::scope(|scope| {
        for &id in &ids {
            let (h, mcp) = (&h, &mcp);
            scope.spawn(move || {
                for _ in 0..5 {
                    let cli = h.task(id);
                    if cli["id"] != json!(id) {
                        errorf!(h, "CLI asked for {id}, got {}", cli["id"]);
                    }
                    let via_mcp = get_task(h, mcp, id, json!({}));
                    if via_mcp["task"]["id"] != json!(id) {
                        errorf!(h, "MCP asked for {id}, got {}", via_mcp["task"]["id"]);
                    }
                }
            });
        }
    });
}

#[test]
fn TestIPC_Framing_LargeRequestUnderLimitIsDelivered() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let mcp = h.mcp();
    let input = "x".repeat(2 * MB);
    tool_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "input": input}),
    );
    if h.task(id)["input"].as_str().map(str::len) != Some(2 * MB) {
        errorf!(h, "2 MB input did not round trip");
    }
}

#[test]
fn TestIPC_Framing_OversizedRequestFailsAndDaemonSurvives() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let mcp = h.mcp();
    let (_, is_err) = mcp.must_call(
        "update_task",
        json!({"task_id": id, "input": "x".repeat(11 * MB)}),
    );
    if !is_err {
        errorf!(h, "an 11 MB request was accepted");
    }
    if h.task(id)["input"] != "input" {
        errorf!(h, "oversized request changed the input");
    }
    if !daemon_running(&h) {
        errorf!(h, "daemon did not survive an oversized request");
    }
}

#[test]
fn TestIPC_Reconnect_ReadRecoversAfterDaemonRestart() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let mcp = h.mcp();
    get_task(&h, &mcp, id, json!({}));
    h.restart_daemon();
    let result = get_task(&h, &mcp, id, json!({}));
    if result["task"]["id"] != json!(id) {
        errorf!(h, "read after restart returned {result}");
    }
}

#[test]
fn TestIPC_Reconnect_ReadFailsWhenDaemonStaysDown() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let mcp = h.mcp();
    get_task(&h, &mcp, id, json!({}));
    h.kill_daemon();
    want_tool_err(
        &h,
        "read with daemon down",
        mcp.must_call("get_task", json!({"task_id": id})),
        "reconnect also failed",
    );
}

#[test]
fn TestIPC_Reconnect_CreateIsNotResent() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let mcp = h.mcp();
    get_task(&h, &mcp, id, json!({}));
    h.restart_daemon();
    let (text, is_err) = mcp.must_call(
        "create_task",
        json!({"workflow": "simple", "input": "resent", "not_before": FAR_FUTURE}),
    );
    if !is_err {
        errorf!(h, "create over a broken connection was resent: {text:?}");
    }
    let listing = h.must_sakusen(&["tasks", "--json"]);
    if listing.contains("resent") {
        errorf!(h, "a task was created by the resend: {listing}");
    }
}

#[test]
fn TestIPC_Subscribe_WaitForReadySeesTaskUpdate() {
    let h = H::new();
    h.respond_default("generated");
    setup(&h);
    let mcp = h.mcp();
    let task = tool_json(
        &h,
        &mcp,
        "create_task",
        json!({"workflow": "simple", "input": "ready please", "wait_for_ready": true}),
    );
    if task["branch"].as_str().unwrap_or("").is_empty() {
        errorf!(
            h,
            "wait_for_ready returned before a task_update resolved the branch: {task}"
        );
    }
    let id = task["id"].as_i64().unwrap_or(0);
    if get_task(&h, &mcp, id, json!({}))["task"]["id"] != json!(id) {
        errorf!(
            h,
            "request after the subscription ended got the wrong reply"
        );
    }
}

#[test]
fn TestIPC_Subscribe_EverySubscriberGetsTheUpdate() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "implementing");
    setup(&h);
    let id = create(&h, &[]);
    wait_step_running(&h, "implementing");
    let (first, second) = (h.mcp(), h.mcp());
    thread::scope(|scope| {
        for mcp in [&first, &second] {
            let h = &h;
            scope.spawn(move || {
                let got = tool_json(
                    h,
                    mcp,
                    "wait_for_task_status",
                    json!({"task_ids": [id], "statuses": ["completed"], "timeout_seconds": 15}),
                );
                if !got.to_string().contains("completed") {
                    errorf!(h, "waiter did not see completion: {got}");
                }
            });
        }
        // The waiters subscribe before this lands or re-read the status; both end in "completed".
        release(&h, "implementing");
    });
}

#[test]
fn TestIPC_TaskRecord_CarriesItsFields() {
    let h = H::new();
    setup(&h);
    let id = create(&h, &["--workflow", "simple", "--not-before", FAR_FUTURE]);
    let task = h.task(id);
    for key in [
        "id",
        "project_name",
        "project_path",
        "title",
        "input",
        "slug",
        "workflow",
        "status",
        "effective_status",
        "priority",
        "created_at",
    ] {
        if task.get(key).is_none() {
            errorf!(h, "task record lacks {key}: {task}");
        }
    }
    if task["effective_status"] != task["status"] {
        errorf!(h, "headless effective_status differs from status: {task}");
    }
}

#[test]
fn TestIPC_TaskRecord_TmuxTaskWithoutWorkflowIsHumanStep() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h).replacen("mode: headless", "mode: tmux", 1));
    h.start_daemon();
    let mcp = h.mcp();
    let task = tool_json(
        &h,
        &mcp,
        "create_task",
        json!({"title": "direct", "input": "go", "tmux_direct": true}),
    );
    let id = task["id"].as_i64().unwrap_or(0);
    h.wait_status(id, "tmux");
    h.eventually(
        Duration::from_secs(10),
        "tmux task reads awaiting-approval",
        || h.task(id)["effective_status"] == "awaiting-approval",
    );
}

#[test]
fn TestIPC_TaskRecord_WorkdirHeldByOnlyForWaitingTask() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "s");
    setup_workflows(
        &h,
        "  - name: exclusive\n    exclusive_workdir: true\n    steps:\n      - {name: s, prompt: p}\n",
    );
    let holder = create(&h, &["--no-worktree", "--workflow", "exclusive"]);
    wait_step_running(&h, "s");
    let waiter = create(&h, &["--no-worktree", "--workflow", "exclusive"]);
    h.eventually(Duration::from_secs(10), "workdir_held_by filled", || {
        h.task(waiter)["workdir_held_by"] == json!(holder)
    });
    if h.task(holder)["workdir_held_by"].as_i64().unwrap_or(0) != 0 {
        errorf!(
            h,
            "running holder reports workdir_held_by: {}",
            h.task(holder)
        );
    }
    release(&h, "s");
}

#[test]
fn TestIPC_TaskRecord_BranchStatusOnlyForParallelWorkflows() {
    let h = H::new();
    h.respond_default("done");
    setup_workflows(&h, PARALLEL);
    let par = create(&h, &["--workflow", "par"]);
    h.wait_status(par, "completed");
    let plain = create(&h, &["--workflow", "plain"]);
    h.wait_status(plain, "completed");
    let status = &h.task(par)["branch_status"];
    if status["x"].is_null() || status["y"].is_null() {
        errorf!(
            h,
            "parallel task lacks branch_status for both branches: {status}"
        );
    }
    let plain_status = &h.task(plain)["branch_status"];
    if !plain_status.is_null() && plain_status.as_object().is_some_and(|m| !m.is_empty()) {
        errorf!(h, "non-parallel task reports branch_status: {plain_status}");
    }
}

#[test]
fn TestIPC_TaskRecord_FanoutFieldsOnlyOnGetTask() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "inventory");
    setup_workflows(&h, FANOUT);
    let parent = create(&h, &["--workflow", "parent"]);
    wait_step_running(&h, "inventory");
    let mcp = h.mcp();
    let published = tool_json(
        &h,
        &mcp,
        "publish_items",
        json!({"task_id": parent, "step_name": "inventory", "items": [{"input": "one", "slug": "a"}]}),
    );
    if published["count"] != 1 || published["items"][0]["slug"] != "a" {
        errorf!(h, "publish reply: {published}");
    }
    let got = get_task(&h, &mcp, parent, json!({}));
    if got["task"]["published_items"]["inventory"][0]["slug"] != "a" {
        errorf!(h, "get_task lacks published_items: {got}");
    }
    let listed = tool_json(&h, &mcp, "list_tasks", json!({}));
    if listed.to_string().contains("published_items") {
        errorf!(h, "list reply carries published_items: {listed}");
    }
    release(&h, "inventory");
    h.eventually(Duration::from_secs(20), "fanout child linked", || {
        let t = get_task(&h, &mcp, parent, json!({}));
        t["task"]["fanout_children"][0]["task_id"]
            .as_i64()
            .unwrap_or(0)
            > 0
    });
    let got = get_task(&h, &mcp, parent, json!({}));
    let child = got["task"]["fanout_children"][0]["task_id"]
        .as_i64()
        .unwrap_or(0);
    let child_task = get_task(&h, &mcp, child, json!({}));
    if child_task["task"]["fanout_parent"]["task_id"] != json!(parent) {
        errorf!(h, "child lacks fanout_parent: {child_task}");
    }
}

#[test]
fn TestIPC_TaskRecord_WaitsOnFilledWhileAwaitingChildren() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "child-work");
    hold(&h, "inventory");
    setup_workflows(&h, FANOUT);
    let parent = create(&h, &["--workflow", "parent"]);
    let mcp = h.mcp();
    h.eventually(Duration::from_secs(20), "parent step started", || {
        h.stub_calls("step").iter().any(|c| c.step == "inventory")
    });
    tool_json(
        &h,
        &mcp,
        "publish_items",
        json!({"task_id": parent, "step_name": "inventory", "items": [{"input": "one", "slug": "a"}]}),
    );
    release(&h, "inventory");
    h.wait_status(parent, "awaiting-children");
    h.eventually(Duration::from_secs(10), "waits_on filled", || {
        h.task(parent)["waits_on"]
            .as_array()
            .is_some_and(|w| !w.is_empty())
    });
    release(&h, "child-work");
}

#[test]
fn TestIPC_ListTasks_ScopedByProjectOrAll() {
    let h = H::new();
    setup(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    create(&h, &["--not-before", FAR_FUTURE, "--slug", "in-main"]);
    h.sakusen_in(
        &other,
        &[
            "create",
            "--title",
            "other",
            "--slug",
            "in-other",
            "--not-before",
            FAR_FUTURE,
            "input",
        ],
    );
    let mcp = h.mcp();
    let scoped = tool_json(&h, &mcp, "list_tasks", json!({"project_path": other})).to_string();
    if !scoped.contains("in-other") || scoped.contains("in-main") {
        errorf!(h, "project filter: {scoped}");
    }
    let all = tool_json(&h, &mcp, "list_tasks", json!({"all_projects": true})).to_string();
    if !all.contains("in-other") || !all.contains("in-main") {
        errorf!(h, "all projects: {all}");
    }
}

#[test]
fn TestIPC_GetTask_UnknownIdFails() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    want_tool_err(
        &h,
        "unknown task",
        mcp.must_call("get_task", json!({"task_id": 99})),
        "failed to get task",
    );
}

#[test]
fn TestIPC_CreateTask_ReturnsRecordWithRequestedFields() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let task = tool_json(
        &h,
        &mcp,
        "create_task",
        json!({"title": "Named", "slug": "named", "input": "body", "workflow": "simple",
               "priority": "high", "branch_name": "feature/named", "not_before": FAR_FUTURE}),
    );
    for (key, want) in [
        ("title", "Named"),
        ("slug", "named"),
        ("input", "body"),
        ("workflow", "simple"),
        ("priority", "high"),
        ("branch_name", "feature/named"),
    ] {
        if task[key] != want {
            errorf!(h, "{key}: want {want:?}, got {}", task[key]);
        }
    }
    if task["worktree"] != true {
        errorf!(
            h,
            "omitted worktree should default to a worktree: {}",
            task["worktree"]
        );
    }
}

#[test]
fn TestIPC_CreateTask_ValidationFailureReachesCaller() {
    let h = H::new();
    setup(&h);
    let out = h.sakusen(&["create", "--workflow", "nope", "input"]);
    want_err(&h, "unknown workflow", &out, "nope");
    if h.sakusen_json(&["tasks", "--json"])
        .as_array()
        .is_some_and(|t| !t.is_empty())
    {
        errorf!(h, "a rejected create left a task");
    }
}

#[test]
fn TestIPC_Retry_ReturnsResetTaskAndReportsErrors() {
    let h = H::new();
    h.respond_default("done");
    h.hook("g-fail", "exit 1\n");
    h.hook("x", "exit 1\n");
    setup_workflows_no_retry(
        &h,
        "  - name: simple\n    steps:\n      - {name: g-fail, prompt: p}\n  - name: par\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: x, prompt: p}\n",
    );
    want_err(
        &h,
        "unknown task",
        &h.sakusen(&["retry", "99"]),
        "failed to get task",
    );
    let failed = create(&h, &["--workflow", "simple"]);
    h.wait_status(failed, "failed");
    want_err(
        &h,
        "unknown step",
        &h.sakusen(&["retry", &failed.to_string(), "--from-step", "nope"]),
        "step \"nope\" not found in workflow \"simple\"",
    );
    let par = create(&h, &["--workflow", "par"]);
    h.wait_status(par, "failed");
    want_err(
        &h,
        "branch step",
        &h.sakusen(&["retry", &par.to_string(), "--from-step", "x"]),
        "step \"x\" is a branch of parallel group \"g\"; retry the group",
    );
    let mcp = h.mcp();
    let reset = tool_json(&h, &mcp, "retry_task", json!({"task_id": failed}));
    if reset["id"] != json!(failed) || reset["status"] == "failed" {
        errorf!(h, "retry reply is not the post-reset task: {reset}");
    }
}

#[test]
fn TestIPC_RetryMerge_RejectsTaskNotMergeFailed() {
    let h = H::new();
    h.respond_default("done");
    setup(&h);
    let id = create_completed(&h);
    let mcp = h.mcp();
    want_tool_err(
        &h,
        "completed task",
        mcp.must_call("retry_merge", json!({"task_id": id})),
        "merge-failed",
    );
}

#[test]
fn TestIPC_Continue_RejectsNonContinuableStates() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    want_err(
        &h,
        "cli",
        &h.sakusen(&["continue", &id.to_string(), "--workflow", "simple"]),
        "task is not in a continuable state (status: pending)",
    );
    let mcp = h.mcp();
    want_tool_err(
        &h,
        "mcp",
        mcp.must_call(
            "continue_task",
            json!({"task_id": id, "workflow": "simple"}),
        ),
        "task is not terminal (status: pending); only completed, failed or merge-failed tasks can be continued this way",
    );
}

#[test]
fn TestIPC_Continue_ReturnsPostChangeTask() {
    let h = H::new();
    h.respond_default("done");
    setup(&h);
    let id = create_completed(&h);
    let mcp = h.mcp();
    let task = tool_json(
        &h,
        &mcp,
        "continue_task",
        json!({"task_id": id, "workflow": "simple", "prompt": "more"}),
    );
    if task["id"] != json!(id) || task["status"] == "completed" {
        errorf!(h, "reply is not the post-change task: {task}");
    }
}

#[test]
fn TestIPC_Advance_FailureReachesCaller() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let id = create_parked(&h);
    let (text, is_err) = mcp.must_call("advance_task", json!({"task_id": id}));
    if !is_err || text.is_empty() {
        errorf!(h, "advance of a pending task: isErr={is_err} text={text:?}");
    }
    want_tool_err(
        &h,
        "unknown task",
        mcp.must_call("advance_task", json!({"task_id": 99})),
        "failed to get task",
    );
}

#[test]
fn TestIPC_Stop_ReturnsStoppedTask() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "implementing");
    setup(&h);
    let id = create(&h, &[]);
    wait_step_running(&h, "implementing");
    let mcp = h.mcp();
    let task = tool_json(&h, &mcp, "stop_task", json!({"task_id": id}));
    if task["id"] != json!(id) {
        errorf!(h, "stop reply: {task}");
    }
    h.eventually(Duration::from_secs(15), "task left running", || {
        h.task(id)["status"] != "running"
    });
}

#[test]
fn TestIPC_Delete_RemovesTaskAndReportsUnknown() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let out = h.must_sakusen(&["delete", &id.to_string(), "--yes"]);
    if !out.contains(&format!("Task #{id} deleted")) {
        errorf!(h, "delete output: {out:?}");
    }
    if h.sakusen(&["tasks", &id.to_string(), "--json"]).code == 0 {
        errorf!(h, "deleted task still readable");
    }
    want_err(
        &h,
        "unknown",
        &h.sakusen(&["delete", "99", "--yes"]),
        "failed to get task",
    );
}

#[test]
fn TestIPC_UpdateFields_ApplyAndReturnTask() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let mcp = h.mcp();
    let task = tool_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "title": "New", "priority": "urgent"}),
    );
    if task["title"] != "New" || task["priority"] != "urgent" {
        errorf!(h, "reply: {task}");
    }
    h.must_sakusen(&["edit", &id.to_string(), "--context", "ctx"]);
    if h.task(id)["context"] != "ctx" {
        errorf!(h, "context not stored: {}", h.task(id));
    }
}

#[test]
fn TestIPC_UpdateFields_BadReferenceLeavesInputUnchanged() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let out = h.sakusen(&["edit", &id.to_string(), "--input", "see {{tasks.99.title}}"]);
    if out.code == 0 {
        errorf!(h, "bad reference accepted");
    }
    if h.task(id)["input"] != "input" {
        errorf!(h, "input changed: {}", h.task(id));
    }
}

#[test]
fn TestIPC_UpdateNotBefore_OnlyOnPending() {
    let h = H::new();
    h.respond_default("done");
    setup(&h);
    let done = create_completed(&h);
    let mcp = h.mcp();
    want_tool_err(
        &h,
        "completed",
        mcp.must_call(
            "update_task",
            json!({"task_id": done, "not_before": FAR_FUTURE}),
        ),
        &format!("not_before can only be changed on a pending task (task #{done} is completed)"),
    );
    want_tool_err(
        &h,
        "unknown",
        mcp.must_call(
            "update_task",
            json!({"task_id": 99, "not_before": FAR_FUTURE}),
        ),
        "not_before can only be changed on a pending task (task #99 is not found)",
    );
    let parked = create_parked(&h);
    let cleared = tool_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": parked, "clear_not_before": true}),
    );
    if !cleared["not_before"].is_null() {
        errorf!(h, "clearing kept not_before: {cleared}");
    }
}

#[test]
fn TestIPC_Revert_ErrorsAndSuccess() {
    let h = H::new();
    h.respond_default("done");
    h.hook(
        "implementing",
        "echo change > feature.txt\ngit add feature.txt\ngit commit -qm change\n",
    );
    setup(&h);
    let parked = create_parked(&h);
    want_err(
        &h,
        "pending",
        &h.sakusen(&["revert", &parked.to_string()]),
        "task must be completed or failed to revert (status: pending)",
    );
    let id = create_completed(&h);
    let out = h.must_sakusen(&["revert", &id.to_string()]);
    if !out.contains(&format!("Task #{id} reverted")) {
        errorf!(h, "revert output: {out:?}");
    }
}

#[test]
fn TestIPC_Revert_NoCommitsFails() {
    let h = H::new();
    h.respond_default("done");
    setup_workflows(&h, TWO_STEPS);
    let id = create(&h, &[]);
    h.wait_status(id, "completed");
    want_err(
        &h,
        "no commits",
        &h.sakusen(&["revert", &id.to_string()]),
        "no commits found for this task",
    );
}

#[test]
fn TestIPC_Dependency_AddRemoveAndErrors() {
    let h = H::new();
    setup(&h);
    let a = create_parked(&h);
    let b = create_parked(&h);
    let (sa, sb) = (a.to_string(), b.to_string());
    h.must_sakusen(&["depends-on", "add", &sb, &sa]);
    if h.task(b)["blocked_by"] != json!([a]) {
        errorf!(h, "after add: {}", h.task(b));
    }
    want_err(
        &h,
        "cycle",
        &h.sakusen(&["depends-on", "add", &sa, &sb]),
        "adding this dependency would create a cycle",
    );
    want_err(
        &h,
        "unknown",
        &h.sakusen(&["depends-on", "add", &sb, "99"]),
        "task #99 not found",
    );
    h.must_sakusen(&["depends-on", "rm", &sb, &sa]);
    let blocked = &h.task(b)["blocked_by"];
    if blocked.as_array().is_some_and(|d| !d.is_empty()) {
        errorf!(h, "after remove: {blocked}");
    }
}

#[test]
fn TestIPC_DetachAttach_ErrorsAndRoundTrip() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "first");
    setup_workflows(&h, TWO_STEPS);
    let id = create(&h, &[]);
    let sid = id.to_string();
    wait_step_running(&h, "first");
    want_err(
        &h,
        "active",
        &h.sakusen(&["detach", &sid]),
        "cannot detach while agent is active (status: running)",
    );
    release(&h, "first");
    h.wait_status(id, "completed");
    want_err(
        &h,
        "attach not detached",
        &h.sakusen(&["attach-branch", &sid]),
        "worktree branch is not detached",
    );
    h.must_sakusen(&["detach", &sid]);
    if h.task(id)["worktree_detached"] != true {
        errorf!(h, "after detach: {}", h.task(id));
    }
    want_err(
        &h,
        "double detach",
        &h.sakusen(&["detach", &sid]),
        "worktree branch is already detached",
    );
    h.must_sakusen(&["attach-branch", &sid]);
    if h.task(id)["worktree_detached"] == true {
        errorf!(h, "after attach: {}", h.task(id));
    }
}

#[test]
fn TestIPC_Detach_NoWorktreeFails() {
    let h = H::new();
    h.respond_default("done");
    setup(&h);
    let id = create(&h, &["--no-worktree"]);
    h.wait_status(id, "completed");
    want_err(
        &h,
        "no worktree",
        &h.sakusen(&["detach", &id.to_string()]),
        "task does not have a worktree",
    );
}

#[test]
fn TestIPC_Steps_UnrunStepsReadPending() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "first");
    setup_workflows(&h, TWO_STEPS);
    let id = create(&h, &[]);
    wait_step_running(&h, "first");
    let mcp = h.mcp();
    let result = get_task(&h, &mcp, id, json!({"include_steps": true}));
    let rows = row_summary(&step_rows(&result));
    let want = vec![
        ("first".to_string(), "running".to_string(), String::new()),
        ("second".to_string(), "pending".to_string(), String::new()),
    ];
    if rows != want {
        errorf!(h, "rows: {rows:?}");
    }
    release(&h, "first");
}

#[test]
fn TestIPC_Steps_ParallelGroupPrecedesBranches() {
    let h = H::new();
    h.respond_default("done");
    h.hook("y", "exit 1\n");
    setup_workflows_no_retry(&h, PARALLEL);
    let id = create(&h, &["--workflow", "par"]);
    h.wait_status(id, "failed");
    let mcp = h.mcp();
    let rows = step_rows(&get_task(&h, &mcp, id, json!({"include_steps": true})));
    let names: Vec<_> = rows
        .iter()
        .map(|r| r["name"].as_str().unwrap_or(""))
        .collect();
    if names != ["g", "x", "y"] {
        fatalf!(h, "rows: {rows:?}");
    }
    if !rows[0]["agent"].as_str().unwrap_or("").is_empty() {
        errorf!(h, "group row has an agent: {}", rows[0]);
    }
    for row in &rows[1..] {
        if row["parent"] != "g" {
            errorf!(h, "branch row without parent: {row}");
        }
    }
    if rows[2]["status"] != "failed" {
        errorf!(h, "failed branch row: {}", rows[2]);
    }
}

#[test]
fn TestIPC_Steps_FailedOrdinaryStepStaysRunning() {
    let h = H::new();
    h.hook("first", "exit 1\n");
    setup_workflows_no_retry(&h, TWO_STEPS);
    let id = create(&h, &[]);
    h.wait_status(id, "failed");
    let mcp = h.mcp();
    let rows = row_summary(&step_rows(&get_task(
        &h,
        &mcp,
        id,
        json!({"include_steps": true}),
    )));
    if rows.first().map(|r| r.1.as_str()) != Some("running") {
        errorf!(h, "rows: {rows:?}");
    }
}

#[test]
fn TestIPC_StepContexts_MapByStepName() {
    let h = H::new();
    h.respond("first", "alpha");
    h.respond("second", "beta");
    setup_workflows(&h, TWO_STEPS);
    let id = create(&h, &[]);
    h.wait_status(id, "completed");
    let mcp = h.mcp();
    let result = get_task(&h, &mcp, id, json!({"include_step_contexts": true}));
    let contexts = &result["step_contexts"];
    if !contexts["first"].as_str().unwrap_or("").contains("alpha")
        || !contexts["second"].as_str().unwrap_or("").contains("beta")
    {
        errorf!(h, "contexts: {contexts}");
    }
}

#[test]
fn TestIPC_ActiveStepContext_WritesAndRejects() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "first");
    setup_workflows(&h, TWO_STEPS);
    let id = create(&h, &[]);
    wait_step_running(&h, "first");
    let mcp = h.mcp();
    let args = |step: &str, mode: &str| json!({"task_id": id, "step_name": step, "context": "ctx", "mode": mode});
    for mode in ["replace", "append"] {
        let (text, is_err) = mcp.must_call("update_step_context", args("first", mode));
        if is_err {
            errorf!(h, "{mode}: {text:?}");
        }
    }
    let rows = step_rows(&get_task(&h, &mcp, id, json!({"include_steps": true})));
    let context = rows
        .first()
        .and_then(|r| r["context"].as_str())
        .unwrap_or("");
    if context.trim() != "ctx\nctx" {
        errorf!(h, "context: {rows:?}");
    }
    want_tool_err(
        &h,
        "not active",
        mcp.must_call("update_step_context", args("second", "replace")),
        "step \"second\" is not the active step (current: \"first\")",
    );
    want_tool_err(
        &h,
        "bad mode",
        mcp.must_call("update_step_context", args("first", "weird")),
        "invalid mode \"weird\": must be \"replace\" or \"append\"",
    );
    release(&h, "first");
    let parked = create_parked(&h);
    want_tool_err(
        &h,
        "no active step",
        mcp.must_call(
            "update_step_context",
            json!({"task_id": parked, "step_name": "first", "context": "ctx"}),
        ),
        &format!("task #{parked} has no active step"),
    );
}

#[test]
fn TestIPC_ActiveStepContext_RejectsGroupName() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "x");
    setup_workflows(&h, PARALLEL);
    let id = create(&h, &["--workflow", "par"]);
    wait_step_running(&h, "x");
    let mcp = h.mcp();
    want_tool_err(
        &h,
        "group",
        mcp.must_call(
            "update_step_context",
            json!({"task_id": id, "step_name": "g", "context": "c"}),
        ),
        "\"g\" is a parallel group; branches publish their own context",
    );
    release(&h, "x");
}

#[test]
fn TestIPC_PublishItems_UnknownTaskFails() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let (text, is_err) = mcp.must_call(
        "publish_items",
        json!({"task_id": 99, "step_name": "s", "items": [{"input": "x"}]}),
    );
    if !is_err || text.is_empty() {
        errorf!(h, "isErr={is_err} text={text:?}");
    }
}

#[test]
fn TestIPC_ListWorkflows_ReportsWorkflowsAndSteps() {
    let h = H::new();
    setup_workflows(&h, PARALLEL);
    let mcp = h.mcp();
    let got = tool_json(
        &h,
        &mcp,
        "list_workflows",
        json!({"project_path": h.project_dir}),
    );
    if got["project_path"] != h.project_dir.as_str()
        || got["project_name"].as_str().unwrap_or("").is_empty()
    {
        errorf!(h, "header: {got}");
    }
    let par = got["workflows"]
        .as_array()
        .and_then(|w| w.iter().find(|x| x["name"] == "par").cloned())
        .unwrap_or(Value::Null);
    let branches = &par["steps"][0]["parallel"]["branches"];
    if branches[0]["name"] != "x" || branches[1]["name"] != "y" {
        errorf!(h, "branches not nested in their group: {par}");
    }
    if par["steps"].as_array().map(Vec::len) != Some(1) {
        errorf!(h, "branches flattened: {par}");
    }
}

#[test]
fn TestIPC_ListWorkflows_RegistersPathAndReportsDefault() {
    let h = H::new();
    setup(&h);
    let bare = h.add_project("{}\n");
    let mcp = h.mcp();
    let got = tool_json(&h, &mcp, "list_workflows", json!({"project_path": bare}));
    let workflows = got["workflows"].as_array().cloned().unwrap_or_default();
    if workflows.len() != 1 || workflows[0]["name"] != "default" {
        errorf!(h, "bare project workflows: {got}");
    }
    let listing = h.must_sakusen(&["projects", "list"]);
    if !listing.contains(&bare) {
        errorf!(h, "project not registered: {listing}");
    }
}

#[test]
fn TestIPC_ListWorkflows_StepsCarryNoMode() {
    let h = H::new();
    setup(&h);
    let bare = h.add_project("{}\n");
    let mcp = h.mcp();
    let got = tool_json(&h, &mcp, "list_workflows", json!({"project_path": bare}));
    for step in got["workflows"][0]["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        if step.get("mode").is_some() {
            errorf!(h, "step reports mode: {step}");
        }
    }
}

#[test]
fn TestIPC_Cleanup_ReportsCountAndUnknownTask() {
    let h = H::new();
    h.respond_default("done");
    setup_workflows(&h, TWO_STEPS);
    let id = create(&h, &[]);
    h.wait_status(id, "completed");
    let worktree = h.task(id)["worktree_path"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if worktree.is_empty() {
        fatalf!(h, "completed task has no worktree_path");
    }
    let out = h.must_sakusen(&["cleanup"]);
    if !out.contains('1') {
        errorf!(h, "cleanup output has no count: {out:?}");
    }
    h.eventually(Duration::from_secs(10), "worktree removed", || {
        !std::path::Path::new(&worktree).exists()
    });
    want_err(
        &h,
        "unknown",
        &h.sakusen(&["cleanup", "99"]),
        "task not found",
    );
}

#[test]
fn TestIPC_SuspendRequests_Removed() {
    let h = H::new();
    setup(&h);
    let tools = h.mcp().must_list_tools();
    for gone in ["create_tasks_and_wait", "wait_for_tasks"] {
        if tools.iter().any(|t| t == gone) {
            errorf!(h, "{gone} still advertised");
        }
    }
    if h.sakusen(&["wait-for-tasks", "--help"]).code == 0 {
        errorf!(h, "wait-for-tasks still accepted");
    }
}

#[test]
fn TestIPC_TaskUpdates_StillReachWaiters() {
    let h = H::new();
    h.respond_default("done");
    setup(&h);
    let id = create(&h, &[]);
    let out = h.must_sakusen(&[
        "wait",
        &id.to_string(),
        "--status",
        "completed",
        "--timeout",
        "15s",
    ]);
    if !out.contains("completed") {
        errorf!(h, "wait output: {out:?}");
    }
}

#[test]
fn TestIPC_Tracks_CreateGetAndListPreview() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let long = "c".repeat(500);
    let made = tool_json(
        &h,
        &mcp,
        "create_track",
        json!({"name": "Root Track", "context": long, "description": "full description"}),
    );
    if made["track"]["slug"] != "root-track" && made["slug"] != "root-track" {
        errorf!(h, "create reply: {made}");
    }
    tool_json(
        &h,
        &mcp,
        "create_track",
        json!({"name": "leaf", "parent_track": "root-track"}),
    );
    let got = tool_json(&h, &mcp, "get_track", json!({"track": "leaf"}));
    let chain: Vec<_> = got["chain"]
        .as_array()
        .map(|c| {
            c.iter()
                .map(|t| t["slug"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    if chain != ["root-track", "leaf"] {
        errorf!(h, "chain is not root-first: {got}");
    }
    if !got["rendered_context"]
        .as_str()
        .unwrap_or("")
        .contains(&long)
    {
        errorf!(h, "rendered_context lacks the ancestor context: {got}");
    }
    let listed = tool_json(&h, &mcp, "list_tracks", json!({}));
    let root = listed
        .as_array()
        .or_else(|| listed["tracks"].as_array())
        .and_then(|t| t.iter().find(|x| x["slug"] == "root-track").cloned())
        .unwrap_or(Value::Null);
    if root["context_preview"].as_str().map(str::len) != Some(200)
        || root["context_len"] != 500
        || root["description"] != "full description"
        || root.get("context").is_some_and(|c| !c.is_null() && c != "")
    {
        errorf!(h, "listed track: {root}");
    }
}

#[test]
fn TestIPC_Tracks_CreateRejectsEmptySlug() {
    let h = H::new();
    setup(&h);
    want_err(
        &h,
        "empty slug",
        &h.sakusen(&["tracks", "create", "!!!"]),
        "track name produces an empty slug",
    );
}

#[test]
fn TestIPC_TrackWrites_ConfirmAndApply() {
    let h = H::new();
    setup(&h);
    h.must_sakusen(&["tracks", "create", "sprint"]);
    let out = h.must_sakusen(&["tracks", "set-context", "sprint", "shared"]);
    if !out.contains("Track sprint context updated (replace)") {
        errorf!(h, "set-context output: {out:?}");
    }
    let out = h.must_sakusen(&["tracks", "set-description", "sprint", "desc"]);
    if !out.contains("Track sprint description updated") {
        errorf!(h, "set-description output: {out:?}");
    }
    let show = h.sakusen_json(&["tracks", "show", "sprint", "--json"]);
    if show["track"]["context"] != "shared" || show["track"]["description"] != "desc" {
        errorf!(h, "after writes: {show}");
    }
}

#[test]
fn TestIPC_TaskTrackWrites_NeedActiveStep() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "first");
    setup_workflows(&h, TWO_STEPS);
    h.must_sakusen(&["tracks", "create", "sprint"]);
    let id = create(&h, &["--track", "sprint"]);
    wait_step_running(&h, "first");
    let mcp = h.mcp();
    let reply = mcp.must_call(
        "update_track",
        json!({"task_id": id, "context": "live", "description": "d"}),
    );
    if reply.1 {
        errorf!(h, "update_track during active step: {reply:?}");
    }
    release(&h, "first");
    h.wait_status(id, "completed");
    let show = h.sakusen_json(&["tracks", "show", "sprint", "--json"]);
    if !show["track"]["context"]
        .as_str()
        .unwrap_or("")
        .contains("live")
        || show["track"]["description"] != "d"
    {
        errorf!(h, "after task-addressed writes: {show}");
    }
    let (_, is_err) = mcp.must_call("update_track", json!({"task_id": id, "context": "late"}));
    if !is_err {
        errorf!(h, "task-addressed write without an active step succeeded");
    }
}

#[test]
fn TestIPC_Routines_ListPauseRunAndErrors() {
    let h = H::new();
    h.respond_default("done");
    let yaml = format!(
        "{}routines:\n  - name: nightly\n    cadence: \"0 3 1 1 *\"\n    workflow: simple\n    input: go\n  - name: manual\n    workflow: simple\n    input: go\n",
        simple_workflow_yaml(&h)
    );
    h.write_config(&yaml);
    h.start_daemon();
    let mcp = h.mcp();
    let listed = tool_json(&h, &mcp, "list_routines", json!({})).to_string();
    if !listed.contains("nightly") || !listed.contains("manual") {
        errorf!(h, "list: {listed}");
    }
    h.must_sakusen(&["routines", "pause", "nightly"]);
    if !h
        .must_sakusen(&["routines", "show", "nightly"])
        .to_lowercase()
        .contains("paused")
    {
        errorf!(h, "pause not visible");
    }
    h.must_sakusen(&["routines", "resume", "nightly"]);
    want_err(
        &h,
        "pause on-demand",
        &h.sakusen(&["routines", "pause", "manual"]),
        "routine \"manual\" has no cadence or after trigger; nothing to pause",
    );
    let fired = tool_json(&h, &mcp, "run_routine", json!({"name": "manual"}));
    let id = fired["id"]
        .as_i64()
        .or(fired["task"]["id"].as_i64())
        .unwrap_or(0);
    if id == 0 {
        fatalf!(h, "run reply has no task: {fired}");
    }
    h.wait_status(id, "completed");
    if !h
        .must_sakusen(&["routines", "runs", "manual"])
        .contains(&id.to_string())
    {
        errorf!(h, "run not listed");
    }
}

#[test]
fn TestIPC_Routines_RemovedRoutineCannotRun() {
    let h = H::new();
    let base = simple_workflow_yaml(&h);
    h.write_config(&format!(
        "{base}routines:\n  - name: gone\n    workflow: simple\n    input: go\n"
    ));
    h.start_daemon();
    h.must_sakusen(&["routines", "list"]);
    h.write_config(&base);
    want_err(
        &h,
        "removed",
        &h.sakusen(&["routines", "run", "gone"]),
        "routine \"gone\" was removed from .sakusen.yml; re-add it before running",
    );
}

#[test]
fn TestIPC_Projects_RemoveErrors() {
    let h = H::new();
    setup(&h);
    want_err(
        &h,
        "unknown",
        &h.sakusen(&["projects", "remove", "99", "--yes"]),
        "no registered project with id 99",
    );
    create_parked(&h);
    let listing = h.must_sakusen(&["projects", "list"]);
    let id = Regex::new(r"(?m)^\s*(\d+)")
        .unwrap()
        .captures(&listing)
        .map(|c| c[1].to_string());
    let Some(id) = id else {
        fatalf!(h, "no project id in {listing:?}");
    };
    let out = h.sakusen(&["projects", "remove", &id, "--yes"]);
    want_err(&h, "active", &out, "active");
}

#[test]
fn TestIPC_Agents_ListRunningAgent() {
    let h = H::new();
    h.respond_default("done");
    hold(&h, "implementing");
    setup(&h);
    let id = create(&h, &[]);
    wait_step_running(&h, "implementing");
    let agents = h.sakusen_json(&["agents", "--json"]);
    let found = agents.as_array().and_then(|a| {
        a.iter()
            .find(|x| x["task_id"] == json!(id) || x["task_id"] == json!(id.to_string()))
            .cloned()
    });
    let Some(agent) = found else {
        fatalf!(h, "agent for task {id} not listed: {agents}");
    };
    if agent["state"] != "running" {
        errorf!(h, "state: {agent}");
    }
    release(&h, "implementing");
}

#[test]
fn TestIPC_StartAgent_OnlyWhenStartable() {
    let h = H::new();
    h.respond_default("done");
    setup(&h);
    let done = create_completed(&h);
    want_err(
        &h,
        "completed",
        &h.sakusen(&["start", &done.to_string()]),
        "task is not startable (status: completed)",
    );
    let parked = create_parked(&h);
    let out = h.must_sakusen(&["start", &parked.to_string()]);
    if !out.contains("Agent started") {
        errorf!(h, "start output: {out:?}");
    }
    h.wait_status(parked, "completed");
}

#[test]
fn TestIPC_Output_FallsBackToTaskLogAfterExit() {
    let h = H::new();
    h.respond_default("done");
    h.hook("implementing", "echo log-marker\n");
    setup(&h);
    let id = create_completed(&h);
    let mcp = h.mcp();
    let result = get_task(&h, &mcp, id, json!({"tail_output": 50}));
    let lines = result["output"]["lines"].to_string();
    if !lines.contains("log-marker") || result["output"]["total_lines"].as_i64().unwrap_or(0) < 1 {
        errorf!(h, "output: {}", result["output"]);
    }
}

#[test]
fn TestIPC_Output_NoLinesIsNotAnError() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let mcp = h.mcp();
    let result = get_task(&h, &mcp, id, json!({"tail_output": 10}));
    let lines = result["output"]["lines"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    if lines != 0 {
        errorf!(h, "parked task has output: {}", result["output"]);
    }
}

#[test]
fn TestIPC_Logs_TailKeepsLastLines() {
    let h = H::new();
    h.respond_default("done");
    h.hook(
        "implementing",
        "for i in 1 2 3 4 5; do echo line-$i; done\n",
    );
    setup(&h);
    let id = create_completed(&h);
    let tail = h.must_sakusen(&["logs", &id.to_string(), "--tail", "1"]);
    if tail.trim().lines().count() != 1 {
        errorf!(h, "tail output: {tail:?}");
    }
    let all = h.must_sakusen(&["logs", &id.to_string()]);
    if !all.contains("line-1") || !all.contains("line-5") {
        errorf!(h, "log output: {all:?}");
    }
}

#[test]
fn TestIPC_Logs_UnknownTaskIsEmpty() {
    let h = H::new();
    setup(&h);
    let out = h.must_sakusen(&["logs", "99"]);
    if !out.contains("No logs available") {
        errorf!(h, "output: {out:?}");
    }
}

#[test]
fn TestIPC_Logs_LongLinesAreNotTruncated() {
    let h = H::new();
    h.respond_default("done");
    h.hook(
        "implementing",
        "echo before-long\nhead -c 1200000 /dev/zero | tr '\\0' 'z'\necho\necho after-long\n",
    );
    setup(&h);
    let id = create(&h, &[]);
    h.wait_status_in(id, "completed", Duration::from_secs(15));
    let out = h.must_sakusen(&["logs", &id.to_string()]);
    if !out.contains("before-long") {
        errorf!(h, "log lacks the line before the long one");
    }
    if !out.contains("after-long") {
        errorf!(h, "log stops at a line over 1 MB (got {} bytes)", out.len());
    }
}

#[test]
fn TestIPC_Shutdown_StopsDaemonWithoutReply() {
    let h = H::new();
    setup(&h);
    h.must_sakusen(&["daemon", "stop"]);
    h.eventually(Duration::from_secs(15), "daemon stopped", || {
        !daemon_running(&h)
    });
}

#[test]
fn TestIPC_Shutdown_NoDaemonFails() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    want_err(
        &h,
        "no daemon",
        &h.sakusen(&["daemon", "stop"]),
        "daemon not running or cannot connect",
    );
}

#[test]
fn TestIPC_Daemon_SecondStartRefusedWhileRunning() {
    let h = H::new();
    setup(&h);
    let id = create_parked(&h);
    let out = h.sakusen(&["daemon", "start"]);
    want_err(&h, "second start", &out, "daemon already running (PID ");
    if !h.task(id)["id"].is_i64() {
        errorf!(
            h,
            "the running daemon stopped serving after a refused start"
        );
    }
}

#[test]
fn TestIPC_TaskRecord_RetryAndVerifyFieldsOmittedWhenUnset() {
    let h = H::new();
    setup(&h);
    let id = create_completed(&h);
    let t = h.task(id);
    for key in [
        "step_attempts",
        "last_failure_class",
        "verify_note",
        "verify_fix_for",
    ] {
        if t.get(key).is_some() {
            errorf!(
                h,
                "{key} present on a task that never retried or verified: {t}"
            );
        }
    }
}

const DYN_YAML: &str = "steps:\n  - {name: d1, prompt: show-me-yaml}\n";

/// Creates a parked task running `DYN_YAML` and returns its ID.
fn create_dynamic(h: &H, mcp: &Mcp) -> i64 {
    let task = tool_json(
        h,
        mcp,
        "create_task",
        json!({"title": "dyn", "slug": "dyn", "input": "go", "workflow_yaml": DYN_YAML, "not_before": FAR_FUTURE}),
    );
    let id = task["id"].as_i64().unwrap_or(0);
    h.wait_status(id, "pending");
    id
}

#[test]
fn TestIPC_CreateTask_WorkflowYamlExclusions() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    want_tool_err(
        &h,
        "workflow and workflow_yaml",
        mcp.must_call(
            "create_task",
            json!({"input": "go", "workflow": "simple", "workflow_yaml": DYN_YAML}),
        ),
        "create task failed: workflow and workflow_yaml are mutually exclusive",
    );
    want_tool_err(
        &h,
        "workflow_yaml and tmux_direct",
        mcp.must_call(
            "create_task",
            json!({"input": "go", "tmux_direct": true, "workflow_yaml": DYN_YAML}),
        ),
        "create task failed: workflow_yaml and tmux_direct are mutually exclusive",
    );
    if !h
        .sakusen_json(&["tasks"])
        .as_array()
        .is_some_and(|a| a.is_empty())
    {
        errorf!(h, "a rejected create left a task behind");
    }
    let id = create_dynamic(&h, &mcp);
    if h.task(id)["workflow"] != format!("dynamic:{id}") {
        errorf!(h, "dynamic task workflow: {}", h.task(id));
    }
}

#[test]
fn TestIPC_UpdateTaskWorkflow_ReplacesPendingAndReportsErrors() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let named = create(&h, &["--workflow", "simple", "--not-before", FAR_FUTURE]);
    h.wait_status(named, "pending");
    want_tool_err(
        &h,
        "named workflow",
        mcp.must_call(
            "update_task",
            json!({"task_id": named, "workflow_yaml": DYN_YAML}),
        ),
        &format!(
            "failed to update workflow_yaml: task #{named} runs the named workflow \"simple\" and cannot be converted to a dynamic workflow"
        ),
    );
    let id = create_dynamic(&h, &mcp);
    want_tool_err(
        &h,
        "invalid definition",
        mcp.must_call(
            "update_task",
            json!({"task_id": id, "workflow_yaml": "steps: []\n"}),
        ),
        "failed to update workflow_yaml: workflow_yaml is invalid (",
    );
    let replaced = "steps:\n  - {name: d2, prompt: go}\n";
    let task = tool_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "workflow_yaml": replaced, "clear_not_before": true}),
    );
    if task["id"] != id {
        errorf!(h, "reply is not the task: {task}");
    }
    h.wait_status(id, "completed");
    let steps: Vec<String> = h.stub_calls("step").into_iter().map(|c| c.step).collect();
    if steps != vec!["d2".to_string()] {
        errorf!(h, "ran steps {steps:?}, want the replacement");
    }
    want_tool_err(
        &h,
        "finished task",
        mcp.must_call(
            "update_task",
            json!({"task_id": id, "workflow_yaml": replaced}),
        ),
        &format!(
            "failed to update workflow_yaml: task #{id} is completed; a finished task's workflow_yaml cannot be edited"
        ),
    );
}

#[test]
fn TestIPC_GetDynamicWorkflow_TuiShowsStoredDefinition() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    create_dynamic(&h, &mcp);
    let tui = h.tui();
    tui.wait_for("dyn");
    tui.keys(&["o", "w"]);
    tui.wait_for("show-me-yaml");
}

#[test]
fn TestIPC_Retry_ResumeMustTargetStoppedStep() {
    let h = H::new();
    h.hook("first", "exit 1\n");
    setup_workflows_no_retry(&h, TWO_STEPS);
    let id = create(&h, &["--workflow", "simple"]);
    h.wait_status(id, "failed");
    want_tool_err(
        &h,
        "resume at another step",
        h.mcp().must_call(
            "retry_task",
            json!({"task_id": id, "resume": true, "step_name": "second"}),
        ),
        "resume retry must target the step the task stopped at (\"first\"), got \"second\"",
    );
    if h.task(id)["status"] != "failed" {
        errorf!(h, "a rejected resume changed the task: {}", h.task(id));
    }
}

#[test]
fn TestIPC_Continue_RejectsAnotherTasksDynamicWorkflow() {
    let h = H::new();
    setup(&h);
    let id = create_completed(&h);
    want_tool_err(
        &h,
        "another task's workflow",
        h.mcp().must_call(
            "continue_task",
            json!({"task_id": id, "workflow": "dynamic:99"}),
        ),
        "workflow \"dynamic:99\" belongs to another task",
    );
}

#[test]
fn TestIPC_ListWorkflows_OmitsDynamicDefinitions() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let id = create_dynamic(&h, &mcp);
    let got = tool_json(
        &h,
        &mcp,
        "list_workflows",
        json!({"project_path": h.project_dir}),
    );
    let names: Vec<String> = got["workflows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|w| w["name"].as_str().unwrap_or("").to_string())
        .collect();
    if !names.contains(&"simple".to_string()) || names.iter().any(|n| n.starts_with("dynamic:")) {
        errorf!(
            h,
            "workflows {names:?} with dynamic task #{id}, want only the named ones"
        );
    }
}
