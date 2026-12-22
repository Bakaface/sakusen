#![allow(non_snake_case)]
use conformance::prelude::*;

const BASE: &str = "default_agent: a\nagents:\n  a:\n    command: \"true\"\n";
const WORKFLOW: &str = "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: p\n";

fn config(extra: &str) -> String {
    format!("{BASE}{WORKFLOW}{extra}")
}

fn run_yaml(h: &H, extra: &str) -> String {
    format!(
        "{}{extra}",
        simple_workflow_yaml(h).replace("on_complete: merge\n", "")
    )
}

fn write(h: &H, yaml: &str) {
    h.write_file(".sakusen.yml", yaml);
}

fn validate(h: &H, args: &[&str]) -> (String, i32) {
    let mut all = vec!["validate"];
    all.extend_from_slice(args);
    let out = h.sakusen(&all);
    (format!("{}{}", out.stdout, out.stderr), out.code)
}

fn validate_fails(h: &H, label: &str, want: &str, args: &[&str]) {
    let (out, code) = validate(h, args);
    if code == 0 || !out.contains(want) {
        errorf!(
            h,
            "{label}: validate exit {code}, want failure containing {want:?}\n{out}"
        );
    }
}

fn validate_ok(h: &H, label: &str, args: &[&str]) -> String {
    let (out, code) = validate(h, args);
    if code != 0 {
        errorf!(h, "{label}: validate exit {code}, want valid\n{out}");
    }
    out
}

fn load_fails(h: &H, label: &str, want: &str) {
    let out = h.sakusen(&["version"]);
    if out.code == 0
        || !out.stderr.contains("failed to load config: ")
        || !out.stderr.contains(want)
    {
        errorf!(
            h,
            "{label}: load exit {}, want failure containing {want:?}\n{}",
            out.code,
            out.stderr
        );
    }
}

fn load_ok(h: &H, label: &str) {
    let out = h.sakusen(&["version"]);
    if out.code != 0 {
        errorf!(h, "{label}: load exit {} stderr={:?}", out.code, out.stderr);
    }
}

fn str_field(task: &Value, key: &str) -> String {
    task[key].as_str().unwrap_or("").to_string()
}

fn read(h: &H, path: &str) -> String {
    match std::fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    }
}

/// Creates a git repository under the root for `sakusen init` to scaffold.
fn init_dir(h: &H, name: &str) -> String {
    let dir = format!("{}/{name}", h.root);
    h.write_file(&format!("{dir}/.keep"), "");
    h.must_git_in(&dir, &["init", "-q"]);
    dir
}

fn hold(h: &H, step: &str, name: &str) {
    h.hook(
        step,
        &format!(
            "i=0; while [ ! -f '{}/release-{name}' ] && [ $i -lt 1600 ]; do sleep 0.05; i=$((i+1)); done",
            h.root
        ),
    );
}

fn release(h: &H, name: &str) {
    h.write_file(&format!("{}/release-{name}", h.root), "go\n");
}

const REMOVED: &[(&str, &str, &str)] = &[
    (
        "claude",
        "claude:\n  flags: x\n",
        "the `claude:` block was removed: define agents under the top-level `agents:` map instead (run `sakusen init` in a fresh project for scaffolded claude agent records)",
    ),
    (
        "yolo",
        "yolo: false\n",
        "`yolo:` was removed with the `claude:` block: put permission flags (e.g. --dangerously-skip-permissions) directly in your agent's `command`",
    ),
    (
        "system_prompt",
        "system_prompt: x\n",
        "`system_prompt:` was removed: bake system-prompt flags into your agent's `command` (e.g. claude --append-system-prompt \"...\") or fold the text into step prompts",
    ),
    (
        "allowed_summarization_models",
        "allowed_summarization_models: [a]\n",
        "`allowed_summarization_models` was removed: summarization now runs the top-level `summarizer:` command; pick the model inside that command",
    ),
    (
        "periodic",
        "periodic: []\n",
        "`periodic:` was removed: declare the steps under `workflows:` and bind them with a `routines:` entry (`- name: <name>` + `workflow: <workflow>`), which also carries the cadence, pins and priority",
    ),
    (
        "merge_conflict_agent",
        "merge_conflict_agent: a\n",
        "`merge_conflict_agent:` was removed: set `agent:` inside the top-level `merge_conflicts:` block instead (it also holds the resolver's `timeout:` and `prompt:`)",
    ),
];

#[test]
fn TestCFG_Shapes_LoadIgnoresUnknownKeys() {
    let h = H::new();
    write(&h, &config("nonsense_key: 1\n"));
    load_ok(&h, "project");
    write(&h, &config(""));
    h.write_file(&format!("{}/.sakusen.yml", h.home), "nonsense_key: 1\n");
    load_ok(&h, "home file");
    h.write_global_config("nonsense_key: 1\n");
    load_ok(&h, "daemon file");
}

#[test]
fn TestCFG_Shapes_ValidateRejectsUnknownKeys() {
    let h = H::new();
    for (label, extra) in [
        ("typo", "worktree_sync_paths: {}\n"),
        ("top", "nonsense_key: 1\n"),
        ("options", "options:\n  bogus: true\n"),
        ("notifications", "notifications:\n  bogus: true\n"),
        ("tmux", "tmux:\n  bogus: 1\n"),
        ("merge", "merge:\n  bogus: 1\n"),
        ("merge_conflicts", "merge_conflicts:\n  bogus: 1\n"),
        ("summarizer", "summarizer:\n  bogus: 1\n"),
        ("agent", "agents:\n  b:\n    command: x\n    bogus: 1\n"),
    ] {
        let body = if label == "agent" {
            format!("{WORKFLOW}{extra}")
        } else {
            config(extra)
        };
        write(&h, &body);
        validate_fails(&h, label, "parse yaml: ", &[]);
    }
}

#[test]
fn TestCFG_Shapes_ValidateToleratesGitRoutinesAndSyncMapUnknowns() {
    let h = H::new();
    for (label, extra) in [
        ("git", "git:\n  bogus: 1\n"),
        (
            "routine",
            "routines:\n  - name: r\n    workflow: w\n    bogus: 1\n",
        ),
        (
            "sync map",
            "worktree-sync-paths:\n  copy: [a]\n  bogus: 1\n",
        ),
    ] {
        write(&h, &config(extra));
        validate_ok(&h, label, &[]);
    }
}

#[test]
fn TestCFG_Shapes_EmptyFile() {
    let h = H::new();
    write(&h, "");
    validate_fails(&h, "empty", "parse yaml: EOF", &[]);
    load_ok(&h, "empty");
}

#[test]
fn TestCFG_Shapes_EnumsCheckedOnlyByValidate() {
    let h = H::new();
    for (extra, want) in [
        (
            "on_complete: bogus\n",
            r#"on_complete: invalid value "bogus" (must be "commit", "merge", or "none")"#,
        ),
        (
            "default_priority: bogus\n",
            r#"default_priority: invalid value "bogus" (must be "low", "medium", "high", or "urgent")"#,
        ),
        (
            "tmux_nested_attach_behavior: bogus\n",
            r#"tmux_nested_attach_behavior: invalid value "bogus" (must be "switch" or "nest")"#,
        ),
    ] {
        write(&h, &config(extra));
        load_ok(&h, extra);
        validate_fails(&h, extra, want, &[]);
        validate_fails(&h, extra, want, &["--file-only"]);
    }
}

#[test]
fn TestCFG_Shapes_WarningsDoNotFailValidate() {
    let h = H::new();
    write(
        &h,
        &config("routines:\n  - name: r\n    workflow: w\n    cadence: \"@every 10s\"\n"),
    );
    let out = validate_ok(&h, "sub-minute cadence", &[]);
    let want = r#"routine "r": sub-minute cadence "@every 10s" is observed at the scheduler's ~30s tick resolution, not to the second"#;
    if !out.contains(want) {
        errorf!(h, "validate output {out:?}, want warning {want:?}");
    }
}

#[test]
fn TestCFG_Shapes_VerificationKeyRemoved() {
    let h = H::new();
    write(&h, &config("verification:\n  max_retries: 1\n"));
    validate_fails(&h, "verification", "parse yaml: ", &[]);
}

