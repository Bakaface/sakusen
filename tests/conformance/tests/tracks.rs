#![allow(non_snake_case)]
use conformance::harness::setup_fail;
use conformance::prelude::*;
use regex::Regex;
use std::fs;

const LONG_LINE_BYTES: usize = 70 * 1024;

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

const TWO_STEPS: &str = "  - name: simple\n    steps:\n      - {name: a, prompt: p}\n      - {name: b, prompt: \"OWN[{{track.own_context}}] CHAIN[{{track.context}}]\"}\n";

const THREE_WORKFLOWS: &str = "  - name: simple\n    steps:\n      - {name: s, prompt: simple-prompt}\n  - name: alt\n    steps:\n      - {name: s, prompt: alt-prompt}\n  - name: other\n    steps:\n      - {name: s, prompt: other-prompt}\n";

/// Parks the step until `release`, marking arrival so the step is known active.
fn hold_step(h: &H, step: &str) {
    let root = &h.root;
    h.hook(
        step,
        &format!("touch {root}/started\nwhile [ ! -f {root}/release ]; do sleep 0.05; done\n"),
    );
}

fn wait_held(h: &H) {
    let started = format!("{}/started", h.root);
    h.eventually(Duration::from_secs(20), "step started", || {
        fs::metadata(&started).is_ok()
    });
}

fn release(h: &H) {
    h.write_file(&format!("{}/release", h.root), "go\n");
}

fn create_track(h: &H, args: &[&str]) {
    let mut full = vec!["tracks", "create"];
    full.extend_from_slice(args);
    h.must_sakusen(&full);
}

fn create_task(h: &H, extra: &[&str]) {
    let mut args = vec!["create", "--title", "t"];
    args.extend_from_slice(extra);
    args.push("input");
    h.must_sakusen(&args);
}

fn show(h: &H, reference: &str) -> Value {
    h.sakusen_json(&["tracks", "show", reference, "--json"])
}

fn track_id(h: &H, slug: &str) -> i64 {
    match show(h, slug)["track"]["id"].as_i64() {
        Some(id) => id,
        None => fatalf!(h, "track {slug:?} has no id"),
    }
}

fn track_list(listing: &Value) -> Vec<Value> {
    listing
        .as_array()
        .or_else(|| listing["tracks"].as_array())
        .cloned()
        .unwrap_or_default()
}

fn slugs(listing: &Value) -> Vec<String> {
    track_list(listing)
        .iter()
        .map(|t| t["slug"].as_str().unwrap_or("").to_string())
        .collect()
}

/// Runs a CLI command that must fail with `want` in its error output.
fn cli_fails(h: &H, label: &str, args: &[&str], want: &str) {
    let out = h.sakusen(args);
    if out.code == 0 || !out.stderr.contains(want) {
        errorf!(
            h,
            "{label}: code={} stderr={:?}, want failure containing {want:?}",
            out.code,
            out.stderr
        );
    }
}

fn mcp_json(h: &H, mcp: &Mcp, tool: &str, args: Value) -> Value {
    let (text, is_err) = mcp.must_call(tool, args);
    if is_err {
        fatalf!(h, "{tool}: unexpected error: {text}");
    }
    match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "{tool}: decode {e}: {text}"),
    }
}

fn mcp_fails(h: &H, mcp: &Mcp, label: &str, tool: &str, args: Value, want: &str) {
    let (text, is_err) = mcp.must_call(tool, args);
    if !is_err || !text.contains(want) {
        errorf!(h, "{label}: isErr={is_err} text={text:?}, want {want:?}");
    }
}

fn mcp_ok_text(h: &H, mcp: &Mcp, label: &str, args: Value, want: &str) {
    let (text, is_err) = mcp.must_call("update_track", args);
    if is_err || text != want {
        errorf!(h, "{label}: isErr={is_err} text={text:?}, want {want:?}");
    }
}

