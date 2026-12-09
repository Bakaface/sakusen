#![allow(non_snake_case)]
use conformance::prelude::*;

const TWO_ITEMS: &str =
    r#"[{"slug":"alpha","input":"build alpha"},{"slug":"beta","input":"build beta"}]"#;

/// Single-quotes `s` for YAML.
fn yq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `on_complete` may be empty to leave the key unset.
fn yaml_with(h: &H, on_complete: &str, git: &str, top: &str, workflows: &str) -> String {
    let action = if on_complete.is_empty() {
        String::new()
    } else {
        format!("on_complete: {on_complete}\n")
    };
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: \"{}\"\npoll_interval: 100ms\ngit:\n  base_branch: main\n{git}{action}{top}workflows:\n{workflows}",
        h.stub_path
    )
}

const SIMPLE: &str = "  - name: simple\n    steps:\n      - name: implementing\n        prompt: \"Implement the task\"\n";

/// An `owner` task keeps its worktree after `commit`, so a `child` task can
/// land on its branch.
const OWNER_CHILD: &str = "  - name: owner\n    on_complete: commit\n    steps:\n      - name: own-step\n        prompt: \"Own\"\n  - name: child\n    steps:\n      - name: child-step\n        prompt: \"Child\"\n";

fn yaml(h: &H, on_complete: &str, git: &str, top: &str) -> String {
    yaml_with(h, on_complete, git, top, SIMPLE)
}

fn verify_key(cmd: &str) -> String {
    format!("  verify_command: {}\n", yq(cmd))
}

fn verify_log(h: &H, id: i64) -> String {
    format!("{}/.sakusen/logs/{id}/verify.log", h.project_dir)
}

fn start(h: &H, config: &str) {
    h.write_config(config);
    h.start_daemon();
}

fn create(h: &H) {
    h.must_sakusen(&["create", "--title", "do thing", "do thing"]);
}

fn work(h: &H) {
    h.hook("implementing", "echo work > work.txt\n");
}

fn logs(h: &H, id: i64) -> String {
    h.sakusen(&["logs", &id.to_string()]).stdout
}

/// Requires each needle to appear in `hay` after the previous one.
fn want_in_order(h: &H, what: &str, hay: &str, needles: &[&str]) {
    let mut from = 0;
    for needle in needles {
        match hay[from..].find(needle) {
            Some(at) => from += at + needle.len(),
            None => errorf!(h, "{what}: {needle:?} missing or out of order in:\n{hay}"),
        }
    }
}

fn want_contains(h: &H, what: &str, hay: &str, needle: &str) {
    if !hay.contains(needle) {
        errorf!(h, "{what}: missing {needle:?} in:\n{hay}");
    }
}

fn str_field(task: &Value, key: &str) -> String {
    task[key].as_str().unwrap_or_default().to_string()
}

fn error_message(h: &H, id: i64) -> String {
    str_field(&h.task(id), "error_message")
}

fn rev(h: &H, name: &str) -> String {
    h.must_git(&["rev-parse", name]).trim().to_string()
}

fn path_exists(path: &str) -> bool {
    std::fs::metadata(path).is_ok()
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn on_branch(h: &H, branch: &str, file: &str) -> bool {
    h.git(&["cat-file", "-e", &format!("{branch}:{file}")]).code == 0
}

fn count(h: &H, args: &[&str]) -> String {
    h.must_git(args).trim().to_string()
}

fn want_linear(h: &H, branch: &str) {
    let merges = count(h, &["rev-list", "--merges", "--count", branch]);
    if merges != "0" {
        errorf!(
            h,
            "{branch} has {merges} merge commits, want a linear history"
        );
    }
}

fn want_merge_failed(h: &H, id: i64) -> String {
    h.wait_status(id, "merge-failed");
    error_message(h, id)
}

fn wait_blocked(h: &H, id: i64, reason: &str) {
    h.wait_status(id, "merge-blocked");
    let got = error_message(h, id);
    if !got.contains(reason) {
        errorf!(
            h,
            "blocked reason: got {got:?}, want it to contain {reason:?}"
        );
    }
}

fn wait_branch(h: &H, id: i64) -> String {
    h.eventually(Duration::from_secs(30), "task branch", || {
        !str_field(&h.task(id), "branch").is_empty()
    });
    str_field(&h.task(id), "branch")
}

/// Makes the agent's own output capture invisible to the readiness check of a
/// task worktree used as a merge target, as `sakusen init` does.
fn ignore_output_log(h: &H) {
    h.write_file(".gitignore", ".sakusen/\n.sakusen-output.log\n");
    h.must_git(&["add", ".gitignore"]);
    h.must_git(&["commit", "-m", "ignore sakusen output log"]);
}

/// Runs an owner task to `completed`, leaving its worktree as a merge target.
/// Returns the owner's branch and worktree path.
fn completed_owner(h: &H) -> (String, String) {
    h.hook("own-step", "echo own > own.txt\n");
    h.must_sakusen(&["create", "--title", "owner", "-w", "owner", "own"]);
    h.wait_status(1, "completed");
    let owner = h.task(1);
    (
        str_field(&owner, "branch"),
        str_field(&owner, "worktree_path"),
    )
}

fn create_child(h: &H, target: &str) {
    h.must_sakusen(&[
        "create", "--title", "child", "-w", "child", "--target", target, "child",
    ]);
}

/// Conflicts with the task's change by landing a commit on main mid-step.
fn conflict_hook(h: &H) -> String {
    let p = &h.project_dir;
    format!(
        "printf 'task\\n' > conflict.txt\nprintf 'main\\n' > '{p}/conflict.txt'\ngit -C '{p}' add conflict.txt\ngit -C '{p}' commit -q -m 'main moved'\n"
    )
}

const RESOLVE: &str = "printf 'resolved\\n' > conflict.txt\ngit add conflict.txt\n";

fn conflict_setup(h: &H) {
    h.hook("implementing", &conflict_hook(h));
}

#[test]
fn TestMERGE_OnCompleteNone_TouchesNothing() {
    let h = H::new();
    start(&h, &yaml(&h, "none", "  checkpoint_commits: false\n", ""));
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved under on_complete: none");
    }
    let task = h.task(1);
    let wt = str_field(&task, "worktree_path");
    if !path_exists(&format!("{wt}/work.txt")) {
        errorf!(h, "worktree or its pending file is gone: {wt}");
    }
    let status = h.must_git_in(&wt, &["status", "--porcelain", "work.txt"]);
    if !status.contains("work.txt") {
        errorf!(h, "work.txt was committed under on_complete: none");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Running on_complete action: none",
            "No on_complete action configured, skipping",
        ],
    );
}

#[test]
fn TestMERGE_OnCompleteDefault_IsCommit() {
    let h = H::new();
    start(&h, &yaml(&h, "", "", ""));
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    let branch = str_field(&h.task(1), "branch");
    if !on_branch(&h, &branch, "work.txt") {
        errorf!(h, "default action did not commit work.txt on {branch}");
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "default action moved main");
    }
    want_contains(
        &h,
        "log",
        &logs(&h, 1),
        "Running on_complete action: commit",
    );
}

#[test]
fn TestMERGE_NoWorktree_SkipsOnComplete() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    let main_before = rev(&h, "main");
    h.must_sakusen(&["create", "--title", "do thing", "--no-worktree", "do thing"]);
    h.wait_status(1, "completed");
    if rev(&h, "main") != main_before {
        errorf!(h, "a no-worktree task moved main");
    }
    if !path_exists(&format!("{}/work.txt", h.project_dir)) {
        errorf!(h, "the no-worktree change was removed");
    }
    let status = h.must_git(&["status", "--porcelain", "work.txt"]);
    if !status.starts_with("??") {
        errorf!(h, "work.txt should stay untracked, status {status:?}");
    }
    want_contains(
        &h,
        "log",
        &logs(&h, 1),
        r#"No-worktree mode: leaving working tree as-is, skipping on_complete="merge""#,
    );
}

#[test]
fn TestMERGE_Commit_KeepsBranchAndWorktree() {
    let h = H::new();
    start(&h, &yaml(&h, "commit", "", ""));
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    let task = h.task(1);
    let (branch, wt) = (
        str_field(&task, "branch"),
        str_field(&task, "worktree_path"),
    );
    if !on_branch(&h, &branch, "work.txt") {
        errorf!(h, "commit action left work.txt off {branch}");
    }
    if on_branch(&h, "main", "work.txt") || rev(&h, "main") != main_before {
        errorf!(h, "commit action touched main");
    }
    if !path_exists(&wt) {
        errorf!(h, "commit action removed the worktree {wt}");
    }
    let dirty = h.must_git_in(&wt, &["status", "--porcelain", "work.txt"]);
    if !dirty.is_empty() {
        errorf!(h, "work.txt still pending: {dirty:?}");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &["Committing changes in worktree...", "Commit completed"],
    );
    let head = h.must_git_in(&wt, &["rev-parse", "HEAD"]);
    let commits = task["commits"].to_string();
    if !commits.contains(head.trim()) {
        errorf!(h, "commits {commits} lack the worktree head {head}");
    }
}

#[test]
fn TestMERGE_Commit_NothingPendingCreatesNoCommit() {
    let h = H::new();
    ignore_output_log(&h);
    start(&h, &yaml(&h, "commit", "", ""));
    h.hook(
        "implementing",
        "echo work > work.txt\ngit add work.txt\ngit commit -q -m 'agent commit'\n",
    );
    create(&h);
    h.wait_status(1, "completed");
    let task = h.task(1);
    let branch = str_field(&task, "branch");
    let subject = count(&h, &["log", "-1", "--format=%s", &branch]);
    if subject != "agent commit" {
        errorf!(h, "tip subject {subject:?}: an extra commit was created");
    }
    let tip = rev(&h, &branch);
    if !task["commits"].to_string().contains(&tip) {
        errorf!(
            h,
            "commits {} lack the unchanged head {tip}",
            task["commits"]
        );
    }
}

#[test]
fn TestMERGE_Commit_FailingHookFailsAction() {
    let h = H::new();
    start(&h, &yaml(&h, "commit", "", ""));
    let hooks = format!("{}/.git/hooks", h.project_dir);
    h.hook(
        "implementing",
        &format!(
            "echo work > work.txt\nmkdir -p '{hooks}'\nprintf '#!/bin/sh\\necho hook-said-no >&2\\nexit 1\\n' > '{hooks}/pre-commit'\nchmod +x '{hooks}/pre-commit'\n"
        ),
    );
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "git commit failed:");
    want_contains(&h, "error", &err, "hook-said-no");
    want_contains(&h, "log", &logs(&h, 1), "Error: on_complete failed:");
}

#[test]
fn TestMERGE_Finalization_RunsActionThenSummarizerThenCleanup() {
    let h = H::new();
    let two_steps = "  - name: two\n    steps:\n      - name: first\n        prompt: \"a\"\n      - name: second\n        prompt: \"b\"\n";
    start(&h, &yaml_with(&h, "merge", "", "", two_steps));
    h.hook("first", "echo work > work.txt\n");
    h.must_sakusen(&["create", "--title", "do thing", "-w", "two", "do thing"]);
    h.wait_status(1, "completed");
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "=== Finalization started for task #1: do thing ===",
            "Running on_complete action: merge",
            "Merge successful",
            "Running summarizer...",
            "Cleaning up worktree and branch...",
            "Cleanup completed",
            "=== Finalization completed ===",
        ],
    );
}

#[test]
fn TestMERGE_Finalization_SummarizerFailureStillCompletes() {
    let h = H::new();
    let two_steps = "  - name: two\n    steps:\n      - name: first\n        prompt: \"a\"\n      - name: second\n        prompt: \"b\"\n";
    let top = "summarizer:\n  agent: fail\n";
    start(
        &h,
        &yaml_with(&h, "merge", "", top, two_steps).replacen(
            "agents:\n",
            "agents:\n  fail: {mode: headless, command: \"exit 7\"}\n",
            1,
        ),
    );
    h.hook("first", "echo work > work.txt\n");
    h.must_sakusen(&["create", "--title", "do thing", "-w", "two", "do thing"]);
    h.wait_status(1, "completed");
    want_contains(&h, "log", &logs(&h, 1), "Warning: summarizer failed");
    h.assert_merged(1);
}

#[test]
fn TestMERGE_VerifyFailure_KeepsWorkAndStopsMerge() {
    let h = H::new();
    start(
        &h,
        &yaml(&h, "merge", &verify_key("echo verify-broke; exit 3"), ""),
    );
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    let err = want_merge_failed(&h, 1);
    let want = format!(
        "verify command failed: `echo verify-broke; exit 3` exited with code 3\nFull output: {}\nOutput tail:\nverify-broke",
        verify_log(&h, 1)
    );
    if err != want {
        errorf!(h, "error_message {err:?}, want {want:?}");
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved after a failed verify");
    }
    let task = h.task(1);
    let (branch, wt) = (
        str_field(&task, "branch"),
        str_field(&task, "worktree_path"),
    );
    if !path_exists(&wt) {
        errorf!(h, "worktree removed after a failed verify: {wt:?}");
    }
    if !on_branch(&h, &branch, "work.txt") {
        errorf!(h, "task branch {branch} lost the work");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Running verify command: echo verify-broke; exit 3",
            "Verify command output (tail):",
            "verify-broke",
            &format!("Full verify output: {}", verify_log(&h, 1)),
            "Verify command exited with code 3",
            "Error: on_complete failed:",
        ],
    );
}

