#![allow(non_snake_case)]
use conformance::prelude::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

const FAR_FUTURE: &str = "2099-01-02T15:04:05Z";
const NO_PROJECTS: &str = "No registered projects.";
const AGENT_FILES: [&str; 5] = [
    "claude-chat-log.sh",
    "claude-headless.sh",
    "claude-settings.json",
    "claude-stream-format.sh",
    "claude-tmux.sh",
];
const INIT_NOTE: &str = "Note: the scaffolded agent scripts require `claude` and `jq` on PATH. Steps reference them via $SAKUSEN_PROJECT_PATH, so worktrees share the project-root copies (`git add -f .sakusen/agents` to share them with teammates).";

fn id_from(output: &str) -> String {
    output
        .split_once('#')
        .map(|(_, rest)| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .unwrap_or_default()
}

fn want_fail(h: &H, label: &str, out: &Output, want: &str) {
    if out.code != 1 || !out.stderr.contains(want) {
        errorf!(
            h,
            "{label}: exit {}, want 1 with {want:?}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

fn want_out(h: &H, label: &str, out: &Output, want: &str) {
    if out.code != 0 || !out.stdout.contains(want) {
        errorf!(
            h,
            "{label}: exit {}, want 0 with {want:?}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

/// A directory outside every git repository.
fn plain_dir(h: &H) -> String {
    let dir = format!("{}/plain", h.root);
    h.write_file(&format!("{dir}/.keep"), "");
    dir
}

/// Creates a git repo with no `.sakusen.yml` at `<root>/<rel>`.
fn bare_repo(h: &H, rel: &str) -> String {
    let dir = format!("{}/{rel}", h.root);
    h.write_file(&format!("{dir}/.gitignore"), ".sakusen/\n");
    h.must_git_in(&dir, &["init", "-b", "main"]);
    h.must_git_in(
        &dir,
        &["config", "user.email", "conformance@example.invalid"],
    );
    h.must_git_in(&dir, &["config", "user.name", "Conformance"]);
    h.must_git_in(&dir, &["add", ".gitignore"]);
    h.must_git_in(&dir, &["commit", "-m", "initial"]);
    dir
}

/// Creates a repo with a committed workflow config at `<root>/<rel>`.
fn repo_at(h: &H, rel: &str) -> String {
    let dir = bare_repo(h, rel);
    h.write_file(&format!("{dir}/.sakusen.yml"), &simple_workflow_yaml(h));
    h.must_git_in(&dir, &["add", ".sakusen.yml"]);
    h.must_git_in(&dir, &["commit", "-m", "config"]);
    dir
}

fn pending_in(h: &H, dir: &str, title: &str) -> String {
    let out = h.sakusen_in(
        dir,
        &[
            "create",
            "--title",
            title,
            "--not-before",
            FAR_FUTURE,
            title,
        ],
    );
    if out.code != 0 {
        fatalf!(h, "create in {dir}: exit {}: {}", out.code, out.stderr);
    }
    id_from(&out.stdout)
}

/// Runs one task to `completed` in the project at `dir`.
fn finished_in(h: &H, dir: &str, title: &str) -> String {
    let out = h.sakusen_in(dir, &["create", "--title", title, title]);
    if out.code != 0 {
        fatalf!(h, "create in {dir}: exit {}: {}", out.code, out.stderr);
    }
    let id = id_from(&out.stdout);
    let out = h.sakusen_in(dir, &["wait", &id, "--timeout", "40s"]);
    if out.code != 0 {
        fatalf!(h, "wait for task {id}: exit {}: {}", out.code, out.stderr);
    }
    id
}

/// `tasks <id> --json` from the project at `dir`.
fn task_in(h: &H, dir: &str, id: &str) -> Value {
    let out = h.sakusen_in(dir, &["tasks", id, "--json"]);
    if out.code != 0 {
        fatalf!(h, "tasks {id} in {dir}: exit {}: {}", out.code, out.stderr);
    }
    match serde_json::from_str(&out.stdout) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "decode task {id}: {e}\nraw: {}", out.stdout),
    }
}

/// Whitespace-separated columns of the listing's row for `path`.
fn project_row(h: &H, path: &str) -> Option<Vec<String>> {
    h.must_sakusen(&["projects"])
        .lines()
        .map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .find(|cols| cols.get(2).map(String::as_str) == Some(path))
}

fn project_id(h: &H, path: &str) -> String {
    project_row(h, path)
        .map(|cols| cols[0].clone())
        .unwrap_or_default()
}

fn remove_dir(h: &H, dir: &str) {
    if let Err(e) = fs::remove_dir_all(dir) {
        fatalf!(h, "remove {dir}: {e}");
    }
}

fn link(h: &H, target: &str, path: &str) {
    if let Err(e) = symlink(target, path) {
        fatalf!(h, "symlink {path}: {e}");
    }
}

fn read(h: &H, path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    }
}

fn mode_of(h: &H, path: &str) -> u32 {
    match fs::metadata(path) {
        Ok(meta) => meta.permissions().mode() & 0o777,
        Err(e) => fatalf!(h, "stat {path}: {e}"),
    }
}

fn exists(path: &str) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn agent_path(h: &H, file: &str) -> String {
    format!("{}/.sakusen/agents/{file}", h.project_dir)
}

/// `sakusen init` in the project directory, which must succeed.
fn init(h: &H) -> Vec<String> {
    let out = h.sakusen(&["init"]);
    if out.code != 0 {
        fatalf!(h, "init: exit {}: {}", out.code, out.stderr);
    }
    out.stdout.lines().map(str::to_string).collect()
}

fn scaffolded_config(h: &H) -> String {
    init(h);
    read(h, &format!("{}/.sakusen.yml", h.project_dir))
}

fn expect_line(h: &H, lines: &[String], want: &str) {
    if !lines.iter().any(|l| l == want) {
        errorf!(h, "no line {want:?} in {lines:?}");
    }
}

fn expect_no_prefix(h: &H, lines: &[String], prefix: &str) {
    if lines.iter().any(|l| l.starts_with(prefix)) {
        errorf!(h, "unexpected {prefix:?} line in {lines:?}");
    }
}

/// Runs a shell script through a git alias, the harness's way to run a command
/// that is neither Sakusen nor a daemon child. Runs in the project directory.
fn run_script(h: &H, body: &str) -> Output {
    let path = format!("{}/conf-script.sh", h.root);
    h.write_file(&path, body);
    let alias = format!("alias.conf-script=!bash {path}");
    h.git(&["-c", &alias, "conf-script"])
}

/// Replaces the `claude` shim with a script that logs its arguments and then
/// runs `body`. Writing over the shim keeps its executable mode.
fn fake_claude(h: &H, body: &str) -> String {
    let log = format!("{}/claude-args.log", h.root);
    h.write_file(
        &format!("{}/claude", h.bin_dir),
        &format!("#!/bin/bash\nprintf '[%s]\\n' \"$@\" >> '{log}'\n{body}\n"),
    );
    log
}

/// Feeds `input` to the scaffolded stream formatter with a result file set.
fn run_formatter(h: &H, input: &str) -> (Output, String) {
    init(h);
    let input_path = format!("{}/stream.ndjson", h.root);
    let result = format!("{}/result.txt", h.root);
    h.write_file(&input_path, input);
    let script = agent_path(h, "claude-stream-format.sh");
    let out = run_script(
        h,
        &format!("export SAKUSEN_RESULT_FILE='{result}'\n'{script}' < '{input_path}'\n"),
    );
    let text = fs::read_to_string(&result).unwrap_or_default();
    (out, text)
}

/// Extracts the single Stop hook command from the scaffolded settings.
fn stop_hook(h: &H) -> String {
    let settings: Value =
        match serde_json::from_str(&read(h, &agent_path(h, "claude-settings.json"))) {
            Ok(value) => value,
            Err(e) => fatalf!(h, "decode claude-settings.json: {e}"),
        };
    let hooks = settings["hooks"]["Stop"][0]["hooks"][0].clone();
    if hooks["type"] != json!("command") {
        errorf!(h, "stop hook = {hooks}");
    }
    match hooks["command"].as_str() {
        Some(command) => command.to_string(),
        None => fatalf!(h, "stop hook has no command: {settings}"),
    }
}

/// Runs the Stop hook with `env` exports and `payload` on stdin.
fn run_stop_hook(h: &H, env: &str, payload: &str) -> Output {
    let hook = stop_hook(h);
    let payload_path = format!("{}/payload.json", h.root);
    h.write_file(&payload_path, payload);
    run_script(h, &format!("{env}\n{{ {hook}\n}} < '{payload_path}'\n"))
}

fn dir_names(h: &H, dir: &str) -> Vec<String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => fatalf!(h, "read dir {dir}: {e}"),
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `claude-chat-log.sh` run in the project directory with `env` exports.
fn run_chat_log(h: &H, env: &str) -> Output {
    let script = agent_path(h, "claude-chat-log.sh");
    run_script(h, &format!("{env}\n'{script}'\n"))
}

/// `sakusen init` on a project holding `files`, as printed lines.
fn detect(h: &H, files: &[(&str, &str)]) -> Vec<String> {
    for (path, body) in files {
        h.write_file(path, body);
    }
    init(h)
}

const SCRIPTS_LINT_FIX: &str = r#"{"scripts":{"lint:fix":"x"}}"#;

#[test]
fn TestPROJ_Registration_FirstTaskRegistersOnce() {
    let h = H::new();
    let plain = plain_dir(&h);
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    want_out(
        &h,
        "before use",
        &h.sakusen_in(&plain, &["projects"]),
        NO_PROJECTS,
    );

    pending_in(&h, &dir, "one");
    pending_in(&h, &dir, "two");
    let rows = h.must_sakusen(&["projects"]);
    if rows.matches(&dir).count() != 1 {
        errorf!(h, "want one row for {dir}:\n{rows}");
    }
}

#[test]
fn TestPROJ_Registration_SurvivesDeletedDirectory() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    pending_in(&h, &dir, "one");
    remove_dir(&h, &dir);
    match project_row(&h, &dir) {
        Some(row) if row[3] == "no" => {}
        row => errorf!(h, "deleted project row = {row:?}, want EXISTS no"),
    }
}

#[test]
fn TestPROJ_Registration_InitDoesNotRegister() {
    let h = H::new();
    h.start_daemon();
    init(&h);
    want_out(&h, "after init", &h.sakusen(&["projects"]), NO_PROJECTS);
}

#[test]
fn TestPROJ_Registration_ProjectScopedRequests() {
    subtests(&["routines", "tracks", "workflows"], |case| {
        let h = H::new();
        h.write_config(&simple_workflow_yaml(&h));
        h.start_daemon();
        match *case {
            "routines" => {
                h.must_sakusen(&["routines", "list"]);
            }
            "tracks" => {
                h.must_sakusen(&["tracks", "create", "Scoped"]);
            }
            _ => {
                h.mcp()
                    .must_call("list_workflows", json!({"project_path": h.project_dir}));
            }
        }
        if project_row(&h, &h.project_dir).is_none() {
            errorf!(h, "{case} did not register the project");
        }
    });
}

#[test]
fn TestPROJ_Identity_SymlinkAliasSharesProject() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    let alias = format!("{}/alias", h.root);
    link(&h, &dir, &alias);
    h.start_daemon();
    pending_in(&h, &alias, "through link");
    pending_in(&h, &dir, "direct");

    let listing = h.must_sakusen(&["projects"]);
    if listing.contains(&alias) {
        errorf!(h, "alias path was stored:\n{listing}");
    }
    match project_row(&h, &dir) {
        Some(row) if row[4] == "2" => {}
        row => errorf!(h, "row = {row:?}, want two tasks on the resolved path"),
    }
}

#[test]
fn TestPROJ_Identity_MissingPathStoredAbsolute() {
    let h = H::new();
    h.start_daemon();
    let missing = format!("{}/not/there", h.root);
    h.mcp()
        .must_call("list_workflows", json!({"project_path": missing}));
    match project_row(&h, &missing) {
        Some(row) if row[3] == "no" => {}
        row => errorf!(h, "row = {row:?}, want the absolute path with EXISTS no"),
    }
}

#[test]
fn TestPROJ_Name_FinalComponentWithDotsReplaced() {
    let h = H::new();
    let dotted = repo_at(&h, "my.project");
    let hidden = repo_at(&h, ".pai");
    h.start_daemon();
    pending_in(&h, &dotted, "a");
    pending_in(&h, &hidden, "b");
    for (path, want) in [(&dotted, "my_project"), (&hidden, "_pai")] {
        match project_row(&h, path) {
            Some(row) if row[1] == want => {}
            row => errorf!(h, "{path}: row = {row:?}, want name {want}"),
        }
    }
}

#[test]
fn TestPROJ_Name_MayBeShared() {
    let h = H::new();
    let first = repo_at(&h, "a/same");
    let second = repo_at(&h, "b/same");
    h.start_daemon();
    pending_in(&h, &first, "a");
    pending_in(&h, &second, "b");
    for path in [&first, &second] {
        match project_row(&h, path) {
            Some(row) if row[1] == "same" => {}
            row => errorf!(h, "{path}: row = {row:?}, want name same"),
        }
    }
}

#[test]
fn TestPROJ_Defaults_NewProjectMediumWithWorktree() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let id = pending_in(&h, &h.project_dir, "plain");
    let task = h.task(&id);
    if task["priority"] != json!("medium") {
        errorf!(h, "priority = {}, want medium", task["priority"]);
    }
    if task["worktree"] != json!(true) {
        errorf!(h, "worktree = {}, want true", task["worktree"]);
    }
}

#[test]
fn TestPROJ_Defaults_ExplicitRequestsAndWorkflowPin() {
    let h = H::new();
    let yaml = format!(
        "{}  - name: pinned\n    worktree: false\n    steps:\n      - name: implementing\n        prompt: p\n",
        simple_workflow_yaml(&h)
    );
    h.write_config(&yaml);
    h.start_daemon();
    let hold = ["--not-before", FAR_FUTURE, "--title", "t"];
    let run = |extra: &[&str]| {
        let mut args = vec!["create"];
        args.extend_from_slice(&hold);
        args.extend_from_slice(extra);
        args.push("input");
        h.task(id_from(&h.must_sakusen(&args)))
    };

    let high = run(&["-p", "high", "-w", "simple"]);
    if high["priority"] != json!("high") {
        errorf!(h, "explicit priority = {}", high["priority"]);
    }
    let no_worktree = run(&["--no-worktree", "-w", "simple"]);
    if no_worktree["worktree"] != json!(false) {
        errorf!(h, "--no-worktree = {}", no_worktree["worktree"]);
    }
    let pinned = run(&["-w", "pinned"]);
    if pinned["worktree"] != json!(false) {
        errorf!(h, "workflow pin = {}", pinned["worktree"]);
    }
    let after = run(&["-w", "simple"]);
    if after["worktree"] != json!(true) {
        errorf!(h, "default after pinned task = {}", after["worktree"]);
    }
}

#[test]
fn TestPROJ_List_RowsCountsAndExists() {
    let h = H::new();
    let first = repo_at(&h, "first");
    let second = repo_at(&h, "second");
    let no_retries = simple_workflow_yaml(&h).replacen("workflows:\n", "retry: {max_attempts: 0}\nworkflows:\n", 1);
    h.write_file(&format!("{first}/.sakusen.yml"), &no_retries);
    h.must_git_in(&first, &["commit", "-am", "no retries"]);
    h.start_daemon();
    finished_in(&h, &first, "done");
    h.hook("implementing", "exit 3");
    let out = h.sakusen_in(&first, &["create", "--title", "bad", "bad"]);
    let bad = id_from(&out.stdout);
    h.eventually(Duration::from_secs(20), "task failed", || {
        task_in(&h, &first, &bad)["status"] == json!("failed")
    });
    pending_in(&h, &first, "waiting");
    pending_in(&h, &second, "other");
    remove_dir(&h, &second);
    h.write_file(&second, "a file, not a directory\n");

    let out = h.sakusen(&["projects", "list"]);
    if out.code != 0 {
        fatalf!(h, "list: exit {}: {}", out.code, out.stderr);
    }
    let rows: Vec<Vec<&str>> = out
        .stdout
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    if rows.len() != 4
        || rows[0] != ["ID", "NAME", "PATH", "EXISTS", "TASKS", "ACTIVE"]
        || rows[1] != ["--", "----", "----", "------", "-----", "------"]
    {
        fatalf!(h, "table:\n{}", out.stdout);
    }
    let first_id: i64 = rows[2][0].parse().unwrap_or(0);
    let second_id: i64 = rows[3][0].parse().unwrap_or(0);
    if first_id == 0 || second_id <= first_id {
        errorf!(h, "ids not ascending:\n{}", out.stdout);
    }
    if rows[2][1..] != ["first", first.as_str(), "yes", "3", "1"] {
        errorf!(h, "first row = {:?}", rows[2]);
    }
    if rows[3][1..] != ["second", second.as_str(), "no", "1", "1"] {
        errorf!(h, "second row = {:?}", rows[3]);
    }
}

#[test]
fn TestPROJ_List_BareEqualsList() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    pending_in(&h, &dir, "one");
    let bare = h.must_sakusen(&["projects"]);
    let list = h.must_sakusen(&["projects", "list"]);
    if bare != list || !bare.contains(&dir) {
        errorf!(h, "bare:\n{bare}\nlist:\n{list}");
    }
    if h.sakusen(&["projects", "stray"]).code == 0
        || h.sakusen(&["projects", "list", "stray"]).code == 0
    {
        errorf!(h, "a positional argument was accepted");
    }
}