fn own_context(h: &H, reference: &str) -> String {
    show(h, reference)["track"]["context"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn description(h: &H, reference: &str) -> String {
    show(h, reference)["track"]["description"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn workflow_of(h: &H, id: i64) -> String {
    h.task(id)["workflow"].as_str().unwrap_or("").to_string()
}

fn write_track_workflow(h: &H, root: &str, slug: &str, file: &str, prompt: &str) {
    h.write_file(
        &format!("{root}/.sakusen/tracks/{slug}/workflows/{file}"),
        &format!("steps:\n  - name: s\n    prompt: {prompt}\n"),
    );
}

fn task_exists(h: &H, id: i64) -> bool {
    h.sakusen(&["tasks", &id.to_string(), "--json"]).code == 0
}

fn wait_task_exists(h: &H, id: i64) {
    h.eventually(Duration::from_secs(20), "task created", || {
        task_exists(h, id)
    });
}

/// True when an indented `label: value` line is present in text output.
fn has_field(out: &str, label: &str, value: &str) -> bool {
    out.lines().any(|line| {
        line.starts_with(' ')
            && line
                .trim_start()
                .split_once(':')
                .is_some_and(|(k, v)| k == label && v.trim() == value)
    })
}

#[test]
fn TestTRACK_Identity_FieldsAndScope() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Root Work", "--global"]);
    create_track(
        &h,
        &[
            "Leaf Work",
            "--parent",
            "root-work",
            "-w",
            "simple",
            "-c",
            "notes",
            "--description",
            "one liner",
        ],
    );
    let leaf = show(&h, "leaf-work")["track"].clone();
    let root_id = track_id(&h, "root-work");
    if leaf["id"].as_i64().unwrap_or(0) <= 0
        || leaf["name"] != "Leaf Work"
        || leaf["slug"] != "leaf-work"
        || leaf["parent_id"] != root_id
        || leaf["workflow"] != "simple"
        || leaf["context"] != "notes"
        || leaf["description"] != "one liner"
    {
        errorf!(h, "leaf fields: {leaf}");
    }
    for key in ["created_at", "updated_at"] {
        if leaf[key].as_str().unwrap_or("").is_empty() {
            errorf!(h, "leaf {key} missing: {leaf}");
        }
    }
    if leaf["global"].as_bool().unwrap_or(false) {
        errorf!(h, "project track reported global: {leaf}");
    }
    if show(&h, "root-work")["track"]["global"] != true {
        errorf!(h, "root track not global");
    }

    let other = h.add_project(&simple_workflow_yaml(&h));
    let out = h.sakusen_in(&other, &["tracks", "show", "root-work", "--json"]);
    if out.code != 0 {
        errorf!(h, "global track not visible from another project: {out:?}");
    }
    let out = h.sakusen_in(&other, &["tracks", "show", "leaf-work", "--json"]);
    if out.code == 0 {
        errorf!(h, "project track visible from another project: {out:?}");
    }
}

#[test]
fn TestTRACK_Identity_SlugUniquePerScope() {
    let h = H::new();
    setup(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    create_track(&h, &["Same"]);
    create_track(&h, &["Same", "--global"]);
    let out = h.sakusen_in(&other, &["tracks", "create", "Same"]);
    if out.code != 0 {
        errorf!(h, "same slug in another project refused: {out:?}");
    }
    let dup = "track \"same\" already exists in this scope";
    cli_fails(&h, "project dup", &["tracks", "create", "Same"], dup);
    cli_fails(
        &h,
        "global dup",
        &["tracks", "create", "Same", "--global"],
        dup,
    );
    let out = h.sakusen_in(&other, &["tracks", "create", "Same", "--global"]);
    if out.code == 0 || !out.stderr.contains(dup) {
        errorf!(h, "global dup from another project: {out:?}");
    }
}

#[test]
fn TestTRACK_Identity_NoStructuralEdits() {
    let h = H::new();
    setup(&h);
    let help = h.must_sakusen(&["tracks", "--help"]);
    for cmd in ["create", "list", "show", "set-context", "set-description"] {
        if !help.contains(cmd) {
            errorf!(h, "tracks help lacks {cmd}: {help}");
        }
    }
    for cmd in ["delete", "rename", "reparent", "set-workflow", "set-parent"] {
        if help.contains(cmd) {
            errorf!(h, "tracks help offers {cmd}: {help}");
        }
    }
    let tools = h.mcp().must_list_tools();
    let track_tools: Vec<&String> = tools.iter().filter(|t| t.contains("track")).collect();
    for tool in &track_tools {
        if !["create_track", "get_track", "list_tracks", "update_track"].contains(&tool.as_str()) {
            errorf!(h, "unexpected track tool {tool}");
        }
    }
}

#[test]
fn TestTRACK_Create_CLIOutputAndFlags() {
    let h = H::new();
    setup(&h);
    let out = h.must_sakusen(&["tracks", "create", "My Track"]);
    let id = track_id(&h, "my-track");
    if out.trim() != format!("Created track #{id} (my-track)") {
        errorf!(h, "create output: {out:?}");
    }
    let plain = show(&h, "my-track")["track"].clone();
    if !plain["workflow"].as_str().unwrap_or("").is_empty()
        || !plain["context"].as_str().unwrap_or("").is_empty()
        || !plain["description"].as_str().unwrap_or("").is_empty()
        || !plain["parent_id"].is_null()
        || plain["global"].as_bool().unwrap_or(false)
    {
        errorf!(h, "defaults: {plain}");
    }

    let by_id = id.to_string();
    h.must_sakusen(&[
        "tracks",
        "create",
        "Child",
        "--parent",
        &by_id,
        "--workflow",
        "simple",
        "--context",
        "ctx",
        "--description",
        "d",
    ]);
    let child = show(&h, "child")["track"].clone();
    if child["parent_id"] != id
        || child["workflow"] != "simple"
        || child["context"] != "ctx"
        || child["description"] != "d"
    {
        errorf!(h, "long flags: {child}");
    }
    h.must_sakusen(&["tracks", "create", "G", "--global"]);
    if show(&h, "g")["track"]["global"] != true {
        errorf!(h, "--global ignored");
    }
}

#[test]
fn TestTRACK_Create_ArgumentCount() {
    let h = H::new();
    setup(&h);
    for (label, args) in [
        ("none", vec!["tracks", "create"]),
        ("two", vec!["tracks", "create", "a", "b"]),
    ] {
        if h.sakusen(&args).code == 0 {
            errorf!(h, "{label}: accepted");
        }
    }
    let listing = h.sakusen_json(&["tracks", "list", "--json"]);
    if !track_list(&listing).is_empty() {
        errorf!(h, "bad arguments created tracks: {listing}");
    }
}

#[test]
fn TestTRACK_Create_RequiresProject() {
    let h = H::new();
    setup(&h);
    let bare = format!("{}/bare", h.root);
    h.write_file(&format!("{bare}/keep"), "x\n");
    let want = "no .sakusen.yml found — run 'sakusen init' first";
    for args in [
        vec!["tracks", "create", "x"],
        vec!["tracks", "create", "x", "--global"],
    ] {
        let out = h.sakusen_in(&bare, &args);
        if out.code == 0 || !out.stderr.contains(want) {
            errorf!(h, "{args:?}: {out:?}");
        }
    }
}

#[test]
fn TestTRACK_Create_DaemonUnreachable() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    cli_fails(
        &h,
        "no daemon",
        &["tracks", "create", "x"],
        "failed to connect to daemon: ",
    );
}

#[test]
fn TestTRACK_Create_FailurePrefix() {
    let h = H::new();
    setup(&h);
    cli_fails(
        &h,
        "blank",
        &["tracks", "create", "   "],
        "failed to create track: track name is required",
    );
}

#[test]
fn TestTRACK_MCPCreate_Validation() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    mcp_fails(
        &h,
        &mcp,
        "blank name",
        "create_track",
        json!({"name": "  "}),
        "name is required",
    );
    mcp_fails(
        &h,
        &mcp,
        "bad scope",
        "create_track",
        json!({"name": "x", "scope": "Team"}),
        "invalid scope \"Team\": must be \"project\" or \"global\"",
    );
    create_track(&h, &["Dup"]);
    mcp_fails(
        &h,
        &mcp,
        "duplicate",
        "create_track",
        json!({"name": "Dup"}),
        "create track failed: failed to create track: track \"dup\" already exists in this scope",
    );
}

#[test]
fn TestTRACK_MCPCreate_ScopesAndFields() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let parent = mcp_json(
        &h,
        &mcp,
        "create_track",
        json!({"name": "Gp", "scope": " GLOBAL "}),
    );
    if parent["global"] != true || parent["slug"] != "gp" {
        errorf!(h, "global scope: {parent}");
    }
    for (name, scope) in [("Pa", ""), ("Pb", "project"), ("Pc", " Project ")] {
        let t = mcp_json(
            &h,
            &mcp,
            "create_track",
            json!({"name": name, "scope": scope}),
        );
        if t["global"].as_bool().unwrap_or(false) {
            errorf!(h, "scope {scope:?} made a global track: {t}");
        }
    }
    let t = mcp_json(
        &h,
        &mcp,
        "create_track",
        json!({
            "name": "Full",
            "parent_track": "gp",
            "workflow": "simple",
            "description": "desc",
            "context": "the whole context",
        }),
    );
    if t["context"] != "the whole context"
        || t["workflow"] != "simple"
        || t["description"] != "desc"
        || t["parent_slug"] != "gp"
    {
        errorf!(h, "fields: {t}");
    }
}

#[test]
fn TestTRACK_MCPCreate_ProjectPathResolution() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let missing = format!("{}/does-not-exist", h.root);
    let g = mcp_json(
        &h,
        &mcp,
        "create_track",
        json!({"name": "G", "scope": "global", "project_path": missing}),
    );
    if g["global"] != true {
        errorf!(h, "global create with unresolvable path: {g}");
    }

    let other = h.add_project(&simple_workflow_yaml(&h));
    mcp_json(
        &h,
        &mcp,
        "create_track",
        json!({"name": "Elsewhere", "project_path": other}),
    );
    if h.sakusen_in(&other, &["tracks", "show", "elsewhere"]).code != 0 {
        errorf!(h, "project_path not honoured");
    }
    if h.sakusen(&["tracks", "show", "elsewhere"]).code == 0 {
        errorf!(h, "track landed in the default project");
    }
}

#[test]
fn TestTRACK_Rules_SlugDerivation() {
    let h = H::new();
    setup(&h);
    let cases = [
        ("  Padded Name  ", "Padded Name", "padded-name"),
        ("Foo_Bar!!Baz", "Foo_Bar!!Baz", "foo-bar-baz"),
        ("---edge---", "---edge---", "edge"),
        ("Café 2", "Café 2", "caf-2"),
        (
            "alpha beta gamma delta epsilon",
            "alpha beta gamma delta epsilon",
            "alpha-beta-gamma-delta",
        ),
        (
            "abcdefghijklmnopqrstuvwxyz0123",
            "abcdefghijklmnopqrstuvwxyz0123",
            "abcdefghijklmnopqrstuvwx",
        ),
        (
            "abc defghijklmnopqrstuvwxyz",
            "abc defghijklmnopqrstuvwxyz",
            "abc-defghijklmnopqrstuvw",
        ),
        (
            "ccccccccccccccccccccccc ddd",
            "ccccccccccccccccccccccc ddd",
            "ccccccccccccccccccccccc",
        ),
    ];
    for (input, name, slug) in cases {
        let out = h.sakusen(&["tracks", "create", "--", input]);
        if out.code != 0 || !out.stdout.contains(&format!("({slug})")) {
            errorf!(h, "{input:?}: want slug {slug}, got {out:?}");
            continue;
        }
        if show(&h, slug)["track"]["name"] != name {
            errorf!(h, "{input:?}: name not stored trimmed as {name:?}");
        }
    }
}

#[test]
fn TestTRACK_Rules_NameRejections() {
    let h = H::new();
    setup(&h);
    let cases = [
        ("blank", "   ", "track name is required".to_string()),
        (
            "no usable characters",
            "!!!",
            "track name produces an empty slug".to_string(),
        ),
        (
            "numeric",
            "12345",
            "track slug \"12345\" cannot be purely numeric (numeric references resolve as track IDs)"
                .to_string(),
        ),
    ];
    for (label, name, want) in &cases {
        cli_fails(&h, label, &["tracks", "create", name], want);
    }
    create_track(&h, &["shared prefix of twenty four xx"]);
    cli_fails(
        &h,
        "long names collide",
        &["tracks", "create", "shared prefix of twenty four yy"],
        "already exists in this scope",
    );
}

