#![allow(non_snake_case)]
use conformance::harness::{StubCall, setup_fail};
use conformance::prelude::*;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

/// Bounds a single wait, generous enough for a heavily loaded machine.
const WT_WAIT: Duration = Duration::from_secs(60);

const WT_ONE_STEP: &str = "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p}\n";

/// A single step's summary becomes the task context without calling the
/// summarizer, so tests that need it to run use two steps.
const WT_TWO_STEPS: &str =
    "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p}\n      - {name: t, prompt: p}\n";

const WT_ISOLATED: &str = r#"workflows:
  - name: w
    steps:
      - {name: a, prompt: p}
      - name: g
        parallel:
          isolation: worktree
          branches:
            - {name: br, prompt: p}
"#;

const WT_WORKDIR_FLOWS: &str = r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
  - name: pinned
    workdir: pin
    steps:
      - {name: s, prompt: p}
"#;

const WT_WORKTREE_DIR: &str = "sakusen-1-wt";
const WT_BRANCH: &str = "sakusen/1-wt";

const WT_COMMIT_A: &str = "echo a > a.txt; git add a.txt; git commit -q -m a";
/// Lets a failing step fail its task at once.
const WT_NO_RETRY: &str = "retry: {max_attempts: 0}\n";
const WT_MERGE_TOP: &str = "on_complete: merge\ngit:\n  base_branch: main\n";

const WT_NOISY_FAILURE: &str =
    "head -c 600 /dev/zero | tr '\\0' A\necho noisy-stderr >&2\nexit 3\n";

/// Defaults on_complete to none so worktrees stay on disk for inspection.
fn wt_yaml(h: &H, top: &str, workflows: &str) -> String {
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
{on_complete}{top}
{workflows}"#
    )
}

fn wt_setup(h: &H, top: &str, workflows: &str) {
    h.write_config(&wt_yaml(h, top, workflows));
    h.start_daemon();
}

fn wt_create(h: &H, extra: &[&str]) {
    let mut args = vec!["create", "--title", "wt"];
    args.extend_from_slice(extra);
    args.push("wt input");
    h.must_sakusen(&args);
}

fn wt_str(task: &Value, key: &str) -> String {
    task[key].as_str().unwrap_or_default().to_string()
}

fn wt_dir(h: &H, name: &str) -> String {
    format!("{}/.sakusen/worktrees/{name}", h.project_dir)
}

fn wt_at(h: &H, rel: &str) -> String {
    format!("{}/{rel}", h.project_dir)
}

fn wt_log(h: &H) -> String {
    format!("{}/setup.log", h.root)
}

fn wt_exists(path: &str) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn wt_read(h: &H, path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(body) => body,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    }
}

fn wt_lines(path: &str) -> Vec<String> {
    fs::read_to_string(path)
        .map(|body| body.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

fn wt_equal_lines(h: &H, path: &str, want: &[&str]) {
    let got = wt_lines(path);
    if got != want {
        errorf!(h, "{path} = {got:?}, want {want:?}");
    }
}

fn wt_same_file(h: &H, a: &str, b: &str) -> bool {
    let stat = |path: &str| match fs::metadata(path) {
        Ok(m) => (m.dev(), m.ino()),
        Err(e) => fatalf!(h, "stat {path}: {e}"),
    };
    stat(a) == stat(b)
}

fn wt_mode(h: &H, path: &str) -> u32 {
    match fs::metadata(path) {
        Ok(m) => m.permissions().mode() & 0o777,
        Err(e) => fatalf!(h, "stat {path}: {e}"),
    }
}

fn wt_is_regular(h: &H, path: &str) -> bool {
    match fs::symlink_metadata(path) {
        Ok(m) => m.file_type().is_file(),
        Err(e) => fatalf!(h, "lstat {path}: {e}"),
    }
}

fn wt_chmod(path: &str, mode: u32) {
    if let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(mode)) {
        setup_fail(&format!("chmod {path}: {e}"));
    }
}

fn wt_symlink(target: &str, link: &str) {
    if let Err(e) = symlink(target, link) {
        setup_fail(&format!("symlink {link}: {e}"));
    }
}

fn wt_remove_dir(path: &str) {
    if let Err(e) = fs::remove_dir_all(path) {
        setup_fail(&format!("remove {path}: {e}"));
    }
}

fn wt_branch_exists(h: &H, branch: &str) -> bool {
    let reference = format!("refs/heads/{branch}");
    h.git(&["rev-parse", "--verify", "--quiet", &reference]).code == 0
}

fn wt_rev(h: &H, rev: &str) -> String {
    h.must_git(&["rev-parse", rev]).trim().to_string()
}

/// Commits `file` on a new branch forked from main and returns its tip.
fn wt_branch_off(h: &H, branch: &str, file: &str) -> String {
    h.must_git(&["checkout", "-q", "-b", branch, "main"]);
    h.write_file(file, &format!("{branch}\n"));
    h.must_git(&["add", file]);
    h.must_git(&["commit", "-q", "-m", &format!("commit on {branch}")]);
    let tip = wt_rev(h, "HEAD");
    h.must_git(&["checkout", "-q", "main"]);
    tip
}

fn wt_commit_on_main(h: &H, file: &str) {
    h.write_file(file, "");
    h.must_git(&["add", file]);
    h.must_git(&["commit", "-q", "-m", &format!("add {file}")]);
}

/// Fails the step's first run after running `first`, and runs `then` on later
/// runs.
fn wt_fail_first_hook(h: &H, first: &str, then: &str) -> String {
    let flag = format!("{}/failed-once", h.root);
    format!("if [ ! -e {flag:?} ]; then\n  touch {flag:?}\n  {first}\n  exit 3\nfi\n{then}\n")
}

fn wt_block_hook(h: &H) -> String {
    format!(
        "touch {:?}\nfor _ in $(seq 1 1200); do sleep 0.1; done\n",
        format!("{}/started", h.root)
    )
}

fn wt_await_started(h: &H) {
    let started = format!("{}/started", h.root);
    h.eventually(WT_WAIT, "hook started", || wt_exists(&started));
}

fn wt_step_calls(h: &H, step: &str) -> usize {
    h.stub_calls("").iter().filter(|c| c.step == step).count()
}

fn wt_step_call(h: &H, task_id: &str, step: &str) -> StubCall {
    let found = h.stub_calls("").into_iter().rev().find(|c| {
        c.step == step && c.env.get("SAKUSEN_TASK_ID").map(String::as_str) == Some(task_id)
    });
    match found {
        Some(call) => call,
        None => fatalf!(h, "no stub call for task {task_id} step {step:?}"),
    }
}

/// Deletes a worktree's directory and its git registration.
fn wt_gone_worktree(h: &H, path: &str) {
    wt_remove_dir(path);
    h.must_git(&["worktree", "prune"]);
}

/// Reruns a failed parallel group and waits for it to complete.
fn wt_retry_group(h: &H) {
    h.must_sakusen(&["retry", "1", "--from-step", "g"]);
    h.wait_status_in(1, "completed", WT_WAIT);
}

/// Writes the user-level tier that carries project-shaped keys.
fn wt_global_tier(h: &H, yaml: &str) {
    h.write_file(&format!("{}/.sakusen.yml", h.home), yaml);
}

fn wt_git_listed(h: &H, path: &str) -> bool {
    h.must_git(&["worktree", "list", "--porcelain"])
        .contains(&format!("worktree {path}\n"))
}

fn wt_want_error(h: &H, got: &str, wants: &[&str]) {
    for want in wants {
        if !got.contains(want) {
            errorf!(h, "error = {got:?}, want it to contain {want:?}");
        }
    }
}

fn wt_cli_error(h: &H, want: &str, args: &[&str]) {
    let out = h.sakusen(args);
    if out.code == 0 {
        errorf!(h, "sakusen {args:?}: exit 0, want failure\n{}", out.stdout);
    }
    wt_want_error(h, &format!("{}{}", out.stdout, out.stderr), &[want]);
}

fn wt_summarizer_yaml(h: &H, summarizer: &str, extra_agents: &str, workflows: &str) -> String {
    wt_yaml(h, "", workflows)
        .replacen(
            "summarizer:\n  agent: stub\n",
            summarizer,
            1,
        )
        .replacen("agents:\n", &format!("agents:\n{extra_agents}"), 1)
}

fn wt_script(h: &H, name: &str, body: &str) -> String {
    let path = format!("{}/{name}", h.root);
    h.write_file(&path, &format!("#!/bin/bash\n{body}"));
    wt_chmod(&path, 0o755);
    path
}

/// A tmux step `s` on agent `ct` (running `chat_log_command: chat_log`)
/// whose context is summarized from its chat, then a headless step.
fn wt_chat_yaml(h: &H, chat_log: &str, summarizer: &str, require: bool) -> String {
    let require = if require { ", require_context: true" } else { "" };
    wt_summarizer_yaml(
        h,
        &format!("summarizer:\n  agent: {summarizer}\n"),
        &format!(
            "  ct: {{mode: tmux, command: {:?}, chat_log_command: {chat_log:?}}}\n",
            h.stub_path
        ),
        &format!(
            "workflows:\n  - name: w\n    steps:\n      - {{name: s, agent: ct, prompt: p, summarization_strategy: summarize_chat{require}}}\n      - {{name: t, prompt: p}}\n"
        ),
    )
}

/// Completes the tmux step `s` through its sentinel.
fn wt_chat_run(h: &H) {
    h.hook(
        "s",
        "touch \"$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-1.json\"\nexec sleep 120\n",
    );
    h.start_daemon();
    wt_create(h, &[]);
}

/// Runs a tmux step whose required chat context cannot be captured and
/// returns the task's error, which carries the runner's error text.
fn wt_chat_failure(h: &H, chat_log: &str, summarizer: &str, extra_agents: &str) -> String {
    let yaml = wt_chat_yaml(h, chat_log, summarizer, true)
        .replacen("agents:\n", &format!("agents:\n{extra_agents}"), 1);
    h.write_config(&yaml);
    wt_chat_run(h);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_str(&h.task(1), "error_message")
}

fn wt_workdir_setup(h: &H) {
    h.write_config(&wt_yaml(h, "", WT_WORKDIR_FLOWS));
    wt_commit_on_main(h, "sub/.keep");
    wt_commit_on_main(h, "pin/.keep");
    wt_commit_on_main(h, "file.txt");
    h.start_daemon();
}

/// Runs detach, parks the project root on the task's branch, reattaches, and
/// returns the branch the root ended up on.
fn wt_root_after_attach(h: &H) -> String {
    h.must_sakusen(&["detach", "1"]);
    h.must_git(&["checkout", "-q", WT_BRANCH]);
    h.must_sakusen(&["attach-branch", "1"]);
    h.must_git(&["symbolic-ref", "--short", "HEAD"])
        .trim()
        .to_string()
}

fn wt_set_origin_head(h: &H, branch: &str, rev: &str) {
    let reference = format!("refs/remotes/origin/{branch}");
    h.must_git(&["update-ref", &reference, rev]);
    h.must_git(&["symbolic-ref", "refs/remotes/origin/HEAD", &reference]);
}

#[test]
fn TestWT_Mode_RequestBeatsWorkflowPinWhichIsNotSaved() {
    let h = H::new();
    wt_setup(
        &h,
        "",
        r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
  - name: pinned
    worktree: false
    steps:
      - {name: s, prompt: p}
"#,
    );
    wt_create(&h, &["-w", "pinned"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if h.task(1)["worktree"] != json!(false) {
        errorf!(h, "workflow pin ignored: {}", h.task(1)["worktree"]);
    }

    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"title": "wt", "input": "x", "workflow": "pinned", "worktree": true}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    h.wait_status_in(2, "completed", WT_WAIT);
    if h.task(2)["worktree"] != json!(true) {
        errorf!(
            h,
            "request did not override workflow pin: {}",
            h.task(2)["worktree"]
        );
    }

    wt_create(&h, &["-w", "w"]);
    h.wait_status_in(3, "completed", WT_WAIT);
    if h.task(3)["worktree"] != json!(true) {
        errorf!(
            h,
            "workflow pin leaked into the project default: {}",
            h.task(3)["worktree"]
        );
    }

    wt_create(&h, &["-w", "w", "--no-worktree"]);
    h.wait_status_in(4, "completed", WT_WAIT);
    if h.task(4)["worktree"] != json!(false) {
        errorf!(h, "--no-worktree ignored: {}", h.task(4)["worktree"]);
    }
}

#[test]
fn TestWT_CreateTasksAndWait_Removed() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    if h.mcp()
        .must_list_tools()
        .iter()
        .any(|t| t == "create_tasks_and_wait")
    {
        errorf!(h, "create_tasks_and_wait still advertised");
    }
}

#[test]
fn TestWT_Branch_DefaultTemplateAndPath() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let task = h.task(1);
    let got = wt_str(&task, "branch");
    if got != WT_BRANCH {
        errorf!(h, "branch = {got:?}, want {WT_BRANCH:?}");
    }
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let got = wt_str(&task, "worktree_path");
    if got != wt {
        errorf!(h, "worktree_path = {got:?}, want {wt:?}");
    }
    if !wt_branch_exists(&h, WT_BRANCH) {
        errorf!(h, "branch {WT_BRANCH} not created");
    }
    if !wt_git_listed(&h, &wt) {
        errorf!(h, "worktree not registered with git");
    }
}