#[test]
fn TestPROJ_List_DaemonDown() {
    let h = H::new();
    let out = h.sakusen_in(plain_dir(&h), &["projects"]);
    want_fail(
        &h,
        "no daemon",
        &out,
        "daemon not running: failed to connect to daemon: ",
    );
}

#[test]
fn TestPROJ_RemoveRef_AllDigitsIsID() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    finished_in(&h, &dir, "done");
    let id = project_id(&h, &dir);
    let out = h.sakusen(&["projects", "remove", &id, "--yes"]);
    want_out(&h, "by id", &out, &format!("Removed project #{id} repo"));
    if project_row(&h, &dir).is_some() {
        errorf!(h, "project still listed");
    }
}

#[test]
fn TestPROJ_RemoveRef_DigitDirectoryNeedsDotSlash() {
    let h = H::new();
    let dir = repo_at(&h, "parent/123");
    let parent = format!("{}/parent", h.root);
    h.start_daemon();
    finished_in(&h, &dir, "done");

    let out = h.sakusen_in(&parent, &["projects", "remove", "123", "--yes"]);
    want_fail(&h, "digits", &out, "no registered project with id 123");
    let out = h.sakusen_in(&parent, &["projects", "remove", "./123", "--yes"]);
    want_out(&h, "dot slash", &out, "Removed project #");
    if project_row(&h, &dir).is_some() {
        errorf!(h, "project still listed");
    }
}