#[test]
fn TestMERGE_Pipeline_RunsStagesAndKeepsHistoryLinear() {
    let h = H::new();
    let mark = format!("{}/verify-saw", h.root);
    let cmd = format!("git status --porcelain > '{mark}'; git log -1 --format=%s >> '{mark}'");
    start(&h, &yaml(&h, "merge", &verify_key(&cmd), ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    h.assert_merged(1);
    want_linear(&h, "main");
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "work.txt did not land on main");
    }
    let saw = read(&mark);
    want_contains(&h, "verify output", &saw, "feat: do thing");
    if saw.contains("work.txt") {
        errorf!(h, "verify ran before the worktree commit: {saw:?}");
    }
    let log = logs(&h, 1);
    want_in_order(
        &h,
        "log",
        &log,
        &[
            "Committing changes in worktree before merge...",
            "Running verify command:",
            "Verify command passed",
            "Checking target checkout is clean and on main...",
            "Merge successful",
        ],
    );
    if log.contains("Merge blocked") {
        errorf!(h, "a ready target should not block:\n{log}");
    }
}

#[test]
fn TestMERGE_BaseBranch_NonMainIsTarget() {
    let h = H::new();
    h.must_git(&["checkout", "-q", "-b", "develop"]);
    let config = yaml(&h, "merge", "", "").replace("base_branch: main", "base_branch: develop");
    start(&h, &config);
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    if !on_branch(&h, "develop", "work.txt") {
        errorf!(h, "work.txt did not land on develop");
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved although develop is the base branch");
    }
}

#[test]
fn TestMERGE_TaskTargetBranch_OverridesBase() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    h.must_git(&["checkout", "-q", "-b", "release"]);
    work(&h);
    let main_before = rev(&h, "main");
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "release", "do thing",
    ]);
    h.wait_status(1, "completed");
    if !on_branch(&h, "release", "work.txt") {
        errorf!(h, "work.txt did not land on the task's target branch");
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved although the task targets release");
    }
}

#[test]
fn TestMERGE_ConcurrentMerges_AllLandLinear() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    h.hook(
        "implementing",
        "echo work > \"work-$SAKUSEN_TASK_ID.txt\"\n",
    );
    for n in 1..=3 {
        h.must_sakusen(&["create", "--title", &format!("job {n}"), "job"]);
    }
    for n in 1..=3 {
        h.wait_status(n, "completed");
        let file = format!("work-{n}.txt");
        if !on_branch(&h, "main", &file) {
            errorf!(h, "{file} did not land on main");
        }
    }
    want_linear(&h, "main");
}

/// Each verify run waits to see the other's marker, so serialized runs would
/// hit the verify timeout.
#[test]
fn TestMERGE_VerifyRuns_OverlapAcrossTasks() {
    let h = H::new();
    let dir = format!("{}/rendezvous", h.root);
    let cmd = format!(
        "mkdir -p '{dir}'; touch \"{dir}/$(basename \"$PWD\")\"; until [ \"$(ls '{dir}' | wc -l)\" -ge 2 ]; do sleep 0.05; done"
    );
    let git = format!("{}  verify_timeout: 30s\n", verify_key(&cmd));
    start(&h, &yaml(&h, "merge", &git, ""));
    h.hook(
        "implementing",
        "echo work > \"work-$SAKUSEN_TASK_ID.txt\"\n",
    );
    for n in 1..=2 {
        h.must_sakusen(&["create", "--title", &format!("job {n}"), "job"]);
    }
    for n in 1..=2 {
        h.wait_status(n, "completed");
    }
}

#[test]
fn TestMERGE_RebaseRetry_LandsAfterBaseAdvances() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    let p = h.project_dir.clone();
    h.hook(
        "implementing",
        &format!("echo work > work.txt\ngit -C '{p}' commit -q --allow-empty -m 'main moved'\n"),
    );
    create(&h);
    h.wait_status(1, "completed");
    want_linear(&h, "main");
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "work.txt did not land after the rebase");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Merge attempt 1/3 failed (counted): git merge --ff-only failed:",
            "Rebasing branch onto main...",
            "Merge attempt 2/3...",
            "Merge successful",
        ],
    );
}

/// An untracked `work.txt` in the main checkout is ignored by the readiness
/// check but makes every fast-forward fail while main stays an ancestor of the
/// task branch, so each failure counts.
#[test]
fn TestMERGE_RebaseRetry_GivesUpAfterThreeAttempts() {
    let h = H::new();
    let runs = format!("{}/verify-runs", h.root);
    let git = verify_key(&format!("echo run >> '{runs}'"));
    start(
        &h,
        &yaml(&h, "merge", &git, "merge:\n  ignore_paths: [work.txt]\n"),
    );
    work(&h);
    h.write_file("work.txt", "mine\n");
    let main_before = rev(&h, "main");
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(
        &h,
        "error",
        &err,
        "merge failed after 3 attempts: git merge --ff-only failed:",
    );
    let log = logs(&h, 1);
    want_in_order(
        &h,
        "log",
        &log,
        &[
            "Merge attempt 1/3 failed (counted):",
            "Rebasing branch onto main...",
            "Merge attempt 2/3...",
            "Merge attempt 2/3 failed (counted):",
            "Rebasing branch onto main...",
            "Merge attempt 3/3...",
            "Merge attempt 3/3 failed (counted):",
        ],
    );
    let rebases = log.matches("Rebasing branch onto main...").count();
    if rebases != 2 {
        errorf!(
            h,
            "{rebases} rebases, want 2 (none after the last attempt):\n{log}"
        );
    }
    if log.contains("not counted") {
        errorf!(
            h,
            "a failure with main still an ancestor was not counted:\n{log}"
        );
    }
    let verify_runs = read(&runs).lines().count();
    if verify_runs != 1 {
        errorf!(
            h,
            "verify ran {verify_runs} times, want 1 (the rebases left the tip unchanged)"
        );
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved despite the failed merge");
    }
    if read(&format!("{}/work.txt", h.project_dir)) != "mine\n" {
        errorf!(h, "the user's untracked work.txt was changed");
    }
}

/// The first two post-rebase verify runs advance main again.
#[test]
fn TestMERGE_RebaseRounds_BaseMovingAfterRebaseIsNotCounted() {
    let h = H::new();
    let p = h.project_dir.clone();
    let runs = format!("{}/verify-runs", h.root);
    let cmd = format!(
        "echo run >> '{runs}'; n=$(wc -l < '{runs}'); if [ $n -ge 2 ] && [ $n -le 3 ]; then git -C '{p}' commit -q --allow-empty -m moved; fi"
    );
    start(&h, &yaml(&h, "merge", &verify_key(&cmd), ""));
    h.hook(
        "implementing",
        &format!("echo work > work.txt\ngit -C '{p}' commit -q --allow-empty -m 'main moved'\n"),
    );
    create(&h);
    h.wait_status(1, "completed");
    want_linear(&h, "main");
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "work.txt did not land");
    }
    let log = logs(&h, 1);
    want_in_order(
        &h,
        "log",
        &log,
        &[
            "Merge attempt 1/3 failed (counted):",
            "Rebasing branch onto main...",
            "Merge attempt 2/3...",
            "Merge attempt 2/3 not counted: main moved during rebase; retrying without consuming an attempt (round 1/10)",
            "Rebasing branch onto main...",
            "Merge attempt 2/3...",
            "Merge attempt 2/3 not counted: main moved during rebase; retrying without consuming an attempt (round 2/10)",
            "Rebasing branch onto main...",
            "Merge attempt 2/3...",
            "Merge successful",
        ],
    );
    if log.contains("Merge attempt 3/3") {
        errorf!(h, "an uncounted round consumed an attempt:\n{log}");
    }
    let verify_runs = read(&runs).lines().count();
    if verify_runs != 4 {
        errorf!(
            h,
            "verify ran {verify_runs} times, want once per rebased tip (4)"
        );
    }
}

/// Every verify run advances main, so every fast-forward after a rebase loses
/// the race.
#[test]
fn TestMERGE_RebaseRounds_GivesUpWhenBaseKeepsMoving() {
    let h = H::new();
    let p = h.project_dir.clone();
    let runs = format!("{}/verify-runs", h.root);
    let cmd = format!("echo run >> '{runs}'; git -C '{p}' commit -q --allow-empty -m moved");
    start(&h, &yaml(&h, "merge", &verify_key(&cmd), ""));
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(
        &h,
        "error",
        &err,
        "merge failed: base branch kept moving: main advanced after each of 10 successful rebases; last error: git merge --ff-only failed:",
    );
    let log = logs(&h, 1);
    want_in_order(
        &h,
        "log",
        &log,
        &[
            "Merge attempt 1/3 failed (counted):",
            "Merge attempt 2/3 not counted: main moved during rebase; retrying without consuming an attempt (round 1/10)",
            "Merge attempt 2/3 not counted: main moved during rebase; retrying without consuming an attempt (round 10/10)",
        ],
    );
    if log.contains("round 11/10") || log.contains("Merge attempt 3/3") {
        errorf!(h, "the merge went past the round limit:\n{log}");
    }
    let rebases = log.matches("Rebasing branch onto main...").count();
    if rebases != 11 {
        errorf!(h, "{rebases} rebases, want 11 (one counted, ten uncounted)");
    }
    let verify_runs = read(&runs).lines().count();
    if verify_runs != 12 {
        errorf!(
            h,
            "verify ran {verify_runs} times, want once per rebased tip (12)"
        );
    }
    if on_branch(&h, "main", "work.txt") {
        errorf!(h, "the task reached main despite the failed merge");
    }
}

#[test]
fn TestMERGE_RebaseFailure_EndsMergeImmediately() {
    let h = H::new();
    let p = h.project_dir.clone();
    start(&h, &yaml(&h, "merge", "", ""));
    h.hook(
        "implementing",
        &format!(
            "echo work > work.txt\nmkdir -p '{p}/.git/hooks'\nprintf '#!/bin/sh\\nexit 1\\n' > '{p}/.git/hooks/pre-rebase'\nchmod +x '{p}/.git/hooks/pre-rebase'\ngit -C '{p}' commit -q --allow-empty -m 'main moved'\n"
        ),
    );
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "rebase failed with no conflicted files:");
    let log = logs(&h, 1);
    if log.contains("Merge attempt 2/3") {
        errorf!(h, "a failed rebase must not use another attempt:\n{log}");
    }
}

#[test]
fn TestMERGE_DirtyTarget_BlocksThenLandsWhenClean() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    h.write_file("scratch.txt", "mine\n");
    create(&h);
    let reason = "target checkout has uncommitted changes: ?? scratch.txt";
    wait_blocked(&h, 1, reason);
    if h.must_git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim() != "main" {
        errorf!(h, "the wait switched the target checkout's branch");
    }
    if read(&format!("{}/scratch.txt", h.project_dir)) != "mine\n" {
        errorf!(h, "the wait changed the user's file");
    }
    if let Err(e) = std::fs::remove_file(format!("{}/scratch.txt", h.project_dir)) {
        fatalf!(h, "remove scratch.txt: {e}");
    }
    h.wait_status(1, "completed");
    if !error_message(&h, 1).is_empty() {
        errorf!(h, "error message not cleared: {:?}", error_message(&h, 1));
    }
    want_contains(&h, "log", &logs(&h, 1), &format!("Merge blocked: {reason}"));
    h.assert_merged(1);
}

#[test]
fn TestMERGE_BlockedReason_ListsEntriesWithStatusCodes() {
    let h = H::new();
    h.write_file("tracked.txt", "v1\n");
    h.must_git(&["add", "tracked.txt"]);
    h.must_git(&["commit", "-q", "-m", "tracked"]);
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    h.write_file("tracked.txt", "v2\n");
    h.write_file("staged.txt", "s\n");
    h.must_git(&["add", "staged.txt"]);
    h.write_file("scratch.txt", "u\n");
    create(&h);
    h.wait_status(1, "merge-blocked");
    let reason = error_message(&h, 1);
    want_contains(
        &h,
        "reason",
        &reason,
        "target checkout has uncommitted changes: ",
    );
    for entry in ["?? scratch.txt", "M tracked.txt", "A staged.txt"] {
        want_contains(&h, "reason", &reason, entry);
    }
}

#[test]
fn TestMERGE_BlockedReason_TruncatesAfterTenEntries() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    for n in 0..13 {
        h.write_file(&format!("f{n:02}.txt"), "x\n");
    }
    create(&h);
    h.wait_status(1, "merge-blocked");
    let reason = error_message(&h, 1);
    if !reason.ends_with(", and 3 more") {
        errorf!(h, "reason {reason:?} lacks the truncation suffix");
    }
    let shown = reason.matches("?? ").count();
    if shown != 10 {
        errorf!(h, "{shown} entries shown in {reason:?}, want 10");
    }
}

#[test]
fn TestMERGE_BlockedReason_WrongBranch() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    h.must_git(&["checkout", "-q", "-b", "other"]);
    create(&h);
    wait_blocked(&h, 1, "main checkout is on branch other instead of main");
    if h.must_git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim() != "other" {
        errorf!(h, "the wait switched the checkout's branch");
    }
}

#[test]
fn TestMERGE_BlockedReason_DetachedHead() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    h.must_git(&["checkout", "-q", "--detach"]);
    create(&h);
    wait_blocked(&h, 1, "main checkout is on a detached HEAD instead of main");
}

