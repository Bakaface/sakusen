#![allow(non_snake_case)]
use conformance::harness::setup_fail;
use conformance::prelude::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

/// Bounds a single wait, generous enough for a heavily loaded machine.
const STATE_WAIT: Duration = Duration::from_secs(60);

const ONE_STEP: &str =
    "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: step-prompt}\n";

/// Fails a failed step at once instead of retrying it.
const NO_RETRY: &str = "retry: {max_attempts: 0}\n";

const FAIL_ONCE: &str =
    "if [ ! -f \"$HOME/failed-once\" ]; then\n  touch \"$HOME/failed-once\"\n  exit 1\nfi\n";

/// Defaults on_complete to none so worktrees stay on disk for inspection.
fn state_yaml(h: &H, top: &str, workflows: &str) -> String {
    let stub = &h.stub_path;
    let on_complete = if top.contains("on_complete:") {
        ""
    } else {
        "on_complete: none\n"
    };
    format!(
        r#"default_agent: stub
agents:
  stub: {{mode: headless, command: {stub:?}}}
  tm: {{mode: tmux, command: {stub:?}}}
  claude-tmux: {{mode: tmux, command: {stub:?}}}
summarizer:
  agent: stub
poll_interval: 100ms
git:
  base_branch: main
{on_complete}{top}
{workflows}"#
    )
}

/// Puts launchctl and systemctl stubs reporting no service first on the
/// sandbox PATH, so `daemon status` never queries the real service manager.
fn no_service_manager(h: &H) {
    for name in ["launchctl", "systemctl"] {
        let path = format!("{}/{name}", h.bin_dir);
        if let Err(e) = fs::write(&path, "#!/bin/sh\nexit 3\n")
            .and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o755)))
        {
            setup_fail(&format!("write {name} stub: {e}"));
        }
    }
}

fn state_setup(h: &H, workflows: &str) {
    h.write_config(&state_yaml(h, "", workflows));
    h.start_daemon();
}

fn state_create(h: &H) {
    h.must_sakusen(&["create", "--title", "state task", "state task input"]);
}

fn state_worktree(h: &H, id: i32) -> String {
    let mut path = String::new();
    h.eventually(STATE_WAIT, "task has a worktree", || {
        path = h.task(id)["worktree_path"]
            .as_str()
            .unwrap_or("")
            .to_string();
        !path.is_empty()
    });
    path
}

fn data_dir(h: &H) -> String {
    format!("{}/sakusen", h.home)
}

fn log_dir(h: &H, id: i32) -> String {
    format!("{}/.sakusen/logs/{id}", h.project_dir)
}

fn task_log(h: &H, id: i32) -> String {
    state_read(h, &format!("{}/task.log", log_dir(h, id)))
}

fn state_read(h: &H, path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(body) => body,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    }
}

fn exists(path: &str) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn mode_of(h: &H, path: &str) -> u32 {
    match fs::metadata(path) {
        Ok(m) => m.permissions().mode() & 0o777,
        Err(e) => fatalf!(h, "stat {path}: {e}"),
    }
}

fn want_mode(h: &H, path: &str, want: u32) {
    let got = mode_of(h, path);
    if got != want {
        errorf!(h, "{path}: mode {got:o}, want {want:o}");
    }
}

fn make_dir(path: &str) {
    if let Err(e) = fs::create_dir_all(path) {
        setup_fail(&format!("mkdir {path}: {e}"));
    }
}

fn remove_path(path: &str) {
    let removed = if fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    if let Err(e) = removed {
        setup_fail(&format!("remove {path}: {e}"));
    }
}

/// An executable bash script under the sandbox root.
fn state_script(h: &H, name: &str, body: &str) -> String {
    let path = format!("{}/{name}", h.root);
    h.write_file(&path, &format!("#!/usr/bin/env bash\n{body}"));
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o755)) {
        setup_fail(&format!("chmod {name}: {e}"));
    }
    path
}

/// Publishes a sentinel atomically so the monitor never reads a partial file.
fn publish_sentinel(h: &H, wt: &str, name: &str, body: &str) {
    let dir = format!("{wt}/.sakusen/step-done");
    let tmp = format!("{dir}/.tmp-{name}");
    h.write_file(&tmp, body);
    if let Err(e) = fs::rename(&tmp, format!("{dir}/{name}")) {
        setup_fail(&format!("publish sentinel: {e}"));
    }
}

fn wait_file(h: &H, path: &str) {
    let base = path.rsplit('/').next().unwrap_or(path);
    h.eventually(STATE_WAIT, &format!("file {base}"), || exists(path));
}