#[test]
fn TestWT_Branch_TaskTemplateSubstitutesAllVariables() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(
        &h,
        &[
            "--branch",
            "x/{{task_id}}-{{task_slug}}-{{task.id}}-{{task.title}}-{{task.slug}}-{{nope}}",
        ],
    );
    h.wait_status_in(1, "completed", WT_WAIT);
    let want = "x/1-wt-1-wt-wt-{{nope}}";
    let task = h.task(1);
    let got = wt_str(&task, "branch");
    if got != want {
        errorf!(h, "branch = {got:?}, want {want:?}");
    }
    let got = wt_str(&task, "worktree_path");
    if got != wt_dir(&h, "x-1-wt-1-wt-wt-{{nope}}") {
        errorf!(h, "worktree_path = {got:?}");
    }
}

#[test]
fn TestWT_Branch_ProjectTemplateReplacesOnlyUnderscoreForms() {
    let h = H::new();
    wt_setup(
        &h,
        "git:\n  branch_template: \"pt/{{task_id}}-{{task_slug}}-{{task.id}}\"\n",
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_str(&h.task(1), "branch");
    if got != "pt/1-wt-{{task.id}}" {
        errorf!(h, "branch = {got:?}");
    }
}

#[test]
fn TestWT_Branch_TitleWithSpacesFailsAtWorktreeCreation() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    h.must_sakusen(&[
        "create",
        "--title",
        "two words",
        "--branch",
        "{{task.title}}",
        "input",
    ]);
    h.wait_status_in(1, "failed", WT_WAIT);
    let task = h.task(1);
    let got = wt_str(&task, "branch");
    if got != "two words" {
        errorf!(h, "branch = {got:?}, want the unsanitized title");
    }
    wt_want_error(
        &h,
        &wt_str(&task, "error_message"),
        &["failed to create worktree:", "(stderr:"],
    );
}

#[test]
fn TestWT_Branch_WorkflowPinsApplyAsAPair() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "",
        r#"workflows:
  - name: bp
    branch: "pin/{{task_id}}"
    steps:
      - {name: s, prompt: p}
  - name: cp
    checkout: feat2
    steps:
      - {name: s, prompt: p}
"#,
    ));
    wt_branch_off(&h, "feat1", "f1");
    wt_branch_off(&h, "feat2", "f2");
    h.start_daemon();

    let cases: [(&[&str], &str, &str); 5] = [
        (&["-w", "bp"], "pin/1", ""),
        (&["-w", "bp", "--branch", "req/x"], "req/x", ""),
        (&["-w", "bp", "--checkout", "feat1"], "feat1", "feat1"),
        (&["-w", "cp", "--branch", "req/y"], "req/y", ""),
        (&["-w", "cp"], "feat2", "feat2"),
    ];
    for (i, (args, branch, source)) in cases.iter().enumerate() {
        let id = i + 1;
        wt_create(&h, args);
        h.wait_status_in(id, "completed", WT_WAIT);
        let task = h.task(id);
        let got = wt_str(&task, "branch");
        if got != *branch {
            errorf!(h, "{args:?}: branch = {got:?}, want {branch:?}");
        }
        let got = wt_str(&task, "checkout_branch");
        if got != *source {
            errorf!(h, "{args:?}: checkout_branch = {got:?}, want {source:?}");
        }
    }
}

#[test]
fn TestWT_Branch_BranchAndCheckoutAreExclusive() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_cli_error(
        &h,
        "cannot specify both --checkout and --branch",
        &[
            "create", "--title", "wt", "--branch", "a", "--checkout", "b", "input",
        ],
    );
}

#[test]
fn TestWT_Path_SlashesBecomeDashes() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &["--branch", "a/b/c"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let want = wt_dir(&h, "a-b-c");
    let got = wt_str(&h.task(1), "worktree_path");
    if got != want {
        errorf!(h, "worktree_path = {got:?}, want {want:?}");
    }
    if !wt_exists(&format!("{want}/.git")) {
        errorf!(h, "worktree missing at the derived path");
    }
}

#[test]
fn TestWT_Path_ParentCreationFailureNamesCause() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    h.write_file(".sakusen/worktrees", "not a directory\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &["failed to create worktree directory:"],
    );
}

#[test]
fn TestWT_Base_TargetThenPinThenProjectBaseBranch() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "git:\n  base_branch: base-b\n",
        r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
  - name: tp
    target: rel2
    steps:
      - {name: s, prompt: p}
"#,
    ));
    let base_tip = wt_branch_off(&h, "base-b", "base-file");
    let rel1 = wt_branch_off(&h, "rel1", "rel1-file");
    let rel2 = wt_branch_off(&h, "rel2", "rel2-file");
    h.start_daemon();

    let cases: [(&[&str], &str); 4] = [
        (&["-w", "w"], &base_tip),
        (&["-w", "w", "--target", "rel1"], &rel1),
        (&["-w", "tp"], &rel2),
        (&["-w", "tp", "--target", "rel1"], &rel1),
    ];
    for (i, (args, base)) in cases.iter().enumerate() {
        let id = i + 1;
        wt_create(&h, args);
        h.wait_status_in(id, "completed", WT_WAIT);
        let branch = wt_str(&h.task(id), "branch");
        let out = h.git(&["merge-base", "--is-ancestor", base, &branch]);
        if out.code != 0 {
            errorf!(
                h,
                "{args:?}: branch {branch} not based on {base}: {}",
                out.stderr
            );
        }
    }
}

#[test]
fn TestWT_Base_FallbackIsLiteralMainIgnoringDetection() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    let dev_tip = wt_branch_off(&h, "dev", "dev-file");
    wt_set_origin_head(&h, "dev", &dev_tip);
    h.must_git(&["checkout", "-q", "dev"]);
    let main_tip = wt_rev(&h, "main");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_rev(&h, WT_BRANCH);
    if got != main_tip {
        errorf!(h, "branch tip = {got}, want main {main_tip}");
    }
}

#[test]
fn TestWT_Create_DiscardsAnythingAtThePath() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let stale = format!("{wt}/stale.txt");
    h.write_file(&stale, "x");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if wt_exists(&stale) {
        errorf!(h, "stale file survived provisioning");
    }
    if !wt_exists(&format!("{wt}/.git")) {
        errorf!(h, "worktree not created over the stale directory");
    }
}

#[test]
fn TestWT_Create_ExistingBranchKeepsItsCommits() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    let tip = wt_branch_off(&h, "kept", "kept-file");
    h.start_daemon();
    wt_create(&h, &["--branch", "kept"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_rev(&h, "kept");
    if got != tip {
        errorf!(h, "branch moved to {got}, want {tip}");
    }
    if !wt_exists(&format!("{}/kept-file", wt_dir(&h, "kept"))) {
        errorf!(h, "worktree not on the existing branch");
    }
}

#[test]
fn TestWT_Collision_RefusesActiveTasksWorktree() {
    let h = H::new();
    wt_setup(&h, "max_workers: 4\n", WT_ONE_STEP);
    h.hook(
        "s",
        &format!(
            "if [ \"$SAKUSEN_TASK_ID\" = 1 ]; then\n  echo x > owned.txt\n  {}\nfi\n",
            wt_block_hook(&h)
        ),
    );
    wt_create(&h, &["--branch", "same"]);
    wt_await_started(&h);
    let owned = format!("{}/owned.txt", wt_dir(&h, "same"));

    wt_create(&h, &["--branch", "same"]);
    let mut status = String::new();
    h.eventually(WT_WAIT, "second task settled", || {
        status = wt_str(&h.task(2), "status");
        status == "failed" || status == "completed"
    });
    if status != "failed" {
        errorf!(h, "colliding task status = {status:?}, want failed");
    }
    if !wt_exists(&owned) {
        errorf!(h, "first task's live worktree was removed");
    }
}

#[test]
fn TestWT_Checkout_ExistingLocalBranch() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    let tip = wt_branch_off(&h, "feature/x", "feature-file");
    h.start_daemon();
    wt_create(&h, &["--checkout", "feature/x"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let task = h.task(1);
    let branch = wt_str(&task, "branch");
    if branch != "feature/x" {
        errorf!(h, "branch = {branch:?}");
    }
    let wt = wt_str(&task, "worktree_path");
    let got = h.must_git_in(&wt, &["rev-parse", "HEAD"]);
    if got.trim() != tip {
        errorf!(h, "worktree HEAD = {got}, want {tip}");
    }
}

#[test]
fn TestWT_Checkout_FetchesMissingBranchFromOrigin() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    let remote = format!("{}/remote.git", h.root);
    h.must_git_in(&h.root, &["init", "-q", "--bare", "-b", "main", &remote]);
    h.must_git(&["remote", "add", "origin", &remote]);
    let tip = wt_branch_off(&h, "rb", "rb-file");
    h.must_git(&["push", "-q", "origin", "main", "rb"]);
    h.must_git(&["branch", "-qD", "rb"]);
    h.must_git(&["update-ref", "-d", "refs/remotes/origin/rb"]);
    h.start_daemon();
    wt_create(&h, &["--checkout", "rb"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_rev(&h, "rb");
    if got != tip {
        errorf!(h, "local rb = {got}, want {tip}");
    }
    let got = h.must_git(&["rev-parse", "--abbrev-ref", "rb@{upstream}"]);
    if got.trim() != "origin/rb" {
        errorf!(h, "rb upstream = {got:?}");
    }
}

#[test]
fn TestWT_Checkout_MissingBranchFails() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &["--checkout", "nope"]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &[
            "failed to checkout worktree:",
            r#"branch "nope" not found locally or on remote:"#,
        ],
    );
}

#[test]
fn TestWT_Checkout_BranchHeldAtProjectRootFails() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &["--checkout", "main"]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &[
            "failed to checkout worktree:",
            "failed to create worktree for branch main:",
            "(stderr:",
        ],
    );
}