#[test]
fn TestMERGE_BlockedReason_UpdatesWithoutNewNotification() {
    let h = H::new();
    let top = "notifications:\n  enabled: true\n  on_merge_blocked: true\n";
    start(&h, &yaml(&h, "merge", "", top));
    work(&h);
    h.write_file("scratch.txt", "x\n");
    create(&h);
    wait_blocked(&h, 1, "?? scratch.txt");
    h.write_file("second.txt", "x\n");
    h.eventually(Duration::from_secs(30), "the reason to change", || {
        error_message(&h, 1).contains("second.txt")
    });
    if str_field(&h.task(1), "status") != "merge-blocked" {
        errorf!(
            h,
            "a re-check with no clean-target timeout ended the wait: {}",
            h.task(1)
        );
    }
    let blocked = h
        .notifications()
        .iter()
        .filter(|n| n.contains("Merge Blocked"))
        .count();
    if blocked != 1 {
        errorf!(
            h,
            "{blocked} merge-blocked notifications, want 1: {:?}",
            h.notifications()
        );
    }
    want_contains(&h, "log", &logs(&h, 1), "second.txt");
}

#[test]
fn TestMERGE_CleanTargetTimeout_FailsAndKeepsEdits() {
    let h = H::new();
    let top = "merge:\n  clean_target_timeout: 1s\n";
    start(&h, &yaml(&h, "merge", "", top));
    work(&h);
    h.write_file("scratch.txt", "mine\n");
    create(&h);
    let err = want_merge_failed(&h, 1);
    let want = "waiting for target branch: target checkout still dirty after 1s: target checkout has uncommitted changes: ?? scratch.txt";
    want_contains(&h, "error", &err, want);
    if read(&format!("{}/scratch.txt", h.project_dir)) != "mine\n" {
        errorf!(h, "the timeout changed the user's file");
    }
    if !path_exists(&str_field(&h.task(1), "worktree_path")) {
        errorf!(h, "the worktree was removed after the timeout");
    }
}

#[test]
fn TestMERGE_IgnorePaths_DoNotBlock() {
    let h = H::new();
    let top = "merge:\n  ignore_paths:\n    - \"*.log\"\n";
    start(&h, &yaml(&h, "merge", "", top));
    work(&h);
    h.write_file("noise.log", "keep\n");
    create(&h);
    h.wait_status(1, "completed");
    if logs(&h, 1).contains("Merge blocked") {
        errorf!(h, "an ignored path blocked the merge");
    }
    if read(&format!("{}/noise.log", h.project_dir)) != "keep\n" {
        errorf!(h, "the ignored file was changed");
    }
    h.assert_merged(1);
}

#[test]
fn TestMERGE_BlockedNotification_ListsEntries() {
    let h = H::new();
    let top = "notifications:\n  enabled: true\n  on_merge_blocked: true\n";
    start(&h, &yaml(&h, "merge", "", top));
    work(&h);
    for n in 0..5 {
        h.write_file(&format!("f{n}.txt"), "x\n");
    }
    create(&h);
    h.wait_status(1, "merge-blocked");
    h.eventually(
        Duration::from_secs(15),
        "a merge-blocked notification",
        || {
            h.notifications()
                .iter()
                .any(|n| n.contains("Merge Blocked"))
        },
    );
    let all = h.notifications().join("\n");
    for want in [
        "#1: do thing",
        "Target checkout has uncommitted changes:",
        "…and 2 more",
    ] {
        want_contains(&h, "notification", &all, want);
    }
}

#[test]
fn TestMERGE_BlockedNotification_OffByDefault() {
    let h = H::new();
    let top = "notifications:\n  enabled: true\n";
    start(&h, &yaml(&h, "merge", "", top));
    work(&h);
    h.write_file("scratch.txt", "x\n");
    create(&h);
    h.wait_status(1, "merge-blocked");
    h.consistently(
        Duration::from_secs(1),
        "no merge-blocked notification",
        || {
            !h.notifications()
                .iter()
                .any(|n| n.contains("Merge Blocked"))
        },
    );
}

#[test]
fn TestMERGE_BlockedNotification_NamesWrongBranch() {
    let h = H::new();
    let top = "notifications:\n  enabled: true\n  on_merge_blocked: true\n";
    start(&h, &yaml(&h, "merge", "", top));
    work(&h);
    h.must_git(&["checkout", "-q", "-b", "wrong-branch"]);
    create(&h);
    h.wait_status(1, "merge-blocked");
    h.eventually(
        Duration::from_secs(15),
        "a merge-blocked notification",
        || {
            h.notifications()
                .iter()
                .any(|n| n.contains("Merge Blocked"))
        },
    );
    let all = h.notifications().join("\n");
    if all.contains("uncommitted changes") || !all.contains("wrong-branch") {
        errorf!(h, "notification does not name the wrong branch: {all}");
    }
}

#[test]
fn TestMERGE_TaskWorktreeTarget_FastForwardsThere() {
    let h = H::new();
    ignore_output_log(&h);
    start(&h, &yaml_with(&h, "merge", "", "", OWNER_CHILD));
    let (branch, wt) = completed_owner(&h);
    let main_before = rev(&h, "main");
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    if !path_exists(&format!("{wt}/child.txt")) {
        errorf!(h, "child.txt did not land in the owner's worktree");
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "the child's merge moved main");
    }
    let head = h.must_git_in(&wt, &["rev-parse", "HEAD"]);
    let commits = h.task(2)["commits"].to_string();
    if !commits.contains(head.trim()) {
        errorf!(h, "commits {commits} lack the target's new head {head}");
    }
    if str_field(&h.task(1), "status") != "completed" {
        errorf!(h, "owner status changed to {:?}", h.task(1)["status"]);
    }
}

#[test]
fn TestMERGE_TaskWorktreeTarget_DirtyBlocks() {
    let h = H::new();
    ignore_output_log(&h);
    start(&h, &yaml_with(&h, "merge", "", "", OWNER_CHILD));
    let (branch, wt) = completed_owner(&h);
    h.write_file(&format!("{wt}/scratch.txt"), "mine\n");
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    wait_blocked(
        &h,
        2,
        "target worktree of task #1 has uncommitted changes: ?? scratch.txt",
    );
}

#[test]
fn TestMERGE_TaskWorktreeTarget_BusyOwnerWaits() {
    let h = H::new();
    ignore_output_log(&h);
    start(&h, &yaml_with(&h, "merge", "", "", OWNER_CHILD));
    let release = format!("{}/release", h.root);
    h.hook(
        "own-step",
        &format!("echo own > own.txt\nfor _ in $(seq 1 800); do [ -f '{release}' ] && exit 0; sleep 0.05; done\n"),
    );
    h.hook("child-step", "echo child > child.txt\n");
    h.must_sakusen(&["create", "--title", "owner", "-w", "owner", "own"]);
    h.wait_status(1, "running");
    let branch = wait_branch(&h, 1);
    create_child(&h, &branch);
    wait_blocked(
        &h,
        2,
        &format!("{branch} is checked out in the worktree of task #1, which is running"),
    );
    h.write_file(&release, "");
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");
    let wt = str_field(&h.task(1), "worktree_path");
    if !path_exists(&format!("{wt}/child.txt")) {
        errorf!(h, "child.txt did not land once the owner was idle");
    }
}

#[test]
fn TestMERGE_UncheckedTarget_FastForwardsRef() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    h.must_git(&["branch", "feature"]);
    let main_before = rev(&h, "main");
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "feature", "do thing",
    ]);
    h.wait_status(1, "completed");
    if !on_branch(&h, "feature", "work.txt") {
        errorf!(h, "work.txt did not land on feature");
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved although the task targets feature");
    }
    if h.must_git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim() != "main" {
        errorf!(h, "the merge switched the main checkout's branch");
    }
    let log = logs(&h, 1);
    if log.contains("Merge blocked") {
        errorf!(h, "the merge was blocked:\n{log}");
    }
}

/// A plain git worktree outside the project with `feature` checked out.
fn plain_worktree(h: &H) -> String {
    let plain = format!("{}/plain", h.root);
    h.must_git(&["branch", "feature"]);
    h.must_git(&["worktree", "add", "-q", &plain, "feature"]);
    plain
}

#[test]
fn TestMERGE_PlainWorktreeTarget_FastForwardsThere() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    let plain = plain_worktree(&h);
    let main_before = rev(&h, "main");
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "feature", "do thing",
    ]);
    h.wait_status(1, "completed");
    if read(&format!("{plain}/work.txt")) != "work\n" {
        errorf!(h, "work.txt did not land in the plain worktree's working tree");
    }
    if h.must_git_in(&plain, &["rev-parse", "HEAD"]).trim() != rev(&h, "feature") {
        errorf!(h, "the plain worktree's HEAD is not feature");
    }
    let status = h.must_git_in(&plain, &["status", "--porcelain"]);
    if !status.is_empty() {
        errorf!(h, "the plain worktree is not clean after the merge:\n{status}");
    }
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved although the task targets feature");
    }
}

#[test]
fn TestMERGE_PlainWorktreeTarget_DirtyBlocksThenLands() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    let plain = plain_worktree(&h);
    h.write_file(&format!("{plain}/scratch.txt"), "mine\n");
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "feature", "do thing",
    ]);
    wait_blocked(&h, 1, "has uncommitted changes: ?? scratch.txt");
    let reason = error_message(&h, 1);
    let canonical = std::fs::canonicalize(&plain)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| plain.clone());
    if !reason.contains(&format!("worktree {canonical} ")) && !reason.contains(&format!("worktree {plain} ")) {
        errorf!(h, "blocked reason {reason:?} does not name the worktree {plain}");
    }
    if let Err(e) = std::fs::remove_file(format!("{plain}/scratch.txt")) {
        fatalf!(h, "remove scratch.txt: {e}");
    }
    h.wait_status(1, "completed");
    if read(&format!("{plain}/work.txt")) != "work\n" {
        errorf!(h, "work.txt did not land in the plain worktree's working tree");
    }
}

#[test]
fn TestMERGE_PlainWorktreeTarget_CleanTargetTimeoutAndNotification() {
    let h = H::new();
    let top = "merge:\n  clean_target_timeout: 1s\nnotifications:\n  enabled: true\n  on_merge_blocked: true\n";
    start(&h, &yaml(&h, "merge", "", top));
    work(&h);
    let plain = plain_worktree(&h);
    h.write_file(&format!("{plain}/scratch.txt"), "mine\n");
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "feature", "do thing",
    ]);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "target checkout still dirty after 1s: worktree ");
    want_contains(&h, "error", &err, "plain has uncommitted changes: ?? scratch.txt");
    if !h.notifications().iter().any(|n| n.contains("Merge Blocked") && n.contains("scratch.txt")) {
        errorf!(h, "no merge-blocked notification for the plain worktree: {:?}", h.notifications());
    }
    if read(&format!("{plain}/scratch.txt")) != "mine\n" {
        errorf!(h, "the timeout changed the user's file");
    }
}

#[test]
fn TestMERGE_UncheckedTarget_BaseBranchStaysBlocked() {
    let h = H::new();
    h.must_git(&["branch", "develop"]);
    h.must_git(&["checkout", "-q", "-b", "other"]);
    let config = yaml(&h, "merge", "", "").replace("base_branch: main", "base_branch: develop");
    start(&h, &config);
    work(&h);
    let develop_before = rev(&h, "develop");
    create(&h);
    wait_blocked(&h, 1, "main checkout is on branch other instead of develop");
    if rev(&h, "develop") != develop_before {
        errorf!(h, "the base branch moved although no checkout holds it");
    }
    h.must_sakusen(&[
        "create", "--title", "on main", "--target", "main", "on main",
    ]);
    h.wait_status(2, "completed");
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "work.txt did not land on main, a non-base branch checked out nowhere");
    }
    if h.must_git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim() != "other" {
        errorf!(h, "the merge switched the main checkout's branch");
    }
}

#[test]
fn TestMERGE_UncheckedTarget_VerifyNoteNamesLandedCommit() {
    let h = H::new();
    let git = format!("{}  verify_on_failure: ignore\n", verify_key("exit 1"));
    start(&h, &yaml(&h, "merge", &git, ""));
    work(&h);
    h.must_git(&["branch", "feature"]);
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "feature", "do thing",
    ]);
    h.wait_status(1, "completed");
    let feature = rev(&h, "feature");
    want_contains(
        &h,
        "verify_note",
        &str_field(&h.task(1), "verify_note"),
        &format!("on merged commit {}; merged anyway", &feature[..12]),
    );
}