fn latest_session(h: &H, id: i32) -> String {
    h.task(id)["latest_chat"]["session_id"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn step_env(h: &H, step: &str, key: &str) -> String {
    h.stub_calls("step")
        .iter()
        .find(|c| c.step == step)
        .and_then(|c| c.env.get(key).cloned())
        .unwrap_or_default()
}

/// Swaps the stub summarizer for an agent record, which is what gets the
/// synchronous prompt and result file contract.
fn with_summarizer_agent(yaml: &str, script: &str) -> String {
    let stub_section = "summarizer:\n  agent: stub\n";
    if !yaml.contains(stub_section) {
        setup_fail("config has no stub summarizer section");
    }
    yaml.replace(
        stub_section,
        &format!("  sum: {{mode: headless, command: {script:?}}}\nsummarizer:\n  agent: sum\n"),
    )
}

fn running_pid(h: &H) -> String {
    let status = h.must_sakusen(&["daemon", "status"]);
    status
        .lines()
        .next()
        .unwrap_or_default()
        .strip_prefix("Daemon is running (PID: ")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or("")
        .to_string()
}

/// A global agent the project can select, tagged by the file defining it.
fn tier_agent(h: &H, tier: &str) -> String {
    format!(
        "agents:\n  probe: {{mode: headless, command: {:?}, env: {{CONF_TIER: {tier}}}}}\n",
        h.stub_path
    )
}

fn tier_project() -> String {
    format!(
        "default_agent: probe\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\n{ONE_STEP}"
    )
}

fn run_tier_task(h: &H, id: i32) -> String {
    h.must_sakusen(&["create", "--title", "tier", "tier input"]);
    h.wait_status_in(id, "completed", STATE_WAIT);
    h.stub_calls("step")
        .last()
        .and_then(|c| c.env.get("CONF_TIER").cloned())
        .unwrap_or_default()
}

#[test]
fn TestSTATE_DataDir_FollowsXDG() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    h.start_daemon();
    if !exists(&format!("{}/daemon.pid", data_dir(&h))) {
        errorf!(h, "pid file not under $XDG_CONFIG_HOME/sakusen");
    }
    let other = format!("{}/other-xdg", h.root);
    let out = h.sakusen_env([("XDG_CONFIG_HOME", other.as_str())], &["daemon", "status"]);
    if !out.stdout.contains("Daemon is not running") {
        errorf!(
            h,
            "another XDG_CONFIG_HOME saw this daemon: {:?}",
            out.stdout
        );
    }
}

#[test]
fn TestSTATE_DataDir_EmptyXDGUsesDotConfigAndCreatesIt() {
    let h = H::with_env([("XDG_CONFIG_HOME", "")]);
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    let dir = format!("{}/.config/sakusen", h.home);
    if exists(&dir) {
        fatalf!(h, "{dir} exists before the daemon started");
    }
    h.start_daemon();
    if !exists(&format!("{dir}/daemon.pid")) {
        errorf!(h, "pid file not under $HOME/.config/sakusen");
    }
    want_mode(&h, &dir, 0o755);
}

#[test]
fn TestSTATE_DataDir_NoHomeUsesTempDir() {
    let h = H::new();
    no_service_manager(&h);
    let tmp = format!("{}/tmpdir", h.root);
    let pid = std::process::id().to_string();
    h.write_file(&format!("{tmp}/sakusen/daemon.pid"), &pid);
    let out = h.sakusen_env(
        [
            ("HOME", ""),
            ("XDG_CONFIG_HOME", ""),
            ("TMPDIR", tmp.as_str()),
        ],
        &["daemon", "status"],
    );
    let want = format!("Daemon is running (PID: {pid})");
    if !out.stdout.contains(&want) {
        errorf!(
            h,
            "code={} stdout={:?} stderr={:?}, want {want:?} from the temp-dir state",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestSTATE_DataDir_SharedAcrossProjects() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    let other = h.add_project(&state_yaml(&h, "", ONE_STEP));
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let out = h.sakusen_in(&other, &["create", "--title", "other", "other input"]);
    if out.code != 0 {
        fatalf!(h, "create in second project: {:?}", out.stderr);
    }
    h.wait_status_in(2, "completed", STATE_WAIT);
    if h.task(2)["project_path"].as_str().unwrap_or("") != other {
        errorf!(h, "task 2 project_path = {}", h.task(2)["project_path"]);
    }
    if h.task(1)["project_path"].as_str().unwrap_or("") != h.project_dir {
        errorf!(h, "task 1 project_path = {}", h.task(1)["project_path"]);
    }
}

#[test]
fn TestSTATE_Database_SurvivesRestart() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    h.restart_daemon();
    if h.task(1)["status"] != "completed" {
        errorf!(h, "task after restart: {}", h.task(1));
    }
}

#[test]
fn TestSTATE_Socket_CrashLeftoverDoesNotBlockStart() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    h.kill_daemon();
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
}

#[test]
fn TestSTATE_Socket_RemovedOnCleanStop() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    h.stop_daemon();
    let out = h.sakusen(&["tasks", "1"]);
    if out.code == 0 {
        errorf!(h, "client reached a stopped daemon: {:?}", out.stdout);
    }
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
}

#[test]
fn TestSTATE_Startup_DirectoryFailureAborts() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    // Config loading tolerates a missing directory, so only mkdir fails here.
    let read_only = format!("{}/read-only", h.root);
    make_dir(&read_only);
    if let Err(e) = fs::set_permissions(&read_only, fs::Permissions::from_mode(0o555)) {
        setup_fail(&format!("chmod read-only: {e}"));
    }
    let out = h.sakusen_env(
        [("XDG_CONFIG_HOME", read_only.as_str())],
        &["daemon", "start"],
    );
    if out.code == 0 || !out.stderr.contains(&read_only) {
        errorf!(
            h,
            "code={} stderr={:?}, want an abort naming the path",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestSTATE_PidFile_ContentModeAndRemoval() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    let path = format!("{}/daemon.pid", data_dir(&h));
    let body = state_read(&h, &path);
    let pid = running_pid(&h);
    if pid.is_empty() || body != pid {
        errorf!(h, "pid file {body:?}, status pid {pid:?}");
    }
    want_mode(&h, &path, 0o644);
    h.stop_daemon();
    if exists(&path) {
        errorf!(h, "pid file survived a clean stop");
    }
    let status = h.must_sakusen(&["daemon", "status"]);
    if !status.contains("Daemon is not running") {
        errorf!(h, "status with no pid file: {status:?}");
    }
}

#[test]
fn TestSTATE_PidFile_StartupReplacesExisting() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    let path = format!("{}/daemon.pid", data_dir(&h));
    h.write_file(&path, "garbage");
    h.start_daemon();
    let body = state_read(&h, &path);
    if body == "garbage" || body != running_pid(&h) {
        errorf!(h, "pid file after start: {body:?}");
    }
}

#[test]
fn TestSTATE_PidFile_UnparseableLeftInPlace() {
    let h = H::new();
    no_service_manager(&h);
    let path = format!("{}/daemon.pid", data_dir(&h));
    h.write_file(&path, "not-a-pid");
    let status = h.must_sakusen(&["daemon", "status"]);
    if !status.contains("Daemon is not running") {
        errorf!(h, "status = {status:?}");
    }
    if state_read(&h, &path) != "not-a-pid" {
        errorf!(h, "unparseable pid file was changed");
    }
}

#[test]
fn TestSTATE_PidFile_DeadProcessDeleted() {
    let h = H::new();
    no_service_manager(&h);
    let path = format!("{}/daemon.pid", data_dir(&h));
    // Above every platform's pid limit, so signalling it always fails.
    h.write_file(&path, "99999999");
    let status = h.must_sakusen(&["daemon", "status"]);
    if !status.contains("Daemon is not running") {
        errorf!(h, "status = {status:?}");
    }
    if exists(&path) {
        errorf!(h, "stale pid file was not deleted");
    }
}