#[test]
fn TestTRACK_Rules_ParentScope() {
    let h = H::new();
    setup(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    create_track(&h, &["Proj"]);
    create_track(&h, &["Glob", "--global"]);
    let proj_id = track_id(&h, "proj").to_string();

    create_track(&h, &["Under Global", "--parent", "glob"]);
    create_track(&h, &["Under Proj", "--parent", "proj"]);
    create_track(&h, &["Global Child", "--global", "--parent", "glob"]);

    cli_fails(
        &h,
        "global with project slug",
        &["tracks", "create", "G2", "--global", "--parent", "proj"],
        "track \"proj\" not found",
    );
    cli_fails(
        &h,
        "global with project id",
        &["tracks", "create", "G3", "--global", "--parent", &proj_id],
        &format!("track #{proj_id} belongs to a different project"),
    );
    let out = h.sakusen_in(&other, &["tracks", "create", "F", "--parent", &proj_id]);
    if out.code == 0
        || !out
            .stderr
            .contains(&format!("track #{proj_id} belongs to a different project"))
    {
        errorf!(h, "foreign parent: {out:?}");
    }
}

#[test]
fn TestTRACK_Rules_DepthCap() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["level-a"]);
    let letters = "bcdefghij";
    let mut parent = "level-a".to_string();
    for c in letters.chars() {
        let name = format!("level-{c}");
        create_track(&h, &[&name, "--parent", &parent]);
        parent = name;
    }
    cli_fails(
        &h,
        "eleventh level",
        &["tracks", "create", "level-k", "--parent", &parent],
        "track chain would exceed max depth 10",
    );
}

#[test]
fn TestTRACK_Rules_WorkflowUncheckedAtCreate() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Bad Wf", "-w", "no-such-workflow"]);
    if show(&h, "bad-wf")["track"]["workflow"] != "no-such-workflow" {
        errorf!(h, "workflow not stored");
    }
    cli_fails(
        &h,
        "create on bad workflow",
        &["create", "--title", "t", "--track", "bad-wf", "input"],
        "track \"bad-wf\" references unknown workflow \"no-such-workflow\"",
    );
    if task_exists(&h, 1) {
        errorf!(h, "a task was created");
    }
}

#[test]
fn TestTRACK_Workflow_InlineDefinitionIgnoresTrackWorkflow() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Bad Wf", "-w", "no-such-workflow"]);
    let mcp = h.mcp();
    let created = mcp_json(
        &h,
        &mcp,
        "create_task",
        json!({
            "workflow_yaml": "steps:\n  - {name: s, prompt: x}\n",
            "input": "i",
            "title": "t",
            "track": "bad-wf",
        }),
    );
    let Some(id) = created["id"].as_i64() else {
        fatalf!(h, "create_task: no id in {created}");
    };
    if !workflow_of(&h, id).starts_with("dynamic:") {
        errorf!(h, "want the inline workflow, got {}", h.task(id));
    }
    if created["track_id"] != show(&h, "bad-wf")["track"]["id"] {
        errorf!(h, "track not attached: {created}");
    }
}

#[test]
fn TestTRACK_Refs_ErrorsAndNumericForms() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Exact Case"]);
    let cases: [(&str, &str, &str); 5] = [
        ("blank", "   ", "track reference is required"),
        ("unknown id", "9999", "track #9999 not found"),
        ("negative id", "-7", "track #-7 not found"),
        ("unknown slug", "nope", "track \"nope\" not found"),
        (
            "case-sensitive",
            "Exact-Case",
            "track \"Exact-Case\" not found",
        ),
    ];
    for (label, reference, want) in cases {
        let out = h.sakusen(&["tracks", "show", "--", reference]);
        if out.code == 0 || !out.stderr.contains(&format!("failed to get track: {want}")) {
            errorf!(h, "{label}: {out:?}, want {want:?}");
        }
    }
    let out = h.must_sakusen(&["tracks", "show", " exact-case ", "--json"]);
    if !out.contains("\"exact-case\"") {
        errorf!(h, "reference not trimmed: {out}");
    }
}

#[test]
fn TestTRACK_Refs_ShadowingAndForeignIDs() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Shade", "--global", "-c", "global side"]);
    let global_id = track_id(&h, "shade");
    create_track(&h, &["Shade", "-c", "project side"]);
    if own_context(&h, "shade") != "project side" {
        errorf!(h, "project track must shadow the global one");
    }
    if own_context(&h, &global_id.to_string()) != "global side" {
        errorf!(h, "global track must stay reachable by ID");
    }

    let other = h.add_project(&simple_workflow_yaml(&h));
    let out = h.sakusen_in(&other, &["tracks", "show", "shade", "--json"]);
    if !out.stdout.contains("global side") {
        errorf!(h, "other project must see the global track: {out:?}");
    }
    let project_id = track_id(&h, "shade");
    let out = h.sakusen_in(&other, &["tracks", "show", &project_id.to_string()]);
    if out.code == 0
        || !out.stderr.contains(&format!(
            "track #{project_id} belongs to a different project"
        ))
    {
        errorf!(h, "foreign ID: {out:?}");
    }
}

#[test]
fn TestTRACK_Refs_RegisterNewProject() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Glob", "--global"]);
    let other = h.add_project(&simple_workflow_yaml(&h));
    let before = h.must_sakusen(&["projects", "list"]);
    if before.contains(&other) {
        fatalf!(h, "project already registered: {before}");
    }
    let mcp = h.mcp();
    mcp_json(
        &h,
        &mcp,
        "get_track",
        json!({"track": "glob", "project_path": other}),
    );
    let after = h.must_sakusen(&["projects", "list"]);
    if !after.contains(&other) {
        errorf!(h, "project not registered: {after}");
    }
}

#[test]
fn TestTRACK_List_OrderAndPreview() {
    let h = H::new();
    setup(&h);
    let context = format!("{}é tail", "a".repeat(199));
    create_track(&h, &["Zed", "--description", "zed desc"]);
    create_track(&h, &["Bee", "--parent", "zed", "-c", &context]);
    create_track(&h, &["Mid", "--global"]);
    create_track(&h, &["Aaa", "--global"]);
    let other = h.add_project(&simple_workflow_yaml(&h));
    let out = h.sakusen_in(&other, &["tracks", "create", "Foreign"]);
    if out.code != 0 {
        fatalf!(h, "foreign track: {out:?}");
    }

    let listing = h.sakusen_json(&["tracks", "list", "--json"]);
    let order = slugs(&listing);
    if order != ["bee", "zed", "aaa", "mid"] {
        errorf!(h, "order: {order:?}");
    }
    let tracks = track_list(&listing);
    if tracks.len() != 4 {
        fatalf!(h, "listing: {listing}");
    }
    let bee = &tracks[0];
    let preview = bee["context_preview"].as_str().unwrap_or("");
    if preview.len() != 199 || !preview.bytes().all(|b| b == b'a') {
        errorf!(
            h,
            "preview must stop before the split character: {preview:?}"
        );
    }
    if bee["context_len"] != context.len() {
        errorf!(h, "context_len: {bee}");
    }
    if !bee["context"].as_str().unwrap_or("").is_empty() {
        errorf!(h, "list leaked full context: {bee}");
    }
    if bee["parent_slug"] != "zed" || tracks[1]["description"] != "zed desc" {
        errorf!(h, "list fields: {listing}");
    }
    let short = h.sakusen_json(&["tracks", "list", "-j"]);
    if slugs(&short) != order {
        errorf!(h, "-j differs: {short}");
    }
}

