#![allow(non_snake_case)]
use conformance::harness::Mcp;
use conformance::prelude::*;

const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";
const REQUIRED_TOOLS: [&str; 21] = [
    "advance_task",
    "continue_task",
    "create_task",
    "create_track",
    "fail_step",
    "get_task",
    "get_track",
    "list_routines",
    "list_tasks",
    "list_tracks",
    "list_workflows",
    "publish_items",
    "retry_merge",
    "retry_task",
    "run_routine",
    "stop_task",
    "update_step_output",
    "update_task",
    "update_track",
    "validate_workflow",
    "wait_for_task_status",
];

const NO_RETRY: &str = "retry: {max_attempts: 0}\n";

fn config(h: &H, extra: &str, workflows: &str) -> String {
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: \"{stub}\"\n  tm:\n    mode: tmux\n    command: \"{stub}\"\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: merge\n{extra}workflows:\n{workflows}",
        stub = h.stub_path
    )
}

fn start(h: &H) -> Mcp {
    h.write_config(&simple_workflow_yaml(h));
    h.start_daemon();
    h.mcp()
}

fn start_with(h: &H, extra: &str, workflows: &str) -> Mcp {
    h.write_config(&config(h, extra, workflows));
    h.start_daemon();
    h.mcp()
}

/// Returns the JSON result of a call that must succeed.
fn ok(h: &H, mcp: &Mcp, tool: &str, args: Value) -> Value {
    let text = ok_text(h, mcp, tool, args);
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "{tool}: decode JSON: {e}\nraw: {text}"),
    }
}

fn ok_text(h: &H, mcp: &Mcp, tool: &str, args: Value) -> String {
    let (text, is_err) = mcp.must_call(tool, args);
    if is_err {
        fatalf!(h, "{tool}: unexpected tool error: {text}");
    }
    text
}

fn want_err(h: &H, mcp: &Mcp, label: &str, tool: &str, args: Value, want: &str) {
    match mcp.call(tool, args) {
        Ok((text, is_err)) => {
            if !is_err || !text.contains(want) {
                errorf!(h, "{label}: isErr={is_err} text={text:?}, want {want:?}");
            }
        }
        Err(e) => errorf!(h, "{label}: protocol-level failure: {e}"),
    }
}

/// Creates a task through MCP. Defaults keep it runnable under `simple`.
fn create(h: &H, mcp: &Mcp, overrides: Value) -> i64 {
    let mut args = json!({"workflow": "simple", "input": "do it", "title": "t"});
    if let (Some(base), Some(extra)) = (args.as_object_mut(), overrides.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    let task = ok(h, mcp, "create_task", args);
    match task["id"].as_i64() {
        Some(id) => id,
        None => fatalf!(h, "create_task: no id in {task}"),
    }
}

fn create_parked(h: &H, mcp: &Mcp, overrides: Value) -> i64 {
    let mut args = json!({"not_before": FAR_FUTURE});
    if let (Some(base), Some(extra)) = (args.as_object_mut(), overrides.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    let id = create(h, mcp, args);
    h.wait_status(id, "pending");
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

/// Feeds the server newline-delimited requests and returns responses by id.
/// Stdin closes after the last line, so only requests answered without the
/// daemon are safe here.
fn raw_session(h: &H, requests: &[Value]) -> Vec<Value> {
    let mut stdin: String = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "conformance", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ]
    .iter()
    .map(|m| format!("{m}\n"))
    .collect();
    for request in requests {
        stdin.push_str(&format!("{request}\n"));
    }
    let out = h.sakusen_stdin(&stdin, &["mcp"]);
    out.stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

struct DirCall {
    label: &'static str,
    cwd: String,
    tool: &'static str,
    args: Value,
}

/// Runs each call from its own working directory, using an agent step as the
/// client because the harness only launches `sakusen mcp` from the project.
/// Returns `(text, is_err)` per call.
fn call_from_dirs(h: &H, calls: &[DirCall]) -> Vec<(String, bool)> {
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2024-11-05", "capabilities": {},
        "clientInfo": {"name": "conformance", "version": "0"}}});
    let done = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let mut script = String::from(
        r#"run_mcp() {
  ( cd "$1" && { printf '%s\n' "$3" "$4" "$5"; n=0; while [ "$n" -lt 800 ] && ! grep -q '"id":2' "$2" 2>/dev/null; do sleep 0.05; n=$((n+1)); done; } | "$CONF_BIN" mcp > "$2" 2>"$2.err" ) || true
}
"#,
    );
    for call in calls {
        let request = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": call.tool, "arguments": call.args}});
        script.push_str(&format!(
            "run_mcp '{}' '{}/out-{}' '{init}' '{done}' '{request}'\n",
            call.cwd, h.root, call.label
        ));
    }
    h.hook("implementing", &script);
    h.must_sakusen(&[
        "create",
        "--workflow",
        "simple",
        "--title",
        "client",
        "drive mcp",
    ]);
    h.wait_status(1, "completed");

    calls
        .iter()
        .map(|call| {
            let result = raw_dir_result(h, call.label);
            let text = result["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (text, result["isError"] == json!(true))
        })
        .collect()
}

fn raw_dir_result(h: &H, label: &str) -> Value {
    let path = format!("{}/out-{label}", h.root);
    let data = std::fs::read_to_string(&path).unwrap_or_default();
    let response = data
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|v| v["id"] == 2);
    match response {
        Some(response) => response["result"].clone(),
        None => fatalf!(h, "{label}: no response in {data:?}"),
    }
}

fn decoded(h: &H, label: &str, result: &(String, bool)) -> Value {
    if result.1 {
        fatalf!(h, "{label}: tool error: {}", result.0);
    }
    match serde_json::from_str(&result.0) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "{label}: decode JSON: {e}\nraw: {}", result.0),
    }
}

fn step_named<'a>(h: &H, steps: &'a Value, name: &str) -> &'a Value {
    let found = steps
        .as_array()
        .and_then(|list| list.iter().find(|s| s["name"] == name));
    match found {
        Some(step) => step,
        None => fatalf!(h, "no step {name:?} in {steps}"),
    }
}

fn workflow_named<'a>(h: &H, listing: &'a Value, name: &str) -> &'a Value {
    let found = listing["workflows"]
        .as_array()
        .and_then(|list| list.iter().find(|w| w["name"] == name));
    match found {
        Some(workflow) => workflow,
        None => fatalf!(h, "no workflow {name:?} in {listing}"),
    }
}

fn task_ids(listing: &Value) -> Vec<i64> {
    listing["tasks"]
        .as_array()
        .map(|list| list.iter().filter_map(|t| t["id"].as_i64()).collect())
        .unwrap_or_default()
}

/// Workflow `two` (steps a, b), where a failed step fails its task at once.
fn two_step(h: &H) -> Mcp {
    start_with(
        h,
        NO_RETRY,
        "  - name: two\n    steps:\n      - {name: a, prompt: x}\n      - {name: b, prompt: y}\n",
    )
}

#[test]
fn TestMCP_Serve_InitializeIdentity() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let responses = raw_session(&h, &[]);
    let Some(init) = responses.iter().find(|r| r["id"] == 1) else {
        fatalf!(h, "no initialize response: {responses:?}");
    };
    let result = &init["result"];
    if result["serverInfo"]["name"] != "sakusen" || result["serverInfo"]["version"] != "0.1.0" {
        errorf!(h, "serverInfo = {}", result["serverInfo"]);
    }
    let tools = &result["capabilities"]["tools"];
    if tools.is_null() {
        errorf!(h, "tools capability missing: {result}");
    }
    if tools["listChanged"] == json!(true) {
        errorf!(h, "list-change notifications advertised: {tools}");
    }
}

#[test]
fn TestMCP_Serve_DaemonUnreachableFailsWithoutStartingIt() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let out = h.sakusen(&["mcp"]);
    if out.code == 0 {
        errorf!(h, "exit 0 without a daemon; stdout={:?}", out.stdout);
    }
    if !out.stderr.contains("sakusen daemon not reachable on ")
        || !out.stderr.contains("failed to connect to daemon: ")
    {
        errorf!(h, "stderr = {:?}", out.stderr);
    }
    let status = h.sakusen(&["daemon", "status"]);
    if status.stdout.contains("Daemon is running") {
        errorf!(h, "mcp started the daemon: {:?}", status.stdout);
    }
}

#[test]
fn TestMCP_Serve_ConfigLoadFailureStopsIt() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.write_global_config("agents: [unterminated\n");
    let out = h.sakusen(&["mcp"]);
    if out.code == 0 || !out.stderr.contains("failed to load config: ") {
        errorf!(h, "code={} stderr={:?}", out.code, out.stderr);
    }
}

#[test]
fn TestMCP_Serve_RunsFromAnyDirectory() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let out = h.sakusen_in(&h.home, &["mcp"]);
    if out.code != 0 {
        errorf!(h, "code={} stderr={:?}", out.code, out.stderr);
    }
}

#[test]
fn TestMCP_Connection_ReconnectsAfterDaemonRestart() {
    let h = H::new();
    let mcp = start(&h);
    create_parked(&h, &mcp, json!({}));
    h.restart_daemon();
    let listing = ok(&h, &mcp, "list_tasks", json!({"all_projects": true}));
    if listing["count"] != 1 {
        errorf!(h, "after restart: {listing}");
    }
}

#[test]
fn TestMCP_Connection_SecondFailureIsReturnedAsToolError() {
    let h = H::new();
    let mcp = start(&h);
    h.stop_daemon();
    want_err(
        &h,
        &mcp,
        "daemon stopped",
        "list_tasks",
        json!({"all_projects": true}),
        "list tasks failed: ",
    );
}

#[test]
fn TestMCP_ListTools_AdvertisesToolSurface() {
    let h = H::new();
    let mcp = start(&h);
    let tools = mcp.must_list_tools();
    for name in REQUIRED_TOOLS {
        if !tools.iter().any(|t| t == name) {
            errorf!(h, "{name} not advertised: {tools:?}");
        }
    }
    for name in [
        "delete_task",
        "revert_task",
        "cleanup",
        "update_task_input",
        "update_task_dependencies",
        "update_track_context",
        "update_track_description",
    ] {
        if tools.iter().any(|t| t == name) {
            errorf!(h, "{name} must not be advertised");
        }
    }
}

#[test]
fn TestMCP_ListTools_EveryToolHasDescribedSchema() {
    let h = H::new();
    let mcp = start(&h);
    for tool in mcp.list_tool_details() {
        if tool.description.trim().is_empty() {
            errorf!(h, "{}: empty description", tool.name);
        }
        if tool.input_schema["type"] != "object" {
            errorf!(h, "{}: schema = {}", tool.name, tool.input_schema);
        }
        let Some(properties) = tool.input_schema["properties"].as_object() else {
            continue;
        };
        for (name, schema) in properties {
            if schema["description"].as_str().unwrap_or("").is_empty() {
                errorf!(h, "{}.{name}: no description: {schema}", tool.name);
            }
        }
    }
}

#[test]
fn TestMCP_ListTools_RequiredParametersAreListed() {
    let h = H::new();
    let mcp = start(&h);
    let tools = mcp.list_tool_details();
    for (tool, param, required) in [
        ("create_task", "workflow", false),
        ("create_task", "workflow_yaml", false),
        ("create_task", "title", false),
        ("update_task", "workflow_yaml", false),
        ("get_task", "task_id", true),
        ("get_task", "tail_output", false),
        ("retry_task", "task_id", true),
        ("retry_task", "step_name", false),
        ("retry_task", "resume", false),
        ("validate_workflow", "workflow_yaml", true),
        ("validate_workflow", "project_path", false),
        ("run_routine", "name", true),
        ("wait_for_task_status", "task_ids", true),
        ("wait_for_task_status", "timeout_seconds", false),
        ("fail_step", "reason", true),
        ("fail_step", "task_id", false),
        ("fail_step", "step_name", false),
    ] {
        let Some(found) = tools.iter().find(|t| t.name == tool) else {
            errorf!(h, "{tool} not advertised");
            continue;
        };
        let listed = found.input_schema["required"]
            .as_array()
            .is_some_and(|names| names.iter().any(|n| n == param));
        if listed != required {
            errorf!(h, "{tool}.{param}: required={listed}, want {required}");
        }
    }
}

#[test]
fn TestMCP_ListTools_ExcludesSuspendTools() {
    let h = H::new();
    let mcp = start(&h);
    let mut tools = mcp.must_list_tools();
    tools.sort();
    if tools != REQUIRED_TOOLS {
        errorf!(h, "advertised tools = {tools:?}, want {REQUIRED_TOOLS:?}");
    }
}

#[test]
fn TestMCP_Results_AreSingleIndentedTextItems() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let results = call_from_dirs(
        &h,
        &[DirCall {
            label: "single",
            cwd: h.project_dir.clone(),
            tool: "list_tasks",
            args: json!({"all_projects": true}),
        }],
    );
    if !results[0].0.starts_with("{\n  \"") {
        errorf!(h, "not two-space indented JSON: {:?}", results[0].0);
    }
    let result = raw_dir_result(&h, "single");
    let content = result["content"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if content.len() != 1 || content[0]["type"] != "text" {
        errorf!(h, "content = {}", result["content"]);
    }
    let responses = raw_session(
        &h,
        &[json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})],
    );
    let Some(listing) = responses.iter().find(|r| r["id"] == 2) else {
        fatalf!(h, "no tools/list response: {responses:?}");
    };
    for tool in listing["result"]["tools"].as_array().into_iter().flatten() {
        if !tool["outputSchema"].is_null() {
            errorf!(h, "{}: advertises an output schema", tool["name"]);
        }
    }
}