#[test]
fn TestSTATE_PidFile_WriteFailureAborts() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    make_dir(&format!("{}/daemon.pid/inner", data_dir(&h)));
    let out = h.sakusen(&["daemon", "start"]);
    if out.code == 0 || !out.stderr.contains("failed to write pid file: ") {
        errorf!(h, "code={} stderr={:?}", out.code, out.stderr);
    }
}

#[test]
fn TestSTATE_DaemonLog_StderrOnlyEndsWithStopped() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    let out = std::thread::scope(|s| {
        let daemon = s.spawn(|| h.sakusen(&["daemon", "start"]));
        h.eventually(STATE_WAIT, "daemon accepts a stop request", || {
            h.sakusen(&["daemon", "stop"]).code == 0
        });
        daemon.join()
    });
    let out = match out {
        Ok(out) => out,
        Err(_) => fatalf!(h, "foreground daemon thread panicked"),
    };
    // Connections torn down by the shutdown can be reported after the final line.
    let last = out
        .stderr
        .lines()
        .rfind(|l| !l.contains("connection closed"))
        .unwrap_or("");
    if !last.ends_with("Daemon stopped") {
        errorf!(h, "last stderr line = {last:?}");
    }
    let entries = fs::read_dir(data_dir(&h))
        .map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>())
        .unwrap_or_default();
    if entries
        .iter()
        .any(|name| name.to_string_lossy().ends_with(".log"))
    {
        errorf!(h, "daemon created a log file: {entries:?}");
    }
}

#[test]
fn TestSTATE_GlobalConfig_YmlOverridesYamlAndIsNeverWritten() {
    let h = H::new();
    no_service_manager(&h);
    let yaml = tier_agent(&h, "from-yaml");
    let yml = tier_agent(&h, "from-yml");
    let (yaml_path, yml_path) = (
        format!("{}/config.yaml", data_dir(&h)),
        format!("{}/config.yml", data_dir(&h)),
    );
    h.write_file(&yaml_path, &yaml);
    h.write_file(&yml_path, &yml);
    h.write_config(&tier_project());
    h.start_daemon();
    let got = run_tier_task(&h, 1);
    if got != "from-yml" {
        errorf!(h, "CONF_TIER = {got:?}, want the config.yml value");
    }
    if state_read(&h, &yaml_path) != yaml || state_read(&h, &yml_path) != yml {
        errorf!(h, "a global config file was rewritten");
    }
}

#[test]
fn TestSTATE_GlobalConfig_NoXDGReadsHomeFiles() {
    let h = H::with_env([("XDG_CONFIG_HOME", "")]);
    no_service_manager(&h);
    h.write_file(
        &format!("{}/.config/sakusen/config.yaml", h.home),
        &tier_agent(&h, "from-dot-config-yaml"),
    );
    h.write_file(
        &format!("{}/.config/sakusen/config.yml", h.home),
        &tier_agent(&h, "from-dot-config-yml"),
    );
    h.write_config(&tier_project());
    h.start_daemon();
    let got = run_tier_task(&h, 1);
    if got != "from-dot-config-yaml" {
        errorf!(
            h,
            "CONF_TIER = {got:?}, want config.yaml with config.yml unread"
        );
    }
}

#[test]
fn TestSTATE_GlobalConfig_HomeSakusenYmlOverridesYaml() {
    let h = H::with_env([("XDG_CONFIG_HOME", "")]);
    no_service_manager(&h);
    h.write_file(
        &format!("{}/.config/sakusen/config.yaml", h.home),
        &tier_agent(&h, "from-dot-config-yaml"),
    );
    h.write_file(
        &format!("{}/.sakusen.yml", h.home),
        &tier_agent(&h, "from-home-yml"),
    );
    h.write_config(&tier_project());
    h.start_daemon();
    let got = run_tier_task(&h, 1);
    if got != "from-home-yml" {
        errorf!(h, "CONF_TIER = {got:?}, want the ~/.sakusen.yml value");
    }
}

#[test]
fn TestSTATE_GlobalConfig_ChangeIsPickedUpByDaemon() {
    let h = H::new();
    no_service_manager(&h);
    h.write_global_config(&tier_agent(&h, "before"));
    h.write_config(&tier_project());
    h.start_daemon();
    let got = run_tier_task(&h, 1);
    if got != "before" {
        errorf!(h, "CONF_TIER = {got:?}, want before");
    }
    h.write_global_config(&tier_agent(&h, "after"));
    let got = run_tier_task(&h, 2);
    if got != "after" {
        errorf!(h, "CONF_TIER = {got:?}, want the rewritten value");
    }
}

#[test]
fn TestSTATE_Definitions_WorkflowFileTiers() {
    subtests(&["project", "home", "xdg", "no_global_file"], |case| {
        let h = H::new();
        no_service_manager(&h);
        // A workflows list in the project would hide the global tier.
        h.write_config(&state_yaml(&h, "", ""));
        let body = "steps:\n  - {name: s, prompt: p}\n";
        match *case {
            "project" => h.write_file(".sakusen/workflows/from-file.yml", body),
            "home" => {
                h.write_file(&format!("{}/.sakusen.yml", h.home), "max_workers: 2\n");
                h.write_file(
                    &format!("{}/.sakusen/workflows/from-file.yml", h.home),
                    body,
                );
            }
            "xdg" => {
                h.write_file(&format!("{}/config.yml", data_dir(&h)), "max_workers: 2\n");
                h.write_file(
                    &format!("{}/.sakusen/workflows/from-file.yml", data_dir(&h)),
                    body,
                );
            }
            _ => h.write_file(
                &format!("{}/.sakusen/workflows/from-file.yml", h.home),
                body,
            ),
        }
        h.start_daemon();
        let out = h.sakusen(&["create", "--workflow", "from-file", "--title", "t", "input"]);
        let found = out.code == 0 && h.task(1)["workflow"] == "from-file";
        if found == (*case == "no_global_file") {
            errorf!(h, "{case}: from-file found = {found} ({:?})", out.stderr);
        }
    });
}

#[test]
fn TestSTATE_Definitions_PromptsProjectThenHomeWithoutGlobalFile() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(
        &h,
        "",
        "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: \"[{{prompt.both}}][{{prompt.home-only}}]\"}\n",
    ));
    h.write_file(".sakusen/prompts/both.md", "project");
    h.write_file(&format!("{}/.sakusen/prompts/both.md", h.home), "home");
    h.write_file(
        &format!("{}/.sakusen/prompts/home-only.md", h.home),
        "fallback",
    );
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let prompt = h.captured_prompt(1, "s");
    if !prompt.contains("[project][fallback]") {
        errorf!(h, "prompt = {prompt:?}");
    }
}