#[test]
fn TestMERGE_FanoutMergeParent_LandsOnParentBranch() {
    let h = H::new();
    ignore_output_log(&h);
    let workflows = "  - name: parent\n    steps:\n      - name: inventory\n        prompt: \"Publish\"\n      - name: units\n        fanout:\n          from: inventory\n          workflow: child\n          merge: parent\n      - name: after\n        prompt: \"After\"\n  - name: child\n    steps:\n      - name: child-work\n        prompt: \"Do {{task.input}}\"\n";
    start(&h, &yaml_with(&h, "merge", "", "", workflows));
    let setup_commits = count(&h, &["rev-list", "--count", "main"]);
    let main_count = format!("{}/after-main-count", h.root);
    let files = format!("{}/after-files", h.root);
    let p = h.project_dir.clone();
    h.hook(
        "inventory",
        &format!(
            "f=\"$(mktemp)\"\ncat > \"$f\" <<'JSON'\n{TWO_ITEMS}\nJSON\ncd \"$SAKUSEN_PROJECT_PATH\"\n\"$CONF_BIN\" publish-items --file \"$f\" >/dev/null\n"
        ),
    );
    h.hook("child-work", "echo c > \"child-$SAKUSEN_TASK_ID.txt\"\n");
    h.hook(
        "after",
        &format!("ls > '{files}'\ngit -C '{p}' rev-list --count main > '{main_count}'\necho p > parent-after.txt\n"),
    );
    h.must_sakusen(&["create", "--title", "parent", "-w", "parent", "parent"]);
    h.wait_status(1, "awaiting-children");
    let parent_branch = str_field(&h.task(1), "branch");
    for id in [2, 3] {
        let target = str_field(&h.task(id), "target_branch");
        if target != parent_branch {
            errorf!(h, "child #{id} targets {target:?}, want {parent_branch:?}");
        }
    }
    for id in [2, 3, 1] {
        h.wait_status(id, "completed");
    }
    let seen = read(&files);
    for f in ["child-2.txt", "child-3.txt"] {
        want_contains(&h, "parent worktree after fanout", &seen, f);
    }
    let main_at_resume = read(&main_count);
    if main_at_resume.trim() != setup_commits {
        errorf!(
            h,
            "main had {main_at_resume:?} commits at resume, want {setup_commits}"
        );
    }
    for f in ["child-2.txt", "child-3.txt", "parent-after.txt"] {
        if !on_branch(&h, "main", f) {
            errorf!(h, "{f} missing from main after the parent's merge");
        }
    }
    want_linear(&h, "main");
}

#[test]
fn TestMERGE_FanoutMergeParent_RejectsNoWorktreeParent() {
    let h = H::new();
    let workflows = "  - name: parent\n    steps:\n      - name: inventory\n        prompt: \"Publish\"\n      - name: units\n        fanout:\n          from: inventory\n          workflow: child\n          merge: parent\n  - name: child\n    steps:\n      - name: child-work\n        prompt: \"Do\"\n";
    start(&h, &yaml_with(&h, "merge", "", "", workflows));
    h.hook(
        "inventory",
        &format!(
            "f=\"$(mktemp)\"\ncat > \"$f\" <<'JSON'\n{TWO_ITEMS}\nJSON\n\"$CONF_BIN\" publish-items --file \"$f\" >/dev/null\n"
        ),
    );
    h.must_sakusen(&[
        "create",
        "--title",
        "parent",
        "-w",
        "parent",
        "--no-worktree",
        "parent",
    ]);
    h.wait_status(1, "failed");
    let err = error_message(&h, 1);
    want_contains(
        &h,
        "error",
        &err,
        "merge: parent: parent task #1 does not run in a worktree, so it has no branch to merge into",
    );
}

#[test]
fn TestMERGE_MergeIntoParentPath_Removed() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    let tools = h.mcp().must_list_tools();
    if tools.iter().any(|t| t == "create_tasks_and_wait") {
        errorf!(
            h,
            "create_tasks_and_wait still offers merge_into_parent: {tools:?}"
        );
    }
}

#[test]
fn TestMERGE_Verify_RunsInWorktreeWithPlainEnv() {
    let h = H::new();
    let out = format!("{}/verify-env", h.root);
    let cmd = format!("pwd > '{out}.cwd'; env > '{out}.env'; cat > '{out}.stdin'");
    start(&h, &yaml(&h, "merge", &verify_key(&cmd), ""));
    h.hook("implementing", "echo work > work.txt\nmkdir -p sub\n");
    create(&h);
    h.wait_status(1, "completed");
    let cwd = read(&format!("{out}.cwd"));
    if !cwd.contains("/.sakusen/worktrees/") {
        errorf!(h, "verify ran in {cwd:?}, want the task worktree root");
    }
    let env = read(&format!("{out}.env"));
    let leaked: Vec<&str> = env.lines().filter(|l| l.starts_with("SAKUSEN_")).collect();
    if !leaked.is_empty() {
        errorf!(h, "verify got Sakusen variables: {leaked:?}");
    }
    want_contains(&h, "verify env", &env, "CONF_LOG=");
    if !read(&format!("{out}.stdin")).is_empty() {
        errorf!(h, "verify stdin was not empty");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &["Running verify command: pwd", "Verify command passed"],
    );
}

#[test]
fn TestMERGE_Verify_CapturesStdoutAndStderrTogether() {
    let h = H::new();
    start(
        &h,
        &yaml(
            &h,
            "merge",
            &verify_key("echo to-out; echo to-err >&2; exit 1"),
            "",
        ),
    );
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "to-out");
    want_contains(&h, "error", &err, "to-err");
}

#[test]
fn TestMERGE_Verify_OnlyAppliesToMerge() {
    let h = H::new();
    start(&h, &yaml(&h, "commit", &verify_key("exit 1"), ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    if logs(&h, 1).contains("Running verify command") {
        errorf!(h, "verify ran for the commit action");
    }
}

/// A background child keeps the output pipe open; only a group kill ends it.
#[test]
fn TestMERGE_Verify_TimeoutKillsProcessGroup() {
    let h = H::new();
    let git = format!(
        "{}  verify_timeout: 1s\n",
        verify_key("echo started; sleep 40 & sleep 40")
    );
    start(&h, &yaml(&h, "merge", &git, ""));
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(
        &h,
        "error",
        &err,
        "verify command failed: `echo started; sleep 40 & sleep 40` timed out after 1s",
    );
    want_contains(&h, "error", &err, "started");
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved after the verify timeout");
    }
}

#[test]
fn TestMERGE_VerifyFailure_ErrorTailCapped() {
    let h = H::new();
    let cmd = "seq 1 2000 | sed 's/^/line-/'; exit 1";
    start(&h, &yaml(&h, "merge", &verify_key(cmd), ""));
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "... (truncated)");
    want_contains(&h, "error", &err, "line-2000");
    if err.contains("line-1\n") {
        errorf!(h, "the error kept the head of the output");
    }
    let tail = err.split_once("(truncated)").map_or("", |(_, t)| t);
    if tail.len() > 2048 {
        errorf!(h, "error tail is {} bytes, want at most 2 KiB", tail.len());
    }
}

#[test]
fn TestMERGE_Verify_FailureAfterRebaseStopsMerge() {
    let h = H::new();
    let p = h.project_dir.clone();
    let runs = format!("{}/verify-runs", h.root);
    let cmd = format!(
        "echo run >> '{runs}'; [ \"$(wc -l < '{runs}')\" -eq 1 ] || exit 9; git -C '{p}' commit -q --allow-empty -m moved"
    );
    start(&h, &yaml(&h, "merge", &verify_key(&cmd), ""));
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "exited with code 9");
    if read(&runs).lines().count() != 2 {
        errorf!(
            h,
            "verify ran {} times, want 2",
            read(&runs).lines().count()
        );
    }
    if on_branch(&h, "main", "work.txt") {
        errorf!(h, "main took the unverified tip");
    }
}

#[test]
fn TestMERGE_VerifyParentMerges_FalseSkipsVerify() {
    let h = H::new();
    ignore_output_log(&h);
    let runs = format!("{}/verify-runs", h.root);
    let git = format!(
        "{}  verify_parent_merges: false\n",
        verify_key(&format!("echo run >> '{runs}'"))
    );
    start(&h, &yaml_with(&h, "merge", &git, "", OWNER_CHILD));
    let (branch, _) = completed_owner(&h);
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    if !read(&runs).is_empty() {
        errorf!(h, "verify ran for a merge into a parent's branch");
    }
    want_contains(
        &h,
        "log",
        &logs(&h, 2),
        &format!(
            "Skipping verify command: {branch} is the branch of a parent task (git.verify_parent_merges: false)"
        ),
    );
    // Merges into the base branch stay verified.
    h.must_sakusen(&["create", "--title", "base", "-w", "child", "base"]);
    h.wait_status(3, "completed");
    if read(&runs).lines().count() != 1 {
        errorf!(
            h,
            "verify ran {:?}, want once for the base merge",
            read(&runs)
        );
    }
}

#[test]
fn TestMERGE_VerifyParentMerges_DefaultVerifies() {
    let h = H::new();
    ignore_output_log(&h);
    let runs = format!("{}/verify-runs", h.root);
    let git = verify_key(&format!("echo run >> '{runs}'"));
    start(&h, &yaml_with(&h, "merge", &git, "", OWNER_CHILD));
    let (branch, _) = completed_owner(&h);
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    if read(&runs).lines().count() != 1 {
        errorf!(
            h,
            "verify ran {:?}, want once for the child's merge",
            read(&runs)
        );
    }
}

#[test]
fn TestMERGE_Conflict_ResolverLands() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    let release = format!("{}/release", h.root);
    conflict_setup(&h);
    h.hook(
        "resolve-conflicts",
        &format!(
            "for _ in $(seq 1 800); do [ -f '{release}' ] && break; sleep 0.05; done\n{RESOLVE}"
        ),
    );
    create(&h);
    h.wait_status(1, "resolving-conflicts");
    h.write_file(&release, "");
    h.wait_status(1, "completed");
    if read(&format!("{}/conflict.txt", h.project_dir)) != "resolved\n" {
        errorf!(h, "main does not hold the resolved content");
    }
    want_linear(&h, "main");
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Found 1 conflicted files, invoking resolver...",
            "Conflicts resolved, continuing rebase...",
            "Merge successful",
        ],
    );
}

#[test]
fn TestMERGE_Conflict_ResolverRunsForEachCommit() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    let p = h.project_dir.clone();
    h.hook(
        "implementing",
        &format!(
            "printf 'one\\n' > conflict.txt\ngit add conflict.txt\ngit commit -q -m first\nprintf 'two\\n' > conflict.txt\ngit add conflict.txt\ngit commit -q -m second\nprintf 'main\\n' > '{p}/conflict.txt'\ngit -C '{p}' add conflict.txt\ngit -C '{p}' commit -q -m 'main moved'\n"
        ),
    );
    h.hook(
        "resolve-conflicts",
        "printf \"resolved-$RANDOM\\n\" > conflict.txt\ngit add conflict.txt\n",
    );
    create(&h);
    h.wait_status(1, "completed");
    let resolver_runs = h.stub_calls("merge_conflict").len();
    if resolver_runs != 2 {
        errorf!(
            h,
            "resolver ran {resolver_runs} times, want once per conflicting commit"
        );
    }
    let subjects = h.must_git(&["log", "--format=%s", "-3", "main"]);
    for subject in ["first", "second"] {
        want_contains(&h, "original commit messages", &subjects, subject);
    }
}

#[test]
fn TestMERGE_Conflict_UnresolvedAbortsRebaseAndSparesTarget() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    conflict_setup(&h);
    h.hook("resolve-conflicts", "true\n");
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(
        &h,
        "error",
        &err,
        "resolver left 1 files still conflicted: [conflict.txt]",
    );
    if read(&format!("{}/conflict.txt", h.project_dir)) != "main\n" {
        errorf!(h, "the target checkout changed during a failed resolution");
    }
    let wt = str_field(&h.task(1), "worktree_path");
    if h.git_in(&wt, &["rev-parse", "--verify", "--quiet", "REBASE_HEAD"])
        .code
        == 0
    {
        errorf!(h, "the worktree was left mid-rebase");
    }
    if !h.must_git(&["status", "--porcelain"]).is_empty() {
        errorf!(h, "the target checkout is dirty after the failure");
    }
}

#[test]
fn TestMERGE_Resolver_UsesConfiguredAgentAndEnv() {
    let h = H::new();
    let top = "merge_conflicts:\n  agent: fixer\n";
    let config = yaml(&h, "merge", "", top).replace(
        "poll_interval:",
        &format!(
            "  fixer:\n    mode: headless\n    command: \"{}\"\npoll_interval:",
            h.stub_path
        ),
    );
    start(&h, &config);
    conflict_setup(&h);
    h.hook("resolve-conflicts", RESOLVE);
    create(&h);
    h.wait_status(1, "completed");
    let calls = h.stub_calls("merge_conflict");
    let Some(call) = calls.first() else {
        fatalf!(h, "no merge_conflict stub call");
    };
    if call.step != "resolve-conflicts" {
        errorf!(h, "resolver step {:?}", call.step);
    }
    if !call.cwd.contains("/.sakusen/worktrees/") {
        errorf!(h, "resolver cwd {:?}, want the task worktree", call.cwd);
    }
    for (key, want) in [
        ("SAKUSEN_TASK_ID", "1"),
        ("SAKUSEN_STEP", "resolve-conflicts"),
        ("SAKUSEN_PURPOSE", "merge_conflict"),
        ("SAKUSEN_AGENT", "fixer"),
        ("SAKUSEN_PROJECT_PATH", h.project_dir.as_str()),
    ] {
        let got = call.env.get(key).map(String::as_str).unwrap_or_default();
        if got != want {
            errorf!(h, "{key}={got:?}, want {want:?}");
        }
    }
    if call.env.get("SAKUSEN_WORKTREE").map(String::as_str) != Some(call.cwd.as_str()) {
        errorf!(
            h,
            "SAKUSEN_WORKTREE {:?}, cwd {:?}",
            call.env.get("SAKUSEN_WORKTREE"),
            call.cwd
        );
    }
}

#[test]
fn TestMERGE_Resolver_FallsBackToDefaultAgent() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    conflict_setup(&h);
    h.hook("resolve-conflicts", RESOLVE);
    create(&h);
    h.wait_status(1, "completed");
    let calls = h.stub_calls("merge_conflict");
    let agent = calls
        .first()
        .and_then(|c| c.env.get("SAKUSEN_AGENT").cloned());
    if agent.as_deref() != Some("stub") {
        errorf!(h, "resolver agent {agent:?}, want the default agent");
    }
}