#[test]
fn TestTRACK_List_MCPForwardsProject() {
    let h = H::new();
    setup(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    create_track(&h, &["Here"]);
    let out = h.sakusen_in(&other, &["tracks", "create", "There"]);
    if out.code != 0 {
        setup_fail(&format!("create: {out:?}"));
    }
    let mcp = h.mcp();
    let here = mcp_json(&h, &mcp, "list_tracks", json!({}));
    if slugs(&here) != ["here"] {
        errorf!(h, "cwd project: {here}");
    }
    let there = mcp_json(&h, &mcp, "list_tracks", json!({"project_path": other}));
    if slugs(&there) != ["there"] {
        errorf!(h, "explicit project: {there}");
    }
}

#[test]
fn TestTRACK_List_Table() {
    let h = H::new();
    setup(&h);
    let empty = h.must_sakusen(&["tracks", "list"]);
    if empty.trim() != "No tracks found. Create one with 'sakusen tracks create <name>'." {
        errorf!(h, "empty list: {empty:?}");
    }

    let long = "x".repeat(45);
    create_track(&h, &["Root", "--global", "-c", "12345"]);
    create_track(
        &h,
        &[
            "Child",
            "--parent",
            "root",
            "-w",
            "simple",
            "--description",
            "two   spaced\nwords",
        ],
    );
    create_track(&h, &["Long", "--description", &long]);
    create_track(&h, &["Exact", "--description", &"y".repeat(40)]);
    let table = h.must_sakusen(&["tracks", "list"]);
    let lines: Vec<&str> = table.lines().collect();
    if lines.len() < 2 {
        fatalf!(h, "table: {table:?}");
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
        errorf!(h, "header: {:?}", lines[0]);
    }
    if !lines[1]
        .split_whitespace()
        .all(|cell| cell.chars().all(|c| c == '-'))
        || lines[1].split_whitespace().count() != 7
    {
        errorf!(h, "dash row: {:?}", lines[1]);
    }
    let row = |slug: &str| -> Vec<String> {
        lines
            .iter()
            .find(|l| l.split_whitespace().nth(1) == Some(slug))
            .map(|l| l.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    };
    let root = row("root");
    if root.get(2).map(String::as_str) != Some("global")
        || root.get(3).map(String::as_str) != Some("-")
        || root.get(4).map(String::as_str) != Some("-")
        || root.get(5).map(String::as_str) != Some("-")
        || root.get(6).map(String::as_str) != Some("5")
    {
        errorf!(h, "root row: {root:?}");
    }
    let child = row("child");
    if child.get(2).map(String::as_str) != Some("project")
        || child.get(3).map(String::as_str) != Some("root")
        || child.get(4).map(String::as_str) != Some("simple")
        || child.get(5).map(String::as_str) != Some("two")
        || child.get(6).map(String::as_str) != Some("spaced")
        || child.get(7).map(String::as_str) != Some("words")
    {
        errorf!(h, "child row: {child:?}");
    }
    let shortened = format!("{}...", "x".repeat(37));
    if row("long").get(5) != Some(&shortened) {
        errorf!(h, "long row: {:?}", row("long"));
    }
    if row("exact").get(5) != Some(&"y".repeat(40)) {
        errorf!(h, "40-byte description must stay whole: {:?}", row("exact"));
    }
}

#[test]
fn TestTRACK_Show_JSONChainAndRendered() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Sprint", "--global", "-c", "  sprint goal\n"]);
    create_track(&h, &["Empty", "--parent", "sprint", "-c", "   "]);
    create_track(&h, &["Leaf Item", "--parent", "empty", "-c", "leaf notes"]);

    let full = show(&h, "leaf-item");
    let chain: Vec<String> = full["chain"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| t["slug"].as_str().unwrap_or("").to_string())
        .collect();
    if chain != ["sprint", "empty", "leaf-item"] {
        errorf!(h, "chain: {chain:?}");
    }
    if full["chain"][0]["context"].as_str().unwrap_or("").trim() != "sprint goal" {
        errorf!(h, "chain contexts: {full}");
    }
    if full["track"]["slug"] != "leaf-item" {
        errorf!(h, "track part: {full}");
    }
    let want = "## Track: Sprint\n\nsprint goal\n\n## Track: Leaf Item\n\nleaf notes";
    if full["rendered_context"] != want {
        errorf!(h, "rendered_context: {:?}", full["rendered_context"]);
    }

    let mcp = h.mcp();
    let via_mcp = mcp_json(&h, &mcp, "get_track", json!({"track": "leaf-item"}));
    if via_mcp["rendered_context"] != want
        || via_mcp["chain"].as_array().map(Vec::len) != Some(3)
        || via_mcp["track"]["context"] != "leaf notes"
    {
        errorf!(h, "get_track: {via_mcp}");
    }
    let short = h.sakusen_json(&["tracks", "show", "leaf-item", "-j"]);
    if short["rendered_context"] != want {
        errorf!(h, "-j: {short}");
    }
}

#[test]
fn TestTRACK_Show_RenderedMatchesPrompt() {
    let h = H::new();
    h.write_config(&workflows_yaml(
        &h,
        "  - name: w\n    steps:\n      - {name: s, prompt: \"[{{track.context}}]\"}\n",
    ));
    h.start_daemon();
    create_track(&h, &["Base", "--global", "-c", "base notes"]);
    create_track(&h, &["Item", "--parent", "base", "-c", "item notes"]);
    create_task(&h, &["--track", "item"]);
    h.wait_status(1, "completed");
    let rendered = show(&h, "item")["rendered_context"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let prompt = h.captured_prompt(1, "s");
    if !prompt.contains(&format!("[{rendered}]")) {
        errorf!(h, "rendered {rendered:?} not in prompt {prompt:?}");
    }
}

#[test]
fn TestTRACK_Show_TimesInCliZone() {
    let h = H::with_env([("TZ", "Asia/Tokyo")]);
    setup(&h);
    create_track(&h, &["Item"]);
    let created = show(&h, "item")["track"]["created_at"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if !created.ends_with('Z') {
        errorf!(h, "want --json times in UTC, got {created:?}");
    }
    let tokyo = h.must_sakusen(&["tracks", "show", "item"]);
    let utc = h.sakusen_env([("TZ", "UTC")], &["tracks", "show", "item"]);
    for (text, suffix) in [(tokyo.as_str(), "+09:00"), (utc.stdout.as_str(), "Z")] {
        for label in ["Created:", "Updated:"] {
            let line = text.lines().find(|l| l.trim_start().starts_with(label));
            if !line.is_some_and(|l| l.ends_with(suffix)) {
                errorf!(h, "want {label} in the CLI's zone ({suffix}):\n{text}");
            }
        }
    }
}

#[test]
fn TestTRACK_Show_TextForm() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Base", "--global", "-c", "base notes"]);
    create_track(
        &h,
        &[
            "Item",
            "--parent",
            "base",
            "-w",
            "simple",
            "--description",
            "about item",
        ],
    );
    let id = track_id(&h, "item");
    let text = h.must_sakusen(&["tracks", "show", "item"]);
    if text.lines().next() != Some(format!("Track #{id}").as_str()) {
        errorf!(h, "first line: {text}");
    }
    for (label, value) in [
        ("Name", "Item"),
        ("Slug", "item"),
        ("Scope", "project"),
        ("Description", "about item"),
        ("Parent", "base"),
        ("Workflow", "simple"),
        ("Size", "0 bytes"),
    ] {
        if !has_field(&text, label, value) {
            errorf!(h, "missing {label}: {value} in\n{text}");
        }
    }
    let rfc3339 = Regex::new(
        r"(?m)^\s+(Created|Updated):\s+\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(Z|[+-]\d{2}:\d{2})$",
    )
    .expect("static regex");
    if rfc3339.find_iter(&text).count() != 2 {
        errorf!(h, "timestamps in\n{text}");
    }
    if !text.ends_with("\n\n## Track: Base\n\nbase notes\n") {
        errorf!(h, "rendered context must follow a blank line:\n{text}");
    }

    create_track(&h, &["Bare"]);
    let bare = h.must_sakusen(&["tracks", "show", "bare"]);
    for label in ["Description:", "Parent:", "Workflow:", "## Track"] {
        if bare.contains(label) {
            errorf!(h, "bare track prints {label}:\n{bare}");
        }
    }
    if !has_field(
        &h.must_sakusen(&["tracks", "show", "base"]),
        "Scope",
        "global",
    ) {
        errorf!(h, "global scope not printed");
    }
}

#[test]
fn TestTRACK_Show_Errors() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    mcp_fails(
        &h,
        &mcp,
        "blank",
        "get_track",
        json!({"track": "  "}),
        "track is required (slug or numeric ID)",
    );
    mcp_fails(
        &h,
        &mcp,
        "unknown",
        "get_track",
        json!({"track": "ghost"}),
        "get track failed: track \"ghost\" not found",
    );
    cli_fails(
        &h,
        "cli unknown",
        &["tracks", "show", "ghost"],
        "failed to get track: track \"ghost\" not found",
    );
}

#[test]
fn TestTRACK_SetContext_ReplaceAppendClear() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T", "-c", "first"]);

    let out = h.must_sakusen(&["tracks", "set-context", "t", "second"]);
    if out.trim() != "Track t context updated (replace)" {
        errorf!(h, "replace output: {out:?}");
    }
    if own_context(&h, "t") != "second" {
        errorf!(h, "replace: {:?}", own_context(&h, "t"));
    }

    let id = track_id(&h, "t").to_string();
    let out = h.must_sakusen(&["tracks", "set-context", &id, "--append", "third"]);
    if out.trim() != format!("Track {id} context updated (append)") {
        errorf!(h, "append output must echo the reference: {out:?}");
    }
    if own_context(&h, "t") != "second\n\nthird" {
        errorf!(h, "append: {:?}", own_context(&h, "t"));
    }

    h.must_sakusen(&["tracks", "set-context", "t", ""]);
    if !own_context(&h, "t").is_empty() {
        errorf!(h, "empty value must clear: {:?}", own_context(&h, "t"));
    }
    h.must_sakusen(&["tracks", "set-context", "t", "--append", "only"]);
    if own_context(&h, "t") != "only" {
        errorf!(h, "append to empty: {:?}", own_context(&h, "t"));
    }
}