#[test]
fn TestMCP_Errors_AreToolLevelNotProtocol() {
    let h = H::new();
    let mcp = start(&h);
    match mcp.call("get_task", json!({"task_id": 0})) {
        Ok((text, true)) if !text.is_empty() => {}
        other => errorf!(h, "validation failure = {other:?}, want a tool error"),
    }
    match mcp.call("get_task", json!({"task_id": 9999})) {
        Ok((text, true)) if text.starts_with("get task failed: ") => {}
        other => errorf!(h, "daemon failure = {other:?}, want a prefixed tool error"),
    }
}

#[test]
fn TestMCP_Errors_WrongArgumentTypeIsBindError() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "string task_id",
        "get_task",
        json!({"task_id": "abc"}),
        "failed to bind arguments:",
    );
}

#[test]
fn TestMCP_Errors_ValidationPrecedesDaemonContact() {
    let h = H::new();
    let mcp = start(&h);
    h.stop_daemon();
    want_err(
        &h,
        &mcp,
        "validation with daemon down",
        "retry_task",
        json!({"task_id": 0}),
        "task_id must be a positive integer",
    );
}

#[test]
fn TestMCP_ProjectPath_ExplicitRelativeAndSymlinkResolve() {
    let h = H::new();
    let mcp = start(&h);
    let listing = ok(&h, &mcp, "list_workflows", json!({"project_path": "."}));
    if listing["project_path"] != h.project_dir.as_str() {
        errorf!(h, "relative: project_path = {}", listing["project_path"]);
    }
    let link = format!("{}/alias", h.root);
    if let Err(e) = std::os::unix::fs::symlink(&h.project_dir, &link) {
        fatalf!(h, "symlink: {e}");
    }
    let listing = ok(&h, &mcp, "list_workflows", json!({"project_path": link}));
    if listing["project_path"] != h.project_dir.as_str() {
        errorf!(h, "symlink: project_path = {}", listing["project_path"]);
    }
}

#[test]
fn TestMCP_ProjectPath_EmptyResolvesFromWorkingDirectory() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let marker_dir = format!("{}/sub", h.project_dir);
    let deep = format!("{marker_dir}/deep/er");
    h.write_file(
        &format!("{marker_dir}/.sakusen.yml"),
        &simple_workflow_yaml(&h),
    );
    h.write_file(&format!("{deep}/.keep"), "");
    h.must_git(&["add", "sub"]);
    h.must_git(&["commit", "-m", "nested project"]);
    let plain = format!("{}/plain", h.root);
    let plain_deep = format!("{plain}/a/b");
    h.write_file(&format!("{plain_deep}/.keep"), "");
    h.must_git_in(&plain, &["init", "-b", "main"]);
    let outside = format!("{}/outside", h.root);
    h.write_file(&format!("{outside}/.keep"), "");
    h.start_daemon();

    let results = call_from_dirs(
        &h,
        &[
            DirCall {
                label: "marker",
                cwd: deep.clone(),
                tool: "list_tasks",
                args: json!({}),
            },
            DirCall {
                label: "toplevel",
                cwd: plain_deep,
                tool: "list_tasks",
                args: json!({}),
            },
            DirCall {
                label: "outside",
                cwd: outside.clone(),
                tool: "list_tasks",
                args: json!({}),
            },
        ],
    );

    let marker = decoded(&h, "marker", &results[0]);
    if marker["project_path"] != marker_dir.as_str() {
        errorf!(h, "marker: project_path = {}", marker["project_path"]);
    }
    let toplevel = decoded(&h, "toplevel", &results[1]);
    if toplevel["project_path"] != plain.as_str() {
        errorf!(h, "toplevel: project_path = {}", toplevel["project_path"]);
    }
    let want = format!(
        "project_path not provided and cwd \"{outside}\" is neither inside a git repository nor a directory containing .sakusen.yml"
    );
    if !results[2].1 || !results[2].0.contains(&want) {
        errorf!(h, "outside: {:?}, want {want:?}", results[2]);
    }
}

#[test]
fn TestMCP_EnvDefaults_ValidationErrors() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let task_required = "task_id is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)";
    let step_required = "step_name is required (SAKUSEN_STEP env var not set; this tool must be called from a running sakusen step)";

    let bare = h.mcp();
    let tools = [
        (
            "update_step_output",
            json!({"output": "c", "step_name": "s"}),
        ),
        ("publish_items", json!({"items": [], "step_name": "s"})),
        ("update_track", json!({"context": "c"})),
        ("fail_step", json!({"reason": "r", "step_name": "s"})),
    ];
    for (tool, args) in &tools {
        want_err(&h, &bare, tool, tool, args.clone(), task_required);
    }
    for tool in ["update_step_output", "publish_items", "fail_step"] {
        let args = json!({"task_id": 1, "step_name": "   ", "output": "c", "items": [], "reason": "r"});
        want_err(&h, &bare, tool, tool, args, step_required);
    }

    let bad = h.mcp_with_env([("SAKUSEN_TASK_ID", "abc"), ("SAKUSEN_STEP", "s")]);
    for (tool, args) in &tools {
        want_err(
            &h,
            &bad,
            tool,
            tool,
            args.clone(),
            "invalid SAKUSEN_TASK_ID=\"abc\"",
        );
    }

    let good = h.mcp_with_env([("SAKUSEN_TASK_ID", "5"), ("SAKUSEN_STEP", "s")]);
    for (tool, args) in &tools {
        let mut args = args.clone();
        args["task_id"] = json!(-1);
        want_err(
            &h,
            &good,
            tool,
            tool,
            args,
            "task_id must be a positive integer",
        );
    }
}

#[test]
fn TestMCP_EnvDefaults_ApplyToRunningStep() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({}));
    wait_step_running(&h, "implementing");

    let id_text = id.to_string();
    let env = h.mcp_with_env([
        ("SAKUSEN_TASK_ID", id_text.as_str()),
        ("SAKUSEN_STEP", "  implementing  "),
    ]);
    let text = ok_text(
        &h,
        &env,
        "update_step_output",
        json!({"output": "from env"}),
    );
    if text != "ok" {
        errorf!(h, "result = {text:?}");
    }
    let wrong_env = h.mcp_with_env([("SAKUSEN_TASK_ID", "9999"), ("SAKUSEN_STEP", "other")]);
    ok_text(
        &h,
        &wrong_env,
        "update_step_output",
        json!({"task_id": id, "step_name": "  implementing ", "output": "explicit"}),
    );
    release(&h, "implementing");
    h.wait_status(id, "completed");
    let output = h.step_output(id, "implementing");
    if output.trim() != "explicit" {
        errorf!(h, "output = {output:?}");
    }
}

#[test]
fn TestMCP_EnvDefaults_ParentTaskIDDefaultRemoved() {
    let h = H::new();
    let mcp = start(&h);
    let result = mcp.call("wait_for_tasks", json!({"child_task_ids": [1]}));
    if let Ok((text, _)) = &result
        && text.contains("parent_task_id")
    {
        errorf!(h, "wait_for_tasks still defaults parent_task_id: {text:?}");
    }
}

#[test]
fn TestMCP_CreateTask_Validation() {
    let h = H::new();
    let mcp = start(&h);
    let workflow_err = "workflow or workflow_yaml is required — call list_workflows to see available workflows (only tmux_direct tasks may omit both)";
    let bad_time = "invalid not-before time \"tomorrow\": expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00";
    want_err(
        &h,
        &mcp,
        "no workflow",
        "create_task",
        json!({"input": "x"}),
        workflow_err,
    );
    want_err(
        &h,
        &mcp,
        "blank workflow_yaml",
        "create_task",
        json!({"input": "x", "workflow_yaml": " \n "}),
        workflow_err,
    );
    want_err(
        &h,
        &mcp,
        "checkout needs workflow",
        "create_task",
        json!({"checkout_branch": "main"}),
        workflow_err,
    );
    want_err(
        &h,
        &mcp,
        "workflow checked before not_before",
        "create_task",
        json!({"input": "x", "not_before": "tomorrow"}),
        workflow_err,
    );
    want_err(
        &h,
        &mcp,
        "bad not_before",
        "create_task",
        json!({"workflow": "simple", "input": "x", "not_before": "tomorrow"}),
        bad_time,
    );
    want_err(
        &h,
        &mcp,
        "not_before checked before project",
        "create_task",
        json!({"workflow": "simple", "input": "x", "not_before": "tomorrow",
               "project_path": format!("{}/missing", h.root)}),
        bad_time,
    );
    want_err(
        &h,
        &mcp,
        "unknown workflow",
        "create_task",
        json!({"workflow": "nope", "input": "x"}),
        "create task failed: ",
    );
    want_err(
        &h,
        &mcp,
        "branch name with checkout",
        "create_task",
        json!({"workflow": "simple", "input": "x", "branch_name": "b", "checkout_branch": "main"}),
        "create task failed: ",
    );
}

#[test]
fn TestMCP_CreateTask_PassesFieldsThrough() {
    let h = H::new();
    let mcp = start(&h);
    ok(&h, &mcp, "create_track", json!({"name": "Alpha Track"}));
    let blocker = create_parked(&h, &mcp, json!({}));
    h.must_git(&["branch", "release"]);
    let id = create_parked(
        &h,
        &mcp,
        json!({
            "input": "the input",
            "title": "My Title",
            "slug": "my-slug",
            "priority": "urgent",
            "branch_name": "feat/{{task.id}}",
            "target_branch": "release",
            "worktree": true,
            "workdir": "sub",
            "blocked_by": [blocker],
            "track": "alpha-track",
            "images": ["/tmp/a.png"],
        }),
    );
    let task = h.task(id);
    for (key, want) in [
        ("title", "My Title"),
        ("slug", "my-slug"),
        ("priority", "urgent"),
        ("target_branch", "release"),
        ("workflow", "simple"),
        ("input", "the input"),
        ("workdir", "sub"),
    ] {
        if task[key] != want {
            errorf!(h, "{key} = {}, want {want:?}", task[key]);
        }
    }
    if task["blocked_by"] != json!([blocker]) {
        errorf!(h, "blocked_by = {}", task["blocked_by"]);
    }
    if task["track_id"].as_i64().unwrap_or(0) <= 0 {
        errorf!(h, "track_id = {}", task["track_id"]);
    }
}

#[test]
fn TestMCP_CreateTask_NotBeforeNormalisedToUTC() {
    let h = H::new();
    let mcp = start(&h);
    let id = create(
        &h,
        &mcp,
        json!({"not_before": " 2099-01-02T03:04:05+02:00 "}),
    );
    let task = ok(&h, &mcp, "get_task", json!({"task_id": id}));
    if task["task"]["not_before"] != "2099-01-02T01:04:05Z" {
        errorf!(h, "not_before = {}", task["task"]["not_before"]);
    }
}

#[test]
fn TestMCP_CreateTask_PastNotBeforeRunsOnNextPoll() {
    let h = H::new();
    let mcp = start(&h);
    let id = create(&h, &mcp, json!({"not_before": "2020-01-02T03:04:05Z"}));
    h.wait_status(id, "completed");
}

#[test]
fn TestMCP_CreateTask_BranchTemplateExpands() {
    let h = H::new();
    let mcp = start(&h);
    let id = create(
        &h,
        &mcp,
        json!({"branch_name": "feat/{{task.id}}", "wait_for_ready": true}),
    );
    let task = h.task(id);
    if task["branch"] != format!("feat/{id}") {
        errorf!(h, "branch = {}", task["branch"]);
    }
}

#[test]
fn TestMCP_CreateTask_WaitForReadyReturnsResolvedBranch() {
    let h = H::new();
    let mcp = start(&h);
    let task = ok(
        &h,
        &mcp,
        "create_task",
        json!({"workflow": "simple", "input": "x", "title": "ready", "wait_for_ready": true}),
    );
    if task["status"] == "init" || task["branch"].as_str().unwrap_or("").is_empty() {
        errorf!(h, "not ready: {task}");
    }
}

#[test]
fn TestMCP_CreateTask_TmuxDirectNeedsNoWorkflow() {
    let h = H::new();
    let mcp = start_with(
        &h,
        "",
        "  - name: w\n    steps:\n      - {name: a, agent: tm, prompt: x}\n",
    );
    let task = ok(
        &h,
        &mcp,
        "create_task",
        json!({"tmux_direct": true, "title": "direct", "input": "x"}),
    );
    if task["id"].as_i64().unwrap_or(0) <= 0 {
        errorf!(h, "no id: {task}");
    }
}

#[test]
fn TestMCP_CreateTask_ExplicitArgumentOverridesWorkflowPin() {
    let h = H::new();
    h.must_git(&["branch", "pinned"]);
    h.must_git(&["branch", "other"]);
    let mcp = start_with(
        &h,
        "",
        "  - name: w\n    target: pinned\n    steps:\n      - {name: a, prompt: x}\n",
    );
    let pinned = create_parked(&h, &mcp, json!({"workflow": "w"}));
    if h.task(pinned)["target_branch"] != "pinned" {
        errorf!(h, "pin not applied: {}", h.task(pinned));
    }
    let id = create_parked(&h, &mcp, json!({"workflow": "w", "target_branch": "other"}));
    if h.task(id)["target_branch"] != "other" {
        errorf!(h, "explicit lost: {}", h.task(id));
    }
}

const DYN_YAML: &str = "steps:\n  - {name: a, prompt: x}\n";
const DYN_WARN_YAML: &str =
    "steps:\n  - {name: plan, prompt: x}\n  - {name: b, prompt: '{{steps.pln.output}}'}\n";
const DYN_INVALID_YAML: &str = "steps:\n  - name: a\n    agent: stb\n    prompt: x\n  - name: b\n    bogus: 1\n    prompt: y\n";

fn task_count(h: &H, mcp: &Mcp) -> i64 {
    let listing = ok(
        h,
        mcp,
        "list_tasks",
        json!({"all_projects": true, "limit": 0}),
    );
    listing["count"].as_i64().unwrap_or(-1)
}