#[test]
fn TestPROJ_RemoveRef_RelativeAndSymlinkedPaths() {
    let h = H::new();
    let relative = repo_at(&h, "real/relative");
    let deleted = repo_at(&h, "real/deleted");
    let parent_link = format!("{}/via", h.root);
    link(&h, &format!("{}/real", h.root), &parent_link);
    h.start_daemon();
    finished_in(&h, &relative, "done");
    finished_in(&h, &deleted, "done");

    let parent = format!("{}/real", h.root);
    let out = h.sakusen_in(&parent, &["projects", "remove", "relative", "--yes"]);
    want_out(&h, "relative", &out, "Removed project #");

    remove_dir(&h, &deleted);
    let through = format!("{parent_link}/deleted");
    let out = h.sakusen(&["projects", "remove", &through, "--yes"]);
    want_out(
        &h,
        "deleted via symlinked parent",
        &out,
        "Removed project #",
    );
    want_out(&h, "registry", &h.sakusen(&["projects"]), NO_PROJECTS);
}

#[test]
fn TestPROJ_RemoveRef_UnknownReferences() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let out = h.sakusen(&["projects", "remove", "424242", "--yes"]);
    want_fail(&h, "id", &out, "no registered project with id 424242");

    let absent = format!("{}/nowhere", h.root);
    let out = h.sakusen(&["projects", "remove", &absent, "--yes"]);
    want_fail(
        &h,
        "path",
        &out,
        &format!("no registered project at {absent}"),
    );

    let huge = "99999999999999999999";
    let out = h.sakusen(&["projects", "remove", huge, "--yes"]);
    want_fail(
        &h,
        "too large",
        &out,
        &format!("no registered project at {}/{huge}", h.project_dir),
    );
}

#[test]
fn TestPROJ_RemoveRef_SignedNumberIsPath() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let id = pending_in(&h, &h.project_dir, "keep");
    let project = project_id(&h, &h.project_dir);
    let signed = format!("+{project}");
    let out = h.sakusen(&["projects", "remove", &signed, "--yes"]);
    want_fail(
        &h,
        "plus",
        &out,
        &format!("no registered project at {}/{signed}", h.project_dir),
    );
    let out = h.sakusen(&["projects", "remove", "--yes", "--", "-1"]);
    want_fail(
        &h,
        "minus",
        &out,
        &format!("no registered project at {}/-1", h.project_dir),
    );
    if h.task(&id)["id"].is_null() {
        errorf!(h, "task disappeared");
    }
}

#[test]
fn TestPROJ_Remove_AcceptedAnswers() {
    subtests(&["y\n", "Y\n", "yes\n", "YES\n", "  yes  \n"], |answer| {
        let h = H::new();
        h.write_config(&simple_workflow_yaml(&h));
        h.start_daemon();
        finished_in(&h, &h.project_dir, "done");
        let id = project_id(&h, &h.project_dir);
        let out = h.sakusen_stdin(answer, &["projects", "remove", &h.project_dir]);
        want_out(
            &h,
            "accept",
            &out,
            &format!(
                "Removed project #{id} project ({}), 1 task(s) deleted",
                h.project_dir
            ),
        );
        want_out(&h, "registry", &h.sakusen(&["projects"]), NO_PROJECTS);
    });
}

#[test]
fn TestPROJ_Remove_OtherAnswersCancel() {
    subtests(&["n\n", "no\n", "maybe\n", "yy\n", "\n", ""], |answer| {
        let h = H::new();
        h.write_config(&simple_workflow_yaml(&h));
        h.start_daemon();
        finished_in(&h, &h.project_dir, "done");
        let id = project_id(&h, &h.project_dir);
        let out = h.sakusen_stdin(answer, &["projects", "remove", &h.project_dir]);
        want_out(&h, "decline", &out, "Cancelled");
        if project_id(&h, &h.project_dir) != id {
            errorf!(h, "declined removal changed the registry");
        }
    });
}

#[test]
fn TestPROJ_Remove_PromptSummary() {
    let h = H::new();
    let plain = repo_at(&h, "plain-tasks");
    let busy = repo_at(&h, "busy");
    h.start_daemon();
    finished_in(&h, &plain, "done");
    pending_in(&h, &busy, "waiting");
    remove_dir(&h, &busy);

    let id = project_id(&h, &plain);
    let out = h.sakusen_stdin("n\n", &["projects", "remove", &plain]);
    want_out(
        &h,
        "plain",
        &out,
        &format!(
            "Remove project #{id} plain-tasks ({plain}, 1 task(s))? This deletes its tasks and their history. [y/N] "
        ),
    );

    let id = project_id(&h, &busy);
    let out = h.sakusen_stdin("n\n", &["projects", "remove", &busy]);
    want_out(
        &h,
        "active and missing",
        &out,
        &format!(
            "Remove project #{id} busy ({busy}, 1 task(s), 1 active, directory missing)? This deletes its tasks and their history. [y/N] "
        ),
    );
}

#[test]
fn TestPROJ_Remove_YesFlagsSkipPrompt() {
    subtests(&["--yes", "-y"], |flag| {
        let h = H::new();
        h.write_config(&simple_workflow_yaml(&h));
        h.start_daemon();
        finished_in(&h, &h.project_dir, "done");
        let out = h.sakusen(&["projects", "remove", &h.project_dir, flag]);
        want_out(&h, "skip", &out, "Removed project #");
        if out.stdout.contains("[y/N]") {
            errorf!(h, "prompted despite {flag}: {}", out.stdout);
        }
    });
}

#[test]
fn TestPROJ_Remove_RequiresExactlyOneArgument() {
    let h = H::new();
    h.start_daemon();
    if h.sakusen(&["projects", "remove"]).code == 0 {
        errorf!(h, "no argument was accepted");
    }
    if h.sakusen(&["projects", "remove", "1", "2"]).code == 0 {
        errorf!(h, "two arguments were accepted");
    }
}

#[test]
fn TestPROJ_RemoveMissing_NoneMissing() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    pending_in(&h, &dir, "one");
    want_out(
        &h,
        "none",
        &h.sakusen(&["projects", "remove", "--missing"]),
        "No registered project has a missing directory.",
    );
    if project_row(&h, &dir).is_none() {
        errorf!(h, "existing project removed");
    }
}