#[test]
fn TestCFG_Removed_RejectedByLoadWithPathPrefix() {
    let h = H::new();
    let path = format!("{}/.sakusen.yml", h.project_dir);
    for (key, extra, message) in REMOVED {
        write(&h, &config(extra));
        load_fails(&h, key, &format!("{path}: {message}"));
    }
}

#[test]
fn TestCFG_Removed_RejectedByValidateBeforeUnknownKeyError() {
    let h = H::new();
    for (key, extra, message) in REMOVED {
        write(&h, &config(extra));
        validate_fails(&h, key, message, &[]);
        let (out, _) = validate(&h, &[]);
        if out.contains("parse yaml") {
            errorf!(h, "{key}: unknown-key error took precedence: {out}");
        }
    }
}

#[test]
fn TestCFG_Removed_RejectedInGlobalFiles() {
    let h = H::new();
    write(&h, &config(""));
    let home_file = format!("{}/.sakusen.yml", h.home);
    let daemon_file = format!("{}/sakusen/config.yaml", h.home);
    for (key, extra, message) in REMOVED {
        h.write_file(&home_file, extra);
        h.write_global_config("");
        load_fails(&h, key, &format!("{home_file}: {message}"));
        h.write_file(&home_file, "");
        h.write_global_config(extra);
        load_fails(&h, key, &format!("{daemon_file}: {message}"));
    }
}

#[test]
fn TestCFG_Removed_InvalidDocumentReportsItsOwnParseResult() {
    let h = H::new();
    for (label, body) in [("bad yaml", "claude: [\n"), ("sequence root", "- claude\n")] {
        write(&h, body);
        validate_fails(&h, label, "parse yaml: ", &[]);
        let (out, _) = validate(&h, &[]);
        if out.contains("was removed") {
            errorf!(h, "{label}: removed-key check ran: {out}");
        }
    }
}

#[test]
fn TestCFG_MaxWorkers_ScaffoldedByInit() {
    let h = H::new();
    let dir = init_dir(&h, "scaffold");
    let out = h.sakusen_in(&dir, &["init"]);
    if out.code != 0 {
        fatalf!(h, "init: exit {} stderr={:?}", out.code, out.stderr);
    }
    let body = read(&h, &format!("{dir}/.sakusen.yml"));
    if !body.lines().any(|l| l == "max_workers: 3") {
        errorf!(h, "scaffold lacks max_workers: 3:\n{body}");
    }
}

#[test]
fn TestCFG_MaxWorkers_DefaultIsThree() {
    let h = H::new();
    h.write_config(&run_yaml(&h, ""));
    hold(&h, "implementing", "w");
    h.start_daemon();
    for title in ["one", "two", "three", "four"] {
        h.must_sakusen(&["create", "--title", title, title]);
    }
    h.eventually(Duration::from_secs(15), "three agents started", || {
        h.stub_calls("step").len() == 3
    });
    h.consistently(Duration::from_secs(1), "the default limit holds", || {
        h.stub_calls("step").len() == 3
    });
    release(&h, "w");
    for id in 1..=4 {
        h.wait_status(id, "completed");
    }
}

#[test]
fn TestCFG_MaxWorkers_NonPositiveInherits() {
    let h = H::new();
    h.write_global_config("max_workers: 1\n");
    h.write_config(&run_yaml(&h, "max_workers: -2\n"));
    hold(&h, "implementing", "w");
    h.start_daemon();
    for title in ["one", "two"] {
        h.must_sakusen(&["create", "--title", title, title]);
    }
    h.eventually(Duration::from_secs(15), "one agent started", || {
        h.stub_calls("step").len() == 1
    });
    h.consistently(Duration::from_secs(1), "the inherited limit holds", || {
        h.stub_calls("step").len() == 1
    });
    release(&h, "w");
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");
}

#[test]
fn TestCFG_DefaultPriority_ValidValuesAccepted() {
    let h = H::new();
    for value in ["low", "medium", "high", "urgent", "\"\""] {
        write(&h, &config(&format!("default_priority: {value}\n")));
        validate_ok(&h, value, &[]);
    }
}

#[test]
fn TestCFG_DefaultPriority_AppliedAtTaskCreation() {
    let h = H::new();
    h.write_config(&run_yaml(&h, "default_priority: high\n"));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    let priority = str_field(&h.task(1), "priority");
    if priority != "high" {
        errorf!(
            h,
            "priority = {priority:?}, want the configured default \"high\""
        );
    }
}

#[test]
fn TestCFG_PollInterval_UnparseableFailsLoad() {
    let h = H::new();
    let want = r#"invalid poll_interval "nope": "#;
    write(&h, &config("poll_interval: nope\n"));
    load_fails(&h, "project", want);
    validate_fails(&h, "project merged", want, &[]);
    validate_ok(&h, "file-only", &["--file-only"]);

    write(&h, &config(""));
    h.write_global_config("poll_interval: nope\n");
    load_fails(&h, "daemon file", want);
}

#[test]
fn TestCFG_PollInterval_NonPositiveIgnored() {
    let h = H::new();
    for value in ["0s", "-1s"] {
        write(&h, &config(&format!("poll_interval: {value}\n")));
        load_ok(&h, value);
        h.write_global_config(&format!("poll_interval: {value}\n"));
        load_ok(&h, value);
    }
}

#[test]
fn TestCFG_Git_DefaultTemplateBaseAndCommitAction() {
    let h = H::new();
    h.write_config(&run_yaml(&h, "").replace("git:\n  base_branch: main\n", ""));
    h.hook("implementing", "echo done > landed.txt");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "My Task", "--slug", "my-task", "do it"]);
    h.wait_status(1, "completed");
    let branch = str_field(&h.task(1), "branch");
    if branch != "sakusen/1-my-task" {
        errorf!(h, "branch = {branch:?}, want sakusen/1-my-task");
    }
    if h.git(&["show", "main:landed.txt"]).code == 0 {
        errorf!(h, "the default commit action merged into main");
    }
    if h.git(&["show", &format!("{branch}:landed.txt")]).code != 0 {
        errorf!(h, "the task branch {branch} lacks the agent's commit");
    }
}

#[test]
fn TestCFG_Git_BranchTemplateCopiesOtherText() {
    let h = H::new();
    h.write_config(&run_yaml(&h, "").replace(
        "git:\n  base_branch: main\n",
        "git:\n  base_branch: main\n  branch_template: \"feat/x-{{task_id}}/{{task_slug}}\"\n",
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "My Task", "--slug", "my-task", "do it"]);
    h.wait_status(1, "completed");
    let branch = str_field(&h.task(1), "branch");
    if branch != "feat/x-1/my-task" {
        errorf!(h, "branch = {branch:?}, want feat/x-1/my-task");
    }
}

#[test]
fn TestCFG_Git_RemovedOnCompleteKeyRejected() {
    let h = H::new();
    let want = r"git.on_complete was moved to the top level: replace `git:\n  on_complete: X` with a top-level `on_complete: X` (it is now also overridable per-workflow)";
    write(&h, &config("git:\n  on_complete: merge\n"));
    load_fails(&h, "load", want);
    validate_fails(&h, "validate", want, &[]);
}

#[test]
fn TestCFG_Git_TimeoutErrors() {
    let h = H::new();
    for (extra, want) in [
        (
            "git:\n  verify_timeout: nope\n",
            r#"invalid git.verify_timeout "nope": "#,
        ),
        (
            "git:\n  verify_timeout: -1s\n",
            r#"invalid git.verify_timeout "-1s": must not be negative"#,
        ),
        (
            "git:\n  commit_message_timeout: nope\n",
            r#"invalid git.commit_message_timeout "nope": "#,
        ),
        (
            "git:\n  commit_message_timeout: 0s\n",
            r#"invalid git.commit_message_timeout "0s": must be positive"#,
        ),
        (
            "git:\n  commit_message_timeout: -1m\n",
            r#"invalid git.commit_message_timeout "-1m": must be positive"#,
        ),
    ] {
        write(&h, &config(extra));
        load_fails(&h, extra, want);
        validate_fails(&h, extra, want, &[]);
    }
}