/// Checks a `warnings` entry produced by `DYN_WARN_YAML`.
fn check_typo_warning(h: &H, label: &str, result: &Value) {
    let Some(warnings) = result["warnings"].as_array() else {
        errorf!(h, "{label}: no warnings array: {result}");
        return;
    };
    let [w] = warnings.as_slice() else {
        errorf!(h, "{label}: warnings = {warnings:?}, want one");
        return;
    };
    if w["severity"] != "warning"
        || w["path"] != "steps[1].prompt"
        || w["line"] != 3
        || !w["message"]
            .as_str()
            .unwrap_or("")
            .contains("did you mean \"plan\"?")
    {
        errorf!(h, "{label}: warning = {w}");
    }
}

#[test]
fn TestMCP_CreateTask_WorkflowYAMLRunsInsteadOfNamedWorkflow() {
    let h = H::new();
    let mcp = start(&h);
    let task = ok(
        &h,
        &mcp,
        "create_task",
        json!({"workflow_yaml": DYN_YAML, "input": "x", "title": "dyn"}),
    );
    let Some(id) = task["id"].as_i64() else {
        fatalf!(h, "no id: {task}");
    };
    if task.get("warnings").is_some() {
        errorf!(h, "warnings key without warnings: {task}");
    }
    h.wait_status(id, "completed");
    if !h.stub_calls("step").iter().any(|c| c.step == "a") {
        errorf!(h, "the submitted step never ran");
    }
}

#[test]
fn TestMCP_CreateTask_WorkflowYAMLWarningsBesideTaskFields() {
    let h = H::new();
    let mcp = start(&h);
    let task = ok(
        &h,
        &mcp,
        "create_task",
        json!({"workflow_yaml": DYN_WARN_YAML, "input": "x", "title": "warned", "not_before": FAR_FUTURE}),
    );
    if task["id"].as_i64().unwrap_or(0) <= 0 || task["title"] != "warned" {
        errorf!(h, "task fields missing: {task}");
    }
    check_typo_warning(&h, "create_task", &task);
}

#[test]
fn TestMCP_CreateTask_WorkflowYAMLRejections() {
    let h = H::new();
    let mcp = start(&h);
    match mcp.call(
        "create_task",
        json!({"workflow_yaml": DYN_INVALID_YAML, "input": "x", "title": "bad"}),
    ) {
        Ok((text, true)) => {
            let want = "create task failed: workflow_yaml is invalid (2 error(s)):\nsteps[0].agent (line 3): ";
            if !text.starts_with(want) || !text.contains("\nsteps[1].bogus (line 6): ") {
                errorf!(h, "invalid yaml: text = {text:?}");
            }
        }
        Ok((text, false)) => errorf!(h, "invalid yaml accepted: {text}"),
        Err(e) => errorf!(h, "invalid yaml: protocol-level failure: {e}"),
    }
    want_err(
        &h,
        &mcp,
        "with workflow",
        "create_task",
        json!({"workflow": "simple", "workflow_yaml": DYN_YAML, "input": "x", "title": "t"}),
        "create task failed: workflow and workflow_yaml are mutually exclusive",
    );
    want_err(
        &h,
        &mcp,
        "with tmux_direct",
        "create_task",
        json!({"tmux_direct": true, "workflow_yaml": DYN_YAML, "input": "x", "title": "t"}),
        "create task failed: workflow_yaml and tmux_direct are mutually exclusive",
    );
    let count = task_count(&h, &mcp);
    if count != 0 {
        errorf!(h, "rejected calls created {count} task(s)");
    }
}

#[test]
fn TestMCP_WaitForTaskStatus_Validation() {
    let h = H::new();
    let mcp = start(&h);
    let unknown = "unknown status \"bogus\" (valid: pending, init, running, awaiting-approval, awaiting-children, tmux, finalizing, summarizing, summarizing_step, merge-blocked, resolving-conflicts, completed, failed, merge-failed)";
    for (label, args, want) in [
        (
            "empty",
            json!({"task_ids": []}),
            "task_ids is required and must be non-empty",
        ),
        (
            "zero",
            json!({"task_ids": [0]}),
            "task_ids must be positive integers (got 0)",
        ),
        (
            "negative",
            json!({"task_ids": [-3]}),
            "task_ids must be positive integers (got -3)",
        ),
        (
            "status",
            json!({"task_ids": [1], "statuses": ["bogus"]}),
            unknown,
        ),
        (
            "timeout zero",
            json!({"task_ids": [1], "timeout_seconds": 0}),
            "timeout_seconds must be between 1 and 3600",
        ),
        (
            "timeout high",
            json!({"task_ids": [1], "timeout_seconds": 3601}),
            "timeout_seconds must be between 1 and 3600",
        ),
    ] {
        want_err(&h, &mcp, label, "wait_for_task_status", args, want);
    }
    h.stop_daemon();
    want_err(
        &h,
        &mcp,
        "validated without daemon",
        "wait_for_task_status",
        json!({"task_ids": []}),
        "task_ids is required and must be non-empty",
    );
    want_err(
        &h,
        &mcp,
        "own connection",
        "wait_for_task_status",
        json!({"task_ids": [1], "timeout_seconds": 1}),
        "sakusen daemon not reachable: ",
    );
}

#[test]
fn TestMCP_WaitForTaskStatus_DefaultsMatchTerminalAndDedupes() {
    let h = H::new();
    let mcp = start(&h);
    let id = create(&h, &mcp, json!({}));
    let result = ok(
        &h,
        &mcp,
        "wait_for_task_status",
        json!({"task_ids": [id, id], "timeout_seconds": 30}),
    );
    if result["timed_out"] != false {
        errorf!(h, "timed_out: {result}");
    }
    if result["matched"].as_array().map(Vec::len) != Some(1)
        || result["tasks"].as_array().map(Vec::len) != Some(1)
    {
        errorf!(h, "duplicates not ignored: {result}");
    }
    if result["matched"][0]["status"] != "completed" {
        errorf!(h, "matched = {}", result["matched"]);
    }
}

#[test]
fn TestMCP_WaitForTaskStatus_TimeoutIsNormalResult() {
    let h = H::new();
    let mcp = start(&h);
    let first = create_parked(&h, &mcp, json!({}));
    let second = create_parked(&h, &mcp, json!({}));
    let result = ok(
        &h,
        &mcp,
        "wait_for_task_status",
        json!({"task_ids": [second, first], "statuses": [" completed ", "completed"], "timeout_seconds": 1}),
    );
    if result["timed_out"] != true || result["matched"].as_array().map(Vec::len) != Some(0) {
        errorf!(h, "timeout result: {result}");
    }
    if task_ids(&result) != vec![second, first] {
        errorf!(h, "tasks not in input order: {}", result["tasks"]);
    }
}

#[test]
fn TestMCP_WaitForTaskStatus_UnknownTaskFails() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "unknown id",
        "wait_for_task_status",
        json!({"task_ids": [999], "timeout_seconds": 5}),
        "wait failed: get task #999: ",
    );
}

#[test]
fn TestMCP_GetTask_RejectsInvalidID() {
    let h = H::new();
    let mcp = start(&h);
    for id in [0, -1] {
        want_err(
            &h,
            &mcp,
            "non-positive",
            "get_task",
            json!({"task_id": id}),
            "task_id must be a positive integer",
        );
    }
}

#[test]
fn TestMCP_GetTask_SectionsOnlyWhenRequested() {
    let h = H::new();
    let mcp = two_step(&h);
    h.respond("a", "output of a\n");
    let id = create(&h, &mcp, json!({"workflow": "two"}));
    h.wait_status(id, "completed");

    let bare = ok(&h, &mcp, "get_task", json!({"task_id": id}));
    if bare["task"]["id"] != id {
        errorf!(h, "task = {}", bare["task"]);
    }
    for key in ["steps", "step_outputs", "output"] {
        if bare.get(key).is_some() {
            errorf!(h, "{key} present unrequested: {bare}");
        }
    }
    let zero = ok(
        &h,
        &mcp,
        "get_task",
        json!({"task_id": id, "tail_output": 0}),
    );
    if zero.get("output").is_some() {
        errorf!(h, "tail_output 0 added output: {zero}");
    }

    let full = ok(
        &h,
        &mcp,
        "get_task",
        json!({"task_id": id, "include_steps": true, "include_step_outputs": true, "tail_output": 1}),
    );
    let names: Vec<_> = full["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| s["name"].clone())
        .collect();
    if names != vec![json!("a"), json!("b")] {
        errorf!(h, "steps = {}", full["steps"]);
    }
    let a = step_named(&h, &full["steps"], "a");
    if a["status"] != "completed" || a["agent"] != "stub" {
        errorf!(h, "step a = {a}");
    }
    if !full["step_outputs"]["a"]
        .as_str()
        .unwrap_or("")
        .contains("output of a")
    {
        errorf!(h, "step_outputs = {}", full["step_outputs"]);
    }
    let output = &full["output"];
    if output["lines"].as_array().map(Vec::len).unwrap_or(9) > 1 {
        errorf!(h, "tail 1 returned {output}");
    }
    if !output["total_lines"].is_number() {
        errorf!(h, "output = {output}");
    }
    if output["source"] != "task_log" && output["source"] != "agent_buffer" {
        errorf!(h, "source = {}", output["source"]);
    }
}

#[test]
fn TestMCP_GetTask_CarriesFanoutFields() {
    let h = H::new();
    hold(&h, "inventory");
    let mcp = start_with(
        &h,
        "",
        "  - name: parent\n    steps:\n      - {name: inventory, prompt: x}\n      - name: units\n        fanout: {from: inventory, workflow: child}\n  - name: child\n    steps:\n      - {name: child-work, prompt: \"{{task.input}}\"}\n",
    );
    let id = create(&h, &mcp, json!({"workflow": "parent"}));
    wait_step_running(&h, "inventory");
    ok(
        &h,
        &mcp,
        "publish_items",
        json!({"task_id": id, "step_name": "inventory", "items": [{"slug": "one", "input": "first", "title": "One"}]}),
    );
    release(&h, "inventory");

    let mut parent = Value::Null;
    h.eventually(Duration::from_secs(30), "fanout child", || {
        parent = ok(&h, &mcp, "get_task", json!({"task_id": id}));
        parent["task"]["fanout_children"]
            .as_array()
            .is_some_and(|c| !c.is_empty())
    });
    let child = &parent["task"]["fanout_children"][0];
    if child["step"] != "units" || child["slug"] != "one" || !child["task_id"].is_number() {
        errorf!(h, "fanout_children = {child}");
    }
    if !child["status"].is_string() || !child["attempts"].is_number() {
        errorf!(h, "fanout child status/attempts = {child}");
    }
    if parent["task"]["published_items"]["inventory"][0]["slug"] != "one" {
        errorf!(h, "published_items = {}", parent["task"]["published_items"]);
    }
    let child_id = child["task_id"].clone();
    let child_view = ok(&h, &mcp, "get_task", json!({"task_id": child_id}));
    let link = &child_view["task"]["fanout_parent"];
    if link["task_id"] != id || link["step"] != "units" || link["item"] != "one" {
        errorf!(h, "fanout_parent = {link}");
    }
}

#[test]
fn TestMCP_GetTask_UnknownTaskFails() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "unknown",
        "get_task",
        json!({"task_id": 999}),
        "get task failed: ",
    );
}

#[test]
fn TestMCP_GetTask_FinishedAgentOutputReportsTaskLog() {
    let h = H::new();
    let mcp = start(&h);
    let id = create(&h, &mcp, json!({}));
    h.wait_status(id, "completed");
    let view = ok(
        &h,
        &mcp,
        "get_task",
        json!({"task_id": id, "tail_output": 5}),
    );
    if view["output"]["source"] != "task_log" {
        errorf!(h, "source = {}, want task_log", view["output"]["source"]);
    }
}

#[test]
fn TestMCP_GetTask_EmptyOutputLinesIsArray() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_parked(&h, &mcp, json!({}));
    let view = ok(
        &h,
        &mcp,
        "get_task",
        json!({"task_id": id, "tail_output": 5}),
    );
    if view["output"]["lines"] != json!([]) {
        errorf!(h, "lines = {}, want []", view["output"]["lines"]);
    }
}