#[test]
fn TestMERGE_Resolver_NonZeroExitFailsMerge() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    conflict_setup(&h);
    h.hook("resolve-conflicts", "exit 4\n");
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "rebase conflict resolution failed:");
    want_contains(&h, "error", &err, "conflict resolution exited with code 4");
}

#[test]
fn TestMERGE_Resolver_TimeoutFailsMerge() {
    let h = H::new();
    let top = "merge_conflicts:\n  timeout: 1s\n";
    start(&h, &yaml(&h, "merge", "", top));
    conflict_setup(&h);
    h.hook("resolve-conflicts", "sleep 40\n");
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(&h, "error", &err, "conflict resolution agent failed:");
}

#[test]
fn TestMERGE_ResolverPrompt_BuiltInListsConflictedFiles() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    conflict_setup(&h);
    h.hook("resolve-conflicts", RESOLVE);
    create(&h);
    h.wait_status(1, "completed");
    want_contains(
        &h,
        "prompt",
        &h.captured_prompt(1, "resolve-conflicts"),
        "- `conflict.txt`",
    );
}

#[test]
fn TestMERGE_ResolverPrompt_CustomReplacesBuiltIn() {
    let h = H::new();
    let top = "merge_conflicts:\n  prompt: \"CUSTOM {{git.base_branch}} {{git.target_branch}} [{{loop.iteration}}] files:{{conflict.files}}\"\n";
    start(&h, &yaml(&h, "merge", "", top));
    conflict_setup(&h);
    h.hook("resolve-conflicts", RESOLVE);
    create(&h);
    h.wait_status(1, "completed");
    let prompt = h.captured_prompt(1, "resolve-conflicts");
    want_contains(
        &h,
        "prompt",
        &prompt,
        "CUSTOM main main [0] files:- `conflict.txt`",
    );
    if prompt.contains("You are resolving merge conflicts") {
        errorf!(
            h,
            "built-in text kept alongside the custom prompt:\n{prompt}"
        );
    }
}

#[test]
fn TestMERGE_ResolverPrompt_NamesRebaseTarget() {
    let h = H::new();
    ignore_output_log(&h);
    start(&h, &yaml_with(&h, "merge", "", "", OWNER_CHILD));
    let (branch, wt) = completed_owner(&h);
    h.hook(
        "child-step",
        &format!(
            "printf 'child\\n' > conflict.txt\nprintf 'owner\\n' > '{wt}/conflict.txt'\ngit -C '{wt}' add conflict.txt\ngit -C '{wt}' commit -q -m 'owner moved'\n"
        ),
    );
    h.hook("resolve-conflicts", RESOLVE);
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    let prompt = h.captured_prompt(2, "resolve-conflicts");
    if !prompt.contains(&format!("`{branch}`")) || prompt.contains("merge commit") {
        errorf!(
            h,
            "prompt does not describe a rebase onto {branch}:\n{prompt}"
        );
    }
}

#[test]
fn TestMERGE_CommitMessage_DerivedFromTitle() {
    let h = H::new();
    start(&h, &yaml(&h, "commit", "", ""));
    h.hook(
        "implementing",
        "echo work > \"work-$SAKUSEN_TASK_ID.txt\"\n",
    );
    let cases = [
        (
            "feat(ui): already conventional",
            "feat(ui): already conventional",
        ),
        ("fix!: breaking", "fix!: breaking"),
        ("Fix the login bug", "fix: the login bug"),
        ("Bugfix crash", "fix: crash"),
        ("repair Stuff", "fix: stuff"),
        ("Refactor Parser", "refactor: parser"),
        ("Rework parser", "refactor: parser"),
        ("Test edge", "test: edge"),
        ("Document Setup", "docs: setup"),
        ("Style buttons", "style: buttons"),
        ("Optimize Loop", "perf: loop"),
        ("Revert change", "revert: change"),
        ("Add widget", "feat: add widget"),
    ];
    // One task at a time: tasks that start together race in `git worktree add`.
    for (n, (title, want)) in cases.iter().enumerate() {
        let id = n as i64 + 1;
        h.must_sakusen(&["create", "--title", title, "body"]);
        h.wait_status(id, "completed");
        let branch = str_field(&h.task(id), "branch");
        let got = count(&h, &["log", "-1", "--format=%s", &branch]);
        if got != *want {
            errorf!(h, "title {title:?}: subject {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestMERGE_CommitMessageCommand_GetsDiffAndEnv() {
    let h = H::new();
    let out = format!("{}/cm", h.root);
    let cmd = format!(
        "cat > '{out}.stdin'; pwd > '{out}.cwd'; env > '{out}.env'; echo; echo '  chore: from command  '; echo ignored"
    );
    let git = format!("  commit_message_command: {}\n", yq(&cmd));
    start(&h, &yaml(&h, "commit", &git, ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    let task = h.task(1);
    let (branch, wt) = (
        str_field(&task, "branch"),
        str_field(&task, "worktree_path"),
    );
    let subject = count(&h, &["log", "-1", "--format=%s", &branch]);
    if subject != "chore: from command" {
        errorf!(h, "subject {subject:?}");
    }
    want_contains(&h, "stdin", &read(&format!("{out}.stdin")), "+work");
    if read(&format!("{out}.cwd")).trim() != wt {
        errorf!(h, "cwd {:?}, want {wt}", read(&format!("{out}.cwd")));
    }
    let env = read(&format!("{out}.env"));
    for want in [
        "SAKUSEN_TASK_ID=1".to_string(),
        "SAKUSEN_TASK_TITLE=do thing".to_string(),
        format!("SAKUSEN_WORKTREE={wt}"),
        format!("SAKUSEN_PROJECT_PATH={}", h.project_dir),
        "SAKUSEN_PURPOSE=commit_message".to_string(),
    ] {
        want_contains(&h, "env", &env, &want);
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Running commit message command:",
            "Commit message: chore: from command",
        ],
    );
}

#[test]
fn TestMERGE_CommitMessageCommand_UsedByMerge() {
    let h = H::new();
    let git = "  commit_message_command: 'echo chore: merged by command'\n";
    start(&h, &yaml(&h, "merge", git, ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    let subject = count(&h, &["log", "-1", "--format=%s", "main"]);
    if subject != "chore: merged by command" {
        errorf!(h, "main subject {subject:?}");
    }
}

#[test]
fn TestMERGE_CommitMessageCommand_SkippedWhenNothingStaged() {
    let h = H::new();
    ignore_output_log(&h);
    let marker = format!("{}/cm-ran", h.root);
    let git = format!(
        "  commit_message_command: {}\n",
        yq(&format!("touch '{marker}'; echo x"))
    );
    start(&h, &yaml(&h, "commit", &git, ""));
    h.hook(
        "implementing",
        "echo work > work.txt\ngit add work.txt\ngit commit -q -m 'agent commit'\n",
    );
    create(&h);
    h.wait_status(1, "completed");
    if path_exists(&marker) {
        errorf!(h, "the command ran with nothing staged");
    }
}

#[test]
fn TestMERGE_CommitMessageCommand_DiffCapped() {
    let h = H::new();
    let out = format!("{}/cm-stdin", h.root);
    let git = format!(
        "  commit_message_command: {}\n",
        yq(&format!("cat > '{out}'; echo chore: big"))
    );
    start(&h, &yaml(&h, "commit", &git, ""));
    h.hook(
        "implementing",
        "seq 1 60000 | sed 's/^/payload-/' > big.txt\n",
    );
    create(&h);
    h.wait_status(1, "completed");
    let diff = read(&out);
    want_contains(&h, "diff", &diff, "[diff truncated: first ");
    if diff.len() > 128 * 1024 + 200 {
        errorf!(h, "diff is {} bytes, want about 128 KiB", diff.len());
    }
}

#[test]
fn TestMERGE_CommitMessageCommand_FailuresUseTitle() {
    subtests::<(&str, &str, &str), _>(
        &[
            (
                "echo chore: ignored; echo oops >&2; exit 2",
                "2m",
                "Commit message command exited with code 2; using title-derived message",
            ),
            (
                "true",
                "2m",
                "Commit message command printed nothing; using title-derived message",
            ),
            (
                "sleep 40",
                "1s",
                "Commit message command timed out after 1s; using title-derived message",
            ),
        ],
        |case| {
            let h = H::new();
            let (cmd, timeout, want_log) = *case;
            let git = format!(
                "  commit_message_command: {}\n  commit_message_timeout: {timeout}\n",
                yq(cmd)
            );
            start(&h, &yaml(&h, "commit", &git, ""));
            work(&h);
            create(&h);
            h.wait_status(1, "completed");
            let branch = str_field(&h.task(1), "branch");
            let subject = count(&h, &["log", "-1", "--format=%s", &branch]);
            if subject != "feat: do thing" {
                errorf!(h, "subject {subject:?}, want the title-derived message");
            }
            let log = logs(&h, 1);
            want_contains(&h, "log", &log, want_log);
            if cmd.contains("oops") {
                want_in_order(
                    &h,
                    "log",
                    &log,
                    &["Commit message command stderr (tail):", "oops"],
                );
            }
        },
    );
}

#[test]
fn TestMERGE_Commits_RecordTargetHeadAfterMerge() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    let commits = h.task(1)["commits"].clone();
    let want = rev(&h, "main");
    if commits.as_array().map(Vec::len) != Some(1) || !commits.to_string().contains(&want) {
        errorf!(h, "commits {commits}, want exactly main's head {want}");
    }
}

#[test]
fn TestMERGE_Cleanup_RemovesWorktreeAndBranch() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    let worktrees_root = format!("{}/.sakusen/worktrees", h.project_dir);
    create(&h);
    let branch = wait_branch(&h, 1);
    h.wait_status(1, "completed");
    let task = h.task(1);
    if !str_field(&task, "worktree_path").is_empty() {
        errorf!(h, "worktree_path kept: {:?}", task["worktree_path"]);
    }
    if h.git(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("refs/heads/{branch}"),
    ])
    .code
        == 0
    {
        errorf!(h, "branch {branch} survived cleanup");
    }
    let leftovers = std::fs::read_dir(&worktrees_root).map_or(0, |d| d.count());
    if leftovers != 0 {
        errorf!(h, "{leftovers} entries left in {worktrees_root}");
    }
    let listed = h.must_git(&["worktree", "list", "--porcelain"]);
    if listed.contains(".sakusen/worktrees") {
        errorf!(h, "stale worktree reference:\n{listed}");
    }
}

#[test]
fn TestMERGE_Cleanup_KeepsUserCheckoutBranch() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    h.must_git(&["branch", "user-branch"]);
    work(&h);
    h.must_sakusen(&[
        "create",
        "--title",
        "do thing",
        "--checkout",
        "user-branch",
        "-w",
        "simple",
        "do thing",
    ]);
    h.wait_status(1, "completed");
    if h.git(&["rev-parse", "--verify", "--quiet", "refs/heads/user-branch"])
        .code
        != 0
    {
        errorf!(h, "cleanup deleted the user-provided branch");
    }
    if !str_field(&h.task(1), "worktree_path").is_empty() {
        errorf!(h, "worktree_path not cleared");
    }
}

/// `test -f` flips verify from failing to passing without a config change.
fn retry_setup(h: &H) -> String {
    let ok = format!("{}/verify-ok", h.root);
    let cmd = format!("test -f '{ok}'");
    start(h, &yaml(h, "merge", &verify_key(&cmd), ""));
    work(h);
    ok
}

#[test]
fn TestMERGE_RetryMerge_CompletesWithoutRerunningSteps() {
    let h = H::new();
    let ok = retry_setup(&h);
    create(&h);
    h.wait_status(1, "merge-failed");
    let steps_before = h.stub_calls("step").len();
    h.write_file(&ok, "");
    h.must_sakusen(&["retry-merge", "1"]);
    h.wait_status(1, "completed");
    if !error_message(&h, 1).is_empty() {
        errorf!(h, "error message not cleared: {:?}", error_message(&h, 1));
    }
    let steps_after = h.stub_calls("step").len();
    if steps_after != steps_before {
        errorf!(
            h,
            "steps rerun: {steps_before} calls before, {steps_after} after"
        );
    }
    h.assert_merged(1);
}

#[test]
fn TestMERGE_RetryMerge_RepeatFailureKeepsWorktree() {
    let h = H::new();
    start(
        &h,
        &yaml(&h, "merge", &verify_key("echo try-$$; exit 1"), ""),
    );
    work(&h);
    create(&h);
    let first = want_merge_failed(&h, 1);
    h.must_sakusen(&["retry-merge", "1"]);
    h.eventually(Duration::from_secs(30), "a new verify error", || {
        let task = h.task(1);
        task["status"] == "merge-failed" && str_field(&task, "error_message") != first
    });
    if !path_exists(&str_field(&h.task(1), "worktree_path")) {
        errorf!(h, "the worktree was removed after the repeat failure");
    }
}

#[test]
fn TestMERGE_RetryMerge_RejectsNonMergeFailed() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    let out = h.sakusen(&["retry-merge", "1"]);
    let text = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 {
        errorf!(h, "retry-merge on a completed task succeeded: {text}");
    }
    want_contains(
        &h,
        "output",
        &text,
        "task is not merge-failed (status: completed); only merge-failed tasks can retry their merge",
    );
    if str_field(&h.task(1), "status") != "completed" {
        errorf!(h, "status changed to {:?}", h.task(1)["status"]);
    }
}

#[test]
fn TestMERGE_RetryMerge_UnknownTask() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    let out = h.sakusen(&["retry-merge", "99"]);
    let text = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 {
        errorf!(h, "retry-merge on an unknown task succeeded: {text}");
    }
    want_contains(&h, "output", &text, "failed to get task:");
}