#[test]
fn TestCFG_Git_VerifyAndCommitMessageKeysAccepted() {
    let h = H::new();
    write(
        &h,
        &config(
            "git:\n  verify_command: \"true\"\n  verify_timeout: 0\n  verify_parent_merges: false\n  commit_message_command: \"true\"\n  commit_message_timeout: 30s\n",
        ),
    );
    load_ok(&h, "all keys");
    validate_ok(&h, "all keys", &[]);
}

#[test]
fn TestCFG_Git_VerifyCommandGatesMerge() {
    let h = H::new();
    let base = run_yaml(&h, "on_complete: merge\n");
    h.write_config(&base.replace(
        "git:\n  base_branch: main\n",
        "git:\n  base_branch: main\n  verify_command: \"exit 7\"\n",
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    h.wait_status(1, "merge-failed");
}

#[test]
fn TestCFG_OnComplete_ValidValuesAccepted() {
    let h = H::new();
    for value in ["commit", "merge", "none", "\"\""] {
        write(&h, &config(&format!("on_complete: {value}\n")));
        validate_ok(&h, value, &[]);
    }
}

#[test]
fn TestCFG_Workflows_EntryForms() {
    let h = H::new();
    h.write_file(
        ".sakusen/workflows/from-file.yml",
        "steps:\n  - name: s\n    prompt: p\n",
    );
    h.write_file(
        ".sakusen/workflows/empty-body.yml",
        "steps:\n  - name: s\n    prompt: p\n",
    );
    h.write_config(&format!(
        "{BASE}workflows:\n  - from-file\n  - name: inline\n    steps:\n      - name: s\n        prompt: p\n  - sugar:\n      name: overridden\n      steps:\n        - name: s\n          prompt: p\n  - empty-body:\n"
    ));
    validate_ok(&h, "forms", &[]);
    h.start_daemon();
    let (text, is_err) = h
        .mcp()
        .must_call("list_workflows", json!({"project_path": h.project_dir}));
    if is_err {
        fatalf!(h, "list_workflows: {text}");
    }
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "list_workflows returned non-JSON {text:?}: {e}"),
    };
    let names: Vec<&str> = parsed["workflows"]
        .as_array()
        .map(|a| a.iter().filter_map(|w| w["name"].as_str()).collect())
        .unwrap_or_default();
    for want in ["from-file", "inline", "sugar", "empty-body"] {
        if !names.contains(&want) {
            errorf!(h, "workflow {want:?} missing from {names:?}");
        }
    }
    if names.contains(&"overridden") {
        errorf!(
            h,
            "the named-body key did not override the body's name: {names:?}"
        );
    }
}

#[test]
fn TestCFG_Workflows_DefinitionKeysAreNotNamedBodies() {
    let h = H::new();
    // Each key has a matching workflow file, so reading it as a named-body
    // reference would validate.
    for key in [
        "description",
        "input",
        "agent",
        "steps",
        "worktree-sync-paths",
        "worktree-setup-command",
        "worktree-setup-commands",
        "tmux-setup-command",
        "workdir",
        "notifications",
        "retry",
        "tmux",
        "print",
    ] {
        h.write_file(
            &format!(".sakusen/workflows/{key}.yml"),
            "steps:\n  - name: s\n    prompt: p\n",
        );
        write(&h, &format!("{BASE}workflows:\n  - {key}:\n"));
        let (out, code) = validate(&h, &[]);
        if code == 0 {
            errorf!(h, "{key}: read as a named-body reference\n{out}");
        }
        let file = format!("{}/.sakusen/workflows/{key}.yml", h.project_dir);
        if let Err(e) = std::fs::remove_file(&file) {
            fatalf!(h, "remove {file}: {e}");
        }
    }
}

#[test]
fn TestCFG_Workflows_ScalarRefFallsBackToGlobalPool() {
    let h = H::new();
    h.write_file(
        &format!("{}/.sakusen.yml", h.home),
        "workflows:\n  - name: shared\n    steps:\n      - name: s\n        prompt: p\n",
    );
    write(&h, &format!("{BASE}workflows:\n  - shared\n"));
    validate_ok(&h, "global ref", &[]);
}

#[test]
fn TestCFG_Workflows_OtherNodeKindFails() {
    let h = H::new();
    let want = "workflow entry must be a string (ref) or mapping (inline), got ";
    write(&h, &format!("{BASE}workflows:\n  - [a, b]\n"));
    load_fails(&h, "sequence", want);
    validate_fails(&h, "sequence", want, &[]);
}

#[test]
fn TestCFG_Notifications_DefaultOff() {
    let h = H::new();
    h.write_config(&run_yaml(&h, ""));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    h.wait_status(1, "completed");
    h.consistently(Duration::from_secs(1), "no notification is sent", || {
        h.notifications().is_empty()
    });
}

#[test]
fn TestCFG_Notifications_EnabledIsMasterSwitch() {
    let h = H::new();
    h.write_config(&run_yaml(
        &h,
        "notifications:\n  enabled: false\n  on_complete: true\n  on_failed: true\n  on_waiting_input: true\n  on_merge_blocked: true\n",
    ));
    validate_ok(&h, "all switches", &[]);
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    h.wait_status(1, "completed");
    h.consistently(Duration::from_secs(1), "the master switch holds", || {
        h.notifications().is_empty()
    });
}