#[test]
fn TestMCP_ListTasks_ProjectScopeAndAllProjects() {
    let h = H::new();
    let mcp = start(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    let here = create_parked(&h, &mcp, json!({}));
    let there = create_parked(&h, &mcp, json!({"project_path": other.clone()}));

    let local = ok(&h, &mcp, "list_tasks", json!({}));
    if task_ids(&local) != vec![here] {
        errorf!(h, "project listing = {local}");
    }
    if local["project_path"] != h.project_dir.as_str() || !local["project_name"].is_string() {
        errorf!(h, "project fields = {local}");
    }

    let scoped = ok(&h, &mcp, "list_tasks", json!({"project_path": other}));
    if task_ids(&scoped) != vec![there] {
        errorf!(h, "explicit project = {scoped}");
    }

    let all = ok(
        &h,
        &mcp,
        "list_tasks",
        json!({"all_projects": true, "project_path": format!("{}/missing", h.root)}),
    );
    if task_ids(&all) != vec![there, here] {
        errorf!(h, "all projects = {all}");
    }
    if all.get("project_path").is_some() || all.get("project_name").is_some() {
        errorf!(h, "project fields on a global listing: {all}");
    }
}

#[test]
fn TestMCP_ListTasks_EmptyIsArrayNotNull() {
    let h = H::new();
    let mcp = start(&h);
    let listing = ok(&h, &mcp, "list_tasks", json!({}));
    if listing["tasks"] != json!([]) || listing["count"] != 0 || listing["total_matched"] != 0 {
        errorf!(h, "empty listing = {listing}");
    }
}

#[test]
fn TestMCP_ListTasks_StatusFilterIsExact() {
    let h = H::new();
    let mcp = start(&h);
    let done = create(&h, &mcp, json!({}));
    h.wait_status(done, "completed");
    let parked = create_parked(&h, &mcp, json!({}));
    let completed = ok(&h, &mcp, "list_tasks", json!({"status": "completed"}));
    if task_ids(&completed) != vec![done] {
        errorf!(h, "completed = {completed}");
    }
    let pending = ok(&h, &mcp, "list_tasks", json!({"status": "pending"}));
    if task_ids(&pending) != vec![parked] {
        errorf!(h, "pending = {pending}");
    }
    let untrimmed = ok(&h, &mcp, "list_tasks", json!({"status": " pending"}));
    if !task_ids(&untrimmed).is_empty() {
        errorf!(h, "status was trimmed: {untrimmed}");
    }
}

#[test]
fn TestMCP_ListTasks_TrackFilterAndSummaryFields() {
    let h = H::new();
    let mcp = start(&h);
    let track = ok(&h, &mcp, "create_track", json!({"name": "My Track"}));
    let on = create_parked(&h, &mcp, json!({"track": "my-track", "slug": "on-track"}));
    create_parked(&h, &mcp, json!({}));

    for filter in [json!(" MY-TRACK "), json!(track["id"].to_string())] {
        let listing = ok(&h, &mcp, "list_tasks", json!({"track": filter}));
        if task_ids(&listing) != vec![on] {
            errorf!(h, "track {filter}: {listing}");
        }
    }
    let listing = ok(&h, &mcp, "list_tasks", json!({"track": "my-track"}));
    let summary = &listing["tasks"][0];
    for key in [
        "id",
        "title",
        "status",
        "effective_status",
        "priority",
        "created_at",
        "slug",
        "track",
        "workflow",
        "not_before",
    ] {
        if summary.get(key).is_none() {
            errorf!(h, "summary lacks {key}: {summary}");
        }
    }
    if summary["track"] != "my-track" {
        errorf!(h, "track = {}", summary["track"]);
    }
    if summary.get("error_message").is_some() || summary.get("completed_at").is_some() {
        errorf!(h, "unset fields present: {summary}");
    }
}

#[test]
fn TestMCP_ListTasks_NewestFirstLimits() {
    let h = H::new();
    let mcp = start(&h);
    let mut ids = Vec::new();
    for _ in 0..51 {
        ids.push(create_parked(&h, &mcp, json!({})));
    }
    ids.reverse();
    let default_limit = ok(&h, &mcp, "list_tasks", json!({}));
    if task_ids(&default_limit) != ids[..50] {
        errorf!(h, "default limit = {:?}", task_ids(&default_limit));
    }
    if default_limit["count"] != 50 || default_limit["total_matched"] != 51 {
        errorf!(
            h,
            "counts = {} {}",
            default_limit["count"],
            default_limit["total_matched"]
        );
    }
    let unlimited = ok(&h, &mcp, "list_tasks", json!({"limit": 0}));
    if task_ids(&unlimited).len() != 51 {
        errorf!(h, "limit 0 = {}", unlimited["count"]);
    }
    let two = ok(&h, &mcp, "list_tasks", json!({"limit": 2}));
    if task_ids(&two) != ids[..2] || two["total_matched"] != 51 {
        errorf!(h, "limit 2 = {two}");
    }
    want_err(
        &h,
        &mcp,
        "negative",
        "list_tasks",
        json!({"limit": -1}),
        "limit must not be negative (pass 0 for no limit)",
    );
}

#[test]
fn TestMCP_ListWorkflows_ReportsPinsAndSteps() {
    let h = H::new();
    let mcp = start_with(
        &h,
        "",
        "  - name: pinned\n    description: pinned wf\n    input: fixed\n    branch: \"p/{{task.id}}\"\n    workdir: sub\n    agent: tm\n    steps:\n      - {name: a, description: first, agent: tm, prompt: x, advance: explicit}\n      - {name: b, agent: tm, prompt: y, human: true}\n  - name: looped\n    steps:\n      - name: l\n        prompt: x\n        loop: {goto: l, max_iterations: 2}\n  - name: plain\n    steps:\n      - {name: a, prompt: x}\n",
    );
    let listing = ok(&h, &mcp, "list_workflows", json!({}));
    if listing["project_path"] != h.project_dir.as_str() {
        errorf!(h, "project_path = {}", listing["project_path"]);
    }
    let pinned = workflow_named(&h, &listing, "pinned");
    for (key, want) in [
        ("description", json!("pinned wf")),
        ("input", json!("fixed")),
        ("branch", json!("p/{{task.id}}")),
        ("workdir", json!("sub")),
        ("agent", json!("tm")),
    ] {
        if pinned[key] != want {
            errorf!(h, "pinned.{key} = {}, want {want}", pinned[key]);
        }
    }
    if !pinned["fully_spec"].is_boolean() {
        errorf!(h, "fully_spec = {}", pinned["fully_spec"]);
    }
    let a = step_named(&h, &pinned["steps"], "a");
    if a["description"] != "first" || a["agent"] != "tm" || a["advance"] != "explicit" {
        errorf!(h, "step a = {a}");
    }
    let b = step_named(&h, &pinned["steps"], "b");
    if b["human"] != true || b["agent"] != "tm" || b["tmux"] != true {
        errorf!(h, "step b = {b}");
    }
    let plain = workflow_named(&h, &listing, "plain");
    if plain.get("input").is_some() {
        errorf!(h, "plain has input: {plain}");
    }
    let looped = workflow_named(&h, &listing, "looped");
    if step_named(&h, &looped["steps"], "l")["loop"].is_null() {
        errorf!(h, "loop not reported: {looped}");
    }
}

#[test]
fn TestMCP_ListWorkflows_ReportsParallelAndFanout() {
    let h = H::new();
    let yaml = config(
        &h,
        "",
        "  - name: par\n    steps:\n      - name: g\n        parallel:\n          require: any\n          branches:\n            - {name: x, prompt: p, agent: other}\n            - {name: y, prompt: q}\n  - name: fan\n    steps:\n      - {name: src, prompt: x}\n      - name: spread\n        fanout: {from: src, workflow: child, allow_empty: true, retries: 2}\n  - name: dag\n    steps:\n      - name: spread\n        fanout:\n          workflow: child\n          nodes:\n            - {name: one, input: i, workflow: child, needs: []}\n            - {name: two, input: j, workflow: child, needs: [one], retries: 1}\n  - name: child\n    steps:\n      - {name: c, prompt: x}\n",
    )
    .replace(
        "  tm:\n",
        &format!("  other:\n    mode: headless\n    command: \"{}\"\n  tm:\n", h.stub_path),
    );
    h.write_config(&yaml);
    h.start_daemon();
    let mcp = h.mcp();
    let listing = ok(&h, &mcp, "list_workflows", json!({}));

    let group = step_named(&h, &workflow_named(&h, &listing, "par")["steps"], "g");
    let parallel = &group["parallel"];
    if parallel["require"] != "any" {
        errorf!(h, "require = {}", parallel["require"]);
    }
    let branch_x = step_named(&h, &parallel["branches"], "x");
    if branch_x["agent"] != "other" {
        errorf!(h, "branch x = {branch_x}");
    }
    if step_named(&h, &parallel["branches"], "y")["agent"] != "stub" {
        errorf!(h, "branch y agent not resolved: {parallel}");
    }

    let fan = step_named(&h, &workflow_named(&h, &listing, "fan")["steps"], "spread");
    let fanout = &fan["fanout"];
    if fanout["from"] != "src" || fanout["workflow"] != "child" || fanout["retries"] != 2 {
        errorf!(h, "fanout = {fanout}");
    }
    if fanout["merge"] != "base" || fanout["allow_empty"] != true || fanout.get("nodes").is_some() {
        errorf!(h, "fanout = {fanout}");
    }

    let dag = step_named(&h, &workflow_named(&h, &listing, "dag")["steps"], "spread");
    if dag["fanout"].get("from").is_some() {
        errorf!(h, "dag has from: {}", dag["fanout"]);
    }
    let two = step_named(&h, &dag["fanout"]["nodes"], "two");
    if two["workflow"] != "child" || two["needs"] != json!(["one"]) || two["retries"] != 1 {
        errorf!(h, "node two = {two}");
    }
}

#[test]
fn TestMCP_ListWorkflows_ExplicitProjectPathAndDaemonFailure() {
    let h = H::new();
    let mcp = start(&h);
    let other = h.add_project(&simple_workflow_yaml(&h).replace("name: simple", "name: elsewhere"));
    let listing = ok(
        &h,
        &mcp,
        "list_workflows",
        json!({"project_path": other.clone()}),
    );
    if listing["project_path"] != other.as_str() {
        errorf!(h, "project_path = {}", listing["project_path"]);
    }
    workflow_named(&h, &listing, "elsewhere");
    h.stop_daemon();
    want_err(
        &h,
        &mcp,
        "daemon down",
        "list_workflows",
        json!({}),
        "list workflows failed: ",
    );
}

#[test]
fn TestMCP_ListWorkflows_OmitsStepMode() {
    let h = H::new();
    let mcp = start_with(
        &h,
        "",
        "  - name: w\n    steps:\n      - {name: a, prompt: x, mode: headless}\n",
    );
    let listing = ok(&h, &mcp, "list_workflows", json!({}));
    let step = step_named(&h, &workflow_named(&h, &listing, "w")["steps"], "a");
    if step.get("mode").is_some() {
        errorf!(h, "step reports mode: {step}");
    }
}

#[test]
fn TestMCP_RetryTask_RejectsInvalidID() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_parked(&h, &mcp, json!({}));
    for bad in [0, -1] {
        want_err(
            &h,
            &mcp,
            "non-positive",
            "retry_task",
            json!({"task_id": bad}),
            "task_id must be a positive integer",
        );
    }
    if h.task(id)["status"] != "pending" {
        errorf!(h, "task changed: {}", h.task(id));
    }
    want_err(
        &h,
        &mcp,
        "unknown",
        "retry_task",
        json!({"task_id": 999}),
        "retry task failed: ",
    );
}

#[test]
fn TestMCP_RetryTask_FromStepKeepsEarlierOutputs() {
    let h = H::new();
    let mcp = two_step(&h);
    h.respond("a", "kept a\n");
    let flag = format!("{}/failed-once", h.root);
    h.hook(
        "b",
        &format!("if [ ! -f '{flag}' ]; then : > '{flag}'; exit 1; fi"),
    );
    let id = create(&h, &mcp, json!({"workflow": "two"}));
    h.wait_status(id, "failed");

    let retried = ok(
        &h,
        &mcp,
        "retry_task",
        json!({"task_id": id, "step_name": " b "}),
    );
    if retried["id"] != id {
        errorf!(h, "retry result = {retried}");
    }
    h.wait_status(id, "completed");
    let a_runs = h
        .stub_calls("step")
        .iter()
        .filter(|c| c.step == "a")
        .count();
    if a_runs != 1 {
        errorf!(h, "step a ran {a_runs} times, want 1");
    }
    if !h.step_output(id, "a").contains("kept a") {
        errorf!(h, "earlier output lost: {:?}", h.step_output(id, "a"));
    }
}

#[test]
fn TestMCP_RetryTask_BlankStepRestartsFromBeginning() {
    let h = H::new();
    let mcp = two_step(&h);
    let flag = format!("{}/failed-once", h.root);
    h.hook(
        "b",
        &format!("if [ ! -f '{flag}' ]; then : > '{flag}'; exit 1; fi"),
    );
    let id = create(&h, &mcp, json!({"workflow": "two"}));
    h.wait_status(id, "failed");

    ok(
        &h,
        &mcp,
        "retry_task",
        json!({"task_id": id, "step_name": "   "}),
    );
    h.wait_status(id, "completed");
    let a_runs = h
        .stub_calls("step")
        .iter()
        .filter(|c| c.step == "a")
        .count();
    if a_runs != 2 {
        errorf!(h, "step a ran {a_runs} times, want 2");
    }
}