#[test]
fn TestPROJ_RemoveMissing_ListsAndCancels() {
    let h = H::new();
    let kept = repo_at(&h, "kept");
    let gone = repo_at(&h, "gone");
    h.start_daemon();
    finished_in(&h, &kept, "done");
    finished_in(&h, &gone, "done");
    let id = project_id(&h, &gone);
    remove_dir(&h, &gone);

    let out = h.sakusen_stdin("nope\n", &["projects", "remove", "--missing"]);
    let want = format!(
        "Projects whose directory no longer exists:\n  #{id} gone ({gone}, 1 task(s), directory missing)\nRemove these 1 project(s)? This deletes their tasks and their history. [y/N] Cancelled\n"
    );
    if out.code != 0 || out.stdout != want {
        errorf!(
            h,
            "exit {}, stdout {:?}, want {want:?}",
            out.code,
            out.stdout
        );
    }
    if project_id(&h, &gone) != id {
        errorf!(h, "cancelled removal changed the registry");
    }
}

#[test]
fn TestPROJ_RemoveMissing_YesRemovesOnlyMissing() {
    let h = H::new();
    let kept = repo_at(&h, "kept");
    let gone = repo_at(&h, "gone");
    h.start_daemon();
    finished_in(&h, &kept, "done");
    finished_in(&h, &gone, "done");
    remove_dir(&h, &gone);

    let out = h.sakusen(&["projects", "remove", "--missing", "--yes"]);
    want_out(&h, "removal", &out, "Removed project #");
    if out.stdout.contains("[y/N]") {
        errorf!(h, "prompted despite --yes: {}", out.stdout);
    }
    if project_row(&h, &gone).is_some() {
        errorf!(h, "missing project still listed");
    }
    if project_row(&h, &kept).is_none() {
        errorf!(h, "existing project removed");
    }
}

#[test]
fn TestPROJ_RemoveMissing_ContinuesPastFailure() {
    let h = H::new();
    let refused = repo_at(&h, "a-refused");
    let removable = repo_at(&h, "b-removable");
    h.start_daemon();
    pending_in(&h, &refused, "waiting");
    finished_in(&h, &removable, "done");
    remove_dir(&h, &refused);
    remove_dir(&h, &removable);

    let out = h.sakusen(&["projects", "remove", "--missing", "--yes"]);
    want_fail(
        &h,
        "per-project error",
        &out,
        &format!("Error: project {refused} has 1 active task(s)"),
    );
    want_fail(&h, "total", &out, "1 of 2 project(s) not removed");
    if !out.stdout.contains("Removed project #") {
        errorf!(h, "later project not attempted: {}", out.stdout);
    }
    if project_row(&h, &removable).is_some() {
        errorf!(h, "removable project still listed");
    }
    if project_row(&h, &refused).is_none() {
        errorf!(h, "refused project was removed");
    }
}

#[test]
fn TestPROJ_Refusal_NamesOnlyActiveTasks() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    finished_in(&h, &dir, "finished one");
    let first = pending_in(&h, &dir, "waiting one");
    let second = pending_in(&h, &dir, "waiting two");
    h.wait_status(&first, "pending");
    h.wait_status(&second, "pending");

    let out = h.sakusen(&["projects", "remove", &dir, "--yes"]);
    want_fail(
        &h,
        "count",
        &out,
        &format!("project {dir} has 2 active task(s): #"),
    );
    want_fail(
        &h,
        "suffix",
        &out,
        " (pending) — finish, stop or delete them first",
    );
    for active in [
        format!("#{first} \"waiting one\" (pending)"),
        format!("#{second} \"waiting two\" (pending)"),
    ] {
        want_fail(&h, "named", &out, &active);
    }
    if out.stderr.contains("finished one") {
        errorf!(h, "refusal named a finished task: {}", out.stderr);
    }
    match project_row(&h, &dir) {
        Some(row) if row[4] == "3" && row[5] == "2" => {}
        row => errorf!(h, "refusal changed the project: {row:?}"),
    }
}

#[test]
fn TestPROJ_Refusal_MergeBlockedCountsAsActive() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.hook("implementing", "echo work > work.txt");
    h.write_file("scratch.txt", "dirty\n");
    h.must_sakusen(&["create", "--title", "blocked", "input"]);
    h.wait_status(1, "merge-blocked");

    let out = h.sakusen(&["projects", "remove", &h.project_dir, "--yes"]);
    want_fail(
        &h,
        "refusal",
        &out,
        &format!(
            "project {} has 1 active task(s): #1 \"blocked\" (merge-blocked)",
            h.project_dir
        ),
    );
    if project_row(&h, &h.project_dir).is_none() {
        errorf!(h, "refused project was removed");
    }
}

#[test]
fn TestPROJ_Remove_MissingDirectoryReportsDeletedCount() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    finished_in(&h, &dir, "one");
    finished_in(&h, &dir, "two");
    let id = project_id(&h, &dir);
    remove_dir(&h, &dir);
    want_out(
        &h,
        "removal",
        &h.sakusen(&["projects", "remove", &dir, "--yes"]),
        &format!("Removed project #{id} repo ({dir}), 2 task(s) deleted"),
    );
}

#[test]
fn TestPROJ_Removal_DeletesOnlyThatProjectsTasks() {
    let h = H::new();
    let removed = repo_at(&h, "removed");
    let other = repo_at(&h, "other");
    h.start_daemon();
    let gone_task = finished_in(&h, &removed, "gone");
    let other_task = finished_in(&h, &other, "stays");

    h.must_sakusen(&["projects", "remove", &removed, "--yes"]);
    if h.sakusen_in(&other, &["tasks", &gone_task, "--json"]).code == 0 {
        errorf!(h, "task {gone_task} survived its project");
    }
    if task_in(&h, &other, &other_task)["status"] != json!("completed") {
        errorf!(h, "other project's task changed");
    }
}

#[test]
fn TestPROJ_Removal_DeletesProjectTracksKeepsGlobal() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    let out = h.sakusen_in(&dir, &["tracks", "create", "Local"]);
    if out.code != 0 {
        fatalf!(h, "create track: {}", out.stderr);
    }
    let out = h.sakusen_in(&dir, &["tracks", "create", "Shared", "--global"]);
    if out.code != 0 {
        fatalf!(h, "create global track: {}", out.stderr);
    }
    h.must_sakusen(&["projects", "remove", &dir, "--yes"]);

    let out = h.sakusen_in(&dir, &["tracks", "show", "local", "--json"]);
    if out.code == 0 {
        errorf!(h, "project track survived: {}", out.stdout);
    }
    let out = h.sakusen_in(&dir, &["tracks", "show", "shared", "--json"]);
    if out.code != 0 {
        errorf!(h, "global track removed: {}", out.stderr);
    }
}

#[test]
fn TestPROJ_Removal_DeletesRoutineHistory() {
    let h = H::new();
    let yaml = format!(
        "{}routines:\n  - name: job\n    workflow: simple\n    input: scheduled\n",
        simple_workflow_yaml(&h)
    );
    h.write_config(&yaml);
    h.start_daemon();
    let out = h.must_sakusen(&["routines", "run", "job"]);
    h.wait_status(id_from(&out), "completed");
    if h.must_sakusen(&["routines", "runs", "job"])
        .contains("No runs")
    {
        fatalf!(h, "routine has no recorded run");
    }

    h.must_sakusen(&["projects", "remove", &h.project_dir, "--yes"]);
    let runs = h.must_sakusen(&["routines", "runs", "job"]);
    if !runs.contains("No runs") {
        errorf!(h, "routine history survived removal:\n{runs}");
    }
}

#[test]
fn TestPROJ_Removal_ReuseRegistersNewProject() {
    let h = H::new();
    let dir = repo_at(&h, "repo");
    h.start_daemon();
    finished_in(&h, &dir, "first life");
    let before: i64 = project_id(&h, &dir).parse().unwrap_or(0);
    h.must_sakusen(&["projects", "remove", &dir, "--yes"]);

    let task = pending_in(&h, &dir, "second life");
    let after: i64 = project_id(&h, &dir).parse().unwrap_or(0);
    if before == 0 || after <= before {
        errorf!(h, "project id before {before}, after {after}");
    }
    match project_row(&h, &dir) {
        Some(row) if row[4] == "1" => {}
        row => errorf!(h, "row = {row:?}, want only the new task"),
    }
    let fresh = task_in(&h, &dir, &task);
    if fresh["priority"] != json!("medium") || fresh["worktree"] != json!(true) {
        errorf!(h, "defaults not fresh: {fresh}");
    }
}