#[test]
fn TestTRACK_SetContext_Stdin() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T"]);
    let out = h.sakusen_stdin("line one\nline two\n", &["tracks", "set-context", "t"]);
    if out.code != 0 {
        fatalf!(h, "stdin: {out:?}");
    }
    if own_context(&h, "t") != "line one\nline two" {
        errorf!(h, "stdin value: {:?}", own_context(&h, "t"));
    }
    let out = h.sakusen_stdin("more", &["tracks", "set-context", "t", "--append"]);
    if out.code != 0 {
        fatalf!(h, "stdin append: {out:?}");
    }
    if own_context(&h, "t") != "line one\nline two\n\nmore" {
        errorf!(h, "stdin append: {:?}", own_context(&h, "t"));
    }
}

#[test]
fn TestTRACK_SetContext_StdinKeepsLongLine() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T", "-c", "before"]);
    let long = "z".repeat(LONG_LINE_BYTES);
    let input = format!("head\n{long}\ntail\n");
    let out = h.sakusen_stdin(&input, &["tracks", "set-context", "t"]);
    if out.code != 0 {
        errorf!(h, "long line refused: {out:?}");
    }
    let got = own_context(&h, "t");
    if got != format!("head\n{long}\ntail") {
        errorf!(h, "long stdin value truncated to {} bytes", got.len());
    }
}

#[test]
fn TestTRACK_SetContext_Errors() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T", "-c", "keep"]);
    let want = "context is required (provide as argument or via stdin)";
    cli_fails(
        &h,
        "blank append",
        &["tracks", "set-context", "t", "--append", "   "],
        want,
    );
    let out = h.sakusen_stdin("\n", &["tracks", "set-context", "t", "--append"]);
    if out.code == 0 || !out.stderr.contains(want) {
        errorf!(h, "blank stdin append: {out:?}");
    }
    if own_context(&h, "t") != "keep" {
        errorf!(h, "failed append changed the context");
    }
    cli_fails(
        &h,
        "unknown track",
        &["tracks", "set-context", "ghost", "x"],
        "failed to set track context: track \"ghost\" not found",
    );
    for args in [
        vec!["tracks", "set-context"],
        vec!["tracks", "set-context", "t", "a", "b"],
    ] {
        if h.sakusen(&args).code == 0 {
            errorf!(h, "{args:?} accepted");
        }
    }
}

#[test]
fn TestTRACK_SetContext_ConcurrentAppendsAllLand() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T"]);
    std::thread::scope(|s| {
        for i in 0..12 {
            let h = &h;
            s.spawn(move || {
                let value = format!("note-{i}");
                let out = h.sakusen(&["tracks", "set-context", "t", "--append", &value]);
                if out.code != 0 {
                    errorf!(h, "append {i}: {out:?}");
                }
            });
        }
    });
    let got = own_context(&h, "t");
    for i in 0..12 {
        if !got.split("\n\n").any(|part| part == format!("note-{i}")) {
            errorf!(h, "note-{i} lost: {got:?}");
        }
    }
}

#[test]
fn TestTRACK_SetContext_BumpsUpdatedTimestamp() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T"]);
    let original = show(&h, "t")["track"]["updated_at"].clone();
    let mut n = 0;
    h.eventually(Duration::from_secs(10), "updated_at moves", || {
        n += 1;
        h.must_sakusen(&["tracks", "set-context", "t", &format!("v{n}")]);
        show(&h, "t")["track"]["updated_at"] != original
    });
}

#[test]
fn TestTRACK_SetDescription_ReplaceAndClear() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T", "-c", "ctx", "--description", "old"]);

    let out = h.must_sakusen(&["tracks", "set-description", "t", "new"]);
    if out.trim() != "Track t description updated" {
        errorf!(h, "output: {out:?}");
    }
    if description(&h, "t") != "new" || own_context(&h, "t") != "ctx" {
        errorf!(h, "after set: {}", show(&h, "t"));
    }

    let id = track_id(&h, "t").to_string();
    let out = h.must_sakusen(&["tracks", "set-description", &id, ""]);
    if out.trim() != format!("Track {id} description updated") {
        errorf!(h, "output must echo the reference: {out:?}");
    }
    if !description(&h, "t").is_empty() {
        errorf!(h, "empty value must clear: {:?}", description(&h, "t"));
    }
}

#[test]
fn TestTRACK_SetDescription_Stdin() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T", "--description", "old"]);
    let out = h.sakusen_stdin("one\ntwo\n", &["tracks", "set-description", "t"]);
    if out.code != 0 {
        fatalf!(h, "stdin: {out:?}");
    }
    if description(&h, "t") != "one\ntwo" {
        errorf!(h, "stdin value: {:?}", description(&h, "t"));
    }
}

#[test]
fn TestTRACK_SetDescription_StdinKeepsLongLine() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T", "--description", "old"]);
    let long = "q".repeat(LONG_LINE_BYTES);
    let input = format!("head\n{long}\n");
    let out = h.sakusen_stdin(&input, &["tracks", "set-description", "t"]);
    if out.code != 0 {
        errorf!(h, "long line refused: {out:?}");
    }
    let got = description(&h, "t");
    if got != format!("head\n{long}") {
        errorf!(h, "long stdin value truncated to {} bytes", got.len());
    }
}

#[test]
fn TestTRACK_SetDescription_Errors() {
    let h = H::new();
    setup(&h);
    cli_fails(
        &h,
        "unknown",
        &["tracks", "set-description", "ghost", "x"],
        "failed to set track description: track \"ghost\" not found",
    );
    for args in [
        vec!["tracks", "set-description"],
        vec!["tracks", "set-description", "t", "a", "b"],
    ] {
        if h.sakusen(&args).code == 0 {
            errorf!(h, "{args:?} accepted");
        }
    }
}

#[test]
fn TestTRACK_UpdateTrack_ArgumentChecks() {
    let h = H::new();
    setup(&h);
    let mcp = h.mcp();
    let cases = [
        (
            "no task",
            json!({"context": "x"}),
            "task_id is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)",
        ),
        (
            "no fields",
            json!({"task_id": 1}),
            "at least one of context or description must be supplied",
        ),
        (
            "empty context",
            json!({"task_id": 1, "context": ""}),
            "at least one of context or description must be supplied",
        ),
        (
            "blank description",
            json!({"task_id": 1, "description": "   "}),
            "description must not be empty",
        ),
        (
            "bad mode",
            json!({"task_id": 1, "context": "x", "context_mode": "Merge"}),
            "invalid context_mode \"Merge\": must be \"replace\" or \"append\"",
        ),
    ];
    for (label, args, want) in cases {
        mcp_fails(&h, &mcp, label, "update_track", args, want);
    }
}

#[test]
fn TestTRACK_UpdateTrack_WritesOwnTrack() {
    let h = H::new();
    h.write_config(&workflows_yaml(&h, TWO_STEPS));
    hold_step(&h, "a");
    h.start_daemon();
    create_track(&h, &["Mine", "-c", "seed", "--description", "old"]);
    create_track(&h, &["Bystander", "-c", "untouched"]);
    create_task(&h, &["--track", "mine"]);
    wait_held(&h);

    let mcp = h.mcp();
    mcp_ok_text(
        &h,
        &mcp,
        "default mode",
        json!({"task_id": 1, "context": "added"}),
        "ok: updated context (append) on task #1's track",
    );
    if own_context(&h, "mine") != "seed\n\nadded" {
        errorf!(h, "append default: {:?}", own_context(&h, "mine"));
    }
    mcp_ok_text(
        &h,
        &mcp,
        "description only",
        json!({"task_id": 1, "description": "fresh"}),
        "ok: updated description on task #1's track",
    );
    if description(&h, "mine") != "fresh" || own_context(&h, "mine") != "seed\n\nadded" {
        errorf!(h, "description only: {}", show(&h, "mine"));
    }
    mcp_ok_text(
        &h,
        &mcp,
        "both, mode normalized",
        json!({"task_id": 1, "context": "swap", "context_mode": " REPLACE ", "description": "both"}),
        "ok: updated context (replace) and description on task #1's track",
    );
    if own_context(&h, "mine") != "swap" || description(&h, "mine") != "both" {
        errorf!(h, "both: {}", show(&h, "mine"));
    }
    if own_context(&h, "bystander") != "untouched" {
        errorf!(h, "another track was written");
    }

    let env = h.mcp_with_env([("SAKUSEN_TASK_ID", "1"), ("SAKUSEN_STEP", "a")]);
    mcp_ok_text(
        &h,
        &env,
        "task id from env",
        json!({"context": "from env", "context_mode": "replace"}),
        "ok: updated context (replace) on task #1's track",
    );
    if own_context(&h, "mine") != "from env" {
        errorf!(h, "env task id: {:?}", own_context(&h, "mine"));
    }
    release(&h);
    h.wait_status(1, "completed");
}