#[test]
fn TestMCP_RetryTask_RejectsParallelBranchName() {
    let h = H::new();
    h.hook(
        "x",
        &format!(
            "n=0; while [ ! -f '{root}/release-x' ] && [ \"$n\" -lt 1200 ]; do sleep 0.05; n=$((n+1)); done; exit 1",
            root = h.root
        ),
    );
    let mcp = start_with(
        &h,
        NO_RETRY,
        "  - name: par\n    steps:\n      - {name: a, prompt: first}\n      - name: g\n        parallel:\n          branches:\n            - {name: x, prompt: p}\n            - {name: y, prompt: q}\n",
    );
    let id = create(&h, &mcp, json!({"workflow": "par"}));
    h.eventually(Duration::from_secs(30), "branch y completed", || {
        let steps = ok(
            &h,
            &mcp,
            "get_task",
            json!({"task_id": id, "include_steps": true}),
        );
        steps["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| s["name"] == "y" && s["status"] == "completed")
    });
    release(&h, "x");
    h.wait_status(id, "failed");
    want_err(
        &h,
        &mcp,
        "branch name",
        "retry_task",
        json!({"task_id": id, "step_name": "x"}),
        "retry task failed: ",
    );
    let y_runs = |h: &H| {
        h.stub_calls("step")
            .iter()
            .filter(|c| c.step == "y")
            .count()
    };
    let before = y_runs(&h);
    ok(
        &h,
        &mcp,
        "retry_task",
        json!({"task_id": id, "step_name": "g"}),
    );
    h.wait_status(id, "failed");
    if y_runs(&h) != before {
        errorf!(h, "completed branch y re-ran");
    }
}

#[test]
fn TestMCP_RetryTask_ResumeTargetsStoppedAtStep() {
    let h = H::new();
    let mcp = two_step(&h);
    h.respond("a", "kept a\n");
    let flag = format!("{}/failed-once", h.root);
    h.hook(
        "b",
        &format!("if [ ! -f '{flag}' ]; then : > '{flag}'; exit 1; fi"),
    );
    let id = create(&h, &mcp, json!({"workflow": "two"}));
    h.wait_status(id, "failed");

    want_err(
        &h,
        &mcp,
        "earlier step",
        "retry_task",
        json!({"task_id": id, "step_name": "a", "resume": true}),
        "retry task failed: resume retry must target the step the task stopped at (\"b\"), got \"a\"",
    );
    if h.task(id)["status"] != "failed" {
        errorf!(h, "a rejected resume changed the task: {}", h.task(id));
    }

    let retried = ok(
        &h,
        &mcp,
        "retry_task",
        json!({"task_id": id, "step_name": " b ", "resume": true}),
    );
    if retried["id"] != id {
        errorf!(h, "retry result = {retried}");
    }
    h.wait_status(id, "completed");
    let a_runs = h
        .stub_calls("step")
        .iter()
        .filter(|c| c.step == "a")
        .count();
    if a_runs != 1 {
        errorf!(h, "step a ran {a_runs} times, want 1");
    }
    if !h.step_output(id, "a").contains("kept a") {
        errorf!(h, "earlier output lost: {:?}", h.step_output(id, "a"));
    }
}

#[test]
fn TestMCP_RetryTask_ResumeRejectsParallelGroup() {
    let h = H::new();
    h.hook("x", "exit 1");
    let mcp = start_with(
        &h,
        NO_RETRY,
        "  - name: par\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: x, prompt: p}\n            - {name: y, prompt: q}\n",
    );
    let grouped = create(&h, &mcp, json!({"workflow": "par"}));
    h.wait_status(grouped, "failed");
    want_err(
        &h,
        &mcp,
        "parallel group",
        "retry_task",
        json!({"task_id": grouped, "resume": true}),
        "retry task failed: step \"g\" is a parallel group; resume is not supported for groups",
    );
    if h.task(grouped)["status"] != "failed" {
        errorf!(h, "a rejected resume changed the task: {}", h.task(grouped));
    }
}

#[test]
fn TestMCP_RetryMerge_ValidatesStatus() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "zero",
        "retry_merge",
        json!({"task_id": 0}),
        "task_id must be a positive integer",
    );
    let id = create(&h, &mcp, json!({}));
    h.wait_status(id, "completed");
    want_err(
        &h,
        &mcp,
        "wrong status",
        "retry_merge",
        json!({"task_id": id}),
        "retry merge failed: task is not merge-failed (status: completed); only merge-failed tasks can retry their merge",
    );
}

#[test]
fn TestMCP_RetryMerge_RerunsOnlyFinalization() {
    let h = H::new();
    let gate = format!("{}/verify-ok", h.root);
    h.hook("implementing", "echo x > change.txt");
    h.respond("implementing", "ctx\n");
    let yaml = simple_workflow_yaml(&h).replace(
        "  base_branch: main\n",
        &format!("  base_branch: main\n  verify_command: \"test -f {gate}\"\n"),
    );
    h.write_config(&yaml);
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({}));
    h.wait_status(id, "merge-failed");
    h.write_file(&gate, "");

    let task = ok(&h, &mcp, "retry_merge", json!({"task_id": id}));
    if task["id"] != id {
        errorf!(h, "retry_merge result = {task}");
    }
    h.wait_status(id, "completed");
    h.assert_merged(id);
    let runs = h.stub_calls("step").len();
    if runs != 1 {
        errorf!(h, "agent ran {runs} times during merge retry");
    }
    if !h.step_output(id, "implementing").contains("ctx") {
        errorf!(
            h,
            "output changed: {:?}",
            h.step_output(id, "implementing")
        );
    }
}

#[test]
fn TestMCP_AdvanceTask_Validation() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "zero",
        "advance_task",
        json!({"task_id": 0}),
        "task_id must be a positive integer",
    );
    let id = create_parked(&h, &mcp, json!({}));
    want_err(
        &h,
        &mcp,
        "not tmux",
        "advance_task",
        json!({"task_id": id}),
        "advance task failed: task is not in tmux state (status: pending)",
    );
}

fn tmux_explicit_workflows() -> &'static str {
    "  - name: w\n    steps:\n      - {name: a, agent: tm, prompt: x, advance: explicit}\n      - {name: b, agent: tm, prompt: y, advance: explicit}\n"
}

#[test]
fn TestMCP_AdvanceTask_MovesThroughSteps() {
    let h = H::new();
    h.hook("a", "exec sleep 120");
    h.hook("b", "exec sleep 120");
    let mcp = start_with(&h, "", tmux_explicit_workflows());
    let id = create(&h, &mcp, json!({"workflow": "w"}));
    h.wait_status(id, "tmux");
    let text = ok_text(&h, &mcp, "advance_task", json!({"task_id": id}));
    if text != format!("task #{id} advancing to next step") {
        errorf!(h, "first advance = {text:?}");
    }
    h.eventually(Duration::from_secs(30), "step b started", || {
        h.stub_calls("step").iter().any(|c| c.step == "b")
    });
    h.wait_status(id, "tmux");
    let text = ok_text(&h, &mcp, "advance_task", json!({"task_id": id}));
    let finalizing = format!("task #{id} finalizing");
    let fast_tracked = format!("task #{id} fast-tracked to completed (no changes)");
    if text != finalizing && text != fast_tracked {
        errorf!(h, "last advance = {text:?}");
    }
    h.wait_status(id, "completed");
}

#[test]
fn TestMCP_AdvanceTask_NoChangesFastTracks() {
    let h = H::new();
    h.hook("a", "exec sleep 120");
    h.write_config(&config(
        &h,
        "",
        "  - name: w\n    steps:\n      - {name: a, agent: tm, prompt: x, advance: explicit}\n",
    ));
    h.write_file(".sakusen-output.log", "noise\n");
    h.must_git(&["add", ".sakusen-output.log"]);
    h.must_git(&["commit", "-m", "noise"]);
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({"workflow": "w"}));
    h.wait_status(id, "tmux");
    let text = ok_text(&h, &mcp, "advance_task", json!({"task_id": id}));
    if text != format!("task #{id} fast-tracked to completed (no changes)") {
        errorf!(h, "advance = {text:?}");
    }
    h.wait_status(id, "completed");
}

#[test]
fn TestMCP_AdvanceTask_LastStepWithChangesFinalizes() {
    let h = H::new();
    h.hook("a", "echo a > a.txt\nexec sleep 120");
    let mcp = start_with(
        &h,
        "",
        "  - name: w\n    steps:\n      - {name: a, agent: tm, prompt: x, advance: explicit}\n",
    );
    let id = create(&h, &mcp, json!({"workflow": "w", "wait_for_ready": true}));
    h.wait_status(id, "tmux");
    let task = h.task(id);
    let worktree = task["worktree_path"].as_str().unwrap_or("").to_string();
    h.eventually(Duration::from_secs(15), "agent change on disk", || {
        std::fs::metadata(format!("{worktree}/a.txt")).is_ok()
    });
    let text = ok_text(&h, &mcp, "advance_task", json!({"task_id": id}));
    if text != format!("task #{id} finalizing") {
        errorf!(h, "advance = {text:?}");
    }
    h.wait_status(id, "completed");
    h.assert_merged(id);
}

#[test]
fn TestMCP_StopTask_Validation() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "zero",
        "stop_task",
        json!({"task_id": 0}),
        "task_id must be a positive integer",
    );
    let id = create_parked(&h, &mcp, json!({}));
    want_err(
        &h,
        &mcp,
        "no agent",
        "stop_task",
        json!({"task_id": id}),
        "stop task failed: failed to stop task: agent not found",
    );
}

#[test]
fn TestMCP_StopTask_FailsRunButKeepsWorktree() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({}));
    wait_step_running(&h, "implementing");

    let task = ok(&h, &mcp, "stop_task", json!({"task_id": id}));
    if task["id"] != id {
        errorf!(h, "stop result = {task}");
    }
    h.wait_status(id, "failed");
    let after = h.task(id);
    let worktree = after["worktree_path"].as_str().unwrap_or("");
    if worktree.is_empty() || std::fs::metadata(worktree).is_err() {
        errorf!(h, "worktree gone: {after}");
    }
    let branch = after["branch"].as_str().unwrap_or("");
    let check = h.git(&["rev-parse", "--verify", &format!("refs/heads/{branch}")]);
    if branch.is_empty() || check.code != 0 {
        errorf!(h, "branch gone: {after}");
    }
    release(&h, "implementing");
}

#[test]
fn TestMCP_ContinueTask_Validation() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    want_err(
        &h,
        &mcp,
        "zero",
        "continue_task",
        json!({"task_id": 0, "workflow": "simple"}),
        "task_id must be a positive integer",
    );
    want_err(
        &h,
        &mcp,
        "blank workflow",
        "continue_task",
        json!({"task_id": 1, "workflow": "   "}),
        "workflow is required — call list_workflows to see available workflows",
    );
    let id = create(&h, &mcp, json!({}));
    wait_step_running(&h, "implementing");
    want_err(
        &h,
        &mcp,
        "not terminal",
        "continue_task",
        json!({"task_id": id, "workflow": " simple "}),
        "continue task failed: task is not terminal (status: running); only completed, failed or merge-failed tasks can be continued this way",
    );
    release(&h, "implementing");
}

#[test]
fn TestMCP_ContinueTask_ResetsAndReplacesInput() {
    let h = H::new();
    let mcp = start(&h);
    h.respond("implementing", "first\n");
    let id = create(&h, &mcp, json!({"input": "original"}));
    h.wait_status(id, "completed");
    let branch = h.task(id)["branch"].clone();

    let task = ok(
        &h,
        &mcp,
        "continue_task",
        json!({"task_id": id, "workflow": " simple ", "prompt": "new input"}),
    );
    if task["id"] != id {
        errorf!(h, "continue result = {task}");
    }
    h.wait_status(id, "completed");
    let after = h.task(id);
    if after["input"] != "new input" || after["branch"] != branch {
        errorf!(
            h,
            "after continue: input={} branch={} (was {branch})",
            after["input"],
            after["branch"]
        );
    }

    ok(
        &h,
        &mcp,
        "continue_task",
        json!({"task_id": id, "workflow": "simple"}),
    );
    h.wait_status(id, "completed");
    if h.task(id)["input"] != "new input" {
        errorf!(h, "input not kept: {}", h.task(id));
    }
    if h.stub_calls("step").len() != 3 {
        errorf!(h, "step runs = {}", h.stub_calls("step").len());
    }
}

#[test]
fn TestMCP_ContinueTask_NeverPassesApprovalGate() {
    let h = H::new();
    let mcp = start_with(
        &h,
        "",
        "  - name: gated\n    steps:\n      - {name: a, prompt: x, human: true}\n      - {name: b, prompt: y}\n",
    );
    let id = create(&h, &mcp, json!({"workflow": "gated"}));
    h.wait_status(id, "awaiting-approval");
    want_err(
        &h,
        &mcp,
        "gate",
        "continue_task",
        json!({"task_id": id, "workflow": "gated"}),
        "continue task failed: task is not terminal (status: awaiting-approval)",
    );
    if h.task(id)["status"] != "awaiting-approval" {
        errorf!(h, "gate passed: {}", h.task(id));
    }
}

#[test]
fn TestMCP_UpdateTask_Validation() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_parked(&h, &mcp, json!({"title": "keep"}));
    for (label, args, want) in [
        ("zero", json!({"task_id": 0, "title": "x"}), "task_id must be a positive integer".to_string()),
        ("nothing", json!({"task_id": id}), "at least one of workflow_yaml, input, title, priority, track, not_before, clear_not_before, step_context, add_blocked_by or remove_blocked_by must be supplied".to_string()),
        ("empty step_context", json!({"task_id": id, "step_context": {}}), "at least one of workflow_yaml, input, title, priority, track, not_before, clear_not_before, step_context, add_blocked_by or remove_blocked_by must be supplied".to_string()),
        ("exclusive", json!({"task_id": id, "not_before": FAR_FUTURE, "clear_not_before": true}), "not_before and clear_not_before are mutually exclusive".to_string()),
        ("bad time", json!({"task_id": id, "not_before": "soon"}), "invalid not-before time \"soon\"".to_string()),
        ("blank workflow_yaml", json!({"task_id": id, "workflow_yaml": " \n", "title": "changed"}), "workflow_yaml must not be empty".to_string()),
        ("blank input", json!({"task_id": id, "input": "  "}), "input must not be empty".to_string()),
        ("blank title", json!({"task_id": id, "title": "\t"}), "title must not be empty".to_string()),
        ("blank track", json!({"task_id": id, "track": " "}), "track must not be empty".to_string()),
        ("bad priority", json!({"task_id": id, "priority": "Urgent"}), "invalid priority \"Urgent\": must be low, medium, high, or urgent".to_string()),
        ("bad dep", json!({"task_id": id, "add_blocked_by": [0]}), "dependency task IDs must be positive integers, got 0".to_string()),
        ("bad removal", json!({"task_id": id, "remove_blocked_by": [-2]}), "dependency task IDs must be positive integers, got -2".to_string()),
        ("self dep", json!({"task_id": id, "title": "changed", "add_blocked_by": [id]}), format!("task #{id} cannot depend on itself")),
    ] {
        want_err(&h, &mcp, label, "update_task", args, &want);
    }
    if h.task(id)["title"] != "keep" {
        errorf!(h, "a rejected call changed the task: {}", h.task(id));
    }
}