#[test]
fn TestMERGE_RetryMerge_OverMCP() {
    let h = H::new();
    let ok = retry_setup(&h);
    create(&h);
    h.wait_status(1, "merge-failed");
    h.write_file(&ok, "");
    let (text, is_err) = h.mcp().must_call("retry_merge", json!({"task_id": 1}));
    if is_err {
        errorf!(h, "retry_merge failed: {text}");
    }
    h.wait_status(1, "completed");
}

#[test]
fn TestMERGE_MergeFailed_DoesNotCascade() {
    let h = H::new();
    let ok = retry_setup(&h);
    create(&h);
    h.wait_status(1, "merge-failed");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"workflow": "simple", "title": "dependent", "input": "dependent", "blocked_by": [1]}),
    );
    if is_err {
        fatalf!(h, "create_task blocked by a merge-failed task: {text}");
    }
    let steps = h.stub_calls("step").len();
    h.consistently(
        Duration::from_secs(2),
        "the dependent stays waiting",
        || {
            let status = str_field(&h.task(2), "status");
            status != "failed" && h.stub_calls("step").len() == steps
        },
    );
    h.write_file(&ok, "");
    h.must_sakusen(&["retry-merge", "1"]);
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");
}

#[test]
fn TestMERGE_FailedMerge_NotReportedAsCompletion() {
    let h = H::new();
    let top = "notifications:\n  enabled: true\n  on_complete: true\n  on_failed: true\n";
    start(&h, &yaml(&h, "merge", &verify_key("exit 1"), top));
    work(&h);
    create(&h);
    h.wait_status(1, "merge-failed");
    h.eventually(
        Duration::from_secs(15),
        "a notification for the outcome",
        || !h.notifications().is_empty(),
    );
    let all = h.notifications().join("\n");
    if all.contains("Agent Completed") || !all.to_lowercase().contains("fail") {
        errorf!(h, "a failed merge should notify as a failure, got: {all}");
    }
}

#[test]
fn TestMERGE_RetryMerge_SendsNoCompletionNotification() {
    let h = H::new();
    let top = "notifications:\n  enabled: true\n  on_complete: true\n";
    let ok = format!("{}/verify-ok", h.root);
    start(
        &h,
        &yaml(&h, "merge", &verify_key(&format!("test -f '{ok}'")), top),
    );
    work(&h);
    create(&h);
    h.wait_status(1, "merge-failed");
    h.eventually(
        Duration::from_secs(15),
        "the agent-driven notification",
        || !h.notifications().is_empty(),
    );
    let completions = || {
        h.notifications()
            .iter()
            .filter(|n| n.contains("Agent Completed"))
            .count()
    };
    let before = completions();
    h.write_file(&ok, "");
    h.must_sakusen(&["retry-merge", "1"]);
    h.wait_status(1, "completed");
    h.consistently(
        Duration::from_secs(1),
        "no notification from retry-merge",
        || completions() == before,
    );
}

/// Kills the daemon during a merge-blocked wait and waits for finalization to
/// start again under the new daemon.
fn restart_while_blocked(h: &H) {
    start(h, &yaml(h, "merge", "", ""));
    work(h);
    h.write_file("scratch.txt", "mine\n");
    create(h);
    h.wait_status(1, "merge-blocked");
    h.kill_daemon();
    h.start_daemon();
    h.eventually(Duration::from_secs(30), "finalization to re-enter", || {
        logs(h, 1).matches("=== Finalization started").count() >= 2
    });
}

#[test]
fn TestMERGE_Restart_ResumesBlockedMergeWithoutTouchingTarget() {
    let h = H::new();
    restart_while_blocked(&h);
    h.wait_status(1, "merge-blocked");
    if read(&format!("{}/scratch.txt", h.project_dir)) != "mine\n" {
        errorf!(h, "recovery changed the user's file");
    }
    if let Err(e) = std::fs::remove_file(format!("{}/scratch.txt", h.project_dir)) {
        fatalf!(h, "remove scratch.txt: {e}");
    }
    h.wait_status(1, "completed");
    h.assert_merged(1);
}

#[test]
fn TestMERGE_Restart_DoesNotRerunSteps() {
    let h = H::new();
    restart_while_blocked(&h);
    let calls = h.stub_calls("step").len();
    if calls != 1 {
        errorf!(
            h,
            "recovery ran the workflow step again: {calls} step calls, want 1"
        );
    }
}

#[test]
fn TestMERGE_Restart_LeavesMergeFailedAlone() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", &verify_key("exit 1"), ""));
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    h.restart_daemon();
    h.consistently(
        Duration::from_secs(2),
        "the task stays merge-failed",
        || {
            let task = h.task(1);
            task["status"] == "merge-failed" && str_field(&task, "error_message") == err
        },
    );
}

#[test]
fn TestMERGE_OnCompleteNone_KeepsCheckpointCommits() {
    let h = H::new();
    start(&h, &yaml(&h, "none", "", ""));
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    if rev(&h, "main") != main_before {
        errorf!(h, "main moved under on_complete: none");
    }
    let branch = str_field(&h.task(1), "branch");
    let subject = count(&h, &["log", "-1", "--format=%s", &branch]);
    if subject != "wip(sakusen): 1 implementing" {
        errorf!(
            h,
            "{branch} tip is {subject:?}, want the unsquashed checkpoint commit"
        );
    }
    if !on_branch(&h, &branch, "work.txt") {
        errorf!(h, "the checkpoint commit does not hold work.txt");
    }
    if logs(&h, 1).contains("Squashed") {
        errorf!(h, "on_complete: none squashed the checkpoints");
    }
}

#[test]
fn TestMERGE_Checkpoints_SquashedIntoMergeCommit() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    let landed = count(&h, &["log", "--format=%s", &format!("{main_before}..main")]);
    if landed != "feat: do thing" {
        errorf!(
            h,
            "main gained {landed:?}, want the single title-derived commit"
        );
    }
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "work.txt did not land");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "=== Step implementing: checkpoint commit",
            "Running on_complete action: merge",
            "Squashed 1 checkpoint commit(s) into the final commit",
            "Committing changes in worktree before merge...",
            "Merge successful",
        ],
    );
}

#[test]
fn TestMERGE_Checkpoints_SquashedByCommitAction() {
    let h = H::new();
    start(&h, &yaml(&h, "commit", "", ""));
    work(&h);
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    let branch = str_field(&h.task(1), "branch");
    let subjects = count(
        &h,
        &["log", "--format=%s", &format!("{main_before}..{branch}")],
    );
    if subjects != "feat: do thing" {
        errorf!(
            h,
            "{branch} holds {subjects:?}, want the single title-derived commit"
        );
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Squashed 1 checkpoint commit(s) into the final commit",
            "Committing changes in worktree...",
            "Commit completed",
        ],
    );
}

/// An agent commit after the checkpoint ends the trailing run, so the
/// checkpoint stays in history.
#[test]
fn TestMERGE_Checkpoints_OnlyTrailingRunSquashed() {
    let h = H::new();
    let two_steps = "  - name: simple\n    steps:\n      - name: implementing\n        prompt: \"Implement\"\n      - name: polishing\n        prompt: \"Polish\"\n";
    start(&h, &yaml_with(&h, "merge", "", "", two_steps));
    work(&h);
    h.hook(
        "polishing",
        "echo polish > polish.txt\ngit add polish.txt\ngit commit -q -m 'agent: polish'\necho extra > extra.txt\n",
    );
    let main_before = rev(&h, "main");
    create(&h);
    h.wait_status(1, "completed");
    let landed = count(
        &h,
        &[
            "log",
            "--reverse",
            "--format=%s",
            &format!("{main_before}..main"),
        ],
    );
    let want = "wip(sakusen): 1 implementing\nagent: polish\nfeat: do thing";
    if landed != want {
        errorf!(h, "main gained {landed:?}, want {want:?}");
    }
}

#[test]
fn TestMERGE_VerifyLog_KeepsFullOutputOfEveryAttempt() {
    let h = H::new();
    let cmd = "seq 1 3000 | sed 's/^/line-/'; exit 3";
    let git = format!("{}  verify_retries: 1\n", verify_key(cmd));
    start(&h, &yaml(&h, "merge", &git, ""));
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    let path = verify_log(&h, 1);
    want_contains(
        &h,
        "error",
        &err,
        &format!(
            "exited with code 3 after 2 attempts\nFull output: {path}\nOutput tail:\n... (truncated)\n"
        ),
    );
    let tip = rev(&h, &str_field(&h.task(1), "branch"));
    let log = read(&path);
    let header = regex::Regex::new(&format!(
        r"(?m)^=== verify attempt ([12])/2 \d{{4}}-\d\d-\d\dT\d\d:\d\d:\d\d(Z|[+-]\d\d:\d\d) tip {} : {} ===$",
        &tip[..12],
        regex::escape(cmd)
    ))
    .unwrap();
    let attempts: Vec<String> = header
        .captures_iter(&log)
        .map(|c| c[1].to_string())
        .collect();
    if attempts != ["1", "2"] {
        errorf!(
            h,
            "verify.log attempt headers {attempts:?}, want [1, 2]:\n{}",
            &log[..log.len().min(600)]
        );
    }
    for n in 1..=2 {
        want_contains(
            &h,
            "verify.log",
            &log,
            &format!("line-3000\n=== verify attempt {n}/2: exited with code 3 ===\n"),
        );
    }
    if log.matches("line-1\n").count() != 2 {
        errorf!(h, "verify.log did not keep the head of both runs");
    }
    want_in_order(
        &h,
        "task log",
        &logs(&h, 1),
        &[
            &format!("Running verify command: {cmd} (attempt 1/2)"),
            "Verify command exited with code 3 (attempt 1/2); retrying on the same tip",
            &format!("Full verify output: {path}"),
            &format!("Running verify command: {cmd} (attempt 2/2)"),
            "Verify command output (tail):",
            "line-3000",
            &format!("Full verify output: {path}"),
            "Verify command exited with code 3 after 2 attempts",
        ],
    );
}

#[test]
fn TestMERGE_VerifyLog_RecordsPassingRun() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", &verify_key("echo all-good"), ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    let log = read(&verify_log(&h, 1));
    want_contains(
        &h,
        "verify.log",
        &log,
        "all-good\n=== verify attempt 1/1: passed ===\n",
    );
    let text = logs(&h, 1);
    want_contains(
        &h,
        "task log",
        &text,
        "Running verify command: echo all-good\n",
    );
    if text.contains("Full verify output:") {
        errorf!(h, "a passing verify pointed at verify.log:\n{text}");
    }
}

const GO_TEST_FAILURE: &str = "=== RUN   TestA\n    a_test.go:12: boom\n--- FAIL: TestA (0.00s)\nFAIL\nFAIL\texample.com/pkg\t0.01s\n";
const GO_TEST_SALIENT: &str =
    "    a_test.go:12: boom\n--- FAIL: TestA (0.00s)\nFAIL\texample.com/pkg\t0.01s";

#[test]
fn TestMERGE_VerifyFailure_LeadsWithFailingTests() {
    let h = H::new();
    let out = format!("{}/verify-out", h.root);
    h.write_file(
        &out,
        &format!("{GO_TEST_FAILURE}[unit] panic: kaboom\n[unit] \n[unit] goroutine 1 [running]:\n[unit] main.main()\nok\tother\n"),
    );
    let cmd = format!("cat '{out}'; exit 1");
    start(&h, &yaml(&h, "merge", &verify_key(&cmd), ""));
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    let want = format!(
        "verify command failed: `{cmd}` exited with code 1\nFull output: {}\nFailures:\n{GO_TEST_SALIENT}\n[unit] panic: kaboom\n[unit] goroutine 1 [running]:\n[unit] main.main()\nok\tother\nOutput tail:\n=== RUN",
        verify_log(&h, 1)
    );
    if !err.starts_with(&want) {
        errorf!(h, "error_message {err:?}, want it to start with {want:?}");
    }
}

#[test]
fn TestMERGE_VerifyRetries_TimeoutIsNotRetried() {
    let h = H::new();
    let runs = format!("{}/verify-runs", h.root);
    let cmd = format!("echo run >> '{runs}'; sleep 30");
    let git = format!(
        "{}  verify_timeout: 1s\n  verify_retries: 2\n",
        verify_key(&cmd)
    );
    start(&h, &yaml(&h, "merge", &git, ""));
    work(&h);
    create(&h);
    let err = want_merge_failed(&h, 1);
    want_contains(
        &h,
        "error",
        &err,
        &format!("verify command failed: `{cmd}` timed out after 1s\n"),
    );
    if err.contains("attempts") {
        errorf!(h, "a timeout was retried: {err:?}");
    }
    if read(&runs).lines().count() != 1 {
        errorf!(h, "verify ran {:?}, want once", read(&runs));
    }
}