#[test]
fn TestWT_Reuse_RetryKeepsExistingWorktree() {
    let h = H::new();
    wt_setup(&h, WT_NO_RETRY, WT_ONE_STEP);
    let seen = format!("{}/seen", h.root);
    h.hook(
        "s",
        &wt_fail_first_hook(
            &h,
            "echo kept > untracked.txt",
            &format!("cat untracked.txt > {seen:?}"),
        ),
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_equal_lines(&h, &seen, &["kept"]);
}

#[test]
fn TestWT_Reuse_ContinueRecreatesMissingWorktree() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    wt_gone_worktree(&h, &wt);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WT_WAIT);
    if !wt_exists(&format!("{wt}/.git")) {
        errorf!(h, "worktree not re-created by continue");
    }
    let got = h.must_git_in(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]);
    if got.trim() != WT_BRANCH {
        errorf!(h, "re-created worktree on {got:?}, want {WT_BRANCH:?}");
    }
}

#[test]
fn TestWT_Reuse_ContinueRecreateFailureReachesCaller() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    wt_branch_off(&h, "rel", "rel-file");
    h.start_daemon();
    wt_create(&h, &["--target", "rel"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_gone_worktree(&h, &wt_dir(&h, WT_WORKTREE_DIR));
    h.must_git(&["branch", "-qD", WT_BRANCH, "rel"]);
    wt_cli_error(
        &h,
        "failed to ensure worktree for task #1:",
        &["continue", "1"],
    );
}

#[test]
fn TestWT_Reuse_RetryRecreatesWorktreeWhosePathIsGone() {
    let h = H::new();
    wt_setup(&h, WT_NO_RETRY, WT_ONE_STEP);
    h.hook("s", &wt_fail_first_hook(&h, ":", ":"));
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    wt_gone_worktree(&h, &wt);
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if !wt_exists(&format!("{wt}/.git")) {
        errorf!(h, "gone worktree was not re-created: {wt} holds no checkout");
    }
}

#[test]
fn TestWT_Isolated_ExistingWorktreeReusedUntouched() {
    let h = H::new();
    wt_setup(&h, WT_NO_RETRY, WT_ISOLATED);
    h.hook("br", &wt_fail_first_hook(&h, ":", ":"));
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    let wt = format!("{}-br", wt_dir(&h, WT_WORKTREE_DIR));
    if !wt_exists(&format!("{wt}/.git")) {
        fatalf!(h, "isolated worktree missing at {wt}");
    }
    let keep = format!("{wt}/keep.txt");
    h.write_file(&keep, "keep\n");
    wt_retry_group(&h);
    if !wt_exists(&keep) {
        errorf!(h, "untracked file lost on reuse");
    }
}

#[test]
fn TestWT_Isolated_MissingWorktreeReaddedAtBranchCommit() {
    let h = H::new();
    wt_setup(&h, WT_NO_RETRY, WT_ISOLATED);
    h.hook(
        "br",
        &wt_fail_first_hook(
            &h,
            "echo c > br.txt; git add br.txt; git commit -q -m br",
            ":",
        ),
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    let tip = wt_rev(&h, &format!("{WT_BRANCH}-br"));
    let wt = format!("{}-br", wt_dir(&h, WT_WORKTREE_DIR));
    h.must_git(&["worktree", "remove", "--force", &wt]);
    wt_retry_group(&h);
    let got = h.must_git_in(&wt, &["rev-parse", "HEAD"]);
    if got.trim() != tip {
        errorf!(h, "re-added worktree HEAD = {got}, want branch commit {tip}");
    }
    if !wt_exists(&format!("{wt}/br.txt")) {
        errorf!(h, "branch content missing from re-added worktree");
    }
}

#[test]
fn TestWT_Isolated_MissingBranchCreatedFromBaseCommit() {
    let h = H::new();
    wt_setup(&h, WT_NO_RETRY, WT_ISOLATED);
    h.hook("a", WT_COMMIT_A);
    h.hook("br", &wt_fail_first_hook(&h, ":", ":"));
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    let wt = format!("{}-br", wt_dir(&h, WT_WORKTREE_DIR));
    h.must_git(&["worktree", "remove", "--force", &wt]);
    let branch = format!("{WT_BRANCH}-br");
    h.must_git(&["branch", "-qD", &branch]);
    let base = wt_rev(&h, WT_BRANCH);
    wt_retry_group(&h);
    let got = wt_rev(&h, &branch);
    if got != base {
        errorf!(h, "recreated branch at {got}, want base commit {base}");
    }
}

#[test]
fn TestWT_Isolated_ProvisionFailureFailsBranch() {
    let h = H::new();
    wt_setup(&h, WT_NO_RETRY, WT_ISOLATED);
    h.hook("a", r#"mkdir -p "$PWD-br/sub"; touch "$PWD-br/sub/x""#);
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &["worktree: failed to create worktree:", "(stderr:"],
    );
    let got = wt_step_calls(&h, "br");
    if got != 0 {
        errorf!(h, "branch ran {got} times despite the provisioning failure");
    }
}

#[test]
fn TestWT_SyncPaths_ProjectMappingCopiesAndLinks() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [a.env]\n  link: [b.env]\n",
        WT_ONE_STEP,
    ));
    h.write_file("a.env", "a\n");
    h.write_file("b.env", "b\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    if wt_same_file(&h, &wt_at(&h, "a.env"), &format!("{wt}/a.env")) {
        errorf!(h, "copy entry shares a file with the source");
    }
    if !wt_same_file(&h, &wt_at(&h, "b.env"), &format!("{wt}/b.env")) {
        errorf!(h, "link entry does not share a file with the source");
    }
}

#[test]
fn TestWT_SyncPaths_WorkflowReplacesProject() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [p.env]\n",
        r#"workflows:
  - name: w
    worktree-sync-paths:
      copy: [w.env]
    steps:
      - {name: s, prompt: p}
"#,
    ));
    h.write_file("p.env", "p\n");
    h.write_file("w.env", "w\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let (w, p) = (
        wt_exists(&format!("{wt}/w.env")),
        wt_exists(&format!("{wt}/p.env")),
    );
    if !w || p {
        errorf!(
            h,
            "w.env present={w} p.env present={p}, want only the workflow's path"
        );
    }
}

#[test]
fn TestWT_SyncPaths_ProjectOverridesGlobal() {
    let h = H::new();
    wt_global_tier(&h, "worktree-sync-paths:\n  copy: [g.env]\n");
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [p.env]\n",
        WT_ONE_STEP,
    ));
    h.write_file("g.env", "g\n");
    h.write_file("p.env", "p\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let (p, g) = (
        wt_exists(&format!("{wt}/p.env")),
        wt_exists(&format!("{wt}/g.env")),
    );
    if !p || g {
        errorf!(
            h,
            "p.env present={p} g.env present={g}, want only the project's path"
        );
    }
}

#[test]
fn TestWT_SyncPaths_GlobalAppliesWithoutProjectValue() {
    let h = H::new();
    wt_global_tier(&h, "worktree-sync-paths:\n  copy: [g.env]\n");
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    h.write_file("g.env", "g\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if !wt_exists(&format!("{}/g.env", wt_dir(&h, WT_WORKTREE_DIR))) {
        errorf!(h, "global sync path not applied");
    }
}

#[test]
fn TestWT_SyncPaths_NothingConfiguredCopiesNothing() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ONE_STEP));
    h.write_file("untracked.env", "u\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if wt_exists(&format!("{}/untracked.env", wt_dir(&h, WT_WORKTREE_DIR))) {
        errorf!(h, "untracked file reached the worktree with no sync configured");
    }
}

#[test]
fn TestWT_SyncPaths_DotDotReachesOutsideRoots() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [\"../outside.txt\"]\n",
        WT_ONE_STEP,
    ));
    h.write_file(&format!("{}/outside.txt", h.root), "out\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_read(&h, &wt_dir(&h, "outside.txt"));
    if got != "out\n" {
        errorf!(h, "escaped copy = {got:?}");
    }
}

#[test]
fn TestWT_SyncPaths_LegacyListRejected() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "worktree-sync-paths: [a.env]\n", WT_ONE_STEP));
    let out = h.sakusen(&["validate"]);
    if out.code == 0 {
        errorf!(
            h,
            "plain-list worktree-sync-paths accepted\n{}{}",
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestWT_Sync_OneWayAndOverwritesOnEveryRun() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [a.env]\nretry: {max_attempts: 0}\n",
        WT_ONE_STEP,
    ));
    let source = wt_at(&h, "a.env");
    h.write_file(&source, "v1\n");
    h.hook("s", &wt_fail_first_hook(&h, "echo wt-edit > a.env", ":"));
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    let got = wt_read(&h, &source);
    if got != "v1\n" {
        errorf!(h, "worktree edit copied back to the root: {got:?}");
    }
    h.write_file(&source, "v2\n");
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_read(&h, &format!("{}/a.env", wt_dir(&h, WT_WORKTREE_DIR)));
    if got != "v2\n" {
        errorf!(h, "retry did not resync: {got:?}");
    }
}

#[test]
fn TestWT_Sync_PathInBothListsEndsLinked() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [x.env]\n  link: [x.env]\n",
        WT_ONE_STEP,
    ));
    h.write_file("x.env", "x\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let linked = format!("{}/x.env", wt_dir(&h, WT_WORKTREE_DIR));
    if !wt_same_file(&h, &wt_at(&h, "x.env"), &linked) {
        errorf!(h, "path in both lists is not linked");
    }
}

#[test]
fn TestWT_Sync_MissingAndFailingEntriesDoNotStopOthers() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [absent, dangling, good.env]\n",
        WT_ONE_STEP,
    ));
    h.write_file("good.env", "g\n");
    wt_symlink("no-such-target", &wt_at(&h, "dangling"));
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let got = wt_read(&h, &format!("{wt}/good.env"));
    if got != "g\n" {
        errorf!(h, "good.env = {got:?}");
    }
    if wt_exists(&format!("{wt}/dangling")) {
        errorf!(h, "dangling symlink created something at its destination");
    }
    if wt_exists(&format!("{wt}/absent")) {
        errorf!(h, "missing source created something at its destination");
    }
}

#[test]
fn TestWT_Sync_RunsForIsolatedBranch() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [a.env]\n",
        WT_ISOLATED,
    ));
    h.write_file("a.env", "a\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if !wt_exists(&format!("{}-br/a.env", wt_dir(&h, WT_WORKTREE_DIR))) {
        errorf!(h, "sync path missing from the isolated branch worktree");
    }
}

#[test]
fn TestWT_Copy_FileKeepsModeAndCreatesParents() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [nested/deep/run.sh]\n",
        WT_ONE_STEP,
    ));
    let source = wt_at(&h, "nested/deep/run.sh");
    h.write_file(&source, "#!/bin/sh\n");
    wt_chmod(&source, 0o750);
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let mode = wt_mode(
        &h,
        &format!("{}/nested/deep/run.sh", wt_dir(&h, WT_WORKTREE_DIR)),
    );
    if mode != 0o750 {
        errorf!(h, "mode = {mode:o}, want 750");
    }
}

#[test]
fn TestWT_Copy_OverwritesExistingFile() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [t.txt]\n",
        WT_ONE_STEP,
    ));
    h.write_file("t.txt", "old\n");
    h.must_git(&["add", "t.txt"]);
    h.must_git(&["commit", "-q", "-m", "t"]);
    h.write_file("t.txt", "new\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_read(&h, &format!("{}/t.txt", wt_dir(&h, WT_WORKTREE_DIR)));
    if got != "new\n" {
        errorf!(h, "t.txt = {got:?}");
    }
}

#[test]
fn TestWT_Copy_DirectoryRecursiveKeepsExtraFiles() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [d]\nretry: {max_attempts: 0}\n",
        WT_ONE_STEP,
    ));
    h.write_file("d/a.txt", "a\n");
    h.write_file("d/sub/b.txt", "b\n");
    wt_chmod(&wt_at(&h, "d/sub"), 0o700);
    h.hook("s", &wt_fail_first_hook(&h, "echo extra > d/extra.txt", ":"));
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let got = wt_read(&h, &format!("{wt}/d/sub/b.txt"));
    if got != "b\n" {
        errorf!(h, "b.txt = {got:?}");
    }
    let mode = wt_mode(&h, &format!("{wt}/d/sub"));
    if mode != 0o700 {
        errorf!(h, "sub mode = {mode:o}, want 700");
    }
    if !wt_exists(&format!("{wt}/d/extra.txt")) {
        errorf!(h, "file absent from the source was removed from the destination");
    }
}