#[test]
fn TestMCP_UpdateTask_AppliesFields() {
    let h = H::new();
    let mcp = start(&h);
    ok(&h, &mcp, "create_track", json!({"name": "T"}));
    let blocker = create_parked(&h, &mcp, json!({}));
    let id = create_parked(&h, &mcp, json!({"title": "old", "input": "old input"}));

    let task = ok(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "input": "new input", "title": "new", "priority": "high",
               "track": "t", "not_before": "2099-06-01T00:00:00+01:00", "add_blocked_by": [blocker]}),
    );
    if task["title"] != "new" || task["priority"] != "high" || task["input"] != "new input" {
        errorf!(h, "result = {task}");
    }
    let after = h.task(id);
    if after["blocked_by"] != json!([blocker]) || after["track_id"].as_i64().unwrap_or(0) <= 0 {
        errorf!(h, "after = {after}");
    }
    let view = ok(&h, &mcp, "get_task", json!({"task_id": id}));
    if view["task"]["not_before"] != "2099-05-31T23:00:00Z" {
        errorf!(h, "not_before = {}", view["task"]["not_before"]);
    }

    let detached = ok(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "track": "none", "clear_not_before": true, "remove_blocked_by": [blocker], "add_blocked_by": [blocker]}),
    );
    if detached["id"] != id {
        errorf!(h, "result = {detached}");
    }
    let after = h.task(id);
    if after["track_id"].as_i64().unwrap_or(0) != 0 {
        errorf!(h, "track not detached: {after}");
    }
    if after["blocked_by"] != json!([blocker]) {
        errorf!(h, "id in both lists must end up a blocker: {after}");
    }
    let view = ok(&h, &mcp, "get_task", json!({"task_id": id}));
    if view["task"].get("not_before").is_some() {
        errorf!(h, "not_before not cleared: {}", view["task"]);
    }
}

#[test]
fn TestMCP_UpdateTask_ReportsPartialApplication() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_parked(&h, &mcp, json!({"title": "old"}));
    want_err(
        &h,
        &mcp,
        "partial",
        "update_task",
        json!({"task_id": id, "title": "landed", "track": "no-such-track"}),
        "(earlier changes in this call were already applied)",
    );
    if h.task(id)["title"] != "landed" {
        errorf!(h, "earlier change missing: {}", h.task(id));
    }

    let (text, is_err) = mcp.must_call("update_task", json!({"task_id": 999, "input": "x"}));
    if !is_err || !text.contains("failed to update input: ") || text.contains("already applied") {
        errorf!(h, "first-change failure: isErr={is_err} text={text:?}");
    }
}

#[test]
fn TestMCP_UpdateTask_NotBeforeOnlyWhilePending() {
    let h = H::new();
    let mcp = start(&h);
    let id = create(&h, &mcp, json!({}));
    h.wait_status(id, "completed");
    want_err(
        &h,
        &mcp,
        "completed",
        "update_task",
        json!({"task_id": id, "not_before": FAR_FUTURE}),
        "failed to update not_before: ",
    );
}

#[test]
fn TestMCP_UpdateTask_InputReferencesAddBlockers() {
    let h = H::new();
    let mcp = start(&h);
    let first = create_parked(&h, &mcp, json!({}));
    let second = create_parked(&h, &mcp, json!({}));
    ok(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": second, "input": format!("use {{{{tasks.{first}.summary}}}}")}),
    );
    if h.task(second)["blocked_by"] != json!([first]) {
        errorf!(h, "auto blocker missing: {}", h.task(second));
    }
}

#[test]
fn TestMCP_UpdateTask_RemovingLastBlockerRunsTask() {
    let h = H::new();
    let mcp = start(&h);
    let blocker = create_parked(&h, &mcp, json!({}));
    let id = create(&h, &mcp, json!({"blocked_by": [blocker]}));
    // A new task starts in `init` until its title is refined.
    h.wait_status(id, "pending");
    h.consistently(Duration::from_millis(500), "stays blocked", || {
        h.task(id)["status"] == "pending"
    });
    ok(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "remove_blocked_by": [blocker]}),
    );
    h.wait_status(id, "completed");
}

fn create_dynamic_parked(h: &H, mcp: &Mcp, title: &str) -> i64 {
    let task = ok(
        h,
        mcp,
        "create_task",
        json!({"workflow_yaml": DYN_YAML, "input": "x", "title": title, "not_before": FAR_FUTURE}),
    );
    let Some(id) = task["id"].as_i64() else {
        fatalf!(h, "no id: {task}");
    };
    h.wait_status(id, "pending");
    id
}

#[test]
fn TestMCP_UpdateTask_WorkflowYAMLAppliedFirstWithWarnings() {
    let h = H::new();
    let mcp = start(&h);
    let id = create_dynamic_parked(&h, &mcp, "old");
    let task = ok(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "workflow_yaml": DYN_WARN_YAML, "title": "new"}),
    );
    if task["id"] != id || task["title"] != "new" {
        errorf!(h, "result = {task}");
    }
    check_typo_warning(&h, "update_task", &task);

    let plain = ok(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "workflow_yaml": DYN_YAML}),
    );
    if plain["id"] != id || plain.get("warnings").is_some() {
        errorf!(h, "result without warnings = {plain}");
    }
}

#[test]
fn TestMCP_UpdateTask_WorkflowYAMLRejections() {
    let h = H::new();
    let mcp = start(&h);
    let dynamic = create_dynamic_parked(&h, &mcp, "keep");
    match mcp.call(
        "update_task",
        json!({"task_id": dynamic, "workflow_yaml": DYN_INVALID_YAML, "title": "changed"}),
    ) {
        Ok((text, true)) => {
            if !text.starts_with(
                "failed to update workflow_yaml: workflow_yaml is invalid (2 error(s)):\n",
            ) || text.contains("already applied")
            {
                errorf!(h, "invalid yaml: text = {text:?}");
            }
        }
        Ok((text, false)) => errorf!(h, "invalid yaml accepted: {text}"),
        Err(e) => errorf!(h, "invalid yaml: protocol-level failure: {e}"),
    }
    if h.task(dynamic)["title"] != "keep" {
        errorf!(
            h,
            "a rejected definition let later changes apply: {}",
            h.task(dynamic)
        );
    }

    let named = create_parked(&h, &mcp, json!({"title": "keep"}));
    want_err(
        &h,
        &mcp,
        "named workflow",
        "update_task",
        json!({"task_id": named, "workflow_yaml": DYN_YAML}),
        &format!(
            "failed to update workflow_yaml: task #{named} runs the named workflow \"simple\" and cannot be converted to a dynamic workflow"
        ),
    );
}

#[test]
fn TestMCP_UpdateStepOutput_Validation() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({}));
    wait_step_running(&h, "implementing");
    want_err(
        &h,
        &mcp,
        "mode after identity",
        "update_step_output",
        json!({"output": "x", "mode": "merge"}),
        "task_id is required",
    );
    want_err(
        &h,
        &mcp,
        "bad mode",
        "update_step_output",
        json!({"task_id": id, "step_name": "implementing", "output": "x", "mode": "merge"}),
        "invalid mode \"merge\": must be \"replace\" or \"append\"",
    );
    want_err(
        &h,
        &mcp,
        "not active",
        "update_step_output",
        json!({"task_id": id, "step_name": "other", "output": "x"}),
        "update step output failed: step \"other\" is not the active step (current: \"implementing\")",
    );
    let parked = create_parked(&h, &mcp, json!({}));
    want_err(
        &h,
        &mcp,
        "no active step",
        "update_step_output",
        json!({"task_id": parked, "step_name": "implementing", "output": "x"}),
        &format!("update step output failed: task #{parked} has no active step"),
    );
    release(&h, "implementing");
}

#[test]
fn TestMCP_UpdateStepOutput_AppendJoinsWithNewline() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({}));
    wait_step_running(&h, "implementing");
    let target = json!({"task_id": id, "step_name": "implementing"});
    let with = |extra: Value| {
        let mut args = target.clone();
        for (key, value) in extra.as_object().into_iter().flatten() {
            args[key] = value.clone();
        }
        args
    };
    ok_text(
        &h,
        &mcp,
        "update_step_output",
        with(json!({"output": "one"})),
    );
    ok_text(
        &h,
        &mcp,
        "update_step_output",
        with(json!({"output": "two", "mode": " APPEND "})),
    );
    release(&h, "implementing");
    h.wait_status(id, "completed");
    let output = h.step_output(id, "implementing");
    if output.trim() != "one\ntwo" {
        errorf!(h, "append = {output:?}");
    }
}

#[test]
fn TestMCP_UpdateStepOutput_EmptyReplaceClears() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.respond("implementing", "agent result\n");
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({}));
    wait_step_running(&h, "implementing");
    let args =
        |output: &str| json!({"task_id": id, "step_name": "implementing", "output": output});
    ok_text(&h, &mcp, "update_step_output", args("old"));
    let text = ok_text(&h, &mcp, "update_step_output", args(""));
    if text != "ok" {
        errorf!(h, "result = {text:?}");
    }
    release(&h, "implementing");
    h.wait_status(id, "completed");
    let output = h.step_output(id, "implementing");
    if output.contains("old") {
        errorf!(h, "cleared value survived: {output:?}");
    }
}

#[test]
fn TestMCP_UpdateStepOutput_ReplacesSummarizerCapture() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.respond("implementing", "agent result\n");
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    let id = create(&h, &mcp, json!({}));
    wait_step_running(&h, "implementing");
    ok_text(
        &h,
        &mcp,
        "update_step_output",
        json!({"task_id": id, "step_name": "implementing", "output": "published"}),
    );
    release(&h, "implementing");
    h.wait_status(id, "completed");
    let output = h.step_output(id, "implementing");
    if !output.contains("published") || output.contains("agent result") {
        errorf!(h, "output = {output:?}");
    }
}

#[test]
fn TestMCP_UpdateStepOutput_ParallelGroupRejected() {
    let h = H::new();
    hold(&h, "x");
    let mcp = start_with(
        &h,
        "",
        "  - name: par\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: x, prompt: p}\n            - {name: y, prompt: q}\n",
    );
    let id = create(&h, &mcp, json!({"workflow": "par"}));
    wait_step_running(&h, "x");
    want_err(
        &h,
        &mcp,
        "group",
        "update_step_output",
        json!({"task_id": id, "step_name": "g", "output": "x"}),
        "update step output failed: \"g\" is a parallel group; branches publish their own output",
    );
    ok_text(
        &h,
        &mcp,
        "update_step_output",
        json!({"task_id": id, "step_name": "x", "output": "branch ctx"}),
    );
    release(&h, "x");
    h.wait_status(id, "completed");
    let output = h.step_output(id, "x");
    if output.trim() != "branch ctx" {
        errorf!(h, "branch output = {output:?}");
    }
}

fn fanout_source_workflows() -> &'static str {
    "  - name: parent\n    steps:\n      - {name: first, prompt: x}\n      - {name: inventory, prompt: x}\n      - name: units\n        fanout: {from: inventory, workflow: child, allow_empty: true}\n  - name: child\n    steps:\n      - {name: child-work, prompt: x}\n  - name: nofan\n    steps:\n      - {name: solo, prompt: x}\n"
}

#[test]
fn TestMCP_PublishItems_RoundTripAndReplace() {
    let h = H::new();
    hold(&h, "inventory");
    let mcp = start_with(&h, "", fanout_source_workflows());
    let id = create(&h, &mcp, json!({"workflow": "parent"}));
    wait_step_running(&h, "inventory");

    let result = ok(
        &h,
        &mcp,
        "publish_items",
        json!({"task_id": id, "step_name": "inventory", "items": [
            {"input": "first"},
            {"slug": "second", "input": "two", "title": "Two", "needs": ["item-1", "item-1"]},
        ]}),
    );
    if result["count"] != 2 || result["items"][0]["slug"] != "item-1" {
        errorf!(h, "result = {result}");
    }
    if result["items"][1]["title"] != "Two" || result["items"][1]["needs"] != json!(["item-1"]) {
        errorf!(h, "item 2 = {}", result["items"][1]);
    }
    if result["items"][0].get("title").is_some() || result["items"][0].get("needs").is_some() {
        errorf!(h, "unset fields present: {}", result["items"][0]);
    }

    ok(
        &h,
        &mcp,
        "publish_items",
        json!({"task_id": id, "step_name": "inventory", "items": [{"slug": "only", "input": "x"}]}),
    );
    let view = ok(&h, &mcp, "get_task", json!({"task_id": id}));
    let published = &view["task"]["published_items"]["inventory"];
    if published.as_array().map(Vec::len) != Some(1) || published[0]["slug"] != "only" {
        errorf!(h, "published_items = {published}");
    }
    release(&h, "inventory");
}

#[test]
fn TestMCP_PublishItems_DaemonValidation() {
    let h = H::new();
    hold(&h, "inventory");
    let mcp = start_with(&h, "", fanout_source_workflows());
    let id = create(&h, &mcp, json!({"workflow": "parent"}));
    wait_step_running(&h, "inventory");

    let long = "s".repeat(65);
    let shape = "item 1: invalid slug";
    for (label, items, want) in [
        (
            "empty",
            json!([]),
            "publish items failed: publish_items: items list is empty".to_string(),
        ),
        (
            "blank input",
            json!([{"input": "   "}]),
            "publish items failed: item 1: input is empty".to_string(),
        ),
        (
            "bad slug",
            json!([{"slug": "-bad", "input": "x"}]),
            format!(
                "publish items failed: {shape} \"-bad\" (letters, digits, '.', '_', '-'; must start with a letter or digit; max 64 chars)"
            ),
        ),
        (
            "long slug",
            json!([{"slug": long, "input": "x"}]),
            format!("publish items failed: {shape}"),
        ),
        (
            "duplicate",
            json!([{"slug": "a", "input": "x"}, {"slug": "a", "input": "y"}]),
            "publish items failed: item 2: duplicate slug \"a\" (also item 1)".to_string(),
        ),
        (
            "self need",
            json!([{"slug": "a", "input": "x", "needs": ["a"]}]),
            "publish items failed: item \"a\" needs itself".to_string(),
        ),
        (
            "unknown need",
            json!([{"slug": "a", "input": "x", "needs": ["b"]}]),
            "publish items failed: item \"a\" needs unknown item \"b\"".to_string(),
        ),
        (
            "cycle",
            json!([{"slug": "a", "input": "x", "needs": ["b"]}, {"slug": "b", "input": "y", "needs": ["a"]}]),
            "publish items failed: cycle: a -> b -> a".to_string(),
        ),
    ] {
        want_err(
            &h,
            &mcp,
            label,
            "publish_items",
            json!({"task_id": id, "step_name": "inventory", "items": items}),
            &want,
        );
    }
    let item = json!([{"input": "x"}]);
    want_err(
        &h,
        &mcp,
        "not started",
        "publish_items",
        json!({"task_id": id, "step_name": "units", "items": item}),
        "publish items failed: ",
    );
    release(&h, "inventory");
}