#[test]
fn TestCFG_Notifications_OnCompleteSends() {
    let h = H::new();
    h.write_config(&run_yaml(
        &h,
        "notifications:\n  enabled: true\n  on_complete: true\n",
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    h.wait_status(1, "completed");
    h.eventually(Duration::from_secs(15), "a completion notification", || {
        !h.notifications().is_empty()
    });
}

#[test]
fn TestCFG_NestedAttach_ValidValuesAccepted() {
    let h = H::new();
    for value in ["switch", "nest", "\"\""] {
        write(
            &h,
            &config(&format!("tmux_nested_attach_behavior: {value}\n")),
        );
        validate_ok(&h, value, &[]);
    }
}

#[test]
fn TestCFG_SyncPaths_MappingFormAccepted() {
    let h = H::new();
    write(
        &h,
        &config("worktree-sync-paths:\n  copy: [\".env\"]\n  link: [\".claude\"]\n"),
    );
    load_ok(&h, "mapping");
    validate_ok(&h, "mapping", &[]);
}

#[test]
fn TestCFG_SyncPaths_ListFormRejected() {
    let h = H::new();
    write(
        &h,
        &config("worktree-sync-paths: [\".claude\", \".env\"]\n"),
    );
    let (out, code) = validate(&h, &[]);
    if code == 0 {
        errorf!(h, "validate accepted the legacy list form\n{out}");
    }
}

#[test]
fn TestCFG_WorktreeSetup_CommandsRun() {
    let h = H::new();
    h.write_config(&run_yaml(
        &h,
        &format!(
            "worktree-setup-command: \"touch '{root}/single'\"\nworktree-setup-commands:\n  - \"touch '{root}/first'\"\n  - \"touch '{root}/second'\"\n",
            root = h.root
        ),
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    h.wait_status(1, "completed");
    for marker in ["single", "first", "second"] {
        if !std::path::Path::new(&format!("{}/{marker}", h.root)).exists() {
            errorf!(h, "setup marker {marker} was not created");
        }
    }
}

#[test]
fn TestCFG_WorktreeSetup_ProjectKeysAccepted() {
    let h = H::new();
    write(
        &h,
        &config("worktree-setup-command: \"true\"\nworktree-setup-commands: [\"true\"]\n"),
    );
    validate_ok(&h, "both keys", &[]);
}

#[test]
fn TestCFG_TmuxSetup_RemovedPlaceholderFailsLoad() {
    let h = H::new();
    write(
        &h,
        &config("tmux-setup-command: \"run {{claude_command}}\"\n"),
    );
    load_fails(
        &h,
        "claude_command",
        "tmux-setup-command: template variable {{claude_command}} was removed — use {{agent_command}} (the resolved agent command) or {{run_agent}} (the wrapper script)",
    );
}

#[test]
fn TestCFG_TmuxSetup_CommandAccepted() {
    let h = H::new();
    write(&h, &config("tmux-setup-command: \"tmux new-session -d\"\n"));
    load_ok(&h, "command");
    validate_ok(&h, "command", &[]);
}

#[test]
fn TestCFG_Options_DisplayKeysAccepted() {
    let h = H::new();
    write(
        &h,
        &config("options:\n  number: false\n  branch: true\n  target: true\n"),
    );
    load_ok(&h, "options");
    validate_ok(&h, "options", &[]);
    h.write_global_config("options:\n  number: false\n");
    load_ok(&h, "global options");
}

#[test]
fn TestCFG_Options_NonBooleanRejected() {
    let h = H::new();
    write(&h, &config("options:\n  number: maybe\n"));
    validate_fails(&h, "number", "parse yaml: ", &[]);
}

#[test]
fn TestCFG_Options_BranchviewKeyAccepted() {
    let h = H::new();
    write(&h, &config("options:\n  branchview: true\n"));
    load_ok(&h, "branchview");
    validate_ok(&h, "branchview", &[]);
}

#[test]
fn TestCFG_Options_Theme() {
    let h = H::new();
    for value in ["auto", "dark", "light"] {
        write(&h, &config(&format!("options:\n  theme: {value}\n")));
        load_ok(&h, value);
        validate_ok(&h, value, &[]);
    }
    h.write_global_config("options:\n  theme: dark\n");
    load_ok(&h, "global theme");
    let want = r#"options.theme: invalid value "solarized" (must be "auto", "dark", or "light")"#;
    write(&h, &config("options:\n  theme: solarized\n"));
    load_fails(&h, "unknown theme", want);
    validate_fails(&h, "unknown theme", want, &[]);
}

#[test]
fn TestCFG_Agents_RecordViolations() {
    let h = H::new();
    for (label, agents, want) in [
        (
            "uppercase slug",
            "agents:\n  Bad:\n    command: x\n",
            r#"agents: invalid agent slug "Bad" (must be kebab-case: [a-z0-9-]+)"#,
        ),
        (
            "leading dash",
            "agents:\n  -bad:\n    command: x\n",
            r#"agents: invalid agent slug "-bad" (must be kebab-case: [a-z0-9-]+)"#,
        ),
        (
            "colon",
            "agents:\n  \"a:b\":\n    command: x\n",
            r#"agents: invalid agent slug "a:b" (must be kebab-case: [a-z0-9-]+)"#,
        ),
        (
            "mode",
            "agents:\n  a:\n    mode: web\n    command: x\n",
            r#"agent "a": invalid mode "web" (must be "headless" or "tmux")"#,
        ),
        (
            "blank command",
            "agents:\n  a:\n    command: \"   \"\n",
            r#"agent "a": command is required"#,
        ),
    ] {
        write(&h, &format!("{WORKFLOW}{agents}"));
        load_fails(&h, label, want);
        validate_fails(&h, label, want, &[]);
        validate_fails(&h, label, want, &["--file-only"]);
    }
}

#[test]
fn TestCFG_Agents_ValidRecords() {
    let h = H::new();
    for (label, body) in [
        ("trailing dash", "agents:\n  bad-:\n    command: x\n"),
        ("digits", "agents:\n  a1-2:\n    command: x\n"),
        (
            "empty mode",
            "agents:\n  a:\n    mode: \"\"\n    command: x\n",
        ),
        (
            "tmux mode",
            "agents:\n  a:\n    mode: tmux\n    command: x\n",
        ),
        ("empty map", "agents: {}\n"),
        ("no agents", ""),
    ] {
        write(&h, &format!("{WORKFLOW}{body}"));
        load_ok(&h, label);
        validate_ok(&h, label, &[]);
    }
}

#[test]
fn TestCFG_Agents_ResumeAndChatLogCommands() {
    let h = H::new();
    for (label, agents, want) in [
        (
            "blank resume",
            "agents:\n  a:\n    command: x\n    resume_command: \"  \"\n",
            r#"agent "a": resume_command must not be blank"#,
        ),
        (
            "blank tmux resume",
            "agents:\n  a:\n    mode: tmux\n    command: x\n    resume_command: \" \"\n",
            r#"agent "a": resume_command must not be blank"#,
        ),
        (
            "chat log",
            "agents:\n  a:\n    mode: headless\n    command: x\n    chat_log_command: c\n",
            r#"agent "a": chat_log_command is only valid for tmux-mode agents"#,
        ),
        (
            "variant inherits chat log",
            "agents:\n  a:\n    mode: tmux\n    command: x\n    chat_log_command: c\n    variants:\n      plain:\n        mode: headless\n",
            r#"agent "a:plain": chat_log_command is only valid for tmux-mode agents"#,
        ),
    ] {
        write(&h, &format!("{WORKFLOW}{agents}"));
        load_fails(&h, label, want);
        validate_fails(&h, label, want, &[]);
    }
    for (label, agents) in [
        (
            "headless resume",
            "agents:\n  a:\n    command: x\n    resume_command: r\n",
        ),
        (
            "explicit headless resume",
            "agents:\n  a:\n    mode: headless\n    command: x\n    resume_command: r\n",
        ),
        (
            "variant inherits resume",
            "agents:\n  a:\n    mode: tmux\n    command: x\n    resume_command: r\n    variants:\n      plain:\n        mode: headless\n",
        ),
        (
            "tmux record",
            "agents:\n  a:\n    mode: tmux\n    command: x\n    resume_command: r\n    chat_log_command: c\n",
        ),
    ] {
        write(&h, &format!("{WORKFLOW}{agents}"));
        load_ok(&h, label);
        validate_ok(&h, label, &[]);
        validate_ok(&h, label, &["--file-only"]);
    }
}

#[test]
fn TestCFG_Agents_EnvExportedAndMergedOnVariant() {
    let h = H::new();
    let out = format!("{}/agent-env", h.root);
    h.write_config(&format!(
        "default_agent: \"a:v\"\nagents:\n  a:\n    mode: headless\n    command: 'printf \"%s|%s\" \"$CFG_SHARED\" \"$CFG_PARENT\" > {out}; exec {stub}'\n    env:\n      CFG_SHARED: parent\n      CFG_PARENT: kept\n    variants:\n      v:\n        env:\n          CFG_SHARED: variant\npoll_interval: 100ms\ngit:\n  base_branch: main\nworkflows:\n  - name: simple\n    steps:\n      - name: implementing\n        prompt: \"Implement the task\"\n",
        stub = h.stub_path,
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    h.wait_status(1, "completed");
    let got = read(&h, &out);
    if got != "variant|kept" {
        errorf!(h, "agent env = {got:?}, want variant|kept");
    }
}

#[test]
fn TestCFG_Agents_VariantErrors() {
    let h = H::new();
    for (label, body, want) in [
        (
            "variant name",
            "agents:\n  a:\n    command: x\n    variants:\n      Bad:\n        command: y\n",
            r#"agent "a": invalid variant name "Bad" (must be kebab-case: [a-z0-9-]+)"#,
        ),
        (
            "nested",
            "agents:\n  a:\n    command: x\n    variants:\n      v:\n        variants:\n          w:\n            command: y\n",
            r#"agent "a" variant "v": nested variants are not supported — declare each combination as its own variant of "a""#,
        ),
    ] {
        write(&h, &format!("{WORKFLOW}{body}"));
        load_fails(&h, label, want);
        validate_fails(&h, label, want, &[]);
    }
}

const COMPOSABLE: &str = "agents:\n  a:\n    command: x\n    variants:\n      p:\n        env:\n          K: \"1\"\n      q:\n        env:\n          L: \"2\"\n      same1:\n        mode: headless\n      same2:\n        mode: headless\n      m1:\n        mode: tmux\n      m2:\n        mode: headless\n      e1:\n        env:\n          Z: \"1\"\n      e2:\n        env:\n          Z: \"2\"\n";

#[test]
fn TestCFG_Agents_ComposedReferences() {
    let h = H::new();
    for reference in ["a:p:q", "a:q:p", "a:same1:same2"] {
        write(
            &h,
            &format!("{WORKFLOW}{COMPOSABLE}default_agent: \"{reference}\"\n"),
        );
        load_ok(&h, reference);
        validate_ok(&h, reference, &[]);
    }
    for (reference, want) in [
        ("a:p:p", r#"agent ref "a:p:p": duplicate modifier "p""#),
        (
            "a:p:nope",
            r#"agent ref "a:p:nope": unknown modifier "nope" for agent "a" (declared variants: "#,
        ),
        (
            "a:m1:m2",
            r#"agent ref "a:m1:m2": modifiers "m1" and "m2" both set mode to different values"#,
        ),
        (
            "a:e1:e2",
            r#"agent ref "a:e1:e2": modifiers "e1" and "e2" both set env Z to different values"#,
        ),
    ] {
        write(
            &h,
            &format!("{WORKFLOW}{COMPOSABLE}default_agent: \"{reference}\"\n"),
        );
        load_fails(&h, reference, want);
        validate_fails(&h, reference, want, &[]);
    }
}

#[test]
fn TestCFG_Aliases_Valid() {
    let h = H::new();
    write(
        &h,
        &format!(
            "{WORKFLOW}{COMPOSABLE}agent_aliases:\n  plain: a\n  variant: \"a:p\"\n  stacked: \"a:q:p\"\ndefault_agent: stacked\n"
        ),
    );
    load_ok(&h, "aliases");
    validate_ok(&h, "aliases", &[]);
}

#[test]
fn TestCFG_Aliases_Violations() {
    let h = H::new();
    let invalid_name =
        r#"agent_aliases: invalid alias name "b:c" (must be kebab-case: [a-z0-9-]+)"#;
    write(
        &h,
        &format!("{WORKFLOW}{BASE}agent_aliases:\n  \"b:c\": a\n"),
    );
    load_fails(&h, "colon", invalid_name);
    validate_fails(&h, "colon", invalid_name, &[]);
    validate_fails(&h, "colon file-only", invalid_name, &["--file-only"]);

    for (label, aliases, want) in [
        (
            "collision",
            "agent_aliases:\n  a: a\n",
            r#"agent_aliases: alias "a" collides with an existing agent or variant slug"#,
        ),
        (
            "chain",
            "agent_aliases:\n  one: a\n  two: one\n",
            r#"agent_aliases: alias "two" targets alias "one" — alias chains are not supported; point it directly at an agent or variant"#,
        ),
        (
            "unknown",
            "agent_aliases:\n  one: nope\n",
            "agent_aliases: alias \"one\" targets unknown agent \"nope\" (no such slug under `agents:`)",
        ),
    ] {
        write(&h, &format!("{WORKFLOW}{BASE}{aliases}"));
        load_fails(&h, label, want);
        validate_fails(&h, label, want, &[]);
        validate_ok(&h, label, &["--file-only"]);
    }
}

#[test]
fn TestCFG_DefaultAgent_ExplicitMustResolve() {
    let h = H::new();
    let want = "default_agent: unknown agent \"ghost\" (no such slug under `agents:`)";
    write(
        &h,
        &format!("{WORKFLOW}agents:\n  a:\n    command: x\ndefault_agent: ghost\n"),
    );
    load_fails(&h, "unknown", want);
    validate_fails(&h, "unknown", want, &[]);
    validate_ok(&h, "file-only", &["--file-only"]);
}

#[test]
fn TestCFG_DefaultAgent_MissingImplicitFailsAtRunTime() {
    let h = H::new();
    h.write_config(&format!(
        "poll_interval: 100ms\ngit:\n  base_branch: main\n{WORKFLOW}"
    ));
    load_ok(&h, "implicit claude");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "body"]);
    h.wait_status(1, "failed");
    let want = "no agent \"claude\" configured: define it under `agents:` in .sakusen.yml (or set `agent:`/`default_agent:` to an existing slug); run `sakusen init` in a fresh project to scaffold defaults";
    let task = h.task(1).to_string();
    if !task.contains(&want.replace('"', "\\\"")) {
        errorf!(h, "task {task}, want error containing {want:?}");
    }
}

#[test]
fn TestCFG_MergeConflicts_Violations() {
    let h = H::new();
    let tmux_agent = "agents:\n  a:\n    command: x\n  t:\n    mode: tmux\n    command: x\n";
    for (label, extra, want, file_only_ok) in [
        (
            "unknown agent",
            "merge_conflicts:\n  agent: ghost\n",
            "merge_conflicts.agent: unknown agent \"ghost\" (no such slug under `agents:`)",
            true,
        ),
        (
            "tmux agent",
            "merge_conflicts:\n  agent: t\n",
            r#"merge_conflicts.agent "t": must be a headless agent (tmux-mode agents cannot run synchronous passes)"#,
            true,
        ),
        (
            "bad timeout",
            "merge_conflicts:\n  timeout: nope\n",
            r#"merge_conflicts.timeout: invalid duration "nope": "#,
            false,
        ),
    ] {
        write(&h, &format!("{WORKFLOW}{tmux_agent}{extra}"));
        load_fails(&h, label, want);
        validate_fails(&h, label, want, &[]);
        if file_only_ok {
            validate_ok(&h, label, &["--file-only"]);
        } else {
            validate_fails(&h, label, want, &["--file-only"]);
        }
    }
}

#[test]
fn TestCFG_MergeConflicts_KeysAccepted() {
    let h = H::new();
    write(
        &h,
        &config("merge_conflicts:\n  agent: a\n  timeout: 5m\n  prompt: fix it\n"),
    );
    load_ok(&h, "block");
    validate_ok(&h, "block", &[]);
}

#[test]
fn TestCFG_Summarizer_AgentsMustResolveAndBeHeadless() {
    let h = H::new();
    let agents = "agents:\n  a:\n    command: x\n  t:\n    mode: tmux\n    command: x\n";
    for (key, value, want) in [
        (
            "agent",
            "ghost",
            "summarizer.agent: unknown agent \"ghost\" (no such slug under `agents:`)".to_string(),
        ),
        (
            "agent",
            "t",
            r#"summarizer.agent "t": must be a headless agent (tmux-mode agents cannot run synchronous passes)"#.to_string(),
        ),
        (
            "slug_agent",
            "ghost",
            "summarizer.slug_agent: unknown agent \"ghost\" (no such slug under `agents:`)".to_string(),
        ),
        (
            "slug_agent",
            "t",
            r#"summarizer.slug_agent "t": must be a headless agent (tmux-mode agents cannot run synchronous passes)"#.to_string(),
        ),
    ] {
        write(
            &h,
            &format!("{WORKFLOW}{agents}summarizer:\n  {key}: {value}\n"),
        );
        load_fails(&h, key, &want);
        validate_fails(&h, key, &want, &[]);
        validate_ok(&h, key, &["--file-only"]);
    }
}

#[test]
fn TestCFG_Summarizer_AgentKeysAccepted() {
    let h = H::new();
    write(&h, &config("summarizer:\n  agent: a\n  slug_agent: a\n"));
    load_ok(&h, "agent keys");
    validate_ok(&h, "agent keys", &[]);
}

#[test]
fn TestCFG_Summarizer_CommandKeyRemoved() {
    let h = H::new();
    write(&h, &config("summarizer:\n  command: \"cat\"\n"));
    validate_fails(&h, "command", "parse yaml: ", &[]);
}

#[test]
fn TestCFG_Summarizer_SlugCommandKeyRemoved() {
    let h = H::new();
    write(&h, &config("summarizer:\n  slug_command: \"cat\"\n"));
    validate_fails(&h, "slug_command", "parse yaml: ", &[]);
}

#[test]
fn TestCFG_Summarizer_PromptKeysAccepted() {
    let h = H::new();
    write(
        &h,
        &config(
            "summarizer:\n  agent: a\n  max_prompt_bytes: 1000\n  title_prompt: \"T {{input}}\"\n  slug_prompt: \"S\"\n",
        ),
    );
    load_ok(&h, "prompts");
    validate_ok(&h, "prompts", &[]);
}

#[test]
fn TestCFG_Summarizer_ScaffoldSetsMaxPromptBytes() {
    let h = H::new();
    let dir = init_dir(&h, "scaffold");
    let out = h.sakusen_in(&dir, &["init"]);
    if out.code != 0 {
        fatalf!(h, "init: exit {} stderr={:?}", out.code, out.stderr);
    }
    let body = read(&h, &format!("{dir}/.sakusen.yml"));
    if !body.contains("max_prompt_bytes: 380000") {
        errorf!(h, "scaffold lacks max_prompt_bytes: 380000:\n{body}");
    }
}

#[test]
fn TestCFG_Tmux_Violations() {
    let h = H::new();
    for (extra, want) in [
        (
            "tmux:\n  hibernate_after: nope\n",
            r#"invalid tmux.hibernate_after "nope": "#,
        ),
        (
            "tmux:\n  hibernate_after: -1h\n",
            r#"invalid tmux.hibernate_after "-1h": must not be negative"#,
        ),
        (
            "tmux:\n  max_live_sessions: -1\n",
            "invalid tmux.max_live_sessions -1: must not be negative",
        ),
    ] {
        write(&h, &config(extra));
        load_fails(&h, extra, want);
        validate_fails(&h, extra, want, &[]);
    }
}

#[test]
fn TestCFG_Tmux_ZeroValuesAccepted() {
    let h = H::new();
    write(
        &h,
        &config("tmux:\n  hibernate_after: 0\n  max_live_sessions: 0\n"),
    );
    load_ok(&h, "zero");
    validate_ok(&h, "zero", &[]);
}

#[test]
fn TestCFG_Merge_Violations() {
    let h = H::new();
    for (extra, want) in [
        (
            "merge:\n  clean_target_timeout: nope\n",
            r#"invalid merge.clean_target_timeout "nope": "#,
        ),
        (
            "merge:\n  clean_target_timeout: -1s\n",
            r#"invalid merge.clean_target_timeout "-1s": must not be negative"#,
        ),
        (
            "merge:\n  ignore_paths: [\"a\", \"  \"]\n",
            "invalid merge.ignore_paths[1]: pattern must not be empty",
        ),
    ] {
        write(&h, &config(extra));
        load_fails(&h, extra, want);
        validate_fails(&h, extra, want, &[]);
    }
}

#[test]
fn TestCFG_Merge_KeysAccepted() {
    let h = H::new();
    write(
        &h,
        &config("merge:\n  clean_target_timeout: 0\n  ignore_paths: [\"*.lock\"]\n"),
    );
    load_ok(&h, "merge");
    validate_ok(&h, "merge", &[]);
}

#[test]
fn TestCFG_Retry_Violations() {
    let h = H::new();
    for (extra, want) in [
        (
            "retry:\n  max_attempts: -3\n",
            "invalid retry.max_attempts -3: must not be negative",
        ),
        (
            "retry:\n  max_resumes: -1\n",
            "invalid retry.max_resumes -1: must not be negative",
        ),
        (
            "retry:\n  max_timeouts: 0\n",
            r#"retry: unknown field "max_timeouts" (valid: max_attempts, backoff_min, backoff_max, quota_wait, max_resumes)"#,
        ),
        (
            "retry:\n  backoff_min: nope\n",
            r#"invalid retry.backoff_min "nope": "#,
        ),
        (
            "retry:\n  backoff_max: -1s\n",
            r#"invalid retry.backoff_max "-1s": must not be negative"#,
        ),
        (
            "retry:\n  quota_wait: 5\n",
            r#"invalid retry.quota_wait "5": "#,
        ),
        (
            "retry:\n  backoff_min: 2m\n  backoff_max: 1m\n",
            "invalid retry: backoff_max (1m0s) is less than backoff_min (2m0s)",
        ),
        (
            "retry:\n  backoff_min: 20m\n",
            "invalid retry: backoff_max (15m0s) is less than backoff_min (20m0s)",
        ),
        (
            "retry:\n  backoff_max: 10s\n",
            "invalid retry: backoff_max (10s) is less than backoff_min (30s)",
        ),
        (
            "retry:\n  max_attempt: 2\n",
            r#"retry: unknown field "max_attempt" (valid: max_attempts, backoff_min, backoff_max, quota_wait, max_resumes)"#,
        ),
    ] {
        write(&h, &config(extra));
        load_fails(&h, extra, want);
        validate_fails(&h, extra, want, &[]);
    }
}

#[test]
fn TestCFG_Retry_KeysAcceptedInEveryTier() {
    let h = H::new();
    let block = "retry:\n  max_attempts: 0\n  backoff_min: 0\n  backoff_max: 0\n  quota_wait: 0\n  max_resumes: 0\n";
    write(&h, &config(block));
    load_ok(&h, "project");
    validate_ok(&h, "project", &[]);
    validate_ok(&h, "project", &["--file-only"]);
    write(&h, &config(""));
    h.write_file(&format!("{}/.sakusen.yml", h.home), block);
    load_ok(&h, "home file");
    h.write_file(&format!("{}/.sakusen.yml", h.home), "");
    h.write_global_config(block);
    load_ok(&h, "daemon file");
}

#[test]
fn TestCFG_Retry_TiersOverlayPerField() {
    let h = H::new();
    let daemon_file = format!("{}/sakusen/config.yaml", h.home);
    h.write_global_config("retry:\n  max_attempts: -3\n");
    write(&h, &config(""));
    load_fails(&h, "daemon file", "invalid retry.max_attempts -3: must not be negative");
    validate_fails(
        &h,
        "daemon file",
        &format!("global config {daemon_file}: invalid retry.max_attempts -3: must not be negative"),
        &[],
    );

    // The project tier inherits the daemon file's backoff_max, so a project
    // backoff_min that is valid against the defaults fails once merged.
    h.write_global_config("retry:\n  backoff_max: 1m\n");
    write(&h, &config("retry:\n  backoff_min: 2m\n"));
    let want = "invalid retry: backoff_max (1m0s) is less than backoff_min (2m0s)";
    load_fails(&h, "merged", want);
    validate_fails(&h, "merged", want, &[]);
    validate_ok(&h, "file only", &["--file-only"]);

    write(&h, &config("retry:\n  backoff_min: 45s\n"));
    load_ok(&h, "inherited max above min");
}

#[test]
fn TestCFG_IdleTimeout_Violations() {
    let h = H::new();
    for (extra, want) in [
        ("idle_timeout: nope\n", r#"project: invalid idle_timeout "nope": "#),
        ("idle_timeout: \"90\"\n", r#"project: invalid idle_timeout "90": "#),
        (
            "idle_timeout: -1m\n",
            r#"project: invalid idle_timeout "-1m": must not be negative"#,
        ),
    ] {
        write(&h, &config(extra));
        load_fails(&h, extra, want);
        validate_fails(&h, extra, want, &[]);
        validate_fails(&h, extra, want, &["--file-only"]);
    }
    write(&h, &config(""));
    h.write_file(&format!("{}/.sakusen.yml", h.home), "idle_timeout: nope\n");
    load_fails(&h, "home file", r#"global: invalid idle_timeout "nope": "#);
    h.write_file(&format!("{}/.sakusen.yml", h.home), "");
    h.write_global_config("idle_timeout: -5s\n");
    load_fails(
        &h,
        "daemon file",
        r#"global: invalid idle_timeout "-5s": must not be negative"#,
    );
}

#[test]
fn TestCFG_IdleTimeout_AcceptedInEveryTier() {
    let h = H::new();
    for value in ["0", "90s", "1h30m"] {
        let line = format!("idle_timeout: {value}\n");
        write(&h, &config(&line));
        load_ok(&h, &line);
        validate_ok(&h, &line, &[]);
    }
    write(&h, &config(""));
    h.write_file(&format!("{}/.sakusen.yml", h.home), "idle_timeout: 0\n");
    load_ok(&h, "home file");
    h.write_file(&format!("{}/.sakusen.yml", h.home), "");
    h.write_global_config("idle_timeout: 2m\n");
    load_ok(&h, "daemon file");
}

#[test]
fn TestCFG_Git_CheckpointAndVerifyRetriesAreTyped() {
    let h = H::new();
    for (extra, want) in [
        (
            "git:\n  checkpoint_commits: maybe\n",
            "cannot unmarshal !!str `maybe` into bool",
        ),
        (
            "git:\n  push_after_merge: maybe\n",
            "cannot unmarshal !!str `maybe` into bool",
        ),
        (
            "git:\n  verify_retries: many\n",
            "cannot unmarshal !!str `many` into int",
        ),
    ] {
        write(&h, &config(extra));
        load_fails(&h, extra, want);
        validate_fails(&h, extra, want, &[]);
    }
    for extra in [
        "git:\n  checkpoint_commits: false\n",
        "git:\n  checkpoint_commits: true\n",
        "git:\n  push_after_merge: false\n",
        "git:\n  verify_retries: 0\n",
        "git:\n  verify_retries: 3\n",
    ] {
        write(&h, &config(extra));
        load_ok(&h, extra);
        validate_ok(&h, extra, &[]);
    }
}

#[test]
fn TestCFG_Git_VerifyFailureKeyViolations() {
    let h = H::new();
    for (extra, want) in [
        (
            "git:\n  verify_retries: -1\n",
            "invalid git.verify_retries -1: must not be negative",
        ),
        (
            "git:\n  verify_on_failure: merge\n",
            r#"git.verify_on_failure: invalid value "merge" (must be "block", "ignore", or "fix_task")"#,
        ),
        (
            "git:\n  verify_fix_priority: critical\n",
            r#"git.verify_fix_priority: invalid value "critical" (must be "low", "medium", "high", or "urgent")"#,
        ),
    ] {
        write(&h, &config(extra));
        load_fails(&h, extra, want);
        validate_fails(&h, extra, want, &[]);
        validate_fails(&h, extra, want, &["--file-only"]);
    }

    let want = r#"git.verify_fix_workflow "nope" is not defined"#;
    write(&h, &config("git:\n  verify_fix_workflow: nope\n"));
    load_fails(&h, "fix workflow", want);
    validate_fails(&h, "fix workflow", want, &[]);
    validate_ok(&h, "fix workflow", &["--file-only"]);
}

#[test]
fn TestCFG_Git_VerifyFailureKeysAccepted() {
    let h = H::new();
    for (label, extra) in [
        ("block", "git:\n  verify_on_failure: block\n"),
        ("ignore", "git:\n  verify_on_failure: ignore\n"),
        (
            "fix task",
            "git:\n  verify_on_failure: fix_task\n  verify_fix_workflow: w\n  verify_fix_priority: low\n",
        ),
        ("urgent", "git:\n  verify_fix_priority: urgent\n"),
    ] {
        write(&h, &config(extra));
        load_ok(&h, label);
        validate_ok(&h, label, &[]);
    }

    h.write_file(
        &format!("{}/.sakusen.yml", h.home),
        "workflows:\n  - name: gfix\n    steps:\n      - name: s\n        prompt: p\n",
    );
    // A project with no workflows list inherits the global tier's.
    write(&h, &format!("{BASE}git:\n  verify_fix_workflow: gfix\n"));
    load_ok(&h, "global-tier workflow");
    validate_ok(&h, "global-tier workflow", &[]);
}

fn routine_cases(h: &H, cases: &[(&str, &str, &str)]) {
    for (label, routines, want) in cases {
        write(h, &config(&format!("routines:\n{routines}")));
        load_fails(h, label, want);
        validate_fails(h, label, want, &[]);
    }
}

#[test]
fn TestCFG_Routines_BindingViolations() {
    let h = H::new();
    routine_cases(
        &h,
        &[
            (
                "missing name",
                "  - workflow: w\n",
                "routines: entry 0 is missing a name",
            ),
            (
                "bad name",
                "  - name: Bad_Name\n    workflow: w\n",
                r#"routines: invalid name "Bad_Name" (must be kebab-case)"#,
            ),
            (
                "duplicate",
                "  - name: r\n    workflow: w\n  - name: r\n    workflow: w\n",
                r#"routines: duplicate name "r""#,
            ),
            (
                "no workflow",
                "  - name: r\n",
                "routine \"r\": `workflow` is required (routines are bindings: define steps under `workflows:`)",
            ),
            (
                "unknown workflow",
                "  - name: r\n    workflow: ghost\n",
                r#"routine "r": referenced workflow "ghost" does not exist"#,
            ),
        ],
    );
}

#[test]
fn TestCFG_Routines_RejectedAndRemovedFields() {
    let h = H::new();
    for key in ["steps", "agent", "summarizer_prompt", "exclusive_workdir"] {
        let value = if key == "steps" { "[]" } else { "x" };
        write(
            &h,
            &config(&format!(
                "routines:\n  - name: r\n    workflow: w\n    {key}: {value}\n"
            )),
        );
        let want = format!(
            "routine field `{key}` is not allowed: routines are bindings — define steps under `workflows:` and reference them with `workflow:`"
        );
        load_fails(&h, key, &want);
        validate_fails(&h, key, &want, &[]);
    }
    for (key, value, want) in [
        (
            "tmux",
            "true",
            "routine field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"tmux\" or \"headless\"",
        ),
        (
            "print",
            "true",
            "routine field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"headless\" (print) or \"tmux\"",
        ),
    ] {
        write(
            &h,
            &config(&format!(
                "routines:\n  - name: r\n    workflow: w\n    {key}: {value}\n"
            )),
        );
        load_fails(&h, key, want);
        validate_fails(&h, key, want, &[]);
    }
}

#[test]
fn TestCFG_Routines_MayBindHiddenWorkflowFile() {
    let h = H::new();
    h.write_file(
        ".sakusen/workflows/hidden-one.yml",
        "steps:\n  - name: s\n    prompt: p\n",
    );
    write(
        &h,
        &config("routines:\n  - name: r\n    workflow: hidden-one\n    description: nightly\n"),
    );
    validate_ok(&h, "hidden", &[]);
}

#[test]
fn TestCFG_Routines_PinViolations() {
    let h = H::new();
    routine_cases(
        &h,
        &[
            (
                "branch and checkout",
                "  - name: r\n    workflow: w\n    branch: b\n    checkout: c\n",
                r#"routine "r": cannot set both branch and checkout"#,
            ),
            (
                "target without worktree",
                "  - name: r\n    workflow: w\n    worktree: false\n    target: t\n",
                r#"routine "r": branch/checkout/target cannot be set when worktree: false"#,
            ),
            (
                "escaping workdir",
                "  - name: r\n    workflow: w\n    workdir: ../out\n",
                r#"routine "r": workdir "../out" must be a relative path inside the checkout"#,
            ),
        ],
    );
}

#[test]
fn TestCFG_Routines_WorktreeFalseAgainstIsolatedParallelGroup() {
    let h = H::new();
    write(
        &h,
        &format!(
            "{BASE}workflows:\n  - name: w\n    steps:\n      - name: g\n        parallel:\n          isolation: worktree\n          branches:\n            - name: b1\n              prompt: p\n            - name: b2\n              prompt: p\nroutines:\n  - name: r\n    workflow: w\n    worktree: false\n"
        ),
    );
    let want = r#"routine "r": workflow "w" parallel group "g" sets isolation: worktree but the routine pins worktree: false"#;
    load_fails(&h, "isolated", want);
    validate_fails(&h, "isolated", want, &[]);
}

#[test]
fn TestCFG_Routines_PinsAccepted() {
    let h = H::new();
    for (label, pins) in [
        (
            "all",
            "    input: x\n    worktree: true\n    branch: b\n    target: t\n    workdir: sub\n",
        ),
        ("checkout", "    checkout: c\n"),
        ("worktree false alone", "    worktree: false\n"),
    ] {
        write(
            &h,
            &config(&format!("routines:\n  - name: r\n    workflow: w\n{pins}")),
        );
        validate_ok(&h, label, &[]);
    }
}

#[test]
fn TestCFG_Routines_TriggerViolations() {
    let h = H::new();
    routine_cases(
        &h,
        &[
            (
                "both",
                "  - name: r\n    workflow: w\n    input: x\n    cadence: \"@daily\"\n    after: s\n  - name: s\n    workflow: w\n",
                r#"routine "r": cadence and after are mutually exclusive"#,
            ),
            (
                "bad cadence",
                "  - name: r\n    workflow: w\n    input: x\n    cadence: nope\n",
                r#"routine "r": invalid cadence "nope": "#,
            ),
            (
                "after self",
                "  - name: r\n    workflow: w\n    input: x\n    after: r\n",
                r#"routine "r": after must name another routine, not itself"#,
            ),
            (
                "after unknown",
                "  - name: r\n    workflow: w\n    input: x\n    after: ghost\n",
                r#"routine "r": after references unknown routine "ghost""#,
            ),
            (
                "after cycle",
                "  - name: r\n    workflow: w\n    input: x\n    after: s\n  - name: s\n    workflow: w\n    input: x\n    after: r\n",
                "after chain forms a cycle through",
            ),
        ],
    );
}

#[test]
fn TestCFG_Routines_TriggerNeedsInputWhenWorkflowUsesIt() {
    let h = H::new();
    let workflow = "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: \"{{task.input}}\"\n";
    let base = format!("{BASE}{workflow}routines:\n");
    for (label, routines, want) in [
        (
            "cadence",
            "  - name: r\n    workflow: w\n    cadence: \"@daily\"\n",
            r#"routine "r": step "s" references {{task.input}} but no input is set and the routine has a cadence"#,
        ),
        (
            "after",
            "  - name: r\n    workflow: w\n    after: o\n  - name: o\n    workflow: w\n    input: x\n",
            r#"routine "r": step "s" references {{task.input}} but no input is set and the routine has an after trigger"#,
        ),
    ] {
        write(&h, &format!("{base}{routines}"));
        load_fails(&h, label, want);
        validate_fails(&h, label, want, &[]);
    }
    write(&h, &format!("{base}  - name: r\n    workflow: w\n"));
    validate_ok(&h, "on demand", &[]);
}

#[test]
fn TestCFG_Routines_CadenceForms() {
    let h = H::new();
    for cadence in ["0 3 * * 1", "@hourly", "@daily", "@weekly", "@every 5m"] {
        write(
            &h,
            &config(&format!(
                "routines:\n  - name: r\n    workflow: w\n    input: x\n    cadence: \"{cadence}\"\n"
            )),
        );
        validate_ok(&h, cadence, &[]);
    }
    write(
        &h,
        &config(
            "routines:\n  - name: o\n    workflow: w\n    input: x\n  - name: r\n    workflow: w\n    input: x\n    after: o\n",
        ),
    );
    validate_ok(&h, "after", &[]);
}

#[test]
fn TestCFG_Routines_PriorityAndNotificationViolations() {
    let h = H::new();
    routine_cases(
        &h,
        &[
            (
                "priority",
                "  - name: r\n    workflow: w\n    priority: bogus\n",
                r#"routine "r": invalid priority "bogus" (must be "low", "medium", "high", or "urgent")"#,
            ),
            (
                "notifications key",
                "  - name: r\n    workflow: w\n    notifications:\n      enabled: true\n",
                r#"notifications: unknown field "enabled" (valid: on_complete, on_failed, on_waiting_input, notify_if)"#,
            ),
        ],
    );
}

#[test]
fn TestCFG_Routines_PriorityPauseAndNotificationsAccepted() {
    let h = H::new();
    for priority in ["low", "medium", "high", "urgent", "\"\""] {
        write(
            &h,
            &config(&format!(
                "routines:\n  - name: r\n    workflow: w\n    priority: {priority}\n    paused: true\n    notifications:\n      on_complete: true\n      on_failed: false\n      on_waiting_input: true\n"
            )),
        );
        validate_ok(&h, priority, &[]);
    }
}

/// Label, files to create, detected type, test command and lint command.
type DetectCase<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, &'a str, &'a str);

#[test]
fn TestCFG_Detect_TypesAndCommands() {
    let h = H::new();
    let node_scripts = r#"{"scripts":{"test":"t","lint":"l","build":"b"}}"#;
    let lint_fix = r#"{"scripts":{"lint:fix":"l"}}"#;
    let cases: &[DetectCase] = &[
        (
            "node",
            &[("package.json", node_scripts)],
            "node",
            "npm test",
            "npm run lint",
        ),
        (
            "node lint fix",
            &[("package.json", lint_fix)],
            "node",
            "",
            "npm run lint:fix",
        ),
        (
            "bun",
            &[("package.json", node_scripts), ("bun.lockb", "")],
            "node",
            "bun test",
            "bun run lint",
        ),
        (
            "go",
            &[("go.mod", "module x\n")],
            "go",
            "go test ./...",
            "golangci-lint run --fix",
        ),
        (
            "ruby rake",
            &[("Gemfile", "")],
            "ruby",
            "bundle exec rake test",
            "bundle exec rubocop -A",
        ),
        (
            "ruby rails",
            &[("Gemfile", ""), ("bin/rails", "")],
            "ruby",
            "bin/rails test",
            "bundle exec rubocop -A",
        ),
        (
            "ruby rspec",
            &[("Gemfile", ""), ("spec/x", "")],
            "ruby",
            "bundle exec rspec",
            "bundle exec rubocop -A",
        ),
        (
            "python pyproject",
            &[("pyproject.toml", "")],
            "python",
            "pytest",
            "ruff check --fix .",
        ),
        (
            "python setup",
            &[("setup.py", "")],
            "python",
            "pytest",
            "ruff check --fix .",
        ),
        (
            "python requirements",
            &[("requirements.txt", "")],
            "python",
            "pytest",
            "ruff check --fix .",
        ),
        (
            "rust",
            &[("Cargo.toml", "")],
            "rust",
            "cargo test",
            "cargo clippy --fix --allow-dirty",
        ),
        (
            "node before go",
            &[("package.json", node_scripts), ("go.mod", "module x\n")],
            "node",
            "npm test",
            "npm run lint",
        ),
        (
            "go before ruby",
            &[("go.mod", "module x\n"), ("Gemfile", "")],
            "go",
            "go test ./...",
            "golangci-lint run --fix",
        ),
        (
            "ruby before python",
            &[("Gemfile", ""), ("setup.py", "")],
            "ruby",
            "bundle exec rake test",
            "bundle exec rubocop -A",
        ),
        (
            "python before rust",
            &[("setup.py", ""), ("Cargo.toml", "")],
            "python",
            "pytest",
            "ruff check --fix .",
        ),
    ];
    for (i, (label, files, kind, test, lint)) in cases.iter().enumerate() {
        let dir = init_dir(&h, &format!("detect-{i}"));
        for (name, body) in *files {
            h.write_file(&format!("{dir}/{name}"), body);
        }
        let out = h.sakusen_in(&dir, &["init"]);
        if out.code != 0 {
            errorf!(h, "{label}: init exit {} stderr={:?}", out.code, out.stderr);
            continue;
        }
        if !out
            .stdout
            .contains(&format!("Detected project type: {kind}\n"))
        {
            errorf!(h, "{label}: stdout {:?}, want type {kind}", out.stdout);
        }
        for (name, want) in [("Test", test), ("Lint", lint)] {
            let line = format!("  {name} command: {want}\n");
            if !want.is_empty() && !out.stdout.contains(&line) {
                errorf!(h, "{label}: stdout {:?}, want line {line:?}", out.stdout);
            }
        }
    }
}

#[test]
fn TestCFG_Detect_UnknownSetsNoCommands() {
    let h = H::new();
    let dir = init_dir(&h, "detect");
    h.write_file(&format!("{dir}/package.json"), "not json");
    let out = h.sakusen_in(&dir, &["init"]);
    if out.code != 0 {
        fatalf!(h, "init: exit {} stderr={:?}", out.code, out.stderr);
    }
    if !out.stdout.contains("Detected project type: unknown\n")
        || out.stdout.contains("Test command:")
        || out.stdout.contains("Lint command:")
    {
        errorf!(
            h,
            "stdout {:?}, want an unknown type and no commands",
            out.stdout
        );
    }
}