#[test]
fn TestWT_Copy_SymlinkToFileBecomesRegularFile() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [top-link, d]\n",
        WT_ONE_STEP,
    ));
    h.write_file("target.txt", "content\n");
    h.write_file("d/plain.txt", "p\n");
    wt_symlink("target.txt", &wt_at(&h, "top-link"));
    wt_symlink("../target.txt", &wt_at(&h, "d/inner-link"));
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    for rel in ["top-link", "d/inner-link"] {
        let path = format!("{wt}/{rel}");
        if !wt_is_regular(&h, &path) {
            errorf!(h, "{rel} is not a regular file");
        }
        let got = wt_read(&h, &path);
        if got != "content\n" {
            errorf!(h, "{rel} = {got:?}");
        }
    }
}

#[test]
fn TestWT_Copy_DirectorySymlinkDoesNotTruncateContainingDirectory() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  copy: [d]\n",
        WT_ONE_STEP,
    ));
    h.write_file("realdir/inner.txt", "inner\n");
    h.write_file("d/a-file", "a\n");
    h.write_file("d/c-file", "c\n");
    wt_symlink("../realdir", &wt_at(&h, "d/b-link"));
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    if !wt_exists(&format!("{wt}/d/c-file")) {
        errorf!(h, "files after the directory symlink were not copied");
    }
    if !wt_exists(&format!("{wt}/d/b-link/inner.txt")) {
        errorf!(h, "directory symlink was not copied through");
    }
}

#[test]
fn TestWT_Link_HardLinksFilesAndCreatesParents() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  link: [f.txt, nest/deep/n.txt]\n",
        WT_ONE_STEP,
    ));
    h.write_file("f.txt", "f\n");
    h.write_file("nest/deep/n.txt", "n\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    for rel in ["f.txt", "nest/deep/n.txt"] {
        let linked = format!("{wt}/{rel}");
        if !wt_is_regular(&h, &linked) {
            errorf!(h, "{rel} is not a regular file");
        }
        if !wt_same_file(&h, &wt_at(&h, rel), &linked) {
            errorf!(h, "{rel} does not share data with the source");
        }
    }
}

#[test]
fn TestWT_Link_ReplacesWhateverIsAtDestination() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  link: [rep]\n",
        WT_ONE_STEP,
    ));
    h.write_file("rep/old.txt", "old\n");
    h.must_git(&["add", "rep/old.txt"]);
    h.must_git(&["commit", "-q", "-m", "rep dir"]);
    wt_remove_dir(&wt_at(&h, "rep"));
    h.write_file("rep", "now a file\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let linked = format!("{}/rep", wt_dir(&h, WT_WORKTREE_DIR));
    if !wt_same_file(&h, &wt_at(&h, "rep"), &linked) {
        errorf!(h, "destination directory not replaced by a link to the source");
    }
}

#[test]
fn TestWT_Link_DirectoriesAndSymlinksAreRecreated() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "worktree-sync-paths:\n  link: [d, top-sym]\n",
        WT_ONE_STEP,
    ));
    h.write_file("d/a.txt", "a\n");
    wt_chmod(&wt_at(&h, "d"), 0o750);
    wt_symlink("no-such-target", &wt_at(&h, "top-sym"));
    wt_symlink("a.txt", &wt_at(&h, "d/inner-sym"));
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    if !wt_same_file(&h, &wt_at(&h, "d/a.txt"), &format!("{wt}/d/a.txt")) {
        errorf!(h, "file inside linked directory does not share data");
    }
    let mode = wt_mode(&h, &format!("{wt}/d"));
    if mode != 0o750 {
        errorf!(h, "linked directory mode = {mode:o}, want 750");
    }
    for (rel, want) in [("top-sym", "no-such-target"), ("d/inner-sym", "a.txt")] {
        match fs::read_link(format!("{wt}/{rel}")) {
            Ok(got) if got.to_string_lossy() == want => {}
            got => errorf!(h, "{rel} readlink = {got:?}, want {want:?}"),
        }
    }
}

#[test]
fn TestWT_SetupConfig_FormsResolveIndependently() {
    let h = H::new();
    let log = wt_log(&h);
    wt_setup(
        &h,
        &format!(
            "worktree-setup-command: \"echo p-single >> {log}\"\nworktree-setup-commands:\n  - \"echo p-list >> {log}\"\n"
        ),
        &format!(
            "workflows:\n  - name: w\n    worktree-setup-command: \"echo w-single >> {log}\"\n    steps:\n      - {{name: s, prompt: p}}\n"
        ),
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_equal_lines(&h, &log, &["w-single", "p-list"]);
}

#[test]
fn TestWT_SetupConfig_ProjectOverridesGlobalPerForm() {
    let h = H::new();
    let log = wt_log(&h);
    wt_global_tier(
        &h,
        &format!(
            "worktree-setup-command: \"echo g-single >> {log}\"\nworktree-setup-commands:\n  - \"echo g-list >> {log}\"\n"
        ),
    );
    wt_setup(
        &h,
        &format!("worktree-setup-commands:\n  - \"echo p-list >> {log}\"\n"),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_equal_lines(&h, &log, &["g-single", "p-list"]);
}

#[test]
fn TestWT_Setup_OrderAfterSyncBeforeSteps() {
    let h = H::new();
    let log = wt_log(&h);
    h.write_config(&wt_yaml(
        &h,
        &format!(
            "worktree-sync-paths:\n  copy: [a.env]\nworktree-setup-command: \"cat {{{{worktree_path}}}}/a.env >> {log}\"\nworktree-setup-commands:\n  - \"echo l1 >> {log}\"\n  - \"\"\n  - \"echo l2 >> {log}\"\n"
        ),
        WT_ONE_STEP,
    ));
    h.write_file("a.env", "synced\n");
    h.hook("s", &format!("echo hook >> {log:?}"));
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_equal_lines(&h, &log, &["synced", "l1", "l2", "hook"]);
}

#[test]
fn TestWT_Setup_RunsAtProjectRootWithLiteralTemplateAndNoTaskEnv() {
    let h = H::new();
    let log = wt_log(&h);
    wt_setup(
        &h,
        &format!(
            "worktree-setup-command: 'echo \"$(pwd)|{{{{worktree_path}}}}|{{{{task.id}}}}|${{SAKUSEN_TASK_ID-unset}}|$(env | grep -c ^SAKUSEN_)\" >> {log}'\n"
        ),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let want = format!(
        "{}|{}|{{{{task.id}}}}|unset|0",
        h.project_dir,
        wt_dir(&h, WT_WORKTREE_DIR)
    );
    wt_equal_lines(&h, &log, &[&want]);
}

#[test]
fn TestWT_Setup_EveryRunAndIsolatedBranchOwnPath() {
    let h = H::new();
    let log = wt_log(&h);
    wt_setup(
        &h,
        &format!("worktree-setup-command: \"echo {{{{worktree_path}}}} >> {log}\"\n{WT_NO_RETRY}"),
        WT_ISOLATED,
    );
    h.hook("a", &wt_fail_first_hook(&h, ":", ":"));
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let branch_wt = format!("{wt}-br");
    wt_equal_lines(&h, &log, &[&wt, &wt, &branch_wt]);
}

#[test]
fn TestWT_Setup_OutputStaysOutOfTaskLog() {
    let h = H::new();
    wt_setup(
        &h,
        "worktree-setup-command: \"echo SETUP-OUTPUT-MARKER\"\n",
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let out = h.sakusen(&["logs", "1"]);
    if format!("{}{}", out.stdout, out.stderr).contains("SETUP-OUTPUT-MARKER") {
        errorf!(h, "setup output reached the task log:\n{}", out.stdout);
    }
}

#[test]
fn TestWT_Setup_CancellingTheRunKillsTheCommand() {
    let h = H::new();
    let started = format!("{}/started", h.root);
    let script = format!("{}/setup.sh", h.root);
    h.write_file(
        &script,
        &format!("touch {started:?}\nwhile :; do sleep 0.2; done\n"),
    );
    wt_setup(
        &h,
        &format!("worktree-setup-command: \"exec sh {script}\"\n"),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    wt_await_started(&h);
    h.must_sakusen(&["stop", "1"]);
    h.eventually(WT_WAIT, "setup command killed", || {
        h.processes_mentioning(&script).is_empty()
    });
}

#[test]
fn TestWT_SetupFailure_SingleStopsListAndKeepsWorktree() {
    let h = H::new();
    let log = wt_log(&h);
    wt_setup(
        &h,
        &format!(
            "worktree-setup-command: \"echo boom; exit 4\"\nworktree-setup-commands:\n  - \"echo never >> {log}\"\n"
        ),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &[
            "worktree setup failed: worktree setup command failed: exit status 4",
            "\nOutput: boom",
        ],
    );
    if wt_exists(&log) {
        errorf!(h, "list ran after the single command failed");
    }
    let got = wt_step_calls(&h, "s");
    if got != 0 {
        errorf!(h, "step ran {got} times after setup failure");
    }
    if !wt_exists(&format!("{}/.git", wt_dir(&h, WT_WORKTREE_DIR))) {
        errorf!(h, "worktree removed after setup failure");
    }
}

#[test]
fn TestWT_SetupFailure_ListStopsAtFirstFailureWithNumbering() {
    let h = H::new();
    let log = wt_log(&h);
    wt_setup(
        &h,
        &format!(
            "worktree-setup-commands:\n  - \"\"\n  - \"echo list-boom; exit 5\"\n  - \"echo after >> {log}\"\n"
        ),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &[
            "worktree setup failed: worktree setup command [2/3] failed: worktree setup command failed: exit status 5",
            "\nOutput: list-boom",
        ],
    );
    if wt_exists(&log) {
        errorf!(h, "list continued past the failing command");
    }
}

#[test]
fn TestWT_SetupFailure_IsolatedBranchFailsTheBranch() {
    let h = H::new();
    wt_setup(
        &h,
        "worktree-setup-command: 'case {{worktree_path}} in *-br) exit 7;; esac'\nretry: {max_attempts: 0}\n",
        WT_ISOLATED,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &["worktree setup failed: worktree setup command failed: exit status 7"],
    );
    let got = wt_step_calls(&h, "a");
    if got != 1 {
        errorf!(h, "step before the group ran {got} times, want 1");
    }
    let got = wt_step_calls(&h, "br");
    if got != 0 {
        errorf!(h, "branch ran {got} times after its setup failed");
    }
}

#[test]
fn TestWT_Recreate_RunsProjectSetupOnceOnlyWhenRecreated() {
    let h = H::new();
    let log = wt_log(&h);
    wt_setup(
        &h,
        &format!("worktree-setup-command: \"echo run >> {log}\"\n"),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_gone_worktree(&h, &wt_dir(&h, WT_WORKTREE_DIR));
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WT_WAIT);
    wt_equal_lines(&h, &log, &["run", "run"]);
}

#[test]
fn TestWT_Recreate_NoSetupWhenWorktreeExists() {
    let h = H::new();
    let log = wt_log(&h);
    wt_setup(
        &h,
        &format!("worktree-setup-command: \"echo run >> {log}\"\n"),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WT_WAIT);
    wt_equal_lines(&h, &log, &["run"]);
}

#[test]
fn TestWT_Recreate_FailingSetupStillContinues() {
    let h = H::new();
    let flag = format!("{}/fail-setup", h.root);
    wt_setup(
        &h,
        &format!("worktree-setup-command: \"test ! -e {flag}\"\n"),
        WT_ONE_STEP,
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    wt_gone_worktree(&h, &wt);
    h.write_file(&flag, "");
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WT_WAIT);
    if !wt_exists(&format!("{wt}/.git")) {
        errorf!(h, "worktree not re-created");
    }
}

#[test]
fn TestWT_Recreate_AppliesSyncAndWorkflowSetup() {
    let h = H::new();
    let log = wt_log(&h);
    h.write_config(&wt_yaml(
        &h,
        &format!(
            "worktree-sync-paths:\n  copy: [a.env]\nworktree-setup-command: \"echo project >> {log}\"\n"
        ),
        &format!(
            "workflows:\n  - name: w\n    worktree-setup-command: \"echo workflow >> {log}\"\n    steps:\n      - {{name: s, prompt: p}}\n"
        ),
    ));
    h.write_file("a.env", "a\n");
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    wt_gone_worktree(&h, &wt);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WT_WAIT);
    if !wt_exists(&format!("{wt}/a.env")) {
        errorf!(h, "sync paths not applied on re-creation");
    }
    wt_equal_lines(&h, &log, &["workflow", "workflow"]);
}

#[test]
fn TestWT_Prep_LogsDirInBothModes() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_create(&h, &["--no-worktree"]);
    h.wait_status_in(2, "completed", WT_WAIT);
    if !wt_exists(&wt_at(&h, ".sakusen/logs")) {
        errorf!(h, ".sakusen/logs missing at the project root");
    }
}

#[test]
fn TestWT_Prep_ImagesCopiedIntoCheckout() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    let image = format!("{}/pic.png", h.root);
    h.write_file(&image, "png-bytes");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"title": "wt", "input": "x", "workflow": "w", "images": [image]}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_read(
        &h,
        &format!("{}/.sakusen/images/pic.png", wt_dir(&h, WT_WORKTREE_DIR)),
    );
    if got != "png-bytes" {
        errorf!(h, "copied image = {got:?}");
    }
}

#[test]
fn TestWT_NoWorktree_RunsAtRootWithoutBranchSyncOrSetup() {
    let h = H::new();
    let log = wt_log(&h);
    h.write_config(&wt_yaml(
        &h,
        &format!(
            "worktree-sync-paths:\n  copy: [a.env]\nworktree-setup-command: \"echo run >> {log}\"\n"
        ),
        WT_ONE_STEP,
    ));
    h.write_file("a.env", "a\n");
    let branches = h.must_git(&["branch", "--list"]);
    h.start_daemon();
    wt_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WT_WAIT);

    let task = h.task(1);
    let got = wt_str(&task, "worktree_path");
    if got != h.project_dir {
        errorf!(h, "worktree_path = {got:?}, want the project root");
    }
    let got = wt_str(&task, "branch");
    if !got.is_empty() {
        errorf!(h, "branch = {got:?}, want none");
    }
    let got = wt_step_call(&h, "1", "s").cwd;
    if got != h.project_dir {
        errorf!(h, "agent cwd = {got:?}");
    }
    let got = h.must_git(&["branch", "--list"]);
    if got != branches {
        errorf!(h, "branches changed: {branches:?} -> {got:?}");
    }
    if wt_exists(&log) {
        errorf!(h, "setup command ran for a no-worktree task");
    }
    if wt_exists(&wt_at(&h, ".sakusen/worktrees")) {
        errorf!(h, "a worktrees directory was created for a no-worktree task");
    }
}