#[test]
fn TestMERGE_VerifyRetries_FlakyPassMergesWithNote() {
    let h = H::new();
    let runs = format!("{}/verify-runs", h.root);
    let cmd = format!("echo run >> '{runs}'; [ $(wc -l < '{runs}') -ge 2 ]");
    let git = format!("{}  verify_retries: 2\n", verify_key(&cmd));
    start(&h, &yaml(&h, "merge", &git, ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    if read(&runs).lines().count() != 2 {
        errorf!(h, "verify ran {:?}, want twice", read(&runs));
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            &format!("Running verify command: {cmd} (attempt 1/3)"),
            "Verify command exited with code 1 (attempt 1/3); retrying on the same tip",
            &format!("Running verify command: {cmd} (attempt 2/3)"),
            "Verify command passed on attempt 2/3",
            "Merge successful",
            "Recorded verify note: Verify note:",
        ],
    );
    let main = rev(&h, "main");
    let want = format!(
        "Verify note: `{cmd}` passed on attempt 2 after failing (flaky) on merged commit {}.\nFull output: {}",
        &main[..12],
        verify_log(&h, 1)
    );
    let note = str_field(&h.task(1), "verify_note");
    if note != want {
        errorf!(h, "verify_note {note:?}, want {want:?}");
    }
}

#[test]
fn TestMERGE_VerifyOnFailureIgnore_MergesAndRecordsNote() {
    let h = H::new();
    let out = format!("{}/verify-out", h.root);
    h.write_file(&out, GO_TEST_FAILURE);
    let cmd = format!("cat '{out}'; exit 1");
    let git = format!("{}  verify_on_failure: ignore\n", verify_key(&cmd));
    start(&h, &yaml(&h, "merge", &git, ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    h.assert_merged(1);
    let task = h.task(1);
    if !str_field(&task, "error_message").is_empty() {
        errorf!(h, "error_message set: {:?}", task["error_message"]);
    }
    let main = rev(&h, "main");
    let path = verify_log(&h, 1);
    let note = format!(
        "Verify note: `{cmd}` exited with code 1 on merged commit {}; merged anyway (git.verify_on_failure: ignore).\nFull output: {path}\nFailures:\n{GO_TEST_SALIENT}",
        &main[..12]
    );
    if str_field(&task, "verify_note") != note {
        errorf!(h, "verify_note {:?}, want {note:?}", task["verify_note"]);
    }
    if !str_field(&task, "summary").ends_with(&format!("\n\n{note}")) {
        errorf!(
            h,
            "summary does not end with the note: {:?}",
            task["summary"]
        );
    }
    if task["verify_fix_for"].as_i64().is_some() {
        errorf!(h, "the merged task is marked as a fix task");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Verify command exited with code 1",
            "Verify command failed; merging anyway (non-blocking verify)",
            "Merge successful",
            &format!(
                "Recorded verify note: Verify note: `{cmd}` exited with code 1 on merged commit {}; merged anyway (git.verify_on_failure: ignore).",
                &main[..12]
            ),
            "Recorded verify note in task summary",
        ],
    );
    let detail = h.must_sakusen(&["tasks", "1"]);
    want_contains(
        &h,
        "tasks 1",
        &detail,
        &format!("  Verify:      Verify note: `{cmd}`"),
    );
    want_contains(
        &h,
        "tasks 1",
        &detail,
        &format!("\n               Full output: {path}\n               Failures:\n"),
    );
    if h.sakusen_json(&["tasks"]).as_array().map_or(0, |a| a.len()) != 1 {
        errorf!(h, "ignore mode created a task");
    }
}

#[test]
fn TestMERGE_VerifyOnFailureIgnore_TimeoutMerges() {
    let h = H::new();
    let git = format!(
        "{}  verify_timeout: 1s\n  verify_on_failure: ignore\n",
        verify_key("sleep 30")
    );
    start(&h, &yaml(&h, "merge", &git, ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    h.assert_merged(1);
    want_contains(
        &h,
        "verify_note",
        &str_field(&h.task(1), "verify_note"),
        "Verify note: `sleep 30` timed out after 1s on merged commit ",
    );
}

/// The pre-merge run fails; main moved during the step, and the re-verify of
/// the rebased tip passes, so the merged tip has no failure to report.
#[test]
fn TestMERGE_VerifyOnFailureIgnore_PassingReverifySupersedesFailure() {
    let h = H::new();
    let p = h.project_dir.clone();
    let runs = format!("{}/verify-runs", h.root);
    let cmd = format!("echo run >> '{runs}'; [ $(wc -l < '{runs}') -ge 2 ]");
    let git = format!("{}  verify_on_failure: ignore\n", verify_key(&cmd));
    start(&h, &yaml(&h, "merge", &git, ""));
    h.hook(
        "implementing",
        &format!("echo work > work.txt\ngit -C '{p}' commit -q --allow-empty -m 'main moved'\n"),
    );
    create(&h);
    h.wait_status(1, "completed");
    h.assert_merged(1);
    if read(&runs).lines().count() != 2 {
        errorf!(h, "verify ran {:?}, want twice", read(&runs));
    }
    let task = h.task(1);
    if !str_field(&task, "verify_note").is_empty() {
        errorf!(h, "superseded failure reported: {:?}", task["verify_note"]);
    }
    if logs(&h, 1).contains("Recorded verify note") {
        errorf!(h, "a note was recorded for a tip that passed");
    }
}

#[test]
fn TestMERGE_VerifyOnFailureBlock_IsDefault() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", &verify_key("exit 1"), ""));
    work(&h);
    create(&h);
    want_merge_failed(&h, 1);
    let log = logs(&h, 1);
    if log.contains("merging anyway") {
        errorf!(h, "default mode merged anyway:\n{log}");
    }
    if !str_field(&h.task(1), "verify_note").is_empty() {
        errorf!(h, "a blocked merge recorded a verify note");
    }
}

/// A fix task whose step waits on `gate` stays open for the test.
const FIX_WORKFLOWS: &str = "  - name: simple\n    steps:\n      - name: implementing\n        prompt: \"Implement the task\"\n  - name: fixer\n    on_complete: none\n    steps:\n      - name: fixing\n        prompt: \"Fix\"\n";

fn fix_task_setup(h: &H, extra_git: &str) -> (String, String) {
    let out = format!("{}/verify-out", h.root);
    let gate = format!("{}/fix-gate", h.root);
    let cmd = format!("cat '{out}'; exit 1");
    let git = format!(
        "{}  verify_on_failure: fix_task\n  verify_fix_workflow: fixer\n{extra_git}",
        verify_key(&cmd)
    );
    start(h, &yaml_with(h, "merge", &git, "", FIX_WORKFLOWS));
    h.hook(
        "fixing",
        &format!("while [ ! -f '{gate}' ]; do sleep 0.2; done\n"),
    );
    (out, cmd)
}

fn create_titled(h: &H, title: &str) {
    h.must_sakusen(&["create", "--title", title, "-w", "simple", title]);
}

#[test]
fn TestMERGE_VerifyFixTask_CreatedWithFailureDetails() {
    let h = H::new();
    let (out, cmd) = fix_task_setup(&h, "");
    h.write_file(&out, GO_TEST_FAILURE);
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    h.assert_merged(1);
    let main = rev(&h, "main");
    let short = &main[..12];
    let path = verify_log(&h, 1);
    h.eventually(Duration::from_secs(30), "fix task #2", || {
        h.sakusen(&["tasks", "2", "--json"]).code == 0
    });
    let fix = h.task(2);
    let checks = [
        ("title", "Fix failing verify after #1".to_string()),
        ("workflow", "fixer".to_string()),
        ("priority", "high".to_string()),
    ];
    for (key, want) in checks {
        if str_field(&fix, key) != want {
            errorf!(h, "fix task {key} {:?}, want {want:?}", fix[key]);
        }
    }
    if fix["verify_fix_for"] != 1 {
        errorf!(h, "verify_fix_for {:?}, want 1", fix["verify_fix_for"]);
    }
    if fix["track_id"].as_i64().is_some() {
        errorf!(h, "the fix task is on a track: {:?}", fix["track_id"]);
    }
    let input = format!(
        "The pre-merge verify command failed on main after task #1 \"do thing\" was merged anyway (commit {short}; git.verify_on_failure: fix_task).\n\nVerify command: {cmd}\nResult: exited with code 1\nFull output: {path}\nMerged task: #1 do thing, commit {short}\nReproduces on main before this merge: unknown (not checked)\n\nFailures:\n{GO_TEST_SALIENT}\n\nFix the tests or the code so that `{cmd}` passes on main. If a test is flaky, make it deterministic rather than deleting or skipping it."
    );
    if str_field(&fix, "input") != input {
        errorf!(h, "fix task input {:?}, want {input:?}", fix["input"]);
    }
    let note = str_field(&h.task(1), "verify_note");
    want_contains(
        &h,
        "verify_note",
        &note,
        &format!(
            "; merged anyway (git.verify_on_failure: fix_task).\nFull output: {path}\nFailures:\n{GO_TEST_SALIENT}\nFix task: #2 created."
        ),
    );
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            "Recorded verify note: Verify note:",
            "] Fix task: #2 created.\n",
        ],
    );
    h.write_file(&format!("{}/fix-gate", h.root), "");
}

#[test]
fn TestMERGE_VerifyFixTask_PriorityAndTargetFollowConfigAndTask() {
    let h = H::new();
    let (out, _) = fix_task_setup(&h, "  verify_fix_priority: low\n");
    h.write_file(&out, "plain failure\n");
    h.must_git(&["checkout", "-q", "-b", "release"]);
    work(&h);
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "release", "do thing",
    ]);
    h.wait_status(1, "completed");
    h.eventually(Duration::from_secs(30), "fix task #2", || {
        h.sakusen(&["tasks", "2", "--json"]).code == 0
    });
    let fix = h.task(2);
    if str_field(&fix, "priority") != "low" {
        errorf!(h, "priority {:?}, want low", fix["priority"]);
    }
    if str_field(&fix, "target_branch") != "release" {
        errorf!(h, "target_branch {:?}, want release", fix["target_branch"]);
    }
    let input = str_field(&fix, "input");
    want_contains(
        &h,
        "input",
        &input,
        "The pre-merge verify command failed on release after task #1",
    );
    want_contains(
        &h,
        "input",
        &input,
        "\n\nFailures:\n(no failure lines recognised; read the full output)\n\n",
    );
    h.write_file(&format!("{}/fix-gate", h.root), "");
}

#[test]
fn TestMERGE_VerifyFixTask_OneOpenPerProjectWithDedupe() {
    let h = H::new();
    let (out, _) = fix_task_setup(&h, "");
    h.write_file(&out, GO_TEST_FAILURE);
    h.hook(
        "implementing",
        "echo $SAKUSEN_TASK_ID > work-$SAKUSEN_TASK_ID.txt\n",
    );
    create_titled(&h, "first");
    h.wait_status(1, "completed");
    h.eventually(Duration::from_secs(30), "fix task #2", || {
        h.sakusen(&["tasks", "2", "--json"]).code == 0
    });
    let input_before = str_field(&h.task(2), "input");

    create_titled(&h, "second");
    h.wait_status(3, "completed");
    want_contains(
        &h,
        "verify_note",
        &str_field(&h.task(3), "verify_note"),
        "\nFix task: #2 already open; failure recorded in its input.",
    );
    if str_field(&h.task(2), "input") != input_before {
        errorf!(h, "the same failure was appended again");
    }

    let other = "    b_test.go:7: other\n--- FAIL: TestB (0.00s)\n";
    h.write_file(&out, other);
    create_titled(&h, "third");
    h.wait_status(4, "completed");
    let main = rev(&h, "main");
    let addendum = format!(
        "\n\nAnother verify failure, after task #4 \"third\" merged (commit {}):\nResult: exited with code 1\nFull output: {}\nFailures:\n    b_test.go:7: other\n--- FAIL: TestB (0.00s)",
        &main[..12],
        verify_log(&h, 4)
    );
    let input = str_field(&h.task(2), "input");
    if input != format!("{input_before}{addendum}") {
        errorf!(
            h,
            "fix task input {input:?}, want the first input plus {addendum:?}"
        );
    }
    let ids: Vec<i64> = h
        .sakusen_json(&["tasks"])
        .as_array()
        .map(|a| a.iter().filter_map(|t| t["id"].as_i64()).collect())
        .unwrap_or_default();
    if ids.len() != 4 {
        errorf!(h, "tasks {ids:?}, want 4 (one fix task)");
    }
    h.write_file(&format!("{}/fix-gate", h.root), "");
}

#[test]
fn TestMERGE_VerifyFixTask_FixTaskSpawnsNoFixTask() {
    let h = H::new();
    let out = format!("{}/verify-out", h.root);
    h.write_file(&out, "still broken\n");
    let cmd = format!("cat '{out}'; exit 1");
    let git = format!("{}  verify_on_failure: fix_task\n", verify_key(&cmd));
    start(&h, &yaml(&h, "merge", &git, ""));
    h.hook(
        "implementing",
        "echo $SAKUSEN_TASK_ID > work-$SAKUSEN_TASK_ID.txt\n",
    );
    create(&h);
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");
    want_contains(
        &h,
        "verify_note",
        &str_field(&h.task(2), "verify_note"),
        "\nFix task: not spawned — this task is itself a verify fix task (for #1).",
    );
    h.consistently(Duration::from_secs(2), "no third task", || {
        h.sakusen(&["tasks", "3", "--json"]).code != 0
    });
}

#[test]
fn TestMERGE_VerifyFixTask_ParentMergeSpawnsNone() {
    let h = H::new();
    ignore_output_log(&h);
    let git = format!(
        "{}  verify_on_failure: fix_task\n",
        verify_key("echo broken; exit 1")
    );
    start(&h, &yaml_with(&h, "merge", &git, "", OWNER_CHILD));
    let (branch, _) = completed_owner(&h);
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    want_contains(
        &h,
        "verify_note",
        &str_field(&h.task(2), "verify_note"),
        &format!(
            "\nFix task: not spawned — merged into parent task branch {branch}; the parent's own merge is verified."
        ),
    );
    h.consistently(Duration::from_secs(2), "no fix task", || {
        h.sakusen(&["tasks", "3", "--json"]).code != 0
    });
}