#[test]
fn TestPROJ_Cleanup_RemovesWorktreeAndBranchKeepsProject() {
    let h = H::new();
    let yaml = simple_workflow_yaml(&h).replace("on_complete: merge", "on_complete: none");
    h.write_config(&yaml);
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "kept", "input"]);
    h.wait_status(1, "completed");
    let branch = h.task(1)["branch"].as_str().unwrap_or("").to_string();
    if branch.is_empty() || h.must_git(&["branch", "--list", &branch]).is_empty() {
        fatalf!(h, "no task branch {branch:?}");
    }
    let worktrees = || {
        h.must_git(&["worktree", "list", "--porcelain"])
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count()
    };
    if worktrees() != 2 {
        fatalf!(h, "want the task's worktree before removal");
    }

    let out = h.sakusen(&["projects", "remove", &h.project_dir, "--yes"]);
    want_out(&h, "removal", &out, "1 task(s) deleted");
    h.eventually(
        Duration::from_secs(15),
        "worktree and branch removed",
        || worktrees() == 1 && h.must_git(&["branch", "--list", &branch]).is_empty(),
    );
    if !exists(&format!("{}/.sakusen.yml", h.project_dir)) {
        errorf!(h, ".sakusen.yml removed with the project");
    }
}

#[test]
fn TestPROJ_Cleanup_DynamicWorkflowTaskWorktreeRemoved() {
    let h = H::new();
    let yaml = simple_workflow_yaml(&h).replace("on_complete: merge", "on_complete: none");
    h.write_config(&yaml);
    h.start_daemon();
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({
            "workflow_yaml": "steps:\n  - name: s1\n    prompt: p\n",
            "input": "dynamic input",
            "title": "dyn",
            "project_path": h.project_dir,
        }),
    );
    if is_err {
        fatalf!(h, "create dynamic task: {text}");
    }
    h.wait_status(1, "completed");
    let task = h.task(1);
    if !task["workflow"]
        .as_str()
        .is_some_and(|w| w.starts_with("dynamic:"))
    {
        fatalf!(h, "task 1 is not a dynamic workflow task: {task}");
    }
    let branch = task["branch"].as_str().unwrap_or("").to_string();
    let worktree = task["worktree_path"].as_str().unwrap_or("").to_string();
    if branch.is_empty() || worktree.is_empty() || !exists(&worktree) {
        fatalf!(h, "no task worktree before removal: {task}");
    }

    let out = h.sakusen(&["projects", "remove", &h.project_dir, "--yes"]);
    want_out(&h, "removal", &out, "1 task(s) deleted");
    h.eventually(
        Duration::from_secs(15),
        "dynamic task's worktree and branch removed",
        || !exists(&worktree) && h.must_git(&["branch", "--list", &branch]).is_empty(),
    );
}

#[test]
fn TestPROJ_Cleanup_LeavesScaffoldedFiles() {
    let h = H::new();
    init(&h);
    h.must_git(&["add", ".sakusen.yml", ".gitignore"]);
    h.must_git(&["commit", "-m", "scaffold"]);
    h.start_daemon();
    let id = project_id_after_track(&h);
    let out = h.sakusen(&["projects", "remove", &id, "--yes"]);
    want_out(&h, "removal", &out, "0 task(s) deleted");
    for file in AGENT_FILES {
        if !exists(&agent_path(&h, file)) {
            errorf!(h, "{file} removed with the project");
        }
    }
    if !exists(&format!("{}/.sakusen.yml", h.project_dir)) {
        errorf!(h, ".sakusen.yml removed with the project");
    }
}

/// Registers the project without creating tasks and returns its ID.
fn project_id_after_track(h: &H) -> String {
    h.must_sakusen(&["tracks", "create", "Register"]);
    project_id(h, &h.project_dir)
}

#[test]
fn TestPROJ_Init_OutsideGitRepoFailsAndWritesNothing() {
    let h = H::new();
    let plain = plain_dir(&h);
    let out = h.sakusen_in(&plain, &["init"]);
    want_fail(&h, "outside git", &out, "not a git repository");
    if dir_names(&h, &plain) != [".keep"] {
        errorf!(h, "init wrote files: {:?}", dir_names(&h, &plain));
    }
}

#[test]
fn TestPROJ_Init_WritesExactFilesAndModes() {
    let h = H::new();
    init(&h);
    let root = &h.project_dir;
    if mode_of(&h, &format!("{root}/.sakusen.yml")) != 0o644 {
        errorf!(h, ".sakusen.yml mode wrong");
    }
    for dir in [".sakusen", ".sakusen/agents"] {
        if mode_of(&h, &format!("{root}/{dir}")) != 0o755 {
            errorf!(h, "{dir} mode wrong");
        }
    }
    let names = dir_names(&h, &format!("{root}/.sakusen/agents"));
    if names != AGENT_FILES {
        errorf!(h, "agent files = {names:?}");
    }
    for file in AGENT_FILES {
        let want = if file.ends_with(".sh") { 0o755 } else { 0o644 };
        let got = mode_of(&h, &agent_path(&h, file));
        if got != want {
            errorf!(h, "{file}: mode {got:o}, want {want:o}");
        }
    }
}

#[test]
fn TestPROJ_Init_TemplateNotAlteredByDetection() {
    let h = H::new();
    let plain = scaffolded_config(&h);
    let detected = bare_repo(&h, "go-project");
    h.write_file(&format!("{detected}/go.mod"), "module x\n");
    let out = h.sakusen_in(&detected, &["init"]);
    want_out(&h, "go init", &out, "Detected project type: go");
    if read(&h, &format!("{detected}/.sakusen.yml")) != plain {
        errorf!(h, "detection changed the scaffolded config");
    }
}