#[test]
fn TestSTATE_Definitions_TracksProjectThenHome() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    let body = "steps:\n  - {name: s, prompt: p}\n";
    h.write_file(".sakusen/tracks/in-project/workflows/go.yml", body);
    h.write_file(
        &format!("{}/.sakusen/tracks/in-home/workflows/go.yml", h.home),
        body,
    );
    h.start_daemon();
    let (text, is_err) = h.mcp().must_call(
        "list_workflows",
        json!({"project_path": h.project_dir, "include_hidden": true}),
    );
    if is_err || !text.contains("in-project:go") || !text.contains("in-home:go") {
        errorf!(h, "is_err={is_err} text={text}");
    }
}

#[test]
fn TestSTATE_Init_WritesFilesWithModes() {
    let h = H::new();
    no_service_manager(&h);
    h.must_sakusen(&["init"]);
    let p = &h.project_dir;
    want_mode(&h, &format!("{p}/.sakusen"), 0o755);
    want_mode(&h, &format!("{p}/.sakusen/agents"), 0o755);
    want_mode(&h, &format!("{p}/.sakusen.yml"), 0o644);
    let agents = match fs::read_dir(format!("{p}/.sakusen/agents")) {
        Ok(d) => d.flatten().map(|e| e.path()).collect::<Vec<_>>(),
        Err(e) => fatalf!(h, "read agents dir: {e}"),
    };
    if agents.is_empty() {
        errorf!(h, "no scaffolded agent files");
    }
    for path in &agents {
        let want = if path.extension().is_some_and(|e| e == "sh") {
            0o755
        } else {
            0o644
        };
        want_mode(&h, &path.to_string_lossy(), want);
    }
    let ignore = state_read(&h, &format!("{p}/.gitignore"));
    for entry in [".sakusen/", ".sakusen-output.log"] {
        let n = ignore.lines().filter(|l| l.trim() == entry).count();
        if n != 1 {
            errorf!(h, ".gitignore has {n} {entry:?} lines:\n{ignore}");
        }
    }
}

#[test]
fn TestSTATE_Init_ExistingFilesLeftAlone() {
    let h = H::new();
    no_service_manager(&h);
    h.must_sakusen(&["init"]);
    let p = h.project_dir.clone();
    let agents = format!("{p}/.sakusen/agents");
    let names = match fs::read_dir(&agents) {
        Ok(d) => d.flatten().map(|e| e.path()).collect::<Vec<_>>(),
        Err(e) => fatalf!(h, "read agents dir: {e}"),
    };
    let Some(first) = names.first() else {
        fatalf!(h, "no scaffolded agent files");
    };
    let first = first.to_string_lossy().into_owned();
    h.write_file(&first, "user edited\n");

    remove_path(&format!("{p}/.sakusen.yml"));
    h.must_sakusen(&["init"]);
    if state_read(&h, &first) != "user edited\n" {
        errorf!(h, "an existing agent file was overwritten");
    }

    let config = state_read(&h, &format!("{p}/.sakusen.yml"));
    remove_path(&first);
    let again = h.must_sakusen(&["init"]);
    if !again.contains(".sakusen.yml already exists") {
        errorf!(h, "second init printed {again:?}");
    }
    if exists(&first) || state_read(&h, &format!("{p}/.sakusen.yml")) != config {
        errorf!(h, "init wrote files although .sakusen.yml exists");
    }
}

#[test]
fn TestSTATE_Init_GitignoreCreatedWhenMissing() {
    let h = H::new();
    no_service_manager(&h);
    let path = format!("{}/.gitignore", h.project_dir);
    remove_path(&path);
    h.must_sakusen(&["init"]);
    want_mode(&h, &path, 0o644);
    let ignore = state_read(&h, &path);
    if !ignore.contains(".sakusen-output.log") {
        errorf!(h, ".gitignore = {ignore:?}");
    }
}

#[test]
fn TestSTATE_Init_GitignoreFailureOnlyWarns() {
    let h = H::new();
    no_service_manager(&h);
    let path = format!("{}/.gitignore", h.project_dir);
    remove_path(&path);
    make_dir(&path);
    let out = h.sakusen(&["init"]);
    let all = format!("{}{}", out.stdout, out.stderr);
    if out.code != 0 || !all.contains("Warning: failed to update .gitignore: ") {
        errorf!(h, "code={} output={all:?}", out.code);
    }
}

#[test]
fn TestSTATE_TaskLog_HeadlessLayoutAndReading() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);

    want_mode(&h, &log_dir(&h, 1), 0o755);
    want_mode(&h, &format!("{}/task.log", log_dir(&h, 1)), 0o644);
    let log = task_log(&h, 1);
    let lines: Vec<&str> = log.lines().collect();
    let timestamped = regex::Regex::new(r"^\[\d{2}:\d{2}:\d{2}\] ").unwrap();
    let header = lines
        .iter()
        .position(|l| timestamped.is_match(l) && l.ends_with("=== Step: s (task #1) ==="));
    let Some(header) = header else {
        fatalf!(h, "no step header in task log:\n{log}");
    };
    if !lines[header + 1..]
        .iter()
        .any(|l| timestamped.is_match(l) && l.ends_with("step-prompt"))
    {
        errorf!(h, "prompt not echoed with a timestamp:\n{log}");
    }
    if !log.contains("stub-stdout-decoy") {
        errorf!(h, "agent output missing from task log:\n{log}");
    }

    let shown = h.must_sakusen(&["logs", "1"]);
    if shown.lines().count() != lines.len() {
        errorf!(
            h,
            "logs printed {} lines, file has {}",
            shown.lines().count(),
            lines.len()
        );
    }
    let tail = h.must_sakusen(&["logs", "1", "--tail", "1"]);
    if tail.trim_end() != lines[lines.len() - 1] {
        errorf!(
            h,
            "--tail 1 = {tail:?}, last line {:?}",
            lines[lines.len() - 1]
        );
    }
}