#[test]
fn TestWT_NoWorktree_CleanupOnlyRemovesLogs() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.must_sakusen(&["cleanup", "1"]);
    if !wt_exists(&wt_at(&h, ".git")) {
        errorf!(h, "project root damaged by cleanup");
    }
    let got = h.must_git(&["rev-parse", "--abbrev-ref", "HEAD"]);
    if got.trim() != "main" {
        errorf!(h, "project root moved to {got:?}");
    }
}

#[test]
fn TestWT_NoWorktree_ContinueUsesProjectRoot() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WT_WAIT);
    h.eventually(WT_WAIT, "interactive agent start", || {
        h.stub_calls("step").len() >= 2
    });
    let calls = h.stub_calls("step");
    let got = calls.last().map(|c| c.cwd.as_str()).unwrap_or_default();
    if got != h.project_dir {
        errorf!(h, "continued agent cwd = {got:?}");
    }
}

#[test]
fn TestWT_Workdir_RequestBeatsPinAndIsNotSaved() {
    let h = H::new();
    wt_workdir_setup(&h);
    let cases: [(&[&str], &str); 4] = [
        (&["-w", "pinned", "--branch", "b1"], "pin"),
        (&["-w", "pinned", "--branch", "b2", "--workdir", "sub"], "sub"),
        (&["-w", "pinned", "--branch", "b3", "--workdir", "."], ""),
        (&["-w", "w", "--branch", "b4"], ""),
    ];
    for (i, (args, rel)) in cases.iter().enumerate() {
        let id = i + 1;
        wt_create(&h, args);
        h.wait_status_in(id, "completed", WT_WAIT);
        let root = wt_dir(&h, &format!("b{id}"));
        let want = if rel.is_empty() {
            root.clone()
        } else {
            format!("{root}/{rel}")
        };
        let call = wt_step_call(&h, &id.to_string(), "s");
        if call.cwd != want {
            errorf!(h, "{args:?}: agent cwd = {:?}, want {want:?}", call.cwd);
        }
        let got = call.env.get("SAKUSEN_WORKTREE").cloned().unwrap_or_default();
        if got != root {
            errorf!(h, "{args:?}: SAKUSEN_WORKTREE = {got:?}, want checkout root {root:?}");
        }
        let got = wt_str(&h.task(id), "workdir");
        if got != *rel {
            errorf!(h, "{args:?}: workdir = {got:?}, want {rel:?}");
        }
    }
}

#[test]
fn TestWT_Workdir_RejectsAbsoluteAndEscaping() {
    let h = H::new();
    wt_workdir_setup(&h);
    for bad in ["/etc", "../x", "sub/../../x"] {
        wt_cli_error(
            &h,
            &format!("workdir {bad:?} must be a relative path inside the checkout"),
            &["create", "--title", "wt", "--workdir", bad, "input"],
        );
    }
}

#[test]
fn TestWT_Workdir_MissingOrFileFailsSpawn() {
    let h = H::new();
    wt_workdir_setup(&h);
    wt_create(&h, &["--branch", "b1", "--workdir", "gone"]);
    h.wait_status_in(1, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(1), "error_message"),
        &[r#"workdir "gone": "#, "does not exist"],
    );

    wt_create(&h, &["--branch", "b2", "--workdir", "file.txt"]);
    h.wait_status_in(2, "failed", WT_WAIT);
    wt_want_error(
        &h,
        &wt_str(&h.task(2), "error_message"),
        &[r#"workdir "file.txt": "#, "is not a directory"],
    );

    let got = wt_step_calls(&h, "s");
    if got != 0 {
        errorf!(h, "agent started {got} times despite an invalid workdir");
    }
}

#[test]
fn TestWT_Workdir_AppliesAtProjectRootAndInTmux() {
    let h = H::new();
    h.write_config(&wt_yaml(
        &h,
        "",
        r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
  - name: tw
    steps:
      - {name: t, agent: tm, prompt: p}
"#,
    ));
    wt_commit_on_main(&h, "sub/.keep");
    h.start_daemon();

    wt_create(&h, &["--no-worktree", "--workdir", "sub"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_step_call(&h, "1", "s").cwd;
    if got != wt_at(&h, "sub") {
        errorf!(h, "project-root agent cwd = {got:?}");
    }

    wt_create(&h, &["-w", "tw", "--branch", "tb", "--workdir", "sub"]);
    h.eventually(WT_WAIT, "tmux agent start", || wt_step_calls(&h, "t") == 1);
    let got = wt_step_call(&h, "2", "t").cwd;
    if got != format!("{}/sub", wt_dir(&h, "tb")) {
        errorf!(h, "tmux agent cwd = {got:?}");
    }
}

#[test]
fn TestWT_Removal_DiscardsDirtyWorkAndPrunes() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    h.write_file(&format!("{wt}/dirty.txt"), "uncommitted\n");
    h.must_sakusen(&["cleanup", "1"]);
    if wt_exists(&wt) {
        errorf!(h, "worktree survived cleanup");
    }
    if wt_git_listed(&h, &wt) {
        errorf!(h, "git still lists the removed worktree");
    }
}

#[test]
fn TestWT_Removal_ToleratesPlainDirectoryAtPath() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    h.must_git(&["worktree", "remove", "--force", &wt]);
    h.write_file(&format!("{wt}/plain.txt"), "x");
    h.must_sakusen(&["cleanup", "1"]);
    if wt_exists(&wt) {
        errorf!(h, "plain directory left at the worktree path");
    }
}

#[test]
fn TestWT_Branches_CheckoutBranchAndItsIsolatedBranchesKept() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "", WT_ISOLATED));
    wt_branch_off(&h, "users-branch", "ub-file");
    h.start_daemon();
    wt_create(&h, &["--checkout", "users-branch"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if !wt_branch_exists(&h, "users-branch-br") {
        fatalf!(h, "isolated branch was never created");
    }
    h.must_sakusen(&["cleanup", "1"]);
    for branch in ["users-branch", "users-branch-br"] {
        if !wt_branch_exists(&h, branch) {
            errorf!(h, "branch {branch} deleted by cleanup");
        }
    }
    if wt_exists(&wt_dir(&h, "users-branch")) {
        errorf!(h, "worktree survived cleanup");
    }
}

#[test]
fn TestWT_Branches_ForceDeletesUnmergedCommits() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    h.hook(
        "s",
        "echo c > c.txt; git add c.txt; git commit -q -m unmerged",
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    if !wt_branch_exists(&h, WT_BRANCH) {
        fatalf!(h, "task branch was never created");
    }
    h.must_sakusen(&["cleanup", "1"]);
    if wt_branch_exists(&h, WT_BRANCH) {
        errorf!(h, "unmerged task branch survived cleanup");
    }
}

#[test]
fn TestWT_Branches_MissingBranchDoesNotBlockCleanup() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    h.must_git(&["worktree", "remove", "--force", &wt]);
    h.must_git(&["branch", "-qD", WT_BRANCH]);
    h.must_sakusen(&["cleanup", "1"]);
    let got = wt_str(&h.task(1), "worktree_path");
    if !got.is_empty() {
        errorf!(h, "worktree_path = {got:?}, want cleared after cleanup");
    }
}

#[test]
fn TestWT_MergeCleanup_RemovesEverythingAndLogs() {
    let h = H::new();
    wt_setup(&h, WT_MERGE_TOP, WT_ISOLATED);
    h.hook("a", WT_COMMIT_A);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.assert_merged(1);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let branch_wt = format!("{wt}-br");
    h.eventually(WT_WAIT, "worktrees removed", || {
        !wt_exists(&wt) && !wt_exists(&branch_wt)
    });
    h.eventually(WT_WAIT, "worktree path cleared", || {
        wt_str(&h.task(1), "worktree_path").is_empty()
    });
    if wt_branch_exists(&h, WT_BRANCH) {
        errorf!(h, "task branch survived the merge cleanup");
    }
    if wt_branch_exists(&h, &format!("{WT_BRANCH}-br")) {
        errorf!(h, "isolated branch survived the merge cleanup");
    }
    let mut logs = String::new();
    h.eventually(WT_WAIT, "cleanup log lines", || {
        logs = h.sakusen(&["logs", "1"]).stdout;
        logs.contains("Cleanup completed")
    });
    wt_want_error(
        &h,
        &logs,
        &["Cleaning up worktree and branch...", "Cleanup completed"],
    );
}