#[test]
fn TestPROJ_Init_ExistingConfigCreatesNothing() {
    let h = H::new();
    h.write_file(".sakusen.yml", "max_workers: 1\n");
    let before = read(&h, &format!("{}/.gitignore", h.project_dir));
    let out = h.sakusen(&["init"]);
    if out.code != 0 || out.stdout != ".sakusen.yml already exists\n" {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
    if exists(&format!("{}/.sakusen", h.project_dir)) {
        errorf!(h, ".sakusen/ was created");
    }
    if read(&h, &format!("{}/.sakusen.yml", h.project_dir)) != "max_workers: 1\n" {
        errorf!(h, "existing config changed");
    }
    if read(&h, &format!("{}/.gitignore", h.project_dir)) != before {
        errorf!(h, ".gitignore changed");
    }
}

#[test]
fn TestPROJ_Init_ExistingAgentFileKeptAndNotCounted() {
    let h = H::new();
    h.write_file(".sakusen/agents/claude-headless.sh", "user owned\n");
    let lines = init(&h);
    let agents = format!("{}/.sakusen/agents", h.project_dir);
    expect_line(
        &h,
        &lines,
        &format!("  Agents: {agents}/ (4 scaffolded scripts — user-owned, edit freely)"),
    );
    if read(&h, &agent_path(&h, "claude-headless.sh")) != "user owned\n" {
        errorf!(h, "user file overwritten");
    }
    if dir_names(&h, &agents) != AGENT_FILES {
        errorf!(h, "agent files = {:?}", dir_names(&h, &agents));
    }
}

const GITIGNORE_CASES: &[(&str, Option<&str>, &str)] = &[
    ("created", None, ".sakusen/\n.sakusen-output.log\n"),
    (
        "appends only missing",
        Some(".sakusen/\n"),
        ".sakusen/\n.sakusen-output.log\n",
    ),
    (
        "adds trailing newline",
        Some("build"),
        "build\n.sakusen/\n.sakusen-output.log\n",
    ),
    (
        "whitespace counts as present",
        Some("  .sakusen/  \n\t.sakusen-output.log\n"),
        "  .sakusen/  \n\t.sakusen-output.log\n",
    ),
    (
        "complete stays identical",
        Some("a\n.sakusen-output.log\n.sakusen/"),
        "a\n.sakusen-output.log\n.sakusen/",
    ),
];

#[test]
fn TestPROJ_Gitignore_Entries() {
    subtests(GITIGNORE_CASES, |(label, before, want)| {
        let h = H::new();
        let path = format!("{}/.gitignore", h.project_dir);
        match before {
            Some(body) => h.write_file(".gitignore", body),
            None => {
                if let Err(e) = fs::remove_file(&path) {
                    fatalf!(h, "remove .gitignore: {e}");
                }
            }
        }
        init(&h);
        let got = read(&h, &path);
        if got != *want {
            errorf!(h, "{label}: .gitignore = {got:?}, want {want:?}");
        }
        if before.is_none() && mode_of(&h, &path) != 0o644 {
            errorf!(h, "{label}: created with mode {:o}", mode_of(&h, &path));
        }
    });
}

#[test]
fn TestPROJ_Gitignore_FailureWarnsAndSucceeds() {
    let h = H::new();
    let path = format!("{}/.gitignore", h.project_dir);
    if let Err(e) = fs::remove_file(&path) {
        fatalf!(h, "remove .gitignore: {e}");
    }
    h.write_file(".gitignore/child", "x\n");
    let out = h.sakusen(&["init"]);
    want_out(
        &h,
        "warning",
        &out,
        "Warning: failed to update .gitignore: ",
    );
    want_out(&h, "still initialized", &out, "Initialized Sakusen");
}

#[test]
fn TestPROJ_Init_OutputUnknownProject() {
    let h = H::new();
    let lines = init(&h);
    let root = &h.project_dir;
    let want = [
        "Initialized Sakusen".to_string(),
        format!("  Config: {root}/.sakusen.yml"),
        format!(
            "  Agents: {root}/.sakusen/agents/ (5 scaffolded scripts — user-owned, edit freely)"
        ),
        "Detected project type: unknown".to_string(),
        INIT_NOTE.to_string(),
    ];
    if lines != want {
        errorf!(h, "output = {lines:?}\nwant {want:?}");
    }
}

#[test]
fn TestPROJ_Init_OutputDetectedCommandsInOrder() {
    let h = H::new();
    let lines = detect(&h, &[("go.mod", "module x\n")]);
    let n = lines.len();
    if n != 7
        || lines[3] != "Detected project type: go"
        || lines[4] != "  Test command: go test ./..."
        || lines[5] != "  Lint command: golangci-lint run --fix"
        || lines[6] != INIT_NOTE
    {
        errorf!(h, "output = {lines:?}");
    }
}

#[test]
fn TestPROJ_Scaffold_PinnedSettings() {
    let h = H::new();
    let yml = scaffolded_config(&h);
    for want in [
        "max_workers: 3",
        "  branch_template: \"sakusen/{{task_id}}-{{task_slug}}\"",
        "on_complete: commit",
        "default_agent: claude",
        "  claude:",
        "    mode: headless",
        "    command: '\"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh\"'",
        "    resume_command: '\"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh\" --resume'",
        "      haiku:",
        "          ANTHROPIC_MODEL: haiku",
        "  claude-tmux:",
        "    mode: tmux",
        "    command: '\"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh\"'",
        "    resume_command: 'claude --dangerously-skip-permissions --resume \"$SAKUSEN_SESSION_ID\"'",
        "    chat_log_command: '\"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-chat-log.sh\"'",
        "  agent: claude:haiku",
        "  max_prompt_bytes: 380000",
    ] {
        if !yml.lines().any(|l| l == want) {
            errorf!(h, "no line {want:?} in:\n{yml}");
        }
    }
}

#[test]
fn TestPROJ_Scaffold_MergeConflictsAndWorkflowsAreCommentedOut() {
    let h = H::new();
    let yml = scaffolded_config(&h);
    for key in ["merge_conflicts:", "workflows:"] {
        if yml.lines().any(|l| l.trim_start().starts_with(key)) {
            errorf!(h, "active {key} in:\n{yml}");
        }
        if !yml.contains(&format!("# {key}")) {
            errorf!(h, "no commented-out {key} example in:\n{yml}");
        }
    }
    for topic in ["headless", "tmux", "Summarizer", "Merge conflicts"] {
        if !yml.lines().any(|l| l.starts_with('#') && l.contains(topic)) {
            errorf!(h, "no comment explaining {topic} in:\n{yml}");
        }
    }
}

#[test]
fn TestPROJ_Scaffold_NoSummarizerCommandOption() {
    let h = H::new();
    let yml = scaffolded_config(&h);
    if yml.contains("`command:`") {
        errorf!(h, "scaffold still offers summarizer command:\n{yml}");
    }
}

#[test]
fn TestPROJ_Scaffold_PassesValidation() {
    let h = H::new();
    init(&h);
    let out = h.sakusen(&["validate"]);
    if out.code != 0 {
        errorf!(
            h,
            "validate: exit {}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestPROJ_ScaffoldHeadless_InvokesClaudeAndWritesResult() {
    let h = H::new();
    init(&h);
    let log = fake_claude(
        &h,
        r#"echo '{"type":"result","result":"FINAL ANSWER","duration_ms":1000,"total_cost_usd":0.5}'"#,
    );
    let prompt = format!("{}/prompt.txt", h.root);
    let result = format!("{}/result.txt", h.root);
    h.write_file(&prompt, "line one\nline two");
    let script = agent_path(&h, "claude-headless.sh");
    let out = run_script(
        &h,
        &format!(
            "export SAKUSEN_PROMPT_FILE='{prompt}' SAKUSEN_RESULT_FILE='{result}'\n'{script}'\n"
        ),
    );
    if out.code != 0 {
        fatalf!(h, "exit {}: {}", out.code, out.stderr);
    }
    let want = "[--dangerously-skip-permissions]\n[--verbose]\n[--output-format]\n[stream-json]\n[--disallowedTools]\n[ScheduleWakeup,CronCreate,CronDelete,RemoteTrigger]\n[-p]\n[line one\nline two]\n";
    let got = read(&h, &log);
    if got != want {
        errorf!(h, "claude args = {got:?}, want {want:?}");
    }
    if read(&h, &result).trim_end() != "FINAL ANSWER" {
        errorf!(h, "result file = {:?}", read(&h, &result));
    }
    if !out.stdout.contains("Done (1s, $0.5)") && !out.stdout.contains("Done (1.0s, $0.5)") {
        errorf!(h, "stdout = {:?}", out.stdout);
    }
}

/// Runs the scaffolded headless script with `args`, `SAKUSEN_SESSION_ID` set to
/// `session` (unset when `None`), and returns the arguments `claude` received.
fn headless_args(h: &H, args: &str, session: Option<&str>) -> String {
    let log = format!("{}/claude-args.log", h.root);
    let _ = fs::remove_file(&log);
    let prompt = format!("{}/prompt.txt", h.root);
    h.write_file(&prompt, "do the step");
    let session = match session {
        Some(id) => format!("export SAKUSEN_SESSION_ID='{id}'"),
        None => "unset SAKUSEN_SESSION_ID".to_string(),
    };
    let script = agent_path(h, "claude-headless.sh");
    let out = run_script(
        h,
        &format!(
            "export SAKUSEN_PROMPT_FILE='{prompt}' SAKUSEN_RESULT_FILE=/dev/null\n{session}\n'{script}' {args}\n"
        ),
    );
    if out.code != 0 {
        fatalf!(h, "headless {args:?}: exit {}: {}", out.code, out.stderr);
    }
    read(h, &log)
}

#[test]
fn TestPROJ_ScaffoldHeadless_SessionFlags() {
    let h = H::new();
    init(&h);
    fake_claude(&h, "");
    let id = "6f1c2a9e-3b4d-4e5f-8a7b-9c0d1e2f3a4b";
    let base = "[--dangerously-skip-permissions]\n[--verbose]\n[--output-format]\n[stream-json]\n[--disallowedTools]\n[ScheduleWakeup,CronCreate,CronDelete,RemoteTrigger]\n";
    let prompt = "[-p]\n[do the step]\n";
    for (label, args, session, want) in [
        (
            "fresh run",
            "",
            Some(id),
            format!("{base}[--session-id]\n[{id}]\n{prompt}"),
        ),
        (
            "resume run",
            "--resume",
            Some(id),
            format!("{base}[--resume]\n[{id}]\n{prompt}"),
        ),
        ("no session", "", None, format!("{base}{prompt}")),
        (
            "resume without session",
            "--resume",
            None,
            format!("{base}{prompt}"),
        ),
        (
            "empty session",
            "--resume",
            Some(""),
            format!("{base}{prompt}"),
        ),
    ] {
        let got = headless_args(&h, args, session);
        if got != want {
            errorf!(h, "{label}: claude args = {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestPROJ_ScaffoldHeadless_StopsOnFailure() {
    let h = H::new();
    init(&h);
    let script = agent_path(&h, "claude-headless.sh");

    fake_claude(&h, "exit 7");
    let prompt = format!("{}/prompt.txt", h.root);
    h.write_file(&prompt, "p");
    let out = run_script(
        &h,
        &format!(
            "export SAKUSEN_PROMPT_FILE='{prompt}' SAKUSEN_RESULT_FILE=/dev/null\n'{script}'\n"
        ),
    );
    if out.code == 0 {
        errorf!(h, "failed claude was reported as success");
    }

    let out = run_script(&h, &format!("unset SAKUSEN_PROMPT_FILE\n'{script}'\n"));
    if out.code == 0 {
        errorf!(h, "unset prompt variable was reported as success");
    }
}

#[test]
fn TestPROJ_Scaffold_HeadlessTaskCompletes() {
    let h = H::new();
    let yml = scaffolded_config(&h);
    h.write_file(
        ".sakusen.yml",
        &format!("{yml}\nworkflows:\n  - name: run\n    steps:\n      - name: implementing\n        prompt: p\n"),
    );
    h.must_git(&["add", ".sakusen.yml", ".gitignore"]);
    h.must_git(&["commit", "-m", "scaffold"]);
    fake_claude(
        &h,
        r#"echo '{"type":"result","result":"scaffold agent reply","duration_ms":10,"total_cost_usd":0}'"#,
    );
    h.start_daemon();
    h.must_sakusen(&[
        "create",
        "--title",
        "t",
        "--slug",
        "scaffold-run",
        "--no-worktree",
        "input",
    ]);
    h.wait_status(1, "completed");
    let steps = h.mcp().must_call(
        "get_task",
        json!({"task_id": 1, "include_step_outputs": true}),
    );
    if !steps.0.contains("scaffold agent reply") {
        errorf!(h, "agent result not stored: {}", steps.0);
    }
    let args: Vec<String> = read(&h, &format!("{}/claude-args.log", h.root))
        .lines()
        .map(str::to_string)
        .collect();
    let uuid = regex::Regex::new(
        r"^\[[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\]$",
    )
    .unwrap();
    let at = args.iter().position(|a| a == "[--session-id]");
    if at.is_none_or(|i| !args.get(i + 1).is_some_and(|v| uuid.is_match(v)))
        || args.iter().any(|a| a == "[--resume]")
    {
        errorf!(
            h,
            "claude args = {args:?}, want --session-id <uuid> and no --resume"
        );
    }
}

#[test]
fn TestPROJ_ScaffoldFormatter_AssistantText() {
    let h = H::new();
    let input = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"first"},{"type":"tool_use","name":"Read","input":{"file_path":"/a/b"}},{"type":"text","text":"second"}]}}"#,
        "\n",
        "not json at all\n",
        r#"{"type":"system"}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bare","input":{}}]}}"#,
        "\n",
    );
    let (out, _) = run_formatter(&h, input);
    if out.code != 0 || out.stdout != "first\nTool: Read — /a/b\nsecond\nTool: Bare\n" {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
}

fn tool_argument_cases() -> Vec<(String, String)> {
    let long = "x".repeat(130);
    let cut = "x".repeat(120);
    vec![
        (
            r#"{"command":"ls -la","file_path":"/p"}"#.to_string(),
            "ls -la".to_string(),
        ),
        (
            r#"{"file_path":"/p","path":"/q"}"#.to_string(),
            "/p".to_string(),
        ),
        (
            r#"{"path":"/q","pattern":"z"}"#.to_string(),
            "/q".to_string(),
        ),
        (r#"{"pattern":"z","url":"u"}"#.to_string(), "z".to_string()),
        (r#"{"url":"u","query":"q"}"#.to_string(), "u".to_string()),
        (
            r#"{"query":"q","description":"d"}"#.to_string(),
            "q".to_string(),
        ),
        (
            r#"{"description":"d","skill":"s"}"#.to_string(),
            "d".to_string(),
        ),
        (r#"{"skill":"s","prompt":"p"}"#.to_string(), "s".to_string()),
        (r#"{"prompt":"p"}"#.to_string(), "p".to_string()),
        (
            r#"{"command":"","path":"/fallback"}"#.to_string(),
            "/fallback".to_string(),
        ),
        (r#"{"command":"one\ntwo"}"#.to_string(), "one".to_string()),
        (format!(r#"{{"command":"{long}"}}"#), format!("{cut}…")),
    ]
}

#[test]
fn TestPROJ_ScaffoldFormatter_ToolArgumentSelection() {
    subtests(&tool_argument_cases(), |(input, want)| {
        let h = H::new();
        let event = format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"T","input":{input}}}]}}}}"#
        );
        let (out, _) = run_formatter(&h, &format!("{event}\n"));
        let line = format!("Tool: T — {want}\n");
        if out.stdout != line {
            errorf!(h, "stdout {:?}, want {line:?}", out.stdout);
        }
    });
}

#[test]
fn TestPROJ_ScaffoldFormatter_ResultEvents() {
    let h = H::new();
    let input = concat!(
        r#"{"type":"result","result":"the answer","duration_ms":1250,"total_cost_usd":0.25}"#,
        "\n",
    );
    let (out, result) = run_formatter(&h, input);
    if out.code != 0 || out.stdout != "Done (1.3s, $0.25)\n" {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
    if result.trim_end() != "the answer" {
        errorf!(h, "result file = {result:?}");
    }
}

#[test]
fn TestPROJ_ScaffoldFormatter_ErrorResultAndNoResultFile() {
    let h = H::new();
    let input = concat!(
        r#"{"type":"result","is_error":true,"result":"boom","duration_ms":2000,"total_cost_usd":1}"#,
        "\n",
    );
    init(&h);
    let input_path = format!("{}/stream.ndjson", h.root);
    h.write_file(&input_path, input);
    let script = agent_path(&h, "claude-stream-format.sh");
    let out = run_script(
        &h,
        &format!("unset SAKUSEN_RESULT_FILE\n'{script}' < '{input_path}'\n"),
    );
    if out.code != 0 || out.stdout != "Failed (2s, $1)\n" {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestPROJ_ScaffoldTmux_PassesPromptAndSettings() {
    let h = H::new();
    init(&h);
    let log = fake_claude(&h, "exit 0");
    let prompt = format!("{}/prompt.txt", h.root);
    h.write_file(&prompt, "do the thing");
    let script = agent_path(&h, "claude-tmux.sh");
    let settings = agent_path(&h, "claude-settings.json");
    let out = run_script(
        &h,
        &format!("export SAKUSEN_PROMPT_FILE='{prompt}'\n'{script}'\n"),
    );
    if out.code != 0 {
        fatalf!(h, "exit {}: {}", out.code, out.stderr);
    }
    let want =
        format!("[--dangerously-skip-permissions]\n[--settings]\n[{settings}]\n[do the thing]\n");
    let got = read(&h, &log);
    if got != want {
        errorf!(h, "claude args = {got:?}, want {want:?}");
    }
}

#[test]
fn TestPROJ_ScaffoldTmux_EmptyPromptOmitted() {
    subtests(&["empty file", "unset"], |case| {
        let h = H::new();
        init(&h);
        let log = fake_claude(&h, "exit 0");
        let script = agent_path(&h, "claude-tmux.sh");
        let settings = agent_path(&h, "claude-settings.json");
        let env = if *case == "unset" {
            "unset SAKUSEN_PROMPT_FILE".to_string()
        } else {
            let prompt = format!("{}/empty.txt", h.root);
            h.write_file(&prompt, "");
            format!("export SAKUSEN_PROMPT_FILE='{prompt}'")
        };
        let out = run_script(&h, &format!("{env}\n'{script}'\n"));
        if out.code != 0 {
            fatalf!(h, "exit {}: {}", out.code, out.stderr);
        }
        let want = format!("[--dangerously-skip-permissions]\n[--settings]\n[{settings}]\n");
        let got = read(&h, &log);
        if got != want {
            errorf!(h, "claude args = {got:?}, want {want:?}");
        }
    });
}

#[test]
fn TestPROJ_ScaffoldHook_WritesSentinelAtomically() {
    subtests(&[Some("implementing"), None], |prefix| {
        let h = H::new();
        init(&h);
        let done = format!("{}/done/nested", h.root);
        let export_prefix = match prefix {
            Some(p) => format!("export SAKUSEN_DONE_PREFIX='{p}'"),
            None => "unset SAKUSEN_DONE_PREFIX".to_string(),
        };
        let out = run_stop_hook(
            &h,
            &format!("export SAKUSEN_DONE_DIR='{done}'\n{export_prefix}"),
            "{\"session_id\":\"abc\"}\n",
        );
        if out.code != 0 {
            fatalf!(h, "hook exit {}: {}", out.code, out.stderr);
        }
        let names = dir_names(&h, &done);
        let want_prefix = format!("{}-", prefix.unwrap_or("step"));
        if names.len() != 1 || !names[0].starts_with(&want_prefix) || !names[0].ends_with(".json") {
            fatalf!(
                h,
                "sentinel files = {names:?}, want one {want_prefix}*.json"
            );
        }
        let got = read(&h, &format!("{done}/{}", names[0]));
        if got != "{\"session_id\":\"abc\"}\n" {
            errorf!(h, "sentinel payload = {got:?}");
        }
    });
}

#[test]
fn TestPROJ_ScaffoldHook_AlwaysExitsZero() {
    let h = H::new();
    init(&h);
    let out = run_stop_hook(&h, "unset SAKUSEN_DONE_DIR", "{}\n");
    if out.code != 0 {
        errorf!(h, "no done dir: exit {}", out.code);
    }

    let blocker = format!("{}/blocker", h.root);
    h.write_file(&blocker, "a file\n");
    let out = run_stop_hook(
        &h,
        &format!("export SAKUSEN_DONE_DIR='{blocker}/sub'"),
        "{}\n",
    );
    if out.code != 0 {
        errorf!(h, "uncreatable done dir: exit {}", out.code);
    }
}

/// A transcript with a user turn, an assistant turn and a non-text block.
const TRANSCRIPT: &str = concat!(
    r#"{"type":"user","message":{"content":"hello there"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"general reply"},{"type":"tool_use","name":"X","input":{}}]}}"#,
    "\n",
    r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"hidden"}]}}"#,
    "\n",
    r#"{"type":"system","message":{"content":"skip me"}}"#,
    "\n",
);
const TRANSCRIPT_OUTPUT: &str = "user: hello there\n\nassistant: general reply\n\n";