#[test]
fn TestSTATE_TaskLog_RetryAppends() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, &[NO_RETRY, ONE_STEP].concat());
    h.hook("s", FAIL_ONCE);
    state_create(&h);
    h.wait_status_in(1, "failed", STATE_WAIT);
    let before = task_log(&h, 1);
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let after = task_log(&h, 1);
    if !after.starts_with(&before) {
        errorf!(
            h,
            "retry rewrote the log:\nbefore:\n{before}\nafter:\n{after}"
        );
    }
    let headers = after.matches("=== Step: s (task #1) ===").count();
    if headers != 2 {
        errorf!(h, "{headers} step headers, want 2:\n{after}");
    }
}

#[test]
fn TestSTATE_TaskLog_LoopIterationHeader() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - {name: a, prompt: p}\n      - {name: b, prompt: p, loop: {goto: a, max_iterations: 2}}\n",
    );
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let log = task_log(&h, 1);
    if !log.contains("=== Step: a (task #1) [iteration 1] ===") {
        errorf!(h, "no iteration header:\n{log}");
    }
}

#[test]
fn TestSTATE_TaskLog_TmuxStepWritesOnlyMarkers() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - {name: s, agent: tm, prompt: p, human: true}\n",
    );
    h.hook("s", "echo pane-output\nexec sleep 120\n");
    state_create(&h);
    h.wait_status_in(1, "tmux", STATE_WAIT);
    h.eventually(STATE_WAIT, "tmux markers logged", || {
        fs::read_to_string(format!("{}/task.log", log_dir(&h, 1)))
            .is_ok_and(|l| l.contains("Attach with: sakusen attach 1"))
    });
    let log = task_log(&h, 1);
    let from_header: Vec<&str> = log
        .lines()
        .skip_while(|l| !l.contains("=== Step: s (task #1) ==="))
        .collect();
    if from_header.len() != 3
        || !from_header[1].contains("Tmux session \"")
        || !from_header[1].ends_with("initiated")
    {
        errorf!(h, "tmux step log lines = {from_header:?}");
    }
    if log.contains("pane-output") {
        errorf!(h, "pane contents reached the task log:\n{log}");
    }
}

#[test]
fn TestSTATE_TaskLog_MissingAndUnknownReadEmpty() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    remove_path(&format!("{}/task.log", log_dir(&h, 1)));
    for id in ["1", "999"] {
        let out = h.must_sakusen(&["logs", id]);
        if !out.contains("No logs available") {
            errorf!(h, "logs {id} = {out:?}");
        }
    }
}

#[test]
fn TestSTATE_TaskLog_OverlongLineEndsReading() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let path = format!("{}/task.log", log_dir(&h, 1));
    let kept = task_log(&h, 1);
    let long = "x".repeat(1024 * 1024 + 16);
    h.write_file(&path, &format!("{kept}{long}\nafter-the-long-line\n"));
    let shown = h.must_sakusen(&["logs", "1"]);
    // A line over 1 MiB is returned like any other line.
    if shown.lines().count() != kept.lines().count() + 2
        || !shown.contains(&long)
        || !shown.contains("after-the-long-line")
    {
        errorf!(
            h,
            "got {} lines, want {} with the long line and the line after it",
            shown.lines().count(),
            kept.lines().count() + 2
        );
    }
}

#[test]
fn TestSTATE_BranchLogs_SeparateFromTaskLog() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: left, prompt: p}\n            - {name: right, prompt: p}\n",
    );
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    for branch in ["left", "right"] {
        let log = state_read(&h, &format!("{}/branch-{branch}.log", log_dir(&h, 1)));
        if !log.contains(&format!("=== Step: {branch} (task #1) ===")) {
            errorf!(h, "branch-{branch}.log has no header:\n{log}");
        }
        let raw = state_read(&h, &format!("{wt}/.sakusen/output-{branch}.log"));
        if !raw.contains("stub-stdout-decoy") {
            errorf!(h, "output-{branch}.log = {raw:?}");
        }
    }
    let log = task_log(&h, 1);
    if log.contains("stub-stdout-decoy") {
        errorf!(h, "branch agent output reached task.log:\n{log}");
    }
}

#[test]
fn TestSTATE_RawOutput_AtWorktreeRootEvenWithWorkdir() {
    let h = H::new();
    no_service_manager(&h);
    h.write_file("sub/.gitkeep", "");
    h.must_git(&["add", "sub/.gitkeep"]);
    h.must_git(&["commit", "-m", "add sub"]);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    workdir: sub\n    steps:\n      - {name: s, prompt: p}\n",
    );
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    let raw = state_read(&h, &format!("{wt}/.sakusen-output.log"));
    if !raw.contains("stub-stdout-decoy") {
        errorf!(h, "raw output = {raw:?}");
    }
    if exists(&format!("{wt}/sub/.sakusen-output.log")) {
        errorf!(h, "raw output written into the start directory");
    }
}

#[test]
fn TestSTATE_RawOutput_TruncatedAtEachStart() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, &[NO_RETRY, ONE_STEP].concat());
    h.hook(
        "s",
        "if [ ! -f \"$HOME/failed-once\" ]; then\n  touch \"$HOME/failed-once\"\n  echo first-run-output\n  exit 1\nfi\n",
    );
    state_create(&h);
    h.wait_status_in(1, "failed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    let first = state_read(&h, &format!("{wt}/.sakusen-output.log"));
    if !first.contains("first-run-output") {
        errorf!(h, "first run output = {first:?}");
    }
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let raw = state_read(&h, &format!("{wt}/.sakusen-output.log"));
    if raw.contains("first-run-output") || !raw.contains("stub-stdout-decoy") {
        errorf!(h, "raw output after retry = {raw:?}");
    }
}

#[test]
fn TestSTATE_RawOutput_IgnoredWhenDecidingChanges() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "on_complete: merge\n", ONE_STEP));
    // The newest commit touches only the raw log, so a fresh worktree has
    // nothing meaningful to report.
    h.write_file(".sakusen-output.log", "noise\n");
    h.must_git(&["add", ".sakusen-output.log"]);
    h.must_git(&["commit", "-m", "noise"]);
    h.start_daemon();
    let head = h.must_git(&["rev-parse", "main"]);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    if h.must_git(&["rev-parse", "main"]) != head {
        errorf!(h, "a task whose only output is the raw log changed main");
    }
}