#[test]
fn TestWT_OtherCleanup_NoChangeFastTrackRemovesWorktree() {
    let h = H::new();
    wt_setup(&h, WT_MERGE_TOP, WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    h.eventually(WT_WAIT, "worktree and branch removed", || {
        !wt_exists(&wt) && !wt_branch_exists(&h, WT_BRANCH)
    });
}

#[test]
fn TestWT_OtherCleanup_DeleteRemovesTaskAndIsolatedWorktrees() {
    let h = H::new();
    wt_setup(&h, "", WT_ISOLATED);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);
    let branch_wt = format!("{wt}-br");
    let isolated = format!("{WT_BRANCH}-br");
    h.must_sakusen(&["delete", "1", "-y"]);
    h.eventually(WT_WAIT, "worktrees and branches removed", || {
        !wt_exists(&wt)
            && !wt_exists(&branch_wt)
            && !wt_branch_exists(&h, WT_BRANCH)
            && !wt_branch_exists(&h, &isolated)
    });
}

#[test]
fn TestWT_OtherCleanup_ProjectRemoval() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.must_sakusen(&["projects", "remove", &h.project_dir, "-y"]);
    h.eventually(WT_WAIT, "worktree and branch removed", || {
        !wt_exists(&wt_dir(&h, WT_WORKTREE_DIR)) && !wt_branch_exists(&h, WT_BRANCH)
    });
}

#[test]
fn TestWT_OtherCleanup_ContinuesPastMissingWorktree() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_gone_worktree(&h, &wt_dir(&h, WT_WORKTREE_DIR));
    h.must_sakusen(&["delete", "1", "-y"]);
    h.eventually(WT_WAIT, "task branch deleted", || {
        !wt_branch_exists(&h, WT_BRANCH)
    });
}

#[test]
fn TestWT_Cleanup_WithoutIDSelectsTerminalTasks() {
    let h = H::new();
    wt_setup(
        &h,
        "max_workers: 4\nretry: {max_attempts: 0}\n",
        r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
  - name: bad
    steps:
      - {name: f, prompt: p}
  - name: held
    steps:
      - {name: h, prompt: p, human: true}
"#,
    );
    h.hook("f", "exit 3");
    wt_create(&h, &["-w", "w", "--branch", "b1"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_create(&h, &["-w", "bad", "--branch", "b2"]);
    h.wait_status_in(2, "failed", WT_WAIT);
    wt_create(&h, &["-w", "held", "--branch", "b3"]);
    h.wait_status_in(3, "awaiting-approval", WT_WAIT);

    let out = h.must_sakusen(&["cleanup"]);
    if !out.contains('2') {
        errorf!(h, "cleanup output = {out:?}, want a count of 2");
    }
    let (b1, b2) = (wt_exists(&wt_dir(&h, "b1")), wt_exists(&wt_dir(&h, "b2")));
    if b1 || b2 {
        errorf!(h, "terminal task worktrees survived: b1={b1} b2={b2}");
    }
    if !wt_exists(&format!("{}/.git", wt_dir(&h, "b3"))) {
        errorf!(h, "batch cleanup removed a non-terminal task's worktree");
    }
}

#[test]
fn TestWT_Cleanup_UnknownID() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_cli_error(&h, "task not found", &["cleanup", "999"]);
}

#[test]
fn TestWT_Cleanup_MergedTaskStillCountsAndRemovesLogs() {
    let h = H::new();
    wt_setup(&h, WT_MERGE_TOP, WT_ONE_STEP);
    h.hook("s", WT_COMMIT_A);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.eventually(WT_WAIT, "worktree path cleared", || {
        wt_str(&h.task(1), "worktree_path").is_empty()
    });
    let before = h.sakusen(&["logs", "1"]).stdout;
    if before.trim().is_empty() {
        fatalf!(h, "task has no logs to remove");
    }
    let out = h.must_sakusen(&["cleanup", "1"]);
    if !out.contains('1') {
        errorf!(h, "cleanup output = {out:?}, want a count of 1");
    }
    let after = h.sakusen(&["logs", "1"]).stdout;
    if after.contains("implementing") || after.contains("Cleanup completed") {
        errorf!(h, "task logs survived cleanup:\n{after}");
    }
}

#[test]
fn TestWT_Cleanup_ExplicitIDRefusesNonTerminalTask() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    h.hook("s", &wt_block_hook(&h));
    wt_create(&h, &[]);
    wt_await_started(&h);
    let out = h.sakusen(&["cleanup", "1"]);
    if out.code == 0 {
        errorf!(h, "cleanup of a running task succeeded");
    }
    if !wt_exists(&format!("{}/.git", wt_dir(&h, WT_WORKTREE_DIR))) {
        errorf!(h, "cleanup removed a running task's worktree");
    }
}

#[test]
fn TestWT_Detach_RefusedWithoutWorktreeAndWhileActive() {
    let h = H::new();
    wt_setup(
        &h,
        "max_workers: 4\n",
        r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
  - name: block
    steps:
      - {name: b, prompt: p}
"#,
    );
    h.hook("b", &wt_block_hook(&h));
    wt_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_cli_error(&h, "task does not have a worktree", &["detach", "1"]);

    wt_create(&h, &["-w", "block"]);
    wt_await_started(&h);
    h.wait_status_in(2, "running", WT_WAIT);
    wt_cli_error(
        &h,
        "cannot detach while agent is active (status: running)",
        &["detach", "2"],
    );
}

#[test]
fn TestWT_DetachAttach_RoundTrip() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let wt = wt_dir(&h, WT_WORKTREE_DIR);

    wt_cli_error(&h, "worktree branch is not detached", &["attach-branch", "1"]);

    h.must_sakusen(&["detach", "1"]);
    if h.task(1)["worktree_detached"] != json!(true) {
        errorf!(
            h,
            "task not recorded as detached: {}",
            h.task(1)["worktree_detached"]
        );
    }
    if h.git_in(&wt, &["symbolic-ref", "-q", "HEAD"]).code == 0 {
        errorf!(h, "worktree HEAD still on a branch after detach");
    }
    wt_cli_error(&h, "worktree branch is already detached", &["detach", "1"]);

    h.must_git(&["checkout", "-q", WT_BRANCH]);
    h.must_sakusen(&["attach-branch", "1"]);
    if h.task(1)["worktree_detached"] == json!(true) {
        errorf!(h, "detached flag not cleared");
    }
    let got = h.must_git_in(&wt, &["symbolic-ref", "--short", "HEAD"]);
    if got.trim() != WT_BRANCH {
        errorf!(h, "worktree HEAD = {got:?}, want {WT_BRANCH:?}");
    }
    let got = h.must_git(&["symbolic-ref", "--short", "HEAD"]);
    if got.trim() != "main" {
        errorf!(h, "project root on {got:?}, want main");
    }
}

#[test]
fn TestWT_Detach_GitFailure() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_remove_dir(&wt_dir(&h, WT_WORKTREE_DIR));
    wt_cli_error(&h, "failed to detach worktree HEAD:", &["detach", "1"]);
}

#[test]
fn TestWT_Attach_RefusedWithoutWorktree() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_cli_error(&h, "task does not have a worktree", &["attach-branch", "1"]);
}

#[test]
fn TestWT_Attach_GitFailure() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.must_sakusen(&["detach", "1"]);
    h.must_git(&["branch", "-qD", WT_BRANCH]);
    wt_cli_error(&h, "failed to reattach branch:", &["attach-branch", "1"]);
}

#[test]
fn TestWT_DefaultBranch_OriginHeadWins() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "git:\n  base_branch: main\n", WT_ONE_STEP));
    let tip = wt_branch_off(&h, "trunk", "trunk-file");
    wt_set_origin_head(&h, "trunk", &tip);
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_root_after_attach(&h);
    if got != "trunk" {
        errorf!(h, "project root on {got:?}, want trunk");
    }
}

#[test]
fn TestWT_DefaultBranch_FallsBackToMaster() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "git:\n  base_branch: master\n", WT_ONE_STEP));
    h.must_git(&["branch", "-m", "main", "master"]);
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let got = wt_root_after_attach(&h);
    if got != "master" {
        errorf!(h, "project root on {got:?}, want master");
    }
}