#[test]
fn TestTRACK_UpdateTrack_ActiveStatusRules() {
    let h = H::new();
    h.write_config(&workflows_yaml(
        &h,
        "  - name: w\n    steps:\n      - {name: a, prompt: x, human: true}\n      - {name: b, prompt: x}\n  - name: quick\n    steps:\n      - {name: q, prompt: x}\n",
    ));
    h.start_daemon();
    create_track(&h, &["Mine"]);
    create_task(&h, &["-w", "w", "--track", "mine"]);
    h.wait_status(1, "awaiting-approval");
    let mcp = h.mcp();
    mcp_fails(
        &h,
        &mcp,
        "active status without a resolvable step",
        "update_track",
        json!({"task_id": 1, "context": "gated"}),
        "update track context failed: task #1 has no active step",
    );
    if !own_context(&h, "mine").is_empty() {
        errorf!(h, "refused write landed: {:?}", own_context(&h, "mine"));
    }

    create_task(&h, &["-w", "quick", "--track", "mine"]);
    h.wait_status(2, "completed");
    mcp_fails(
        &h,
        &mcp,
        "finished task",
        "update_track",
        json!({"task_id": 2, "context": "late"}),
        "task #2 has no active step (status completed)",
    );

    create_task(&h, &["-w", "quick"]);
    h.wait_status(3, "completed");
    mcp_fails(
        &h,
        &mcp,
        "trackless task",
        "update_track",
        json!({"task_id": 3, "context": "x"}),
        "task #3 has no track",
    );
}

#[test]
fn TestTRACK_Attach_BySlugIDAndGlobal() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Proj"]);
    create_track(&h, &["Glob", "--global"]);
    let proj_id = track_id(&h, "proj");
    let glob_id = track_id(&h, "glob");

    create_task(&h, &["--track", "proj"]);
    create_task(&h, &["--track", &proj_id.to_string()]);
    create_task(&h, &["--track", "glob"]);
    for (id, want) in [(1, proj_id), (2, proj_id), (3, glob_id)] {
        h.wait_status(id, "completed");
        if h.task(id)["track_id"] != want {
            errorf!(h, "task {id}: {}", h.task(id));
        }
    }

    let other = h.add_project(&simple_workflow_yaml(&h));
    let out = h.sakusen_in(
        &other,
        &["create", "--title", "t", "--track", "glob", "input"],
    );
    if out.code != 0 {
        fatalf!(h, "global track from another project: {out:?}");
    }
    if h.task(4)["track_id"] != glob_id {
        errorf!(h, "cross-project global attach: {}", h.task(4));
    }

    let mcp = h.mcp();
    let created = mcp_json(
        &h,
        &mcp,
        "create_task",
        json!({"input": "i", "title": "t", "workflow": "simple", "track": "proj"}),
    );
    if created["track_id"] != proj_id {
        errorf!(h, "create_task track: {created}");
    }
}

#[test]
fn TestTRACK_Attach_FailuresCreateNothing() {
    let h = H::new();
    setup(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    let out = h.sakusen_in(&other, &["tracks", "create", "Foreign"]);
    if out.code != 0 {
        fatalf!(h, "create foreign: {out:?}");
    }
    let foreign = h
        .sakusen_in(&other, &["tracks", "show", "foreign", "--json"])
        .stdout;
    let foreign: Value = match serde_json::from_str(&foreign) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode: {e}"),
    };
    let foreign_id = foreign["track"]["id"].to_string();

    cli_fails(
        &h,
        "unknown slug",
        &["create", "--title", "t", "--track", "ghost", "input"],
        "track \"ghost\" not found",
    );
    cli_fails(
        &h,
        "foreign id",
        &["create", "--title", "t", "--track", &foreign_id, "input"],
        &format!("track #{foreign_id} belongs to a different project"),
    );
    if task_exists(&h, 1) {
        errorf!(h, "a failed create left a task");
    }
}

#[test]
fn TestTRACK_Attach_NoneMeansTrackless() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T"]);
    for (id, value) in [(1, "none"), (2, " NoNe ")] {
        create_task(&h, &["--track", value]);
        h.wait_status(id, "completed");
        if !h.task(id)["track_id"].is_null() {
            errorf!(h, "{value:?} attached a track: {}", h.task(id));
        }
    }
}

#[test]
fn TestTRACK_Attach_ContinueKeepsTrack() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["T"]);
    let tid = track_id(&h, "t");
    create_task(&h, &["--track", "t"]);
    h.wait_status(1, "completed");
    let mcp = h.mcp();
    let (text, is_err) =
        mcp.must_call("continue_task", json!({"task_id": 1, "workflow": "simple"}));
    if is_err {
        fatalf!(h, "continue_task: {text}");
    }
    h.wait_stub("step", 2);
    h.wait_status(1, "completed");
    if h.task(1)["track_id"] != tid {
        errorf!(h, "continue changed the track: {}", h.task(1));
    }
}

#[test]
fn TestTRACK_UpdateTask_AttachMoveDetach() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["One"]);
    create_track(&h, &["Two"]);
    let (one, two) = (track_id(&h, "one"), track_id(&h, "two"));
    create_task(&h, &[]);
    h.wait_status(1, "completed");
    let workflow = workflow_of(&h, 1);

    let mcp = h.mcp();
    let got = mcp_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": 1, "track": "one"}),
    );
    if got["track_id"] != one {
        errorf!(h, "attach reply: {got}");
    }
    if h.task(1)["track_id"] != one {
        errorf!(h, "attach on a completed task: {}", h.task(1));
    }
    mcp_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": 1, "track": two.to_string()}),
    );
    if h.task(1)["track_id"] != two {
        errorf!(h, "move: {}", h.task(1));
    }
    if workflow_of(&h, 1) != workflow {
        errorf!(h, "track change altered the workflow");
    }
    mcp_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": 1, "track": " NONE "}),
    );
    if !h.task(1)["track_id"].is_null() {
        errorf!(h, "detach: {}", h.task(1));
    }
}

#[test]
fn TestTRACK_UpdateTask_Errors() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["One"]);
    let one = track_id(&h, "one");
    create_task(&h, &["--track", "one"]);
    h.wait_status(1, "completed");
    let mcp = h.mcp();
    mcp_fails(
        &h,
        &mcp,
        "whitespace",
        "update_task",
        json!({"task_id": 1, "track": "   "}),
        "track must not be empty",
    );
    mcp_fails(
        &h,
        &mcp,
        "unknown",
        "update_task",
        json!({"task_id": 1, "track": "ghost"}),
        "failed to update track: ",
    );
    if h.task(1)["track_id"] != one {
        errorf!(h, "failed update changed the track: {}", h.task(1));
    }
}

#[test]
fn TestTRACK_UpdateTask_ResolvesFromTaskProject() {
    let h = H::new();
    setup(&h);
    create_task(&h, &[]);
    h.wait_status(1, "completed");
    let other = h.add_project(&simple_workflow_yaml(&h));
    let out = h.sakusen_in(&other, &["tracks", "create", "Foreign"]);
    if out.code != 0 {
        fatalf!(h, "create foreign: {out:?}");
    }
    let mcp = h.mcp();
    mcp_fails(
        &h,
        &mcp,
        "other project's slug",
        "update_task",
        json!({"task_id": 1, "track": "foreign"}),
        "failed to update track: track \"foreign\" not found",
    );
}

#[test]
fn TestTRACK_UpdateTask_RetryUsesNewTrack() {
    let h = H::new();
    h.write_config(&workflows_yaml(
        &h,
        "  - name: w\n    steps:\n      - {name: a, prompt: \"OWN[{{track.own_context}}]\"}\n",
    ));
    h.start_daemon();
    create_track(&h, &["First", "-c", "first-notes"]);
    create_track(&h, &["Second", "-c", "second-notes"]);
    let second_id = track_id(&h, "second").to_string();
    create_task(&h, &["--track", "first"]);
    h.wait_status(1, "completed");

    let mcp = h.mcp();
    mcp_json(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": 1, "track": "second"}),
    );
    let (text, is_err) = mcp.must_call("retry_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "retry_task: {text}");
    }
    h.wait_stub("step", 2);
    h.wait_status(1, "completed");
    let prompt = h.captured_prompt(1, "a");
    if !prompt.contains("OWN[second-notes]") || prompt.contains("first-notes") {
        errorf!(h, "relaunched prompt: {prompt:?}");
    }
    let calls = h.stub_calls("step");
    if calls.last().and_then(|c| c.env.get("SAKUSEN_TRACK_ID")) != Some(&second_id) {
        errorf!(h, "relaunched env: {:?}", calls.last());
    }
}