#[test]
fn TestSTATE_StepFiles_PromptAndResultPaths() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    h.respond("s", "the-result\n");
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    let prompt = format!("{wt}/.sakusen/step-prompt-s.txt");
    let result = format!("{wt}/.sakusen/step-result-s.txt");
    if step_env(&h, "s", "SAKUSEN_PROMPT_FILE") != prompt {
        errorf!(
            h,
            "SAKUSEN_PROMPT_FILE = {:?}",
            step_env(&h, "s", "SAKUSEN_PROMPT_FILE")
        );
    }
    if step_env(&h, "s", "SAKUSEN_RESULT_FILE") != result {
        errorf!(
            h,
            "SAKUSEN_RESULT_FILE = {:?}",
            step_env(&h, "s", "SAKUSEN_RESULT_FILE")
        );
    }
    want_mode(&h, &prompt, 0o644);
    if !state_read(&h, &prompt).contains("step-prompt") {
        errorf!(h, "prompt file = {:?}", state_read(&h, &prompt));
    }
    if h.step_context(1, "s").trim() != "the-result" {
        errorf!(h, "step context = {:?}", h.step_context(1, "s"));
    }
}

#[test]
fn TestSTATE_StepFiles_RetryReplacesPromptAndClearsResult() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, &[NO_RETRY, ONE_STEP].concat());
    h.hook(
        "s",
        r#"[ ! -e "$SAKUSEN_RESULT_FILE" ] || touch "$HOME/stale-result"
if [ ! -f "$HOME/failed-once" ]; then
  touch "$HOME/failed-once"
  echo earlier-result > "$SAKUSEN_RESULT_FILE"
  echo tampered >> "$SAKUSEN_PROMPT_FILE"
  exit 1
fi
"#,
    );
    state_create(&h);
    h.wait_status_in(1, "failed", STATE_WAIT);
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", STATE_WAIT);
    if exists(&format!("{}/stale-result", h.home)) {
        errorf!(h, "an earlier result file was visible to the next run");
    }
    let wt = state_worktree(&h, 1);
    let prompt = state_read(&h, &format!("{wt}/.sakusen/step-prompt-s.txt"));
    if prompt.contains("tampered") {
        errorf!(h, "prompt file not replaced: {prompt:?}");
    }
}

#[test]
fn TestSTATE_StepName_SlashRejectedAtLoad() {
    let h = H::new();
    no_service_manager(&h);
    h.write_file(
        ".sakusen.yml",
        &state_yaml(
            &h,
            "",
            "workflows:\n  - name: w\n    steps:\n      - {name: a/b, prompt: p}\n",
        ),
    );
    let out = h.sakusen(&["validate"]);
    if out.code == 0 || !format!("{}{}", out.stdout, out.stderr).contains("a/b") {
        errorf!(
            h,
            "code={} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestSTATE_TmuxFiles_WrapperAndSentinelDir() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - {name: s, agent: tm, prompt: p, human: true}\n",
    );
    h.hook("s", "exec sleep 120\n");
    state_create(&h);
    h.wait_status_in(1, "tmux", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    want_mode(&h, &format!("{wt}/.sakusen/run-step-s.sh"), 0o755);
    want_mode(&h, &format!("{wt}/.sakusen/step-done"), 0o755);
    let done_dir = step_env(&h, "s", "SAKUSEN_DONE_DIR");
    if done_dir != format!("{wt}/.sakusen/step-done") {
        errorf!(h, "SAKUSEN_DONE_DIR = {done_dir:?}");
    }
}

#[test]
fn TestSTATE_TmuxFiles_ContinueUsesSeparateNames() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    let step_prompt = state_read(&h, &format!("{wt}/.sakusen/step-prompt-s.txt"));
    h.must_sakusen(&["continue", "1"]);
    wait_file(&h, &format!("{wt}/.sakusen/run-continue.sh"));
    want_mode(
        &h,
        &format!("{wt}/.sakusen/session-prompt-continue.txt"),
        0o644,
    );
    want_mode(&h, &format!("{wt}/.sakusen/run-continue.sh"), 0o755);
    if state_read(&h, &format!("{wt}/.sakusen/step-prompt-s.txt")) != step_prompt {
        errorf!(h, "continue overwrote the step prompt file");
    }
}

#[test]
fn TestSTATE_Sentinel_PrefixSanitized() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - {name: a.b, agent: tm, prompt: p}\n",
    );
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let prefix = step_env(&h, "a.b", "SAKUSEN_DONE_PREFIX");
    if prefix != "a_b" {
        errorf!(h, "SAKUSEN_DONE_PREFIX = {prefix:?}");
    }
}

#[test]
fn TestSTATE_Sentinel_MatchingRules() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - {name: reviewing, agent: tm, prompt: p}\n",
    );
    h.hook("reviewing", "exec sleep 120\n");
    state_create(&h);
    h.wait_status_in(1, "tmux", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    for name in [
        "reviewing-tests-100.json",
        ".reviewing-100.json",
        "reviewing-100.txt",
        "reviewing-abc.json",
    ] {
        publish_sentinel(&h, &wt, name, "{}");
    }
    h.consistently(
        Duration::from_secs(2),
        "non-matching sentinels ignored",
        || h.task(1)["status"] == "tmux",
    );
    // Unparseable content still signals the end of the turn.
    publish_sentinel(&h, &wt, "reviewing-100.json", "not json");
    h.wait_status_in(1, "completed", STATE_WAIT);
}

#[test]
fn TestSTATE_Sentinel_OwnClearedBeforeLaunchOthersKept() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "retry: {max_attempts: 0}\nworkflows:\n  - name: w\n    steps:\n      - {name: a, agent: tm, prompt: p}\n      - {name: f, prompt: p}\n",
    );
    h.hook(
        "a",
        r#"ls -A "$SAKUSEN_DONE_DIR" >> "$HOME/listing"
echo --- >> "$HOME/listing"
touch "$SAKUSEN_DONE_DIR/other-1.json"
exec sleep 120
"#,
    );
    h.hook("f", FAIL_ONCE);
    state_create(&h);
    let path = format!("{}/listing", h.home);
    let launches =
        |n: usize| fs::read_to_string(&path).is_ok_and(|l| l.matches("---\n").count() >= n);
    h.wait_status_in(1, "tmux", STATE_WAIT);
    h.eventually(STATE_WAIT, "first launch listed", || launches(1));
    let wt = state_worktree(&h, 1);
    publish_sentinel(&h, &wt, "a-100.json", "{}");
    h.wait_status_in(1, "failed", STATE_WAIT);
    h.must_sakusen(&["retry", "1", "--from-step", "a"]);
    h.eventually(STATE_WAIT, "second launch listed", || launches(2));
    let listing = state_read(&h, &path);
    let second = listing.split("---\n").nth(1).unwrap_or("");
    if !second.contains("other-1.json") {
        errorf!(h, "another step's sentinel was removed: {listing:?}");
    }
    if second.lines().any(|l| l.starts_with("a-")) {
        errorf!(h, "own sentinel survived relaunch: {listing:?}");
    }
}