#[test]
fn TestWT_DefaultBranch_KeepsSlashInName() {
    let h = H::new();
    h.write_config(&wt_yaml(&h, "git:\n  base_branch: main\n", WT_ONE_STEP));
    let tip = wt_branch_off(&h, "release/2.0", "rel-file");
    wt_set_origin_head(&h, "release/2.0", &tip);
    h.start_daemon();
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.must_sakusen(&["detach", "1"]);
    h.must_git(&["checkout", "-q", WT_BRANCH]);
    let out = h.sakusen(&["attach-branch", "1"]);
    if out.code != 0 {
        errorf!(
            h,
            "attach-branch: exit {}\n{}{}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    let got = h.must_git(&["symbolic-ref", "--short", "HEAD"]);
    if got.trim() != "release/2.0" {
        errorf!(h, "project root on {got:?}, want release/2.0");
    }
}

#[test]
fn TestWT_BareCommand_ContractForSummarizer() {
    // The bare runner is observed through chat_log_command, whose output
    // feeds the summarizer; it runs with no input, so stdin stays empty.
    let h = H::with_env([("CLAUDECODE", "1")]);
    let out = format!("{}/out", h.root);
    let prompt = format!("{}/sum.prompt", h.root);
    let chat_log = wt_script(
        &h,
        "chat.sh",
        &format!(
            r#"{{ pwd; echo "cc=${{CLAUDECODE-unset}}"; echo "file=${{SAKUSEN_PROMPT_FILE-unset}}"; echo "step=${{SAKUSEN_STEP-unset}}"; echo "stdin=[$(cat)]"; }} > {out:?}
echo "BARE-CHAT-MARKER"
"#
        ),
    );
    let sum = wt_script(
        &h,
        "sum.sh",
        &format!(
            r#"[ "$SAKUSEN_PURPOSE" = summarize_chat ] && cp "$SAKUSEN_PROMPT_FILE" {prompt:?}
echo "chat summary" > "$SAKUSEN_RESULT_FILE"
"#
        ),
    );
    h.write_config(
        &wt_chat_yaml(&h, &chat_log, "sum", false).replacen(
            "agents:\n",
            &format!("agents:\n  sum: {{mode: headless, command: {sum:?}}}\n"),
            1,
        ),
    );
    wt_chat_run(&h);
    h.wait_status_in(1, "completed", WT_WAIT);
    let lines = wt_lines(&out);
    if lines.len() < 5 {
        fatalf!(h, "chat log out = {lines:?}");
    }
    let wt = wt_str(&h.task(1), "worktree_path");
    if wt.is_empty() || lines[0] != wt {
        errorf!(h, "cwd = {:?}, want the worktree {wt:?}", lines[0]);
    }
    if lines[1] != "cc=unset" {
        errorf!(h, "CLAUDECODE not removed: {:?}", lines[1]);
    }
    if lines[2] != "file=unset" {
        errorf!(h, "bare command received the file contract: {:?}", lines[2]);
    }
    if lines[3] != "step=s" {
        errorf!(h, "given variables not added: {:?}", lines[3]);
    }
    if lines[4] != "stdin=[]" {
        errorf!(h, "empty input was piped: {:?}", lines[4]);
    }
    let got = wt_read(&h, &prompt);
    if !got.contains("BARE-CHAT-MARKER") {
        errorf!(h, "summarizer prompt lacks the command's stdout:\n{got}");
    }
    let ctx = h.step_context(1, "s");
    if ctx != "chat summary" {
        errorf!(h, "step context = {ctx:?}, want the summarizer's output");
    }
}

#[test]
fn TestWT_AgentSync_FileContract() {
    let h = H::with_env([("CLAUDECODE", "1")]);
    let out = format!("{}/out", h.root);
    let script = wt_script(
        &h,
        "sa.sh",
        &format!(
            r#"[ "$SAKUSEN_PURPOSE" = title ] || exit 0
{{ echo "$SAKUSEN_PROMPT_FILE"; echo "$SAKUSEN_PROJECT_PATH"; echo "${{CLAUDECODE-unset}}"; echo "$CONF_MINE"; pwd; cat "$SAKUSEN_PROMPT_FILE"; }} > {out:?}
echo "  agent-title  " > "$SAKUSEN_RESULT_FILE"
echo stdout-decoy
"#
        ),
    );
    h.write_config(&wt_summarizer_yaml(
        &h,
        "summarizer:\n  agent: sa\n",
        &format!(
            "  sa: {{mode: headless, command: {script:?}, env: {{SAKUSEN_PROJECT_PATH: masked, CONF_MINE: agent-env}}}}\n"
        ),
        WT_ONE_STEP,
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "INPUT-MARKER text"]);
    h.eventually(WT_WAIT, "title from the result file", || {
        wt_str(&h.task(1), "title") == "agent-title"
    });
    let lines = wt_lines(&out);
    if lines.len() < 6 {
        fatalf!(h, "agent out = {lines:?}");
    }
    if lines[0].starts_with(&h.project_dir) {
        errorf!(h, "prompt file {:?} is inside the project", lines[0]);
    }
    h.eventually(WT_WAIT, "scratch prompt removed", || !wt_exists(&lines[0]));
    if lines[1] != h.project_dir {
        errorf!(h, "contract variable did not win over the agent's env: {:?}", lines[1]);
    }
    if lines[2] != "unset" {
        errorf!(h, "CLAUDECODE not removed: {:?}", lines[2]);
    }
    if lines[3] != "agent-env" {
        errorf!(h, "agent env not applied: {:?}", lines[3]);
    }
    if lines[4] != h.project_dir {
        errorf!(h, "cwd = {:?}", lines[4]);
    }
    if !lines[5..].join("\n").contains("INPUT-MARKER") {
        errorf!(h, "prompt file content: {:?}", &lines[5..]);
    }
}

#[test]
fn TestWT_AgentSync_FallsBackToStdoutTail() {
    let h = H::new();
    let script = wt_script(&h, "sa.sh", "echo \"  fallback-title  \"\n");
    h.write_config(&wt_summarizer_yaml(
        &h,
        "summarizer:\n  agent: sa\n",
        &format!("  sa: {{mode: headless, command: {script:?}}}\n"),
        WT_ONE_STEP,
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "some input"]);
    h.eventually(WT_WAIT, "title from stdout", || {
        wt_str(&h.task(1), "title") == "fallback-title"
    });
}

#[test]
fn TestWT_BareCommand_FailureTextTruncatesStreams() {
    let h = H::new();
    let script = wt_script(&h, "fail.sh", WT_NOISY_FAILURE);
    let out = wt_chat_failure(&h, &script, "stub", "");
    wt_want_error(
        &h,
        &out,
        &[
            "chat_log_command failed for tmux step \"s\": command failed: exit status 3 (stdout: AAA",
            "... (truncated, 600 total bytes)",
            "stderr: noisy-stderr",
        ],
    );
}

#[test]
fn TestWT_AgentSync_FailureTextNamesAgentCommand() {
    let h = H::new();
    let script = wt_script(&h, "fail.sh", WT_NOISY_FAILURE);
    let chat_log = wt_script(&h, "chat.sh", "echo chat-body\n");
    let out = wt_chat_failure(
        &h,
        &chat_log,
        "sa",
        &format!("  sa: {{mode: headless, command: {script:?}}}\n"),
    );
    wt_want_error(
        &h,
        &out,
        &[
            "agent command failed: exit status 3 (stdout: AAA",
            "... (truncated, 600 total bytes)",
            "stderr: noisy-stderr",
        ],
    );
}

#[test]
fn TestWT_TmuxWrapper_ValuesLiteralAndPaneSurvives() {
    let h = H::new();
    let tricky = "it's $HOME `date` \"q\"";
    let agent = format!(
        "  quoted:\n    mode: tmux\n    command: {:?}\n    env:\n      CONF_TRICKY: {tricky:?}\n      CONF_ALPHA: first\n",
        h.stub_path
    );
    h.write_config(&wt_yaml(
        &h,
        "",
        "workflows:\n  - name: w\n    steps:\n      - {name: t, agent: quoted, prompt: p}\n",
    )
    .replacen("agents:\n", &format!("agents:\n{agent}"), 1));
    h.hook("t", "exit 0");
    h.start_daemon();
    wt_create(&h, &[]);
    h.eventually(WT_WAIT, "tmux agent start", || wt_step_calls(&h, "t") == 1);
    let call = wt_step_call(&h, "1", "t");
    let got = call.env.get("CONF_TRICKY").cloned().unwrap_or_default();
    if got != tricky {
        errorf!(h, "value = {got:?}, want literal {tricky:?}");
    }

    let mut start = String::new();
    h.eventually(WT_WAIT, "tmux pane", || {
        let out = h.tmux(&["list-panes", "-a", "-F", "#{pane_start_command}"]);
        start = out.stdout.trim().to_string();
        out.code == 0 && !start.is_empty()
    });
    let script = start
        .rsplit(' ')
        .next()
        .unwrap_or_default()
        .trim_matches(|c| c == '"' || c == '\'');
    let body = wt_read(&h, script);
    if !body.starts_with("#!/bin/bash\n") {
        errorf!(h, "script does not start with the bash shebang:\n{body}");
    }
    if !body.ends_with("\nexec bash\n") {
        errorf!(h, "script does not end with exec bash:\n{body}");
    }
    if !body.contains(r"'it'\''s $HOME") {
        errorf!(h, "value not single-quoted with escaped quotes:\n{body}");
    }
    match (
        body.find("export CONF_ALPHA="),
        body.find("export CONF_TRICKY="),
    ) {
        (Some(alpha), Some(tricky_at)) if alpha < tricky_at => {}
        (alpha, tricky_at) => errorf!(
            h,
            "exports not sorted (CONF_ALPHA at {alpha:?}, CONF_TRICKY at {tricky_at:?}):\n{body}"
        ),
    }

    h.consistently(
        Duration::from_millis(1500),
        "pane stays after the agent exits",
        || h.tmux_sessions().len() == 1,
    );
}

fn wt_create_named(h: &H, slug: &str, branch: &str) {
    let mut args = vec!["--slug", slug];
    if !branch.is_empty() {
        args.extend_from_slice(&["--branch", branch]);
    }
    wt_create(h, &args);
}

/// Waits for the task's title, slug and branch to be claimed and returns the
/// task.
fn wt_claimed(h: &H, id: usize) -> Value {
    let mut task = Value::Null;
    h.eventually(WT_WAIT, "identity claimed", || {
        task = h.task(id);
        let status = wt_str(&task, "status");
        !status.is_empty() && status != "init"
    });
    task
}

fn wt_want_identity(h: &H, id: usize, slug: &str, branch: &str) {
    let task = wt_claimed(h, id);
    let (got_slug, got_branch) = (wt_str(&task, "slug"), wt_str(&task, "branch"));
    if got_slug != slug || got_branch != branch {
        errorf!(
            h,
            "task {id}: slug, branch = {got_slug:?}, {got_branch:?}, want {slug:?}, {branch:?}"
        );
    }
}

/// Subjects of `git log <range>`, newest first.
fn wt_subjects(h: &H, range: &str) -> Vec<String> {
    h.must_git(&["log", "--format=%s", range])
        .lines()
        .map(str::to_string)
        .collect()
}

/// `git status --porcelain` in `dir` without the raw output log.
fn wt_dirty(h: &H, dir: &str) -> Vec<String> {
    h.must_git_in(dir, &["status", "--porcelain"])
        .lines()
        .filter(|l| !l.ends_with(".sakusen-output.log"))
        .map(str::to_string)
        .collect()
}

fn wt_logs_containing(h: &H, id: usize, needle: &str) -> String {
    let mut logs = String::new();
    h.eventually(WT_WAIT, needle, || {
        logs = h.sakusen(&["logs", &id.to_string()]).stdout;
        logs.contains(needle)
    });
    logs
}

fn wt_want_log_line(h: &H, logs: &str, pattern: &str) {
    let re = regex::Regex::new(pattern).expect("valid pattern");
    if !re.is_match(logs) {
        errorf!(h, "task log has no line matching {pattern:?}:\n{logs}");
    }
}

/// Writes `t<id>.txt`, marks the task started, then waits for the release
/// file.
fn wt_hold_hook(h: &H) -> String {
    let root = &h.root;
    format!(
        "echo \"$SAKUSEN_TASK_ID\" > \"t$SAKUSEN_TASK_ID.txt\"\ntouch \"{root}/started-$SAKUSEN_TASK_ID\"\nfor _ in $(seq 1 1200); do\n  if [ -e \"{root}/release\" ]; then exit 0; fi\n  sleep 0.1\ndone\nexit 3\n"
    )
}

fn wt_await_held(h: &H, id: usize) {
    let started = format!("{}/started-{id}", h.root);
    h.eventually(WT_WAIT, "held task started", || wt_exists(&started));
}

fn wt_release(h: &H) {
    h.write_file(&format!("{}/release", h.root), "");
}

#[test]
fn TestWT_Identity_ConcurrentSameSlugGetDistinctBranchesAndBothMerge() {
    let h = H::new();
    wt_setup(
        &h,
        "max_workers: 4\non_complete: merge\ngit:\n  base_branch: main\n  branch_template: \"feat/{{task_slug}}\"\n",
        WT_ONE_STEP,
    );
    h.hook("s", &wt_hold_hook(&h));
    wt_create_named(&h, "same", "");
    wt_create_named(&h, "same", "");
    wt_await_held(&h, 1);
    wt_await_held(&h, 2);

    let mut slugs = Vec::new();
    for id in [1, 2] {
        let task = h.task(id);
        let slug = wt_str(&task, "slug");
        let branch = wt_str(&task, "branch");
        if branch != format!("feat/{slug}") {
            errorf!(h, "task {id}: branch = {branch:?}, want feat/{slug}");
        }
        let path = wt_str(&task, "worktree_path");
        if path != wt_dir(&h, &format!("feat-{slug}")) {
            errorf!(h, "task {id}: worktree_path = {path:?}");
        }
        slugs.push(slug);
    }
    slugs.sort();
    if slugs != ["same", "same-2"] {
        errorf!(h, "slugs = {slugs:?}, want same and same-2");
    }

    wt_release(&h);
    h.wait_status_in(1, "completed", WT_WAIT);
    h.wait_status_in(2, "completed", WT_WAIT);
    h.assert_merged(1);
    h.assert_merged(2);
    let files = h.must_git(&["ls-tree", "--name-only", "main"]);
    for file in ["t1.txt", "t2.txt"] {
        if !files.lines().any(|f| f == file) {
            errorf!(h, "main is missing {file}:\n{files}");
        }
    }
}

#[test]
fn TestWT_Identity_HeldSlugSuffixedWithinCapUntilReleased() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    let slug = "abcdefghijklmnopqrstu-wx";
    wt_create_named(&h, slug, "");
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_want_identity(&h, 1, slug, &format!("sakusen/1-{slug}"));

    for (id, want) in [(2, "abcdefghijklmnopqrstu-2"), (3, "abcdefghijklmnopqrstu-3")] {
        wt_create_named(&h, slug, "");
        h.wait_status_in(id, "completed", WT_WAIT);
        wt_want_identity(&h, id, want, &format!("sakusen/{id}-{want}"));
    }

    h.must_sakusen(&["cleanup", "1"]);
    h.eventually(WT_WAIT, "task 1 worktree path cleared", || {
        wt_str(&h.task(1), "worktree_path").is_empty()
    });
    wt_create_named(&h, slug, "");
    h.wait_status_in(4, "completed", WT_WAIT);
    wt_want_identity(&h, 4, slug, &format!("sakusen/4-{slug}"));
}

#[test]
fn TestWT_Identity_HeldWorktreeDirectorySuffixesSlugIgnoringCase() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create_named(&h, "b-wt", "a-{{task_slug}}");
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_want_identity(&h, 1, "b-wt", "a-b-wt");

    wt_create_named(&h, "wt", "A-B/{{task_slug}}");
    h.wait_status_in(2, "completed", WT_WAIT);
    wt_want_identity(&h, 2, "wt-2", "A-B/wt-2");
    let path = wt_str(&h.task(2), "worktree_path");
    if path != wt_dir(&h, "A-B-wt-2") {
        errorf!(h, "worktree_path = {path:?}, want A-B-wt-2");
    }
}