const FANOUT_PARENT: &str = "  - name: parent\n    steps:\n      - name: units\n        fanout:\n          nodes:\n            - {name: n, workflow: child, input: unit}\n  - name: child\n    steps:\n      - {name: cwork, prompt: p}\n";

#[test]
fn TestTRACK_Inheritance_FanoutChildTakesParentTrack() {
    let h = H::new();
    h.write_config(&workflows_yaml(&h, FANOUT_PARENT));
    h.start_daemon();
    create_track(&h, &["T"]);
    let tid = track_id(&h, "t");
    create_task(&h, &["-w", "parent", "--track", "t"]);
    wait_task_exists(&h, 2);
    if h.task(2)["track_id"] != tid {
        errorf!(h, "fan-out child: {}", h.task(2));
    }
}

#[test]
fn TestTRACK_Inheritance_FanoutChildTracklessWithParent() {
    let h = H::new();
    h.write_config(&workflows_yaml(&h, FANOUT_PARENT));
    h.start_daemon();
    create_task(&h, &["-w", "parent"]);
    wait_task_exists(&h, 2);
    if !h.task(2)["track_id"].is_null() {
        errorf!(h, "fan-out child of a trackless parent: {}", h.task(2));
    }
}

#[test]
fn TestTRACK_Inheritance_SuspendToolPathRemoved() {
    let h = H::new();
    setup(&h);
    let tools = h.mcp().must_list_tools();
    if tools.iter().any(|t| t == "create_tasks_and_wait") {
        errorf!(h, "create_tasks_and_wait still advertised: {tools:?}");
    }
}

#[test]
fn TestTRACK_TaskInfo_ShowsTrack() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Shown"]);
    let tid = track_id(&h, "shown");
    create_task(&h, &["--track", "shown"]);
    create_task(&h, &[]);
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");

    let tracked = h.task(1);
    if tracked["track_id"] != tid || tracked["track"] != "shown" {
        errorf!(h, "tracked info: {tracked}");
    }
    let plain = h.task(2);
    if !plain["track_id"].is_null() || !plain["track"].as_str().unwrap_or("").is_empty() {
        errorf!(h, "trackless info: {plain}");
    }
    let text = h.must_sakusen(&["tasks", "1"]);
    if !has_field(&text, "Track", "shown") {
        errorf!(h, "detail lacks Track line:\n{text}");
    }
    let text = h.must_sakusen(&["tasks", "2"]);
    if text.contains("Track:") {
        errorf!(h, "trackless detail prints Track:\n{text}");
    }
}

#[test]
fn TestTRACK_TaskInfo_ListTasksFilter() {
    let h = H::new();
    setup(&h);
    create_track(&h, &["Wanted"]);
    create_track(&h, &["Other"]);
    let tid = track_id(&h, "wanted").to_string();
    create_task(&h, &["--track", "wanted"]);
    create_task(&h, &["--track", "other"]);
    create_task(&h, &[]);
    for id in 1..=3 {
        h.wait_status(id, "completed");
    }
    let mcp = h.mcp();
    for filter in ["wanted", " WANTED ", tid.as_str()] {
        let listing = mcp_json(&h, &mcp, "list_tasks", json!({"track": filter}));
        let tasks = listing["tasks"].as_array().cloned().unwrap_or_default();
        let ids: Vec<i64> = tasks.iter().filter_map(|t| t["id"].as_i64()).collect();
        if ids != [1] {
            errorf!(h, "filter {filter:?}: {listing}");
        }
    }
}

#[test]
fn TestTRACK_Workflow_Precedence() {
    let h = H::new();
    h.write_config(&workflows_yaml(&h, THREE_WORKFLOWS));
    h.start_daemon();
    create_track(&h, &["With", "-w", "alt"]);
    create_track(&h, &["Without"]);

    create_task(&h, &["--track", "with"]);
    create_task(&h, &["--track", "with", "-w", "other"]);
    create_task(&h, &["--track", "without"]);
    create_task(&h, &[]);
    for id in 1..=4 {
        h.wait_status(id, "completed");
    }
    if workflow_of(&h, 1) != "alt" {
        errorf!(h, "track workflow not selected: {}", h.task(1));
    }
    if !h.captured_prompt(1, "s").contains("alt-prompt") {
        errorf!(h, "alt prompt did not run");
    }
    if workflow_of(&h, 2) != "other" {
        errorf!(h, "explicit workflow must win: {}", h.task(2));
    }
    let prompt = h.captured_prompt(3, "s");
    if !prompt.contains("simple-prompt") {
        errorf!(h, "track with no workflow must use the default: {prompt:?}");
    }
    let prompt = h.captured_prompt(4, "s");
    if !prompt.contains("simple-prompt") {
        errorf!(
            h,
            "track workflow became the remembered default: {prompt:?}"
        );
    }
}

#[test]
fn TestTRACK_Workflow_HiddenTrackWorkflowSelected() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    create_task(&h, &[]);
    h.wait_status(1, "completed");

    let dir = h.project_dir.clone();
    write_track_workflow(&h, &dir, "payments-api", "impl.yml", "track-workflow-step");
    create_track(&h, &["Payments API", "--workflow", "payments-api:impl"]);
    create_task(&h, &["--track", "payments-api"]);
    h.wait_status(2, "completed");
    if workflow_of(&h, 2) != "payments-api:impl" {
        errorf!(h, "task workflow: {}", h.task(2));
    }
    if !h.captured_prompt(2, "s").contains("track-workflow-step") {
        errorf!(h, "track workflow prompt did not run");
    }
}

#[test]
fn TestTRACK_Files_ProjectAndGlobalTiers() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let (dir, home) = (h.project_dir.clone(), h.home.clone());
    write_track_workflow(&h, &dir, "local", "impl.yml", "local-prompt");
    write_track_workflow(&h, &dir, "local", "second.yaml", "second-prompt");
    write_track_workflow(&h, &home, "shared", "ops.yml", "global-prompt");
    write_track_workflow(&h, &home, "both", "dup.yml", "global-dup");
    write_track_workflow(&h, &dir, "both", "dup.yml", "project-dup");
    h.write_file(".sakusen/tracks/stray.txt", "not a directory\n");
    h.start_daemon();

    let mcp = h.mcp();
    let listing = mcp_json(&h, &mcp, "list_workflows", json!({}));
    let names: Vec<String> = listing["workflows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| w["name"].as_str().unwrap_or("").to_string())
        .collect();
    for want in ["local:impl", "local:second", "shared:ops", "both:dup"] {
        if !names.iter().any(|n| n == want) {
            errorf!(h, "list_workflows lacks {want}: {names:?}");
        }
    }
    if names.iter().filter(|n| *n == "both:dup").count() != 1 {
        errorf!(h, "shadowed name registered twice: {names:?}");
    }

    let cases = [
        ("local:second", "second-prompt"),
        ("shared:ops", "global-prompt"),
        ("both:dup", "project-dup"),
    ];
    for (i, (name, want)) in cases.iter().enumerate() {
        let id = i as i64 + 1;
        create_task(&h, &["-w", name]);
        h.wait_status(id, "completed");
        let prompt = h.captured_prompt(id, "s");
        if !prompt.contains(want) {
            errorf!(h, "{name}: prompt {prompt:?}, want {want:?}");
        }
    }
}

#[test]
fn TestTRACK_Files_NeverImplicitDefault() {
    let h = H::new();
    h.write_config(&format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: {:?}}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\n",
        h.stub_path
    ));
    let dir = h.project_dir.clone();
    write_track_workflow(&h, &dir, "only", "impl.yml", "hidden-prompt");
    h.start_daemon();
    create_task(&h, &[]);
    h.wait_status(1, "failed");
    if workflow_of(&h, 1) == "only:impl" {
        errorf!(h, "hidden workflow became the default: {}", h.task(1));
    }
    let calls = h.stub_calls("step");
    if calls.iter().any(|c| c.step == "s") {
        errorf!(h, "hidden workflow's step ran: {calls:?}");
    }
}