#[test]
fn TestMCP_PublishItems_StepMustBeRunningFanoutSource() {
    let h = H::new();
    hold(&h, "first");
    hold(&h, "solo");
    let mcp = start_with(&h, "", fanout_source_workflows());
    let id = create(&h, &mcp, json!({"workflow": "parent"}));
    wait_step_running(&h, "first");
    let item = json!([{"input": "x"}]);
    want_err(
        &h,
        &mcp,
        "not started",
        "publish_items",
        json!({"task_id": id, "step_name": "inventory", "items": item}),
        "publish items failed: step \"inventory\" is not running (not started)",
    );
    release(&h, "first");
    h.wait_status(id, "completed");
    want_err(
        &h,
        &mcp,
        "finished",
        "publish_items",
        json!({"task_id": id, "step_name": "inventory", "items": item}),
        "publish items failed: step \"inventory\" is not running (status: completed)",
    );

    let other = create(&h, &mcp, json!({"workflow": "nofan"}));
    wait_step_running(&h, "solo");
    want_err(
        &h,
        &mcp,
        "not a source",
        "publish_items",
        json!({"task_id": other, "step_name": "solo", "items": item}),
        "publish items failed: step \"solo\" in workflow \"nofan\" is not a fanout source: no fanout step names it in its from field",
    );
    release(&h, "solo");
}

fn routines_config(h: &H) -> String {
    config(
        h,
        "routines:\n  - name: nightly\n    description: Nightly job\n    cadence: \"0 3 1 1 *\"\n    workflow: simple\n    input: scheduled\n  - name: follow\n    after: nightly\n    workflow: simple\n    input: follow\n  - name: asked\n    workflow: simple\n    requires_input: true\n",
        "  - name: simple\n    steps:\n      - {name: implementing, prompt: \"{{task.input}}\"}\n",
    )
}

#[test]
fn TestMCP_ListRoutines_ProjectsFields() {
    let h = H::new();
    h.write_config(&routines_config(&h));
    h.start_daemon();
    let mcp = h.mcp();
    let listing = ok(&h, &mcp, "list_routines", json!({}));
    let routine = |name: &str| {
        listing["routines"]
            .as_array()
            .and_then(|list| list.iter().find(|r| r["name"] == name))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let nightly = routine("nightly");
    if nightly["workflow"] != "simple"
        || nightly["description"] != "Nightly job"
        || nightly["cadence"] != "0 3 1 1 *"
        || nightly["input"] != "scheduled"
        || nightly["requires_input"] != false
        || nightly["paused"] != false
        || !nightly["next_fire_at"].is_string()
    {
        errorf!(h, "nightly = {nightly}");
    }
    if nightly.get("id").is_some() || nightly.get("project_id").is_some() {
        errorf!(h, "row ids exposed: {nightly}");
    }
    let follow = routine("follow");
    if follow["after"] != "nightly" || follow.get("next_fire_at").is_some() {
        errorf!(h, "follow = {follow}");
    }
    let asked = routine("asked");
    if asked["requires_input"] != true || asked.get("cadence").is_some() {
        errorf!(h, "asked = {asked}");
    }
}

#[test]
fn TestMCP_Routines_ExplicitProjectPath() {
    let h = H::new();
    let mcp = start(&h);
    let other = h.add_project(&routines_config(&h));
    let listing = ok(
        &h,
        &mcp,
        "list_routines",
        json!({"project_path": other.clone()}),
    );
    if listing["routines"].as_array().map(Vec::len) != Some(3) {
        errorf!(h, "listing = {listing}");
    }
    let task = ok(
        &h,
        &mcp,
        "run_routine",
        json!({"name": "nightly", "project_path": other}),
    );
    if !task["id"].is_number() {
        errorf!(h, "run result = {task}");
    }
}

#[test]
fn TestMCP_RunRoutine_Validation() {
    let h = H::new();
    h.write_config(&routines_config(&h));
    h.start_daemon();
    let mcp = h.mcp();
    want_err(
        &h,
        &mcp,
        "blank name",
        "run_routine",
        json!({"name": ""}),
        "name is required",
    );
    want_err(
        &h,
        &mcp,
        "unknown",
        "run_routine",
        json!({"name": "ghost"}),
        "run routine failed: ",
    );
    want_err(
        &h,
        &mcp,
        "requires input",
        "run_routine",
        json!({"name": "asked"}),
        "run routine failed: ",
    );
}

#[test]
fn TestMCP_RunRoutine_CreatesTaskAndKeepsCadence() {
    let h = H::new();
    h.write_config(&routines_config(&h));
    h.start_daemon();
    let mcp = h.mcp();
    let next_fire =
        |h: &H| ok(h, &mcp, "list_routines", json!({}))["routines"][0]["next_fire_at"].clone();
    let before = next_fire(&h);

    let task = ok(
        &h,
        &mcp,
        "run_routine",
        json!({"name": "nightly", "input": "overridden"}),
    );
    let Some(id) = task["id"].as_i64() else {
        fatalf!(h, "run result = {task}");
    };
    h.wait_status(id, "completed");
    let after = h.task(id);
    if after["input"] != "overridden" || after["workflow"] != "simple" {
        errorf!(h, "task = {after}");
    }
    if next_fire(&h) != before {
        errorf!(h, "cadence moved: {} -> {}", before, next_fire(&h));
    }
    let own = ok(
        &h,
        &mcp,
        "run_routine",
        json!({"name": "asked", "input": "given"}),
    );
    if !own["id"].is_number() {
        errorf!(h, "requires_input run = {own}");
    }
}

fn project_path_description(h: &H, mcp: &Mcp, tool: &str) -> String {
    let details = mcp.list_tool_details();
    let Some(found) = details.iter().find(|t| t.name == tool) else {
        fatalf!(h, "{tool} not advertised");
    };
    found.input_schema["properties"]["project_path"]["description"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

#[test]
fn TestMCP_ListRoutines_ProjectPathDescribesNearestMarker() {
    let h = H::new();
    let mcp = start(&h);
    let description = project_path_description(&h, &mcp, "list_routines");
    if !description.contains(".sakusen.yml") {
        errorf!(h, "description = {description:?}");
    }
}

#[test]
fn TestMCP_RunRoutine_ProjectPathDescribesNearestMarker() {
    let h = H::new();
    let mcp = start(&h);
    let description = project_path_description(&h, &mcp, "run_routine");
    if !description.contains(".sakusen.yml") {
        errorf!(h, "description = {description:?}");
    }
}

#[test]
fn TestMCP_CreateTrack_ReturnsTrackAndValidates() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "blank",
        "create_track",
        json!({"name": "  "}),
        "name is required",
    );
    want_err(
        &h,
        &mcp,
        "scope",
        "create_track",
        json!({"name": "x", "scope": "team"}),
        "invalid scope \"team\": must be \"project\" or \"global\"",
    );
    let parent = ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "Parent Track", "scope": " GLOBAL "}),
    );
    if parent["slug"] != "parent-track" || parent["global"] != true || parent["context_len"] != 0 {
        errorf!(h, "parent = {parent}");
    }
    let child = ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "Child", "parent_track": "parent-track", "workflow": "simple",
               "description": "one line", "context": "seed"}),
    );
    if child["parent_slug"] != "parent-track"
        || child["workflow"] != "simple"
        || child["description"] != "one line"
        || child["context"] != "seed"
        || child["context_len"] != 4
        || !child["project_id"].is_number()
    {
        errorf!(h, "child = {child}");
    }
    want_err(
        &h,
        &mcp,
        "global with project parent",
        "create_track",
        json!({"name": "Up", "scope": "global", "parent_track": "child"}),
        "create track failed: ",
    );
}

#[test]
fn TestMCP_CreateTrack_ProjectResolutionByScope() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let outside = format!("{}/outside", h.root);
    h.write_file(&format!("{outside}/.keep"), "");
    let results = call_from_dirs(
        &h,
        &[
            DirCall {
                label: "project",
                cwd: outside.clone(),
                tool: "create_track",
                args: json!({"name": "A"}),
            },
            DirCall {
                label: "global",
                cwd: outside,
                tool: "create_track",
                args: json!({"name": "B", "scope": "global"}),
            },
        ],
    );
    if !results[0].1 || !results[0].0.contains("project_path not provided") {
        errorf!(h, "project scope = {:?}", results[0]);
    }
    let global = decoded(&h, "global", &results[1]);
    if global["global"] != true {
        errorf!(h, "global scope = {global}");
    }
}

#[test]
fn TestMCP_GetTrack_ReturnsChainAndRenderedContext() {
    let h = H::new();
    let mcp = start(&h);
    want_err(
        &h,
        &mcp,
        "blank",
        "get_track",
        json!({"track": "  "}),
        "track is required (slug or numeric ID)",
    );
    want_err(
        &h,
        &mcp,
        "unknown",
        "get_track",
        json!({"track": "ghost"}),
        "get track failed: ",
    );
    ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "root", "context": "root ctx"}),
    );
    let leaf = ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "leaf", "parent_track": "root", "context": "leaf ctx"}),
    );

    for reference in [json!(" leaf "), json!(leaf["id"].to_string())] {
        let got = ok(&h, &mcp, "get_track", json!({"track": reference}));
        if got["track"]["slug"] != "leaf" || got["track"]["context"] != "leaf ctx" {
            errorf!(h, "track = {}", got["track"]);
        }
        if got["chain"][0]["slug"] != "root" || got["chain"][0]["context"] != "root ctx" {
            errorf!(h, "chain = {}", got["chain"]);
        }
        let rendered = got["rendered_context"].as_str().unwrap_or("");
        let (root_at, leaf_at) = (rendered.find("root ctx"), rendered.find("leaf ctx"));
        if root_at.is_none() || leaf_at.is_none() || root_at > leaf_at {
            errorf!(h, "rendered_context = {rendered:?}");
        }
    }
}

#[test]
fn TestMCP_GetTrack_ProjectTrackShadowsGlobal() {
    let h = H::new();
    let mcp = start(&h);
    ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "same", "scope": "global", "context": "global"}),
    );
    ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "same", "context": "project"}),
    );
    let got = ok(&h, &mcp, "get_track", json!({"track": "same"}));
    if got["track"]["context"] != "project" {
        errorf!(h, "track = {}", got["track"]);
    }
}

#[test]
fn TestMCP_ListTracks_ProjectPlusGlobalWithPreview() {
    let h = H::new();
    let mcp = start(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    let long = format!("{}é", "x".repeat(199));
    ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "mine", "context": long.clone()}),
    );
    ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "shared", "scope": "global"}),
    );
    ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "theirs", "project_path": other}),
    );

    let listing = ok(&h, &mcp, "list_tracks", json!({}));
    let slugs: Vec<_> = listing
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| t["slug"].as_str().unwrap_or(""))
        .collect();
    if !slugs.contains(&"mine") || !slugs.contains(&"shared") || slugs.contains(&"theirs") {
        errorf!(h, "slugs = {slugs:?}");
    }
    let mine = listing
        .as_array()
        .and_then(|list| list.iter().find(|t| t["slug"] == "mine"))
        .cloned()
        .unwrap_or(Value::Null);
    if mine["context_len"] != long.len() {
        errorf!(h, "context_len = {}", mine["context_len"]);
    }
    if mine["context_preview"] != "x".repeat(199) {
        errorf!(h, "preview not char-aligned: {}", mine["context_preview"]);
    }
    if mine.get("context").is_some() {
        errorf!(h, "full context leaked: {mine}");
    }
}

#[test]
fn TestMCP_ListTracks_EmptyIsArray() {
    let h = H::new();
    let mcp = start(&h);
    let listing = ok(&h, &mcp, "list_tracks", json!({}));
    if listing != json!([]) {
        errorf!(h, "listing = {listing}, want []");
    }
}

#[test]
fn TestMCP_UpdateTrack_Validation() {
    let h = H::new();
    let mcp = start(&h);
    for (label, args, want) in [
        (
            "nothing",
            json!({"task_id": 1}),
            "at least one of context or description must be supplied",
        ),
        (
            "blank description",
            json!({"task_id": 1, "description": "  "}),
            "description must not be empty",
        ),
        (
            "bad mode",
            json!({"task_id": 1, "context": "x", "context_mode": "merge"}),
            "invalid context_mode \"merge\": must be \"replace\" or \"append\"",
        ),
        (
            "identity first",
            json!({"context_mode": "merge", "context": "x"}),
            "task_id is required",
        ),
    ] {
        want_err(&h, &mcp, label, "update_track", args, want);
    }
    let id = create_parked(&h, &mcp, json!({}));
    want_err(
        &h,
        &mcp,
        "no track",
        "update_track",
        json!({"task_id": id, "context": "x"}),
        &format!("update track context failed: task #{id} has no track"),
    );
}

#[test]
fn TestMCP_UpdateTrack_NoActiveStep() {
    let h = H::new();
    let mcp = start(&h);
    ok(&h, &mcp, "create_track", json!({"name": "t"}));
    let id = create(&h, &mcp, json!({"track": "t"}));
    h.wait_status(id, "completed");
    want_err(
        &h,
        &mcp,
        "completed",
        "update_track",
        json!({"task_id": id, "context": "x"}),
        &format!("update track context failed: task #{id} has no active step"),
    );
}