#[test]
fn TestSTATE_Worktree_NoUnusedLogsDir() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    if exists(&format!("{wt}/.sakusen/logs")) {
        errorf!(h, "unused worktree .sakusen/logs directory exists");
    }
}

#[test]
fn TestSTATE_Images_SuspendToolPathGone() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    let tools = h.mcp().must_list_tools();
    if tools.iter().any(|t| t == "create_tasks_and_wait") {
        errorf!(h, "create_tasks_and_wait still advertised: {tools:?}");
    }
}

fn state_images(h: &H, images: &[String]) {
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "images task", "title": "images", "workflow": "w", "images": images}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
}

#[test]
fn TestSTATE_Images_CopiedByBaseName() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    let (a, b) = (
        format!("{}/one/same.png", h.root),
        format!("{}/two/same.png", h.root),
    );
    h.write_file(&a, "first");
    h.write_file(&b, "second");
    state_images(&h, &[a, b]);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    let copied = format!("{wt}/.sakusen/images/same.png");
    want_mode(&h, &copied, 0o644);
    if state_read(&h, &copied) != "second" {
        errorf!(
            h,
            "same base name did not overwrite: {:?}",
            state_read(&h, &copied)
        );
    }
}

#[test]
fn TestSTATE_Images_CopyFailureDoesNotStopTask() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_images(&h, &[format!("{}/absent/gone.png", h.root)]);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let wt = state_worktree(&h, 1);
    if exists(&format!("{wt}/.sakusen/images/gone.png")) {
        errorf!(h, "a missing source produced a copy");
    }
}

#[test]
fn TestSTATE_WorktreeRoot_SlashesInBranchReplaced() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let task = h.task(1);
    let branch = task["branch"].as_str().unwrap_or("");
    if !branch.contains('/') {
        fatalf!(h, "branch {branch:?} has no slash to replace");
    }
    let want = format!(
        "{}/.sakusen/worktrees/{}",
        h.project_dir,
        branch.replace('/', "-")
    );
    if task["worktree_path"].as_str().unwrap_or("") != want || !exists(&want) {
        errorf!(h, "worktree_path = {}, want {want}", task["worktree_path"]);
    }
    want_mode(&h, &format!("{}/.sakusen/worktrees", h.project_dir), 0o755);
}

#[test]
fn TestSTATE_WorktreeRoot_IsolatedBranchIsSibling() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - {name: a, prompt: p}\n      - name: g\n        parallel:\n          isolation: worktree\n          branches:\n            - {name: br, prompt: p}\n",
    );
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let want = format!("{}-br", state_worktree(&h, 1));
    let cwd = h
        .stub_calls("step")
        .iter()
        .find(|c| c.step == "br")
        .map(|c| c.cwd.clone())
        .unwrap_or_default();
    if cwd != want {
        errorf!(h, "branch agent cwd = {cwd:?}, want {want:?}");
    }
}

#[test]
fn TestSTATE_TempFiles_SyncAgentScratchRemoved() {
    let h = H::new();
    no_service_manager(&h);
    let summarizer = state_script(
        &h,
        "title.sh",
        r#"dirname "$SAKUSEN_PROMPT_FILE" > "$HOME/scratch-dir"
basename "$SAKUSEN_PROMPT_FILE" > "$HOME/prompt-name"
basename "$SAKUSEN_RESULT_FILE" > "$HOME/result-name"
[ -z "$(find "$SAKUSEN_PROMPT_FILE" -perm 644)" ] || touch "$HOME/prompt-mode-ok"
echo Generated title > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&with_summarizer_agent(
        &state_yaml(&h, "", ONE_STEP),
        &summarizer,
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "needs a generated title"]);
    h.wait_status_in(1, "completed", STATE_WAIT);

    let read = |name: &str| {
        state_read(&h, &format!("{}/{name}", h.home))
            .trim()
            .to_string()
    };
    let scratch = read("scratch-dir");
    let base = scratch.rsplit('/').next().unwrap_or("");
    if !base.starts_with("sakusen-agent-") {
        errorf!(h, "scratch dir = {scratch:?}");
    }
    if read("prompt-name") != "prompt.txt" || read("result-name") != "result.txt" {
        errorf!(
            h,
            "scratch files = {:?} {:?}",
            read("prompt-name"),
            read("result-name")
        );
    }
    if !exists(&format!("{}/prompt-mode-ok", h.home)) {
        errorf!(h, "prompt.txt is not mode 0644");
    }
    if exists(&scratch) {
        errorf!(h, "scratch dir {scratch} survived the call");
    }
}

#[test]
fn TestSTATE_LogRemoval_MergedKeepsThenCleanupRemoves() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "on_complete: merge\n", ONE_STEP));
    h.hook(
        "s",
        "echo change > change.txt\ngit add change.txt\ngit commit -q -m change\n",
    );
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    h.assert_merged(1);
    let dir = log_dir(&h, 1);
    if !exists(&dir) {
        fatalf!(h, "merged task lost its logs");
    }
    let out = h.must_sakusen(&["cleanup", "1"]);
    if !out.contains("Cleaned up task #1") {
        errorf!(h, "cleanup = {out:?}");
    }
    if exists(&dir) {
        errorf!(h, "cleanup left the log directory");
    }
}

#[test]
fn TestSTATE_LogRemoval_CleanupCountsMissingLogDirAsCleaned() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "on_complete: merge\n", ONE_STEP));
    h.hook(
        "s",
        "echo change > change.txt\ngit add change.txt\ngit commit -q -m change\n",
    );
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    h.assert_merged(1);
    remove_path(&log_dir(&h, 1));
    let out = h.must_sakusen(&["cleanup", "1"]);
    if !out.contains("Cleaned up task #1") {
        errorf!(h, "cleanup = {out:?}");
    }
}