#[test]
fn TestTRACK_Files_LoadErrors() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let tracks = format!("{}/.sakusen/tracks", h.project_dir);
    let good = "steps:\n  - {name: s, prompt: p}\n";
    let cases: [(&str, &str, &str, &str); 4] = [
        (
            "bad directory",
            "Not_Kebab/workflows/x.yml",
            good,
            "tracks: invalid track directory name \"Not_Kebab\" (must be kebab-case)",
        ),
        (
            "subdirectory",
            "ok/workflows/nested/x.yml",
            good,
            "subdirectories not supported",
        ),
        (
            "extension",
            "ok/workflows/x.txt",
            good,
            "invalid file extension",
        ),
        ("invalid workflow", "ok/workflows/x.yml", "steps: []\n", ""),
    ];
    for (label, rel, body, want) in cases {
        h.write_file(&format!("{tracks}/{rel}"), body);
        let out = h.sakusen(&["tracks", "list"]);
        if out.code == 0 || !out.stderr.contains(want) {
            errorf!(h, "{label}: {out:?}, want failure containing {want:?}");
        }
        if let Err(e) = fs::remove_dir_all(&tracks) {
            fatalf!(h, "clean {tracks}: {e}");
        }
    }
}

#[test]
fn TestTRACK_Files_NameCollision() {
    let h = H::new();
    let yaml = workflows_yaml(
        &h,
        "  - name: \"pay:impl\"\n    steps:\n      - {name: s, prompt: p}\n",
    );
    h.write_config(&yaml);
    let dir = h.project_dir.clone();
    write_track_workflow(&h, &dir, "pay", "impl.yml", "p");
    let out = h.sakusen(&["tracks", "list"]);
    let want = "tracks: workflow \"pay:impl\" collides with an existing workflow";
    if out.code == 0 || !out.stderr.contains(want) {
        errorf!(h, "collision: {out:?}");
    }
}

#[test]
fn TestTRACK_Fresh_AddAndRemoveWithoutRestart() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    create_task(&h, &[]);
    h.wait_status(1, "completed");
    let dir = h.project_dir.clone();

    for (slug, file, name, id) in [
        ("a-track", "impl.yml", "a-track:impl", 2),
        ("b-track", "x.yaml", "b-track:x", 3),
    ] {
        write_track_workflow(&h, &dir, slug, file, "fresh-prompt");
        create_task(&h, &["-w", name]);
        h.wait_status(id, "completed");
        if !h.captured_prompt(id, "s").contains("fresh-prompt") {
            errorf!(h, "{name}: added workflow did not run");
        }
    }

    let removed = format!("{dir}/.sakusen/tracks/a-track/workflows/impl.yml");
    if let Err(e) = fs::remove_file(&removed) {
        fatalf!(h, "remove {removed}: {e}");
    }
    cli_fails(
        &h,
        "removed workflow",
        &["create", "--title", "t", "-w", "a-track:impl", "input"],
        "unknown workflow \"a-track:impl\"",
    );
}

#[test]
fn TestTRACK_Prompt_ChainOwnAndEnv() {
    let h = H::new();
    h.write_config(&workflows_yaml(
        &h,
        "  - name: w\n    steps:\n      - {name: s, prompt: \"CHAIN[{{track.context}}] OWN[{{track.own_context}}]\"}\n",
    ));
    h.start_daemon();
    create_track(&h, &["Sprint 12", "--global", "-c", " sprint goal "]);
    create_track(&h, &["Blank", "--parent", "sprint-12"]);
    create_track(&h, &["Payments", "--parent", "blank", "-c", "seed\n"]);
    let tid = track_id(&h, "payments").to_string();

    create_task(&h, &["--track", "payments"]);
    create_task(&h, &[]);
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");

    let prompt = h.captured_prompt(1, "s");
    if !prompt.contains("CHAIN[## Track: Sprint 12\n\nsprint goal\n\n## Track: Payments\n\nseed]") {
        errorf!(h, "chain: {prompt:?}");
    }
    if !prompt.contains("OWN[seed") || prompt.contains("OWN[## Track") {
        errorf!(h, "own context: {prompt:?}");
    }
    let empty = h.captured_prompt(2, "s");
    if !empty.contains("CHAIN[] OWN[]") {
        errorf!(h, "trackless prompt: {empty:?}");
    }

    let calls = h.stub_calls("step");
    let env_of = |id: &str| {
        calls
            .iter()
            .find(|c| c.env.get("SAKUSEN_TASK_ID").map(String::as_str) == Some(id))
    };
    match env_of("1") {
        Some(c) if c.env.get("SAKUSEN_TRACK_ID") == Some(&tid) => {}
        other => errorf!(h, "tracked env: {other:?}"),
    }
    match env_of("2") {
        Some(c) if !c.env.contains_key("SAKUSEN_TRACK_ID") => {}
        other => errorf!(h, "trackless env: {other:?}"),
    }
}

#[test]
fn TestTRACK_Prompt_MidRunWriteReachesLaterStep() {
    let h = H::new();
    h.write_config(&workflows_yaml(&h, TWO_STEPS));
    hold_step(&h, "a");
    h.start_daemon();
    create_track(&h, &["T", "-c", "before"]);
    create_task(&h, &["--track", "t"]);
    wait_held(&h);
    h.must_sakusen(&["tracks", "set-context", "t", "written mid run"]);
    release(&h);
    h.wait_status(1, "completed");
    let prompt = h.captured_prompt(1, "b");
    if !prompt.contains("OWN[written mid run]") {
        errorf!(h, "later step: {prompt:?}");
    }
}

#[test]
fn TestTRACK_Prompt_RetrySeesNewContext() {
    let h = H::new();
    h.write_config(&workflows_yaml(
        &h,
        "  - name: w\n    steps:\n      - {name: a, prompt: \"OWN[{{track.own_context}}]\"}\n",
    ));
    h.start_daemon();
    create_track(&h, &["T", "-c", "before"]);
    let tid = track_id(&h, "t");
    create_task(&h, &["--track", "t"]);
    h.wait_status(1, "completed");
    h.must_sakusen(&["tracks", "set-context", "t", "after-retry"]);
    let mcp = h.mcp();
    let (text, is_err) = mcp.must_call("retry_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "retry_task: {text}");
    }
    h.wait_stub("step", 2);
    h.wait_status(1, "completed");
    let prompt = h.captured_prompt(1, "a");
    if !prompt.contains("OWN[after-retry]") {
        errorf!(h, "retried prompt: {prompt:?}");
    }
    if h.task(1)["track_id"] != tid {
        errorf!(h, "retry changed the track: {}", h.task(1));
    }
}

#[test]
fn TestTRACK_Prompt_MergeConflictAgentGetsTrackID() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.hook(
        "implementing",
        "printf task > conflict.txt\nroot=\"$SAKUSEN_PROJECT_PATH\"\nprintf main > \"$root/conflict.txt\"\ngit -C \"$root\" add conflict.txt\ngit -C \"$root\" commit -qm \"main side\"\n",
    );
    h.hook(
        "resolve-conflicts",
        "printf merged > conflict.txt\ngit add conflict.txt\n",
    );
    h.start_daemon();
    create_track(&h, &["T"]);
    let tid = track_id(&h, "t").to_string();
    create_task(&h, &["--track", "t"]);
    h.wait_status(1, "completed");
    let calls = h.stub_calls("merge_conflict");
    if calls.len() != 1 || calls[0].env.get("SAKUSEN_TRACK_ID") != Some(&tid) {
        errorf!(h, "merge-conflict agent env: {calls:?}");
    }
}

#[test]
fn TestTRACK_ProjectRemoval_DeletesItsTracksOnly() {
    let h = H::new();
    setup(&h);
    let other = h.add_project(&simple_workflow_yaml(&h));
    create_track(&h, &["Glob", "--global"]);
    let out = h.sakusen_in(&other, &["tracks", "create", "Doomed"]);
    if out.code != 0 {
        fatalf!(h, "create doomed: {out:?}");
    }
    let doomed: Value = match serde_json::from_str(
        &h.sakusen_in(&other, &["tracks", "show", "doomed", "--json"])
            .stdout,
    ) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "decode: {e}"),
    };
    let doomed_id = doomed["track"]["id"].to_string();

    h.must_sakusen(&["projects", "remove", &other, "--yes"]);

    let out = h.sakusen(&["tracks", "show", &doomed_id]);
    if out.code == 0
        || !out
            .stderr
            .contains(&format!("track #{doomed_id} not found"))
    {
        errorf!(h, "project track survived: {out:?}");
    }
    if h.sakusen(&["tracks", "show", "glob"]).code != 0 {
        errorf!(h, "global track removed with the project");
    }
    let out = h.sakusen_in(&other, &["tracks", "list", "--json"]);
    let listing: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    if slugs(&listing) != ["glob"] {
        errorf!(h, "re-registered project must only see globals: {out:?}");
    }
}