#[test]
fn TestMCP_UpdateTrack_WritesContextAndDescription() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    hold(&h, "implementing");
    h.start_daemon();
    let mcp = h.mcp();
    ok(
        &h,
        &mcp,
        "create_track",
        json!({"name": "t", "context": "seed", "description": "old"}),
    );
    let id = create(&h, &mcp, json!({"track": "t"}));
    wait_step_running(&h, "implementing");

    let track = |h: &H| ok(h, &mcp, "get_track", json!({"track": "t"}))["track"].clone();
    let text = ok_text(
        &h,
        &mcp,
        "update_track",
        json!({"task_id": id, "context": "more"}),
    );
    if text != format!("ok: updated context (append) on task #{id}'s track") {
        errorf!(h, "append text = {text:?}");
    }
    if track(&h)["context"] != "seed\n\nmore" {
        errorf!(h, "append = {}", track(&h)["context"]);
    }

    let text = ok_text(
        &h,
        &mcp,
        "update_track",
        json!({"task_id": id, "context": "fresh", "context_mode": " REPLACE ", "description": "new"}),
    );
    if text != format!("ok: updated context (replace) and description on task #{id}'s track") {
        errorf!(h, "both text = {text:?}");
    }
    let current = track(&h);
    if current["context"] != "fresh" || current["description"] != "new" {
        errorf!(h, "track = {current}");
    }

    let text = ok_text(
        &h,
        &mcp,
        "update_track",
        json!({"task_id": id, "description": "last"}),
    );
    if text != format!("ok: updated description on task #{id}'s track") {
        errorf!(h, "description text = {text:?}");
    }
    let id_text = id.to_string();
    let env = h.mcp_with_env([("SAKUSEN_TASK_ID", id_text.as_str())]);
    ok_text(&h, &env, "update_track", json!({"context": "via env"}));
    if track(&h)["context"] != "fresh\n\nvia env" {
        errorf!(h, "env default = {}", track(&h)["context"]);
    }
    release(&h, "implementing");
}

#[test]
fn TestMCP_ValidateWorkflow_ValidAndWarnings() {
    let h = H::new();
    let mcp = start(&h);
    let valid = ok(
        &h,
        &mcp,
        "validate_workflow",
        json!({"workflow_yaml": DYN_YAML}),
    );
    if valid != json!({"valid": true, "errors": [], "warnings": []}) {
        errorf!(h, "valid result = {valid}");
    }
    let warned = ok(
        &h,
        &mcp,
        "validate_workflow",
        json!({"workflow_yaml": DYN_WARN_YAML}),
    );
    if warned["valid"] != true || warned["errors"] != json!([]) {
        errorf!(h, "warned result = {warned}");
    }
    check_typo_warning(&h, "validate_workflow", &warned);
}

#[test]
fn TestMCP_ValidateWorkflow_InvalidIsSuccessfulResult() {
    let h = H::new();
    let mcp = start(&h);
    let result = ok(
        &h,
        &mcp,
        "validate_workflow",
        json!({"workflow_yaml": DYN_INVALID_YAML}),
    );
    if result["valid"] != false || result["warnings"] != json!([]) {
        errorf!(h, "result = {result}");
    }
    let errors = result["errors"].as_array().cloned().unwrap_or_default();
    let [agent, field] = errors.as_slice() else {
        fatalf!(h, "errors = {errors:?}, want two");
    };
    let lists = |e: &Value, name: &str| {
        e["valid_values"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == name))
    };
    if agent["path"] != "steps[0].agent"
        || agent["line"] != 3
        || agent["kind"] != "unknown_agent"
        || agent["did_you_mean"] != "stub"
        || !lists(agent, "stub")
        || agent["message"].as_str().unwrap_or("").is_empty()
    {
        errorf!(h, "agent error = {agent}");
    }
    if field["path"] != "steps[1].bogus"
        || field["line"] != 6
        || field["kind"].as_str().unwrap_or("").is_empty()
        || !lists(field, "prompt")
    {
        errorf!(h, "field error = {field}");
    }
}

#[test]
fn TestMCP_ValidateWorkflow_ResolvesProjectWithoutDaemon() {
    let h = H::new();
    let mcp = start(&h);
    let other = format!("{}/other", h.root);
    h.write_file(
        &format!("{other}/.sakusen.yml"),
        &format!(
            "agents:\n  elsewhere:\n    mode: headless\n    command: \"{}\"\n",
            h.stub_path
        ),
    );
    let broken = format!("{}/broken", h.root);
    h.write_file(&format!("{broken}/.sakusen.yml"), "on_complete: [\n");
    let doc = "steps:\n  - {name: a, prompt: x, agent: elsewhere}\n";
    h.stop_daemon();

    let there = ok(
        &h,
        &mcp,
        "validate_workflow",
        json!({"workflow_yaml": doc, "project_path": other}),
    );
    if there["valid"] != true {
        errorf!(h, "explicit project_path: {there}");
    }
    let here = ok(&h, &mcp, "validate_workflow", json!({"workflow_yaml": doc}));
    if here["valid"] != false || here["errors"][0]["kind"] != "unknown_agent" {
        errorf!(h, "default project_path: {here}");
    }
    want_err(
        &h,
        &mcp,
        "blank",
        "validate_workflow",
        json!({"workflow_yaml": " \n"}),
        "workflow_yaml is required",
    );
    match mcp.call(
        "validate_workflow",
        json!({"workflow_yaml": DYN_YAML, "project_path": broken}),
    ) {
        Ok((text, true)) => {
            if !text.starts_with("load config for ") || !text.contains("/broken: ") {
                errorf!(h, "config load failure: text = {text:?}");
            }
        }
        Ok((text, false)) => errorf!(h, "broken config accepted: {text}"),
        Err(e) => errorf!(h, "broken config: protocol-level failure: {e}"),
    }
}

const FAIL_STEP_WORKFLOW: &str = "  - name: w\n    steps:\n      - {name: a, prompt: x}\n      - {name: b, prompt: y}\n";

/// Holds step `a` running, calls `fail_step` with the agent's env identity and releases it.
fn self_fail_a(h: &H, id: i64, reason: &str) {
    wait_step_running(h, "a");
    let id_text = id.to_string();
    let agent = h.mcp_with_env([("SAKUSEN_TASK_ID", id_text.as_str()), ("SAKUSEN_STEP", "a")]);
    let text = ok_text(h, &agent, "fail_step", json!({"reason": reason}));
    if !text.contains("will fail when its agent's turn ends") {
        errorf!(h, "fail_step = {text:?}");
    }
    release(h, "a");
}

#[test]
fn TestMCP_FailStep_SelfFailedStepFailsTask() {
    let h = H::new();
    h.hook(
        "a",
        &format!(
            "echo a > a.txt\nn=0; while [ ! -f '{root}/release-a' ] && [ \"$n\" -lt 1200 ]; do sleep 0.05; n=$((n+1)); done",
            root = h.root
        ),
    );
    h.respond("a", "CI stayed red; PR left open");
    let mcp = start_with(&h, NO_RETRY, FAIL_STEP_WORKFLOW);
    let main_before = h.must_git(&["rev-parse", "main"]);
    let id = create(&h, &mcp, json!({"workflow": "w"}));
    self_fail_a(&h, id, "CI stayed red");
    h.wait_status(id, "failed");

    let task = h.task(id);
    let message = task["error_message"].as_str().unwrap_or("");
    if !message.contains(r#"step "a" reported failure: CI stayed red"#) {
        errorf!(h, "error_message = {message:?}");
    }
    if h.stub_calls("step").iter().any(|c| c.step == "b") {
        errorf!(h, "step b ran after a self-failed step");
    }
    if h.must_git(&["rev-parse", "main"]) != main_before {
        errorf!(h, "main moved: the failed task merged");
    }
    let worktree = task["worktree_path"].as_str().unwrap_or("");
    if worktree.is_empty() || std::fs::metadata(format!("{worktree}/a.txt")).is_err() {
        errorf!(h, "worktree {worktree:?} not kept with the agent's change");
    }
    let detail = ok(&h, &mcp, "get_task", json!({"task_id": id, "include_step_passes": true}));
    let last = detail["step_passes"]["a"].as_array().and_then(|p| p.last()).cloned().unwrap_or_default();
    if last["status"] != "failed" || last["output"] != "CI stayed red; PR left open" {
        errorf!(h, "step a latest pass = {last}");
    }

    ok_text(&h, &mcp, "retry_task", json!({"task_id": id}));
    h.wait_status(id, "completed");
}

#[test]
fn TestMCP_FailStep_NotRetriedAsTransient() {
    let h = H::new();
    h.hook(
        "a",
        &format!(
            "n=0; while [ ! -f '{root}/release-a' ] && [ \"$n\" -lt 1200 ]; do sleep 0.05; n=$((n+1)); done\nexit 7",
            root = h.root
        ),
    );
    let mcp = start_with(&h, "retry: {backoff_min: 1s, backoff_max: 1s}\n", FAIL_STEP_WORKFLOW);
    let id = create(&h, &mcp, json!({"workflow": "w"}));
    wait_step_running(&h, "a");
    let id_text = id.to_string();
    let agent = h.mcp_with_env([("SAKUSEN_TASK_ID", id_text.as_str()), ("SAKUSEN_STEP", "a")]);
    ok_text(&h, &agent, "update_step_output", json!({"output": "published before giving up"}));
    self_fail_a(&h, id, r#"API Error: 529 {"type":"overloaded_error"}"#);
    h.wait_status(id, "failed");
    h.consistently(Duration::from_secs(2), "task stays failed with one run of a", || {
        let task = h.task(id);
        task["status"] == "failed"
            && task["last_failure_class"].as_str().unwrap_or("").is_empty()
            && h.stub_calls("step").iter().filter(|c| c.step == "a").count() == 1
    });
    let task = h.task(id);
    let message = task["error_message"].as_str().unwrap_or("");
    if !message.contains(r#"step "a" reported failure: API Error: 529"#) || message.contains("exited with code") {
        errorf!(h, "error_message = {message:?}, want the reported failure over the exit code");
    }
    let detail = ok(&h, &mcp, "get_task", json!({"task_id": id, "include_step_passes": true}));
    let last = detail["step_passes"]["a"].as_array().and_then(|p| p.last()).cloned().unwrap_or_default();
    if last["status"] != "failed" || last["output"] != "published before giving up" {
        errorf!(h, "step a latest pass = {last}");
    }
}

#[test]
fn TestMCP_FailStep_OutsideRunningStepErrors() {
    let h = H::new();
    hold(&h, "a");
    h.hook("t", "exec sleep 120");
    let mcp = start_with(
        &h,
        NO_RETRY,
        &format!("{FAIL_STEP_WORKFLOW}  - name: tw\n    steps:\n      - {{name: t, agent: tm, prompt: x}}\n"),
    );
    let bare = h.mcp();

    let parked = create_parked(&h, &mcp, json!({"workflow": "w"}));
    want_err(
        &h,
        &bare,
        "pending task",
        "fail_step",
        json!({"task_id": parked, "step_name": "a", "reason": "r"}),
        &format!("task #{parked} has no running step"),
    );

    let tmux = create(&h, &mcp, json!({"workflow": "tw"}));
    h.wait_status(tmux, "tmux");
    want_err(
        &h,
        &bare,
        "task paused at tmux",
        "fail_step",
        json!({"task_id": tmux, "step_name": "t", "reason": "r"}),
        &format!("task #{tmux} has no running step"),
    );

    let id = create(&h, &mcp, json!({"workflow": "w"}));
    wait_step_running(&h, "a");
    want_err(
        &h,
        &bare,
        "other step",
        "fail_step",
        json!({"task_id": id, "step_name": "b", "reason": "r"}),
        r#"step "b" is not the active step (current: "a")"#,
    );
    release(&h, "a");
    h.wait_status(id, "completed");
    want_err(
        &h,
        &bare,
        "completed task",
        "fail_step",
        json!({"task_id": id, "step_name": "a", "reason": "r"}),
        &format!("task #{id} has no running step"),
    );
}

/// A group of branches `p` and `q` under `require`, both held; `p`'s agent calls `fail_step`.
fn self_fail_branch(h: &H, require: &str) -> i64 {
    hold(h, "p");
    hold(h, "q");
    let mcp = start_with(
        h,
        "retry: {backoff_min: 1s, backoff_max: 1s}\n",
        &format!(
            "  - name: w\n    steps:\n      - name: g\n        parallel:\n          require: {require}\n          branches:\n            - {{name: p, prompt: x}}\n            - {{name: q, prompt: x}}\n"
        ),
    );
    let id = create(h, &mcp, json!({"workflow": "w"}));
    wait_step_running(h, "p");
    wait_step_running(h, "q");
    let id_text = id.to_string();
    let agent = h.mcp_with_env([("SAKUSEN_TASK_ID", id_text.as_str()), ("SAKUSEN_STEP", "p")]);
    ok_text(h, &agent, "fail_step", json!({"reason": "p gave up"}));
    release(h, "p");
    release(h, "q");
    id
}

#[test]
fn TestMCP_FailStep_BranchFailsItsGroup() {
    let h = H::new();
    let id = self_fail_branch(&h, "all");
    h.wait_status(id, "failed");
    h.consistently(Duration::from_secs(2), "task stays failed with one run of each branch", || {
        let task = h.task(id);
        let calls = h.stub_calls("step");
        task["status"] == "failed"
            && task["last_failure_class"].as_str().unwrap_or("").is_empty()
            && calls.iter().filter(|c| c.step == "p").count() == 1
            && calls.iter().filter(|c| c.step == "q").count() == 1
    });
    let message = h.task(id)["error_message"].as_str().unwrap_or("").to_owned();
    if !message.contains("p: reported failure: p gave up") {
        errorf!(h, "error_message = {message:?}");
    }
}

#[test]
fn TestMCP_FailStep_BranchLeavesRequireAnyGroup() {
    let h = H::new();
    let id = self_fail_branch(&h, "any");
    h.wait_status(id, "completed");
    let aggregate = h.step_output(id, "g");
    if !aggregate.contains("reported failure: p gave up") {
        errorf!(h, "group output = {aggregate:?}");
    }
}