#[test]
fn TestSTATE_LogRemoval_DeleteRemovesLogs() {
    let h = H::new();
    no_service_manager(&h);
    state_setup(&h, ONE_STEP);
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let dir = log_dir(&h, 1);
    if !exists(&dir) {
        fatalf!(h, "task has no logs");
    }
    h.must_sakusen(&["delete", "1", "--yes"]);
    h.eventually(STATE_WAIT, "logs removed after delete", || !exists(&dir));
}

#[test]
fn TestSTATE_LogRemoval_ProjectRemoveRemovesLogs() {
    let h = H::new();
    no_service_manager(&h);
    h.write_config(&state_yaml(&h, "", ONE_STEP));
    let other = h.add_project(&state_yaml(&h, "", ONE_STEP));
    h.start_daemon();
    let out = h.sakusen_in(&other, &["create", "--title", "other", "other input"]);
    if out.code != 0 {
        fatalf!(h, "create: {:?}", out.stderr);
    }
    h.wait_status_in(1, "completed", STATE_WAIT);
    let dir = format!("{other}/.sakusen/logs/1");
    if !exists(&dir) {
        fatalf!(h, "task has no logs");
    }
    h.must_sakusen(&["projects", "remove", other.as_str(), "--yes"]);
    h.eventually(STATE_WAIT, "logs removed after project removal", || {
        !exists(&dir)
    });
}

const CHAT_FLOW: &str = "workflows:\n  - name: w\n    steps:\n      - {name: a, agent: tm, prompt: p}\n      - {name: f, prompt: p}\n";

/// Runs tmux step `a` to a recorded session, then fails headless step `f`.
fn chat_to_failure(h: &H) {
    state_setup(h, &[NO_RETRY, CHAT_FLOW].concat());
    h.hook("a", "exec sleep 120\n");
    h.hook("f", FAIL_ONCE);
    state_create(h);
    h.wait_status_in(1, "tmux", STATE_WAIT);
    let wt = state_worktree(h, 1);
    publish_sentinel(h, &wt, "a-100.json", r#"{"session_id":"sess-a"}"#);
    h.wait_status_in(1, "failed", STATE_WAIT);
    if latest_session(h, 1) != "sess-a" {
        fatalf!(h, "latest_chat = {}", h.task(1)["latest_chat"]);
    }
}

#[test]
fn TestSTATE_Chats_FullRetryDeletesRecords() {
    let h = H::new();
    no_service_manager(&h);
    chat_to_failure(&h);
    h.hook("a", "exec sleep 120\n");
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "tmux", STATE_WAIT);
    if latest_session(&h, 1) == "sess-a" {
        errorf!(
            h,
            "full retry kept the session: {}",
            h.task(1)["latest_chat"]
        );
    }
}

#[test]
fn TestSTATE_Chats_FromStepRetryKeepsEarlierRecords() {
    let h = H::new();
    no_service_manager(&h);
    chat_to_failure(&h);
    h.must_sakusen(&["retry", "1", "--from-step", "f"]);
    h.wait_status_in(1, "completed", STATE_WAIT);
    if latest_session(&h, 1) != "sess-a" {
        errorf!(h, "latest_chat = {}", h.task(1)["latest_chat"]);
    }
}

#[test]
fn TestSTATE_ChatContent_HeadlessFromTaskLog() {
    let h = H::new();
    no_service_manager(&h);
    let summarizer = state_script(
        &h,
        "chat-sum.sh",
        r#"case "${SAKUSEN_PURPOSE:-step}" in
  step) for _ in $(seq 400); do echo HEADLESS-CHAT-MARKER; done ;;
  summarize_chat)
    cp "$SAKUSEN_PROMPT_FILE" "$HOME/chat-prompt"
    echo chat summary > "$SAKUSEN_RESULT_FILE"
    ;;
  *) echo summary > "$SAKUSEN_RESULT_FILE" ;;
esac
"#,
    );
    let yaml = state_yaml(
        &h,
        "",
        "workflows:\n  - name: w\n    steps:\n      - {name: s, agent: sum, prompt: step-prompt, summarization_strategy: summarize_chat}\n      - {name: t, prompt: p}\n",
    );
    h.write_config(&with_summarizer_agent(&yaml, &summarizer));
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "completed", STATE_WAIT);
    let prompt = state_read(&h, &format!("{}/chat-prompt", h.home));
    if !prompt.contains("HEADLESS-CHAT-MARKER") {
        errorf!(
            h,
            "summarize_chat prompt lacks the streamed output:\n{prompt}"
        );
    }
}

#[test]
fn TestSTATE_ChatContent_TmuxUsesChatLogCommand() {
    let h = H::new();
    no_service_manager(&h);
    let chat_log = state_script(
        &h,
        "chat.sh",
        r#"pwd > "$HOME/chat-cwd"
echo CHAT-BODY-MARKER
"#,
    );
    let summarizer = state_script(
        &h,
        "chat-sum.sh",
        r#"if [ "${SAKUSEN_PURPOSE:-}" = summarize_chat ]; then
  cp "$SAKUSEN_PROMPT_FILE" "$HOME/chat-prompt"
fi
echo chat summary > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.hook("s", "exec sleep 120\n");
    h.write_config(&format!(
        "default_agent: t\nagents:\n  t: {{mode: tmux, command: {:?}, chat_log_command: {chat_log:?}}}\n  sum: {{mode: headless, command: {summarizer:?}}}\nsummarizer: {{agent: sum}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nworkflows:\n  - name: w\n    steps:\n      - {{name: s, prompt: p, summarization_strategy: summarize_chat}}\n      - {{name: after, agent: sum, prompt: p}}\n",
        h.stub_path
    ));
    h.start_daemon();
    state_create(&h);
    h.wait_status_in(1, "tmux", STATE_WAIT);
    publish_sentinel(&h, &state_worktree(&h, 1), "s-100.json", "{}");
    h.wait_status_in(1, "completed", STATE_WAIT);
    let prompt = state_read(&h, &format!("{}/chat-prompt", h.home));
    if !prompt.contains("CHAT-BODY-MARKER") {
        errorf!(h, "summarize_chat prompt lacks the chat log:\n{prompt}");
    }
    let wt = state_worktree(&h, 1);
    let cwd = state_read(&h, &format!("{}/chat-cwd", h.home));
    if cwd.trim() != wt {
        errorf!(h, "chat_log_command cwd = {cwd:?}, want {wt:?}");
    }
}