#[test]
fn TestPROJ_ScaffoldChatLog_TranscriptPath() {
    let h = H::new();
    init(&h);
    let transcript = format!("{}/transcript.jsonl", h.root);
    h.write_file(&transcript, TRANSCRIPT);
    let out = run_chat_log(
        &h,
        &format!("export SAKUSEN_TRANSCRIPT_PATH='{transcript}'"),
    );
    if out.code != 0 || out.stdout != TRANSCRIPT_OUTPUT {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestPROJ_ScaffoldChatLog_SessionLookup() {
    let h = H::new();
    init(&h);
    let encoded: String = h
        .project_dir
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let session = format!("{}/.claude/projects/{encoded}/sess-1.jsonl", h.home);
    h.write_file(&session, TRANSCRIPT);
    let out = run_chat_log(
        &h,
        "unset SAKUSEN_TRANSCRIPT_PATH\nexport SAKUSEN_SESSION_ID=sess-1",
    );
    if out.code != 0 || out.stdout != TRANSCRIPT_OUTPUT {
        errorf!(h, "exit {}, stdout {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestPROJ_ScaffoldChatLog_NothingToPrint() {
    let h = H::new();
    init(&h);
    let no_assistant = format!("{}/user-only.jsonl", h.root);
    h.write_file(
        &no_assistant,
        "{\"type\":\"user\",\"message\":{\"content\":\"prompt only\"}}\n",
    );
    for (label, env) in [
        (
            "no variables",
            "unset SAKUSEN_TRANSCRIPT_PATH SAKUSEN_SESSION_ID".to_string(),
        ),
        (
            "missing transcript",
            format!("export SAKUSEN_TRANSCRIPT_PATH='{}/absent.jsonl'", h.root),
        ),
        (
            "no assistant turn",
            format!("export SAKUSEN_TRANSCRIPT_PATH='{no_assistant}'"),
        ),
    ] {
        let out = run_chat_log(&h, &env);
        if out.code != 0 || !out.stdout.is_empty() {
            errorf!(h, "{label}: exit {}, stdout {:?}", out.code, out.stdout);
        }
    }
}

#[derive(Debug)]
struct DetectCase {
    files: &'static [(&'static str, &'static str)],
    kind: &'static str,
    test: Option<&'static str>,
    lint: Option<&'static str>,
}

const GO_MOD: (&str, &str) = ("go.mod", "module x\n");
const GEMFILE: (&str, &str) = ("Gemfile", "source 'x'\n");
const CARGO: (&str, &str) = ("Cargo.toml", "[package]\n");
const REQUIREMENTS: (&str, &str) = ("requirements.txt", "x\n");
const GO_CMDS: (&str, &str) = ("go test ./...", "golangci-lint run --fix");
const RUBOCOP: &str = "bundle exec rubocop -A";
const PYTEST: (&str, &str) = ("pytest", "ruff check --fix .");
const CARGO_CMDS: (&str, &str) = ("cargo test", "cargo clippy --fix --allow-dirty");

const fn case(
    files: &'static [(&'static str, &'static str)],
    kind: &'static str,
    cmds: (&'static str, &'static str),
) -> DetectCase {
    DetectCase {
        files,
        kind,
        test: Some(cmds.0),
        lint: Some(cmds.1),
    }
}

const DETECT_CASES: &[DetectCase] = &[
    DetectCase {
        files: &[],
        kind: "unknown",
        test: None,
        lint: None,
    },
    DetectCase {
        files: &[("package.json", "{}"), GO_MOD],
        kind: "node",
        test: None,
        lint: None,
    },
    case(&[("package.json", "{not json"), GO_MOD], "go", GO_CMDS),
    case(&[GO_MOD, GEMFILE], "go", GO_CMDS),
    case(
        &[GEMFILE, ("bin/rails", "#!/bin/sh\n")],
        "ruby",
        ("bin/rails test", RUBOCOP),
    ),
    case(
        &[GEMFILE, ("spec/a_spec.rb", "x\n")],
        "ruby",
        ("bundle exec rspec", RUBOCOP),
    ),
    case(&[GEMFILE], "ruby", ("bundle exec rake test", RUBOCOP)),
    case(
        &[GEMFILE, REQUIREMENTS],
        "ruby",
        ("bundle exec rake test", RUBOCOP),
    ),
    case(&[("pyproject.toml", "[x]\n")], "python", PYTEST),
    case(&[("setup.py", "x\n")], "python", PYTEST),
    case(&[REQUIREMENTS], "python", PYTEST),
    case(&[REQUIREMENTS, CARGO], "python", PYTEST),
    case(&[CARGO], "rust", CARGO_CMDS),
    DetectCase {
        files: &[("nested/go.mod", "module x\n")],
        kind: "unknown",
        test: None,
        lint: None,
    },
];

#[test]
fn TestPROJ_Detect_TypesAndOrder() {
    subtests(DETECT_CASES, |c| {
        let h = H::new();
        let lines = detect(&h, c.files);
        expect_line(&h, &lines, &format!("Detected project type: {}", c.kind));
        match c.test {
            Some(cmd) => expect_line(&h, &lines, &format!("  Test command: {cmd}")),
            None => expect_no_prefix(&h, &lines, "  Test command:"),
        }
        match c.lint {
            Some(cmd) => expect_line(&h, &lines, &format!("  Lint command: {cmd}")),
            None => expect_no_prefix(&h, &lines, "  Lint command:"),
        }
    });
}

const NODE_ALL: &str = r#"{"scripts":{"test":"x","lint":"y","lint:fix":"z","build":"b"}}"#;
const NODE_CASES: &[(&str, bool, Option<&str>, Option<&str>)] = &[
    (r#"{"scripts":{}}"#, false, None, None),
    (r#"{"scripts":{"test":"x"}}"#, false, Some("npm test"), None),
    (NODE_ALL, false, Some("npm test"), Some("npm run lint")),
    (SCRIPTS_LINT_FIX, false, None, Some("npm run lint:fix")),
    (r#"{"scripts":{"build":"b"}}"#, false, None, None),
    (NODE_ALL, true, Some("bun test"), Some("bun run lint")),
    (
        r#"{"scripts":{"lint":"y"}}"#,
        true,
        None,
        Some("bun run lint"),
    ),
    (r#"{"scripts":{"build":"b"}}"#, true, None, None),
];

#[test]
fn TestPROJ_Detect_NodeScripts() {
    subtests(NODE_CASES, |(package, bun, test, lint)| {
        let h = H::new();
        h.write_file("package.json", package);
        if *bun {
            h.write_file("bun.lockb", "");
        }
        let lines = init(&h);
        expect_line(&h, &lines, "Detected project type: node");
        match test {
            Some(cmd) => expect_line(&h, &lines, &format!("  Test command: {cmd}")),
            None => expect_no_prefix(&h, &lines, "  Test command:"),
        }
        match lint {
            Some(cmd) => expect_line(&h, &lines, &format!("  Lint command: {cmd}")),
            None => expect_no_prefix(&h, &lines, "  Lint command:"),
        }
    });
}

#[test]
fn TestPROJ_Detect_BunUsesDeclaredLintFix() {
    let h = H::new();
    h.write_file("package.json", SCRIPTS_LINT_FIX);
    h.write_file("bun.lockb", "");
    let lines = init(&h);
    expect_line(&h, &lines, "  Lint command: bun run lint:fix");
}