#[test]
fn TestMERGE_RetryMerge_RecreatesMissingWorktreeFromBranch() {
    let h = H::new();
    let ok = retry_setup(&h);
    create(&h);
    want_merge_failed(&h, 1);
    let task = h.task(1);
    let (branch, wt) = (
        str_field(&task, "branch"),
        str_field(&task, "worktree_path"),
    );
    if let Err(e) = std::fs::remove_dir_all(&wt) {
        fatalf!(h, "remove worktree {wt}: {e}");
    }
    h.write_file(&ok, "");
    let steps_before = h.stub_calls("step").len();
    h.must_sakusen(&["retry-merge", "1"]);
    h.eventually(Duration::from_secs(60), "the retried merge ends", || {
        let status = str_field(&h.task(1), "status");
        status == "completed" || status == "merge-failed" || status == "failed"
    });
    let task = h.task(1);
    if str_field(&task, "status") != "completed" {
        errorf!(
            h,
            "retry-merge with the worktree gone ended {:?}: {:?}",
            task["status"],
            task["error_message"]
        );
    }
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "the work kept on {branch} did not land");
    }
    if h.stub_calls("step").len() != steps_before {
        errorf!(h, "steps were re-run");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &[
            &format!("Worktree {wt} no longer exists; recreating it from branch {branch}"),
            "Merge successful",
        ],
    );
}

/// Runs a task targeting `release`, deleting that branch while the task works,
/// and checks that the merge fails at once instead of waiting for it.
fn missing_target_fails(h: &H, top: &str) {
    start(h, &yaml(h, "merge", "", top));
    h.must_git(&["branch", "release"]);
    h.hook("implementing", "echo work > work.txt\ngit branch -D release\n");
    h.must_sakusen(&[
        "create", "--title", "do thing", "--target", "release", "do thing",
    ]);
    let branch = wait_branch(h, 1);
    h.wait_status_in(1, "merge-failed", Duration::from_secs(45));
    let task = h.task(1);
    want_contains(
        h,
        "error",
        &str_field(&task, "error_message"),
        "target branch release does not exist",
    );
    if h.git(&["rev-parse", "--verify", "--quiet", "refs/heads/release"])
        .code
        == 0
    {
        errorf!(h, "release was recreated");
    }
    if h.git(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("refs/heads/{branch}"),
    ])
    .code
        != 0
    {
        errorf!(h, "task branch {branch} was not kept");
    }
    if !path_exists(&str_field(&task, "worktree_path")) {
        errorf!(h, "the task worktree was not kept: {task}");
    }
}

#[test]
fn TestMERGE_MissingTargetBranch_FailsInsteadOfWaiting() {
    let h = H::new();
    missing_target_fails(&h, "");
}

#[test]
fn TestMERGE_MissingTargetBranch_FailsBeforeCleanTargetTimeout() {
    let h = H::new();
    missing_target_fails(&h, "merge:\n  clean_target_timeout: 5m\n");
}

/// Adds a bare repository as `origin` holding the current main. Returns its path.
fn add_origin(h: &H) -> String {
    let origin = format!("{}/origin.git", h.root);
    h.must_git(&["init", "-q", "--bare", &origin]);
    h.must_git(&["remote", "add", "origin", &origin]);
    h.must_git(&["push", "-q", "origin", "main"]);
    origin
}

fn origin_rev(h: &H, origin: &str, branch: &str) -> String {
    h.must_git_in(origin, &["rev-parse", branch]).trim().to_string()
}

#[test]
fn TestMERGE_PushAfterMerge_DefaultPushesTarget() {
    let h = H::new();
    let origin = add_origin(&h);
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    if origin_rev(&h, &origin, "main") != rev(&h, "main") {
        errorf!(h, "origin main was not pushed to the merged main");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 1),
        &["Merge successful", "Pushing main to origin...", "Push successful"],
    );
}

#[test]
fn TestMERGE_PushAfterMerge_FalseDoesNotPush() {
    let h = H::new();
    let origin = add_origin(&h);
    let before = origin_rev(&h, &origin, "main");
    start(&h, &yaml(&h, "merge", "  push_after_merge: false\n", ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    if origin_rev(&h, &origin, "main") != before {
        errorf!(h, "origin main moved under push_after_merge: false");
    }
    if logs(&h, 1).contains("Pushing") {
        errorf!(h, "log mentions a push under push_after_merge: false");
    }
}

#[test]
fn TestMERGE_PushAfterMerge_NoOriginSkipsPush() {
    let h = H::new();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "work.txt did not land on main");
    }
    if logs(&h, 1).contains("Pushing") {
        errorf!(h, "log mentions a push without an origin");
    }
}

#[test]
fn TestMERGE_PushAfterMerge_FailureStillCompletes() {
    let h = H::new();
    let origin = add_origin(&h);
    std::fs::remove_dir_all(&origin).unwrap();
    start(&h, &yaml(&h, "merge", "", ""));
    work(&h);
    create(&h);
    h.wait_status(1, "completed");
    if !on_branch(&h, "main", "work.txt") {
        errorf!(h, "work.txt did not land on main");
    }
    want_contains(&h, "log", &logs(&h, 1), "Warning: push to origin failed: git push failed");
}

#[test]
fn TestMERGE_PushAfterMerge_ParentMergeNotPushed() {
    let h = H::new();
    ignore_output_log(&h);
    let origin = add_origin(&h);
    start(&h, &yaml_with(&h, "merge", "", "", OWNER_CHILD));
    let (branch, _) = completed_owner(&h);
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    if h.git_in(&origin, &["rev-parse", "--verify", "-q", &branch]).code == 0 {
        errorf!(h, "the parent's branch {branch} was pushed to origin");
    }
    if logs(&h, 2).contains("Pushing") {
        errorf!(h, "log mentions a push for a merge into a parent's branch");
    }
}

/// Runs owner `#1` to `completed` with an `origin` remote, optionally pushing its branch there
/// and removing its worktree. Returns the origin path, the owner's branch and its worktree.
fn owner_for_follow_up(
    h: &H,
    git_keys: &str,
    on_origin: bool,
    keep_worktree: bool,
) -> (String, String, String) {
    ignore_output_log(h);
    let origin = add_origin(h);
    start(h, &yaml_with(h, "merge", git_keys, "", OWNER_CHILD));
    let (branch, wt) = completed_owner(h);
    if on_origin {
        h.must_git(&["push", "-q", "-u", "origin", &branch]);
    }
    if !keep_worktree {
        h.must_git(&["worktree", "remove", "--force", &wt]);
    }
    (origin, branch, wt)
}

/// Runs follow-up `#2` of the owner to `completed` and checks it landed on the owner's branch.
fn follow_up_into(h: &H, branch: &str) {
    follow_up_into_with(h, branch, &[]);
}

fn follow_up_into_with(h: &H, branch: &str, extra: &[&str]) {
    h.hook("child-step", "echo fu > fu.txt\n");
    let mut args = vec!["create", "--title", "fu", "-w", "child", "--follow-up-of", "1"];
    args.extend_from_slice(extra);
    args.push("fu");
    h.must_sakusen(&args);
    h.wait_status(2, "completed");
    let target = str_field(&h.task(2), "target_branch");
    if target != branch {
        fatalf!(h, "follow-up target_branch = {target:?}, want the owner's {branch:?}");
    }
    if !on_branch(h, branch, "fu.txt") {
        fatalf!(h, "fu.txt did not land on the owner's branch {branch}");
    }
}

#[test]
fn TestMERGE_PushAfterMerge_FollowUpRefLandingPushesOriginBranch() {
    let h = H::new();
    let (origin, branch, _) = owner_for_follow_up(&h, "", true, false);
    follow_up_into(&h, &branch);
    if origin_rev(&h, &origin, &branch) != rev(&h, &branch) {
        errorf!(h, "origin {branch} was not pushed to the follow-up's merge");
    }
    want_in_order(
        &h,
        "log",
        &logs(&h, 2),
        &[
            "is not checked out anywhere",
            "Merge successful",
            &format!("Pushing {branch} to origin..."),
            "Push successful",
        ],
    );
}

#[test]
fn TestMERGE_PushAfterMerge_FollowUpWorktreeLandingPushesOriginBranch() {
    let h = H::new();
    let (origin, branch, wt) = owner_for_follow_up(&h, "", true, true);
    follow_up_into(&h, &branch);
    if !std::path::Path::new(&wt).join("fu.txt").exists() {
        errorf!(h, "fu.txt is not in the owner's worktree {wt}");
    }
    let log = logs(&h, 2);
    if log.contains("is not checked out anywhere") {
        errorf!(h, "the follow-up landed by a ref fast-forward, want the owner's worktree");
    }
    if origin_rev(&h, &origin, &branch) != rev(&h, &branch) {
        errorf!(h, "origin {branch} was not pushed to the follow-up's merge");
    }
    want_contains(&h, "log", &log, "Push successful");
}

#[test]
fn TestMERGE_PushAfterMerge_FollowUpExplicitTargetPushesOriginBranch() {
    let h = H::new();
    let (origin, branch, _) = owner_for_follow_up(&h, "", true, false);
    follow_up_into_with(&h, &branch, &["--target", &branch]);
    if origin_rev(&h, &origin, &branch) != rev(&h, &branch) {
        errorf!(h, "origin {branch} was not pushed to the follow-up's merge");
    }
    want_contains(&h, "log", &logs(&h, 2), "Push successful");
}

#[test]
fn TestMERGE_PushAfterMerge_FollowUpLandedThereNotPushed() {
    let h = H::new();
    let (origin, branch, _) = owner_for_follow_up(&h, "", true, true);
    let before = origin_rev(&h, &origin, &branch);
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    h.hook("child-step", "echo fu > fu.txt\n");
    h.must_sakusen(&["create", "--title", "fu", "-w", "child", "--follow-up-of", "2", "fu"]);
    h.wait_status(3, "completed");
    let target = str_field(&h.task(3), "target_branch");
    if target != branch {
        fatalf!(h, "follow-up target_branch = {target:?}, want the owner's {branch:?}");
    }
    if !on_branch(&h, &branch, "fu.txt") {
        fatalf!(h, "fu.txt did not land on the owner's branch {branch}");
    }
    if origin_rev(&h, &origin, &branch) != before {
        errorf!(h, "the branch {branch} the follow-up's origin landed on was pushed to origin");
    }
    if logs(&h, 3).contains("Pushing") {
        errorf!(h, "log mentions a push for a follow-up into the branch its origin landed on");
    }
}

#[test]
fn TestMERGE_PushAfterMerge_FollowUpLocalOnlyBranchNotPushed() {
    let h = H::new();
    let (origin, branch, _) = owner_for_follow_up(&h, "", false, false);
    follow_up_into(&h, &branch);
    if h.git_in(&origin, &["rev-parse", "--verify", "-q", &branch]).code == 0 {
        errorf!(h, "the local-only branch {branch} was pushed to origin");
    }
    if logs(&h, 2).contains("Pushing") {
        errorf!(h, "log mentions a push for a local-only branch");
    }
}

#[test]
fn TestMERGE_PushAfterMerge_FollowUpFalseDoesNotPush() {
    let h = H::new();
    let (origin, branch, _) = owner_for_follow_up(&h, "  push_after_merge: false\n", true, false);
    let before = origin_rev(&h, &origin, &branch);
    follow_up_into(&h, &branch);
    if origin_rev(&h, &origin, &branch) != before {
        errorf!(h, "origin {branch} moved under push_after_merge: false");
    }
    if logs(&h, 2).contains("Pushing") {
        errorf!(h, "log mentions a push under push_after_merge: false");
    }
}

#[test]
fn TestMERGE_PushAfterMerge_ParentMergeOnOriginNotPushed() {
    let h = H::new();
    ignore_output_log(&h);
    let origin = add_origin(&h);
    start(&h, &yaml_with(&h, "merge", "", "", OWNER_CHILD));
    let (branch, _) = completed_owner(&h);
    h.must_git(&["push", "-q", "-u", "origin", &branch]);
    let before = origin_rev(&h, &origin, &branch);
    h.hook("child-step", "echo child > child.txt\n");
    create_child(&h, &branch);
    h.wait_status(2, "completed");
    if !on_branch(&h, &branch, "child.txt") {
        errorf!(h, "child.txt did not land on the parent's branch {branch}");
    }
    if origin_rev(&h, &origin, &branch) != before {
        errorf!(h, "the parent's branch {branch} was pushed to origin");
    }
    if logs(&h, 2).contains("Pushing") {
        errorf!(h, "log mentions a push for a merge into a parent's branch");
    }
}

#[test]
fn TestMERGE_PushAfterMerge_FollowUpNonFastForwardNotForced() {
    let h = H::new();
    let (origin, branch, _) = owner_for_follow_up(&h, "", true, false);
    // A sibling of the local tip, so origin diverges instead of being only ahead.
    let div = h
        .must_git(&["commit-tree", &format!("{branch}^{{tree}}"), "-p", &format!("{branch}^"), "-m", "remote moved"])
        .trim()
        .to_string();
    h.must_git(&["push", "-q", "origin", &format!("+{div}:refs/heads/{branch}")]);
    follow_up_into(&h, &branch);
    if origin_rev(&h, &origin, &branch) != div {
        errorf!(h, "origin {branch} was overwritten by a non-fast-forward push");
    }
    want_contains(&h, "log", &logs(&h, 2), "Warning: push to origin failed");
}