#[test]
fn TestWT_Identity_StaticBranchWrittenAsGiven() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    wt_create_named(&h, "s", "same");
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_create_named(&h, "s", "same");
    wt_want_identity(&h, 2, "s-2", "same");
    h.wait_status_in(2, "completed", WT_WAIT);
}

#[test]
fn TestWT_Identity_RevivedTaskDoesNotTakeLiveTasksBranch() {
    let h = H::new();
    wt_setup(&h, &format!("max_workers: 4\n{WT_MERGE_TOP}"), WT_ONE_STEP);
    h.hook(
        "s",
        &format!(
            "if [ \"$SAKUSEN_TASK_ID\" = 2 ]; then\n{}\nfi\n",
            wt_hold_hook(&h)
        ),
    );
    wt_create_named(&h, "s", "feat/{{task_slug}}");
    h.wait_status_in(1, "completed", WT_WAIT);
    h.eventually(WT_WAIT, "task 1 cleaned up", || {
        wt_str(&h.task(1), "worktree_path").is_empty() && !wt_branch_exists(&h, "feat/s")
    });

    wt_create_named(&h, "s", "feat/{{task_slug}}");
    wt_await_held(&h, 2);
    wt_want_identity(&h, 2, "s", "feat/s");
    let held = format!("{}/t2.txt", wt_dir(&h, "feat-s"));

    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "tmux", WT_WAIT);
    wt_want_identity(&h, 1, "s-2", "feat/s-2");
    let revived = wt_dir(&h, "feat-s-2");
    let path = wt_str(&h.task(1), "worktree_path");
    if path != revived {
        errorf!(h, "revived worktree_path = {path:?}, want {revived:?}");
    }
    if !wt_exists(&format!("{revived}/.git")) {
        errorf!(h, "revived task has no worktree at {revived}");
    }
    if !wt_exists(&held) {
        errorf!(h, "the live task's worktree was replaced");
    }
    wt_want_identity(&h, 2, "s", "feat/s");
    wt_release(&h);
    h.wait_status_in(2, "completed", WT_WAIT);
}

#[test]
fn TestWT_OtherCleanup_DeleteKeepsWorktreeAnotherLiveTaskUses() {
    let h = H::new();
    wt_setup(&h, "max_workers: 4\n", WT_ONE_STEP);
    h.hook(
        "s",
        &format!(
            "if [ \"$SAKUSEN_TASK_ID\" = 1 ]; then\n{}\nfi\n",
            wt_hold_hook(&h)
        ),
    );
    wt_create(&h, &["--branch", "same"]);
    wt_await_held(&h, 1);
    wt_create(&h, &["--branch", "same"]);
    h.eventually(WT_WAIT, "second task settled", || {
        let status = wt_str(&h.task(2), "status");
        status == "failed" || status == "completed"
    });

    h.must_sakusen(&["delete", "2", "-y"]);
    let wt = wt_dir(&h, "same");
    h.consistently(Duration::from_secs(2), "shared worktree and branch kept", || {
        wt_exists(&format!("{wt}/.git")) && wt_branch_exists(&h, "same")
    });
    wt_release(&h);
    h.wait_status_in(1, "completed", WT_WAIT);
    if wt_str(&h.task(1), "worktree_path") != wt {
        errorf!(h, "live task lost its worktree path");
    }
}

#[test]
fn TestWT_Checkpoint_StepsCommittedThenSquashedAtMerge() {
    let h = H::new();
    wt_setup(&h, WT_MERGE_TOP, WT_TWO_STEPS);
    let seen = format!("{}/t-log.txt", h.root);
    h.hook("s", "echo a > a.txt");
    h.hook("t", &format!("git log --format=%s > {seen:?}\necho b > b.txt"));
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);

    let history = wt_lines(&seen);
    if history.first().map(String::as_str) != Some("wip(sakusen): 1 s") {
        errorf!(h, "step t started on {history:?}, want the step s checkpoint at HEAD");
    }
    let subjects = wt_subjects(&h, "main");
    if subjects.len() != 3 || subjects.iter().any(|s| s.starts_with("wip(sakusen)")) {
        errorf!(h, "main subjects = {subjects:?}, want the setup commits and one task commit");
    }
    let files = h.must_git(&["ls-tree", "--name-only", "main"]);
    for file in ["a.txt", "b.txt"] {
        if !files.lines().any(|f| f == file) {
            errorf!(h, "main is missing {file}:\n{files}");
        }
    }
    let logs = wt_logs_containing(&h, 1, "Squashed 2 checkpoint commit(s) into the final commit");
    wt_want_log_line(&h, &logs, r"=== Step s: checkpoint commit [0-9a-f]{7} ===");
    wt_want_log_line(&h, &logs, r"=== Step t: checkpoint commit [0-9a-f]{7} ===");
}

#[test]
fn TestWT_Checkpoint_UnchangedStepGetsNoCommitAndNoneKeepsThem() {
    let h = H::new();
    wt_setup(&h, "", WT_TWO_STEPS);
    h.hook("t", "echo b > b.txt");
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let subjects = wt_subjects(&h, &format!("main..{WT_BRANCH}"));
    if subjects != ["wip(sakusen): 1 t"] {
        errorf!(h, "branch commits = {subjects:?}, want only the step t checkpoint");
    }
    let dirty = wt_dirty(&h, &wt_dir(&h, WT_WORKTREE_DIR));
    if !dirty.is_empty() {
        errorf!(h, "worktree left dirty: {dirty:?}");
    }
    let logs = h.sakusen(&["logs", "1"]).stdout;
    if logs.contains("=== Step s: checkpoint commit") {
        errorf!(h, "unchanged step s logged a checkpoint:\n{logs}");
    }
}

#[test]
fn TestWT_Checkpoint_DisabledLeavesChangesUncommitted() {
    let h = H::new();
    wt_setup(&h, "git:\n  checkpoint_commits: false\n", WT_ONE_STEP);
    h.hook("s", "echo a > a.txt");
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let subjects = wt_subjects(&h, &format!("main..{WT_BRANCH}"));
    if !subjects.is_empty() {
        errorf!(h, "branch commits = {subjects:?}, want none");
    }
    let dirty = wt_dirty(&h, &wt_dir(&h, WT_WORKTREE_DIR));
    if dirty != ["?? a.txt"] {
        errorf!(h, "worktree status = {dirty:?}, want a.txt uncommitted");
    }
}

#[test]
fn TestWT_Checkpoint_NoWorktreeTaskGetsNoCommit() {
    let h = H::new();
    wt_setup(&h, "", WT_ONE_STEP);
    h.hook("s", "echo a > nw.txt");
    wt_create(&h, &["--no-worktree"]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let subjects = wt_subjects(&h, "--all");
    if subjects.iter().any(|s| s.starts_with("wip(sakusen)")) {
        errorf!(h, "a no-worktree task made a checkpoint: {subjects:?}");
    }
    if !wt_dirty(&h, &h.project_dir).contains(&"?? nw.txt".to_string()) {
        errorf!(h, "nw.txt is not left uncommitted in the project root");
    }
}

#[test]
fn TestWT_Checkpoint_LoopPassesCommittedAfterExitCommand() {
    let h = H::new();
    let seen = format!("{}/exit-seen.txt", h.root);
    let exit = wt_script(
        &h,
        "exit.sh",
        &format!(
            "git status --porcelain | grep -v sakusen-output.log >> {seen:?} || true\necho --- >> {seen:?}\nif [ -e pass-2.txt ]; then exit 0; fi\nexit 1\n"
        ),
    );
    wt_setup(
        &h,
        "",
        &format!(
            "workflows:\n  - name: w\n    steps:\n      - name: s\n        prompt: p\n        loop: {{goto: s, max_iterations: 3, exit_condition: {{command: {exit:?}}}}}\n"
        ),
    );
    h.hook(
        "s",
        "n=1\nwhile [ -e pass-$n.txt ]; do n=$((n + 1)); done\necho $n > pass-$n.txt",
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_equal_lines(&h, &seen, &["?? pass-1.txt", "---", "?? pass-2.txt", "---"]);
    let subjects = wt_subjects(&h, &format!("main..{WT_BRANCH}"));
    if subjects != ["wip(sakusen): 1 s", "wip(sakusen): 1 s"] {
        errorf!(h, "branch commits = {subjects:?}, want one checkpoint per pass");
    }
}

#[test]
fn TestWT_Checkpoint_InterruptedStepCommittedBeforeRetry() {
    let h = H::new();
    wt_setup(&h, "retry: {backoff_min: 1s, backoff_max: 1s}\n", WT_ONE_STEP);
    let overloaded = format!("{}/overloaded.txt", h.root);
    h.write_file(
        &overloaded,
        "API Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n",
    );
    let (head, status) = (format!("{}/head.txt", h.root), format!("{}/status.txt", h.root));
    h.hook(
        "s",
        &wt_fail_first_hook(
            &h,
            &format!("echo interrupted > interrupted.txt\n  cat {overloaded:?}"),
            &format!(
                "git log -1 --format=%s > {head:?}\ngit status --porcelain | grep -v sakusen-output.log > {status:?} || true"
            ),
        )
        .replace("exit 3", "exit 1"),
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    wt_equal_lines(&h, &head, &["wip(sakusen): 1 s interrupted"]);
    wt_equal_lines(&h, &status, &[]);
    let logs = wt_logs_containing(&h, 1, "(interrupted) ===");
    wt_want_log_line(
        &h,
        &logs,
        r"=== Step s: checkpoint commit [0-9a-f]{7} \(interrupted\) ===",
    );
}

#[test]
fn TestWT_Checkpoint_CommitSquashStopsAtOtherCommit() {
    let h = H::new();
    wt_setup(&h, "on_complete: commit\n", WT_TWO_STEPS);
    h.hook("s", "echo a > a.txt");
    h.hook(
        "t",
        "echo m > m.txt\ngit add m.txt\ngit commit -q -m manual\necho b > b.txt",
    );
    wt_create(&h, &[]);
    h.wait_status_in(1, "completed", WT_WAIT);
    let subjects = wt_subjects(&h, &format!("main..{WT_BRANCH}"));
    let ok = subjects.len() == 3
        && !subjects[0].starts_with("wip(sakusen)")
        && subjects[1] == "manual"
        && subjects[2] == "wip(sakusen): 1 s";
    if !ok {
        errorf!(h, "branch commits = {subjects:?}, want final, manual, then the step s checkpoint");
    }
    let tip = h.must_git(&["show", "--name-only", "--format=", WT_BRANCH]);
    if tip.split_whitespace().collect::<Vec<_>>() != ["b.txt"] {
        errorf!(h, "final commit files = {tip:?}, want b.txt");
    }
    wt_logs_containing(&h, 1, "Squashed 1 checkpoint commit(s) into the final commit");
}
