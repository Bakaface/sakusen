#![allow(non_snake_case)]
use conformance::prelude::*;
use std::fs;
use std::path::Path;

// Upper bound only: merges slow down sharply on a busy machine.
const FU_WAIT: Duration = Duration::from_secs(60);

const FU_PROBE: &str = "summary=[{{follow_up.summary}}] id=[{{follow_up.id}}] title=[{{follow_up.title}}] \
input=[{{follow_up.input}}] branch=[{{follow_up.branch}}] status=[{{follow_up.status}}] \
target=[{{git.target_branch}}]";

/// Workflow `o` (step `orig`), `f` (step `fu`, whose prompt is `FU_PROBE`)
/// and `bad` (step `doomed`, which fails). No summarizer, so a single-step
/// task's summary is its step output.
fn fu_config(h: &H, on_complete: &str) -> String {
    fu_config_with(h, on_complete, "", "")
}

/// `fu_config` with extra `git:` keys and extra keys on workflow `f`.
fn fu_config_with(h: &H, on_complete: &str, git: &str, f: &str) -> String {
    format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: '{stub}'
  boom:
    mode: headless
    command: 'exit 1'
poll_interval: 100ms
retry: {{max_attempts: 0}}
git:
  base_branch: main
{git}on_complete: {on_complete}
workflows:
  - name: o
    steps:
      - name: orig
        prompt: origin work
  - name: f
{f}    steps:
      - name: fu
        prompt: "{FU_PROBE}"
  - name: bad
    steps:
      - name: doomed
        agent: boom
        prompt: fail
"#,
        stub = h.stub_path
    )
}

fn fu_gate_dir(h: &H) -> String {
    format!("{}/gates", h.root)
}

/// A hook body that marks the step entered, then holds it until `fu_open`.
fn fu_gate(h: &H, name: &str) -> String {
    let dir = fu_gate_dir(h);
    h.write_file(&format!("{dir}/.keep"), "");
    format!(
        "touch {:?}\nwaited=0\nuntil [ -f {:?} ]; do\n  waited=$((waited + 1))\n  [ \"$waited\" -gt 1200 ] && exit 1\n  sleep 0.05\ndone\n",
        format!("{dir}/{name}.in"),
        format!("{dir}/{name}.open"),
    )
}

fn fu_await_gate(h: &H, name: &str) {
    let path = format!("{}/{name}.in", fu_gate_dir(h));
    h.eventually(FU_WAIT, &format!("step entered gate {name}"), || {
        Path::new(&path).exists()
    });
}

fn fu_open(h: &H, name: &str) {
    h.write_file(&format!("{}/{name}.open", fu_gate_dir(h)), "");
}

fn fu_create(h: &H, workflow: &str, title: &str, extra: &[&str], input: &str) {
    let mut args = vec!["create", "--title", title, "--workflow", workflow];
    args.extend_from_slice(extra);
    args.push(input);
    h.must_sakusen(&args);
}

fn fu_str(h: &H, id: u32, field: &str) -> String {
    h.task(id)[field].as_str().unwrap_or("").to_string()
}

fn fu_ids(v: &Value) -> Vec<i64> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

fn fu_contains(h: &H, what: &str, text: &str, wants: &[&str]) {
    for want in wants {
        if !text.contains(want) {
            errorf!(h, "{what}: missing {want:?} in:\n{text}");
        }
    }
}

fn fu_json(h: &H, what: &str, text: &str) -> Value {
    match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "{what}: not JSON ({e}): {text}"),
    }
}

fn fu_titled(h: &H, title: &str) -> usize {
    h.sakusen_json(&["tasks"])
        .as_array()
        .map_or(0, |a| a.iter().filter(|t| t["title"] == title).count())
}

#[test]
fn TestFOLLOW_Create_CliAndMcp() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);

    fu_create(&h, "f", "cli follow-up", &["--follow-up-of", "1"], "more");
    if h.task(2)["follow_up_of"].as_i64() != Some(1) {
        errorf!(h, "CLI follow-up: follow_up_of = {}, want 1", h.task(2)["follow_up_of"]);
    }

    let m = h.mcp();
    let (text, is_err) = m.must_call(
        "create_task",
        json!({"title": "mcp follow-up", "workflow": "f", "input": "more", "follow_up_of": 1}),
    );
    if is_err {
        fatalf!(h, "MCP create_task failed: {text}");
    }
    let created = fu_json(&h, "create_task", &text);
    if created["follow_up_of"].as_i64() != Some(1) {
        errorf!(h, "create_task result follow_up_of = {}, want 1", created["follow_up_of"]);
    }
    let id = created["id"].as_i64().unwrap_or(0);
    let (text, _) = m.must_call("get_task", json!({"task_id": id}));
    let got = fu_json(&h, "get_task", &text)["task"].clone();
    if got["follow_up_of"].as_i64() != Some(1) {
        errorf!(h, "get_task follow_up_of = {}, want 1", got["follow_up_of"]);
    }
    let (text, _) = m.must_call("list_tasks", json!({}));
    let listing = fu_json(&h, "list_tasks", &text);
    let tasks = listing["tasks"].as_array().cloned().unwrap_or_default();
    for t in &tasks {
        let want = if t["id"].as_i64() == Some(1) { None } else { Some(1) };
        if t["follow_up_of"].as_i64() != want {
            errorf!(h, "list_tasks task {}: follow_up_of = {}, want {want:?}", t["id"], t["follow_up_of"]);
        }
    }
    if tasks.len() != 3 {
        errorf!(h, "list_tasks returned {} tasks, want 3", tasks.len());
    }

    if h.task(1).get("follow_up_of").is_some() {
        errorf!(h, "plain task has a follow_up_of key in CLI JSON");
    }
    let (text, _) = m.must_call("get_task", json!({"task_id": 1}));
    let plain = fu_json(&h, "get_task", &text)["task"].clone();
    if plain["id"].as_i64() != Some(1) || plain.get("follow_up_of").is_some() {
        errorf!(h, "plain task has a follow_up_of key in get_task");
    }

    let out = h.sakusen(&["create", "--title", "x", "--workflow", "f", "--follow-up-of", "abc", "x"]);
    if out.code == 0 || !out.stderr.contains("invalid follow-up-of ID: abc") {
        errorf!(h, "--follow-up-of abc: exit {} stderr={:?}", out.code, out.stderr);
    }
}

#[test]
fn TestFOLLOW_Create_RejectsUnknownAndCrossProject() {
    let h = H::new();
    let cfg = fu_config(&h, "none");
    h.write_config(&cfg);
    let other = h.add_project(&cfg);
    h.start_daemon();
    let out = h.sakusen_in(&other, &["create", "--title", "elsewhere", "--workflow", "o", "elsewhere"]);
    if out.code != 0 {
        fatalf!(h, "create in other project: {}", out.stderr);
    }
    let m = h.mcp();
    for (origin, want) in [
        ("99", "task #99 in follow_up_of does not exist"),
        ("1", "task #1 in follow_up_of belongs to another project"),
    ] {
        let out = h.sakusen(&["create", "--title", "bad", "--workflow", "f", "--follow-up-of", origin, "bad"]);
        if out.code == 0 || !out.stderr.contains(want) {
            errorf!(h, "CLI --follow-up-of {origin}: exit {} stderr={:?}, want {want:?}", out.code, out.stderr);
        }
        let id: i64 = origin.parse().unwrap_or(0);
        let (text, is_err) = m.must_call(
            "create_task",
            json!({"title": "bad", "workflow": "f", "input": "bad", "follow_up_of": id}),
        );
        if !is_err || !text.contains(want) {
            errorf!(h, "MCP follow_up_of {origin}: isErr={is_err} text={text:?}, want {want:?}");
        }
    }
    let n = fu_titled(&h, "bad");
    if n != 0 {
        errorf!(h, "rejected creates left {n} task(s)");
    }
}

#[test]
fn TestFOLLOW_WaitsForOrigin() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.hook("orig", &fu_gate(&h, "orig"));
    // Records the origin's status as the follow-up's step sees it.
    let seen = format!("{}/seen", h.root);
    h.hook(
        "fu",
        &format!("sakusen tasks \"$(cat {seen:?}/origin-of-$SAKUSEN_TASK_ID)\" --json > {seen:?}/at-$SAKUSEN_TASK_ID.json\n"),
    );
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    fu_await_gate(&h, "orig");

    h.write_file(&format!("{seen}/origin-of-2"), "1");
    fu_create(&h, "f", "waiting", &["--follow-up-of", "1"], "more");
    let (origin_branch, planned) = (fu_str(&h, 1, "branch"), fu_str(&h, 2, "target_branch"));
    if planned != origin_branch {
        errorf!(h, "follow-up of a running origin at creation: target_branch = {planned:?}, want {origin_branch:?}");
    }
    let blocked = fu_ids(&h.task(2)["blocked_by"]);
    if blocked != [1] {
        errorf!(h, "follow-up of a running origin: blocked_by = {blocked:?}, want [1]");
    }
    h.write_file(&format!("{seen}/origin-of-3"), "1");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"title": "also blocked", "workflow": "f", "input": "more", "follow_up_of": 1, "blocked_by": [1]}),
    );
    if is_err {
        fatalf!(h, "follow-up with an explicit blocker on its origin: {text}");
    }
    let blocked = fu_ids(&h.task(3)["blocked_by"]);
    if blocked != [1] {
        errorf!(h, "follow-up also blocked_by its origin: blocked_by = {blocked:?}, want [1]");
    }
    h.wait_status(2, "pending");
    h.wait_status(3, "pending");
    h.consistently(Duration::from_secs(2), "follow-ups stay pending", || {
        fu_str(&h, 2, "status") == "pending" && fu_str(&h, 3, "status") == "pending"
    });
    fu_open(&h, "orig");
    h.wait_status_in(1, "completed", FU_WAIT);
    h.wait_status_in(2, "completed", FU_WAIT);
    h.wait_status_in(3, "completed", FU_WAIT);
    // The origin ended with nothing to merge, so the target decided at creation no longer applies.
    let target = fu_str(&h, 2, "target_branch");
    if target != "main" {
        errorf!(h, "follow-up of an origin with no work: target_branch = {target:?}, want main");
    }
    // Created while the origin ran, so these values are only right if read at launch.
    let summary = fu_str(&h, 1, "summary");
    fu_contains(
        &h,
        "follow-up prompt",
        &h.captured_prompt(2, "fu"),
        &[&format!("summary=[{summary}]"), "status=[completed]"],
    );
    let at = fs::read_to_string(format!("{seen}/at-2.json")).unwrap_or_default();
    let status = fu_json(&h, "origin at follow-up start", &at)["status"].clone();
    if status != "completed" {
        errorf!(h, "follow-up ran while its origin was {status}");
    }

    h.write_file(&format!("{seen}/origin-of-4"), "1");
    fu_create(&h, "f", "late", &["--follow-up-of", "1"], "more");
    if !h.task(4)["blocked_by"].is_null() {
        errorf!(h, "follow-up of a completed origin has blocked_by {}", h.task(4)["blocked_by"]);
    }
    h.wait_status_in(4, "completed", FU_WAIT);

    fu_create(&h, "bad", "failing origin", &[], "doomed");
    h.wait_status_in(5, "failed", FU_WAIT);
    h.write_file(&format!("{seen}/origin-of-6"), "5");
    fu_create(&h, "f", "after failure", &["--follow-up-of", "5"], "more");
    if !h.task(6)["blocked_by"].is_null() {
        errorf!(h, "follow-up of a failed origin has blocked_by {}", h.task(6)["blocked_by"]);
    }
    h.wait_status_in(6, "completed", FU_WAIT);
}

#[test]
fn TestFOLLOW_OriginFailingFailsWaitingFollowUp() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.hook("orig", &format!("{}exit 1\n", fu_gate(&h, "orig")));
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    fu_await_gate(&h, "orig");
    fu_create(&h, "f", "waiting", &["--follow-up-of", "1"], "more");
    fu_open(&h, "orig");
    h.wait_status_in(1, "failed", FU_WAIT);
    h.wait_status_in(2, "failed", FU_WAIT);
    let error = fu_str(&h, 2, "error_message");
    if !error.contains("blocker task #1 failed") {
        errorf!(h, "follow-up of a failed origin: error_message = {error:?}");
    }
}

#[test]
fn TestFOLLOW_MergeFailedOriginAccepted() {
    let h = H::new();
    let ok = format!("{}/verify-ok", h.root);
    h.write_config(&fu_config_with(
        &h,
        "merge",
        &format!("  verify_command: \"test -f '{ok}'\"\n"),
        "    on_complete: none\n",
    ));
    h.hook("orig", "echo origin > origin.txt\n");
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "merge-failed", FU_WAIT);
    fu_create(&h, "f", "fix the merge", &["--follow-up-of", "1"], "more");
    if !h.task(2)["blocked_by"].is_null() {
        errorf!(h, "follow-up of a merge-failed origin has blocked_by {}", h.task(2)["blocked_by"]);
    }
    h.wait_status_in(2, "completed", FU_WAIT);
    fu_contains(&h, "follow-up prompt", &h.captured_prompt(2, "fu"), &["status=[merge-failed]"]);
}

#[test]
fn TestFOLLOW_SummaryPlaceholderRendersOriginSummary() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.respond("orig", "origin summary text");
    h.start_daemon();
    fu_create(&h, "o", "origin title", &[], "origin input {{task.id}}");
    h.wait_status_in(1, "completed", FU_WAIT);
    let origin = h.task(1);
    let summary = origin["summary"].as_str().unwrap_or("").to_string();
    let branch = origin["branch"].as_str().unwrap_or("").to_string();
    if !summary.contains("origin summary text") {
        errorf!(h, "origin summary {summary:?} lacks its step response");
    }
    if branch.is_empty() {
        errorf!(h, "origin has no branch");
    }

    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    fu_contains(
        &h,
        "follow-up prompt",
        &h.captured_prompt(2, "fu"),
        &[
            &format!("summary=[{summary}]"),
            "id=[1]",
            "title=[origin title]",
            "input=[origin input {{task.id}}]",
            &format!("branch=[{branch}]"),
            "status=[completed]",
        ],
    );
}

#[test]
fn TestFOLLOW_PlaceholdersEmptyWithoutOrigin() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.start_daemon();
    fu_create(&h, "f", "plain", &[], "plain");
    h.wait_status_in(1, "completed", FU_WAIT);
    fu_contains(
        &h,
        "plain prompt",
        &h.captured_prompt(1, "fu"),
        &["summary=[] id=[] title=[] input=[] branch=[] status=[] target=[main]"],
    );
}

/// Commits `origin.txt` on the origin's branch.
const FU_COMMIT_ORIGIN: &str = "echo origin > origin.txt\ngit add origin.txt\ngit commit -q -m 'origin work'\n";

/// Records whether the follow-up's worktree has the origin's file.
fn fu_probe_hook(h: &H) -> String {
    let dir = format!("{}/probe", h.root);
    h.write_file(&format!("{dir}/.keep"), "");
    format!("if [ -f origin.txt ]; then echo yes; else echo no; fi > {dir:?}/$SAKUSEN_TASK_ID\n")
}

fn fu_probe(h: &H, id: u32) -> String {
    fs::read_to_string(format!("{}/probe/{id}", h.root))
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[test]
fn TestFOLLOW_BranchBase_MergedOriginUsesBase() {
    let h = H::new();
    h.write_config(&fu_config(&h, "merge"));
    h.hook("orig", FU_COMMIT_ORIGIN);
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);

    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    let planned = fu_str(&h, 2, "target_branch");
    if planned != "main" {
        errorf!(h, "follow-up of a merged origin at creation: target_branch = {planned:?}, want main");
    }
    h.wait_status_in(2, "completed", FU_WAIT);
    fu_contains(&h, "follow-up prompt", &h.captured_prompt(2, "fu"), &["target=[main]"]);
    let target = fu_str(&h, 2, "target_branch");
    if target != "main" {
        errorf!(h, "follow-up of a merged origin: target_branch = {target:?}, want main");
    }
}

#[test]
fn TestFOLLOW_BranchBase_UnmergedOriginUsesOriginBranch() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.hook("orig", FU_COMMIT_ORIGIN);
    h.hook("fu", &fu_probe_hook(&h));
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);
    let branch = fu_str(&h, 1, "branch");
    if branch.is_empty() {
        fatalf!(h, "origin has no branch");
    }

    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    fu_contains(
        &h,
        "follow-up prompt",
        &h.captured_prompt(2, "fu"),
        &[&format!("target=[{branch}]")],
    );
    let target = fu_str(&h, 2, "target_branch");
    if target != branch {
        errorf!(h, "follow-up target_branch = {target:?}, want the origin's {branch:?}");
    }
    if fu_probe(&h, 2) != "yes" {
        errorf!(h, "follow-up worktree lacks the origin's origin.txt");
    }

    fu_create(&h, "f", "explicit", &["--follow-up-of", "1", "--target", "main"], "more");
    h.wait_status_in(3, "completed", FU_WAIT);
    fu_contains(&h, "explicit prompt", &h.captured_prompt(3, "fu"), &["target=[main]"]);
    if fu_probe(&h, 3) != "no" {
        errorf!(h, "explicit --target main follow-up has the origin's origin.txt");
    }
}

#[test]
fn TestFOLLOW_BranchBase_KeptMergedBranchUsesBase() {
    let h = H::new();
    h.write_config(&fu_config(&h, "merge"));
    h.must_git(&["branch", "kept", "main"]);
    h.hook("orig", "echo origin > origin.txt\n");
    h.start_daemon();
    // A checked-out branch survives its merge, so only ancestry shows it merged.
    fu_create(&h, "o", "origin", &["--checkout", "kept"], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    fu_contains(&h, "follow-up prompt", &h.captured_prompt(2, "fu"), &["branch=[kept]", "target=[main]"]);
    let target = fu_str(&h, 2, "target_branch");
    if target != "main" {
        errorf!(h, "follow-up of a merged kept branch: target_branch = {target:?}, want main");
    }
}

#[test]
fn TestFOLLOW_BranchBase_ChainLandsOnUnmergedOrigin() {
    let h = H::new();
    h.write_config(&fu_config_with(&h, "commit", "", "    on_complete: merge\n"));
    h.hook("orig", FU_COMMIT_ORIGIN);
    h.hook("fu", "echo fu-$SAKUSEN_TASK_ID > fu-$SAKUSEN_TASK_ID.txt\n");
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);
    let branch = fu_str(&h, 1, "branch");
    if branch.is_empty() {
        fatalf!(h, "origin has no branch");
    }

    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    if h.git(&["cat-file", "-e", &format!("{branch}:fu-2.txt")]).code != 0 {
        errorf!(h, "the follow-up's work did not land on the origin's branch {branch}");
    }
    if h.git(&["cat-file", "-e", "main:fu-2.txt"]).code == 0 {
        errorf!(h, "the follow-up's work landed on main");
    }

    // Task 2 merged into the origin's branch, so its own follow-up builds on and lands there too.
    fu_create(&h, "f", "second follow-up", &["--follow-up-of", "2"], "more");
    h.wait_status_in(3, "completed", FU_WAIT);
    fu_contains(&h, "second follow-up prompt", &h.captured_prompt(3, "fu"), &[&format!("target=[{branch}]")]);
    let target = fu_str(&h, 3, "target_branch");
    if target != branch {
        errorf!(h, "second follow-up target_branch = {target:?}, want {branch:?}");
    }
    for file in ["fu-2.txt", "fu-3.txt"] {
        if h.git(&["cat-file", "-e", &format!("{branch}:{file}")]).code != 0 {
            errorf!(h, "{file} is missing from the origin's branch {branch}");
        }
    }
}

/// Runs a merging origin `#1` to completion and removes its worktree, leaving its branch only as
/// a ref; `prune` deletes the directory behind git's back, leaving a prunable record. Returns the
/// branch.
fn fu_origin_without_worktree(h: &H, prune: bool) -> String {
    h.write_config(&fu_config_with(h, "commit", "", "    on_complete: merge\n"));
    h.hook("orig", FU_COMMIT_ORIGIN);
    h.start_daemon();
    fu_create(h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);
    let branch = fu_str(h, 1, "branch");
    let wt = fu_str(h, 1, "worktree_path");
    if branch.is_empty() || wt.is_empty() {
        fatalf!(h, "origin has no branch or worktree: {}", h.task(1));
    }
    if prune {
        if let Err(e) = fs::remove_dir_all(&wt) {
            fatalf!(h, "remove {wt}: {e}");
        }
    } else {
        h.must_git(&["worktree", "remove", "--force", &wt]);
    }
    branch
}

/// The main checkout's branch, HEAD and `status --porcelain`.
fn fu_main_state(h: &H) -> (String, String, String) {
    (
        h.must_git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim().to_string(),
        h.must_git(&["rev-parse", "HEAD"]).trim().to_string(),
        h.must_git(&["status", "--porcelain"]),
    )
}

#[test]
fn TestFOLLOW_BranchBase_RemovedOriginWorktreeMergesIntoOriginBranch() {
    let h = H::new();
    let branch = fu_origin_without_worktree(&h, false);
    h.write_file("mine.txt", "mine\n");
    let before = fu_main_state(&h);
    if before.0 != "main" {
        fatalf!(h, "main checkout is on {:?}, want main", before.0);
    }
    h.hook("fu", "echo fu-$SAKUSEN_TASK_ID > fu-$SAKUSEN_TASK_ID.txt\n");
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    let target = fu_str(&h, 2, "target_branch");
    if target != branch {
        errorf!(h, "follow-up target_branch = {target:?}, want the origin's {branch:?}");
    }
    if h.git(&["cat-file", "-e", &format!("{branch}:fu-2.txt")]).code != 0 {
        errorf!(h, "the follow-up's work did not land on the origin's branch {branch}");
    }
    if h.git(&["cat-file", "-e", "main:fu-2.txt"]).code == 0 {
        errorf!(h, "the follow-up's work landed on main");
    }
    let after = fu_main_state(&h);
    if after != before {
        errorf!(h, "main checkout changed: before {before:?}, after {after:?}");
    }
    if fs::read_to_string(format!("{}/mine.txt", h.project_dir)).unwrap_or_default() != "mine\n" {
        errorf!(h, "the merge changed the main checkout's untracked file");
    }
    let log = h.sakusen(&["logs", "2"]).stdout;
    if log.contains("Merge blocked") {
        errorf!(h, "the follow-up's merge was blocked:\n{log}");
    }
    fu_contains(&h, "follow-up log", &log, &["Merge successful"]);
    let tip = h.must_git(&["rev-parse", &branch]);
    let commits = h.task(2)["commits"].to_string();
    if !commits.contains(tip.trim()) {
        errorf!(h, "commits {commits} lack {branch}'s new tip {tip}");
    }
}

#[test]
fn TestFOLLOW_BranchBase_RemovedOriginWorktreeRebasesOntoMovedBranch() {
    let h = H::new();
    let branch = fu_origin_without_worktree(&h, false);
    let before = fu_main_state(&h);
    // Advances the origin's branch while the follow-up runs, leaving it checked out nowhere.
    let adv = format!("{}/advance", h.root);
    h.hook(
        "fu",
        &format!(
            "git -C \"$SAKUSEN_PROJECT_PATH\" worktree add -q {adv:?} {branch:?}\n\
             echo extra > {adv:?}/extra.txt\n\
             git -C {adv:?} add extra.txt\n\
             git -C {adv:?} commit -q -m extra\n\
             git -C \"$SAKUSEN_PROJECT_PATH\" worktree remove --force {adv:?}\n\
             echo fu-$SAKUSEN_TASK_ID > fu-$SAKUSEN_TASK_ID.txt\n"
        ),
    );
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    for file in ["extra.txt", "fu-2.txt"] {
        if h.git(&["cat-file", "-e", &format!("{branch}:{file}")]).code != 0 {
            errorf!(h, "{file} is missing from the origin's branch {branch}");
        }
    }
    let merges = h.must_git(&["rev-list", "--merges", "--count", &branch]);
    if merges.trim() != "0" {
        errorf!(h, "{branch} has {} merge commits, want a linear history", merges.trim());
    }
    let log = h.sakusen(&["logs", "2"]).stdout;
    fu_contains(
        &h,
        "follow-up log",
        &log,
        &[
            &format!("{branch} is not checked out anywhere; fast-forwarding its ref"),
            &format!("fast-forward of {branch} not possible"),
            &format!("Rebasing branch onto {branch}"),
            "Merge successful",
        ],
    );
    if log.contains("Merge blocked") {
        errorf!(h, "the follow-up's merge was blocked:\n{log}");
    }
    let after = fu_main_state(&h);
    if after.0 != before.0 || after.1 != before.1 {
        errorf!(h, "main checkout moved: before {before:?}, after {after:?}");
    }
}

#[test]
fn TestFOLLOW_BranchBase_DeletedOriginWorktreeDirMergesIntoOriginBranch() {
    let h = H::new();
    let branch = fu_origin_without_worktree(&h, true);
    h.hook("fu", "echo fu-$SAKUSEN_TASK_ID > fu-$SAKUSEN_TASK_ID.txt\n");
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    if h.git(&["cat-file", "-e", &format!("{branch}:fu-2.txt")]).code != 0 {
        errorf!(h, "the follow-up's work did not land on the origin's branch {branch}");
    }
    if h.must_git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim() != "main" {
        errorf!(h, "the merge switched the main checkout's branch");
    }
}

#[test]
fn TestFOLLOW_BranchBase_KeptAcrossRetry() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.hook("orig", FU_COMMIT_ORIGIN);
    h.hook("fu", "exit 7");
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);
    let branch = fu_str(&h, 1, "branch");
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "failed", FU_WAIT);
    h.hook("fu", "true");
    h.must_sakusen(&["retry", "2"]);
    h.wait_status_in(2, "completed", FU_WAIT);
    fu_contains(&h, "retried prompt", &h.captured_prompt(2, "fu"), &[&format!("target=[{branch}]")]);
    let target = fu_str(&h, 2, "target_branch");
    if target != branch {
        errorf!(h, "retried follow-up target_branch = {target:?}, want {branch:?}");
    }
}

#[test]
fn TestFOLLOW_DeleteOriginClearsLink() {
    let h = H::new();
    h.write_config(&fu_config(&h, "none"));
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "completed", FU_WAIT);
    h.must_sakusen(&["delete", "1", "--yes"]);
    if h.task(2).get("follow_up_of").is_some() {
        errorf!(h, "follow-up still links its deleted origin: {}", h.task(2)["follow_up_of"]);
    }
}

/// Pushes the origin's work to `origin`, then makes the empty "shipped as PR" commit that sends the
/// task through the no-change fast-track, which removes its worktree.
const FU_SHIP_ORIGIN: &str = "echo origin > origin.txt\ngit add origin.txt\ngit commit -q -m 'origin work'\n\
git push -q -u origin HEAD\ngit commit -q --allow-empty -m 'chore(sakusen): shipped as PR'\n";

/// A bare `origin` holding `main`; returns its path.
fn fu_add_origin(h: &H) -> String {
    let origin = format!("{}/origin.git", h.root);
    h.must_git(&["init", "-q", "--bare", &origin]);
    h.must_git(&["remote", "add", "origin", &origin]);
    h.must_git(&["push", "-q", "origin", "main"]);
    origin
}

fn fu_local_branch(h: &H, branch: &str) -> bool {
    h.git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).code == 0
}

/// Origin #1 shipped as a PR on `origin`, its local branch gone. Returns the bare origin and the
/// origin task's branch.
fn fu_shipped_origin(h: &H) -> (String, String) {
    let origin = fu_add_origin(h);
    h.write_config(&fu_config_with(h, "none", "", "    on_complete: merge\n"));
    h.hook("orig", FU_SHIP_ORIGIN);
    h.start_daemon();
    fu_create(h, "o", "origin", &[], "origin input");
    h.wait_status_in(1, "completed", FU_WAIT);
    let branch = fu_str(h, 1, "branch");
    if branch.is_empty() {
        fatalf!(h, "origin has no branch");
    }
    if fu_local_branch(h, &branch) {
        fatalf!(h, "the shipped origin's local branch {branch} survived");
    }
    (origin, branch)
}

#[test]
fn TestFOLLOW_BranchBase_ShippedOriginLandsOnPushedBranch() {
    fu_lands_on_pushed_branch(true);
}

/// Without the remote-tracking ref nothing local shows the branch, so only the fetch at start finds it.
#[test]
fn TestFOLLOW_BranchBase_ShippedOriginFetchedAtStart() {
    fu_lands_on_pushed_branch(false);
}

fn fu_lands_on_pushed_branch(tracking_ref: bool) {
    let h = H::new();
    let (origin, branch) = fu_shipped_origin(&h);
    h.hook("fu", "echo fu-$SAKUSEN_TASK_ID > fu-$SAKUSEN_TASK_ID.txt\n");
    if !tracking_ref {
        h.must_git(&["update-ref", "-d", &format!("refs/remotes/origin/{branch}")]);
    }
    let before = fu_main_state(&h);
    let origin_main = h.must_git_in(&origin, &["rev-parse", "main"]);
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    let planned = fu_str(&h, 2, "target_branch");
    let want = if tracking_ref { branch.as_str() } else { "main" };
    if planned != want {
        errorf!(h, "follow-up at creation: target_branch = {planned:?}, want {want:?}");
    }
    h.wait_status_in(2, "completed", FU_WAIT);
    let target = fu_str(&h, 2, "target_branch");
    if target != branch {
        errorf!(h, "follow-up after it ran: target_branch = {target:?}, want the PR branch {branch:?}");
    }
    if h.git_in(&origin, &["cat-file", "-e", &format!("{branch}:fu-2.txt")]).code != 0 {
        errorf!(h, "the follow-up's work is not on origin's {branch}");
    }
    if h.must_git_in(&origin, &["rev-parse", "main"]) != origin_main {
        errorf!(h, "origin's main moved");
    }
    let after = fu_main_state(&h);
    if after != before {
        errorf!(h, "main checkout changed: before {before:?}, after {after:?}");
    }
    let log = h.sakusen(&["logs", "2"]).stdout;
    if log.contains("Pushing main") {
        errorf!(h, "the follow-up pushed main:\n{log}");
    }
    fu_contains(&h, "follow-up log", &log, &[&format!("Pushing {branch} to origin")]);
}

#[test]
fn TestFOLLOW_BranchBase_ShippedOriginUnreachableRefuses() {
    let h = H::new();
    let (origin, branch) = fu_shipped_origin(&h);
    let ran = format!("{}/fu-ran", h.root);
    h.hook("fu", &format!("touch {ran:?}\n"));
    h.must_git(&["remote", "set-url", "origin", &format!("{}/missing.git", h.root)]);
    let before = fu_main_state(&h);
    let origin_main = h.must_git_in(&origin, &["rev-parse", "main"]);
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    h.wait_status_in(2, "failed", FU_WAIT);
    let error = fu_str(&h, 2, "error_message");
    fu_contains(&h, "refusal", &error, &["#1", &branch, "target_branch"]);
    if Path::new(&ran).exists() {
        errorf!(h, "the refused follow-up ran a step");
    }
    if h.must_git_in(&origin, &["rev-parse", "main"]) != origin_main {
        errorf!(h, "origin's main moved");
    }
    let after = fu_main_state(&h);
    if after != before {
        errorf!(h, "main checkout changed: before {before:?}, after {after:?}");
    }
}

#[test]
fn TestFOLLOW_ShippedOriginKeepsBranchWhilePending() {
    fu_keeps_branch_while_pending(true);
}

/// An unpushed follow-up merge is on neither origin nor the landed branch, so the kept branch stays.
#[test]
fn TestFOLLOW_ShippedOriginKeepsUnpushedBranch() {
    fu_keeps_branch_while_pending(false);
}

fn fu_keeps_branch_while_pending(push: bool) {
    let h = H::new();
    let origin = fu_add_origin(&h);
    let git = if push { "" } else { "  push_after_merge: false\n" };
    h.write_config(&fu_config_with(&h, "none", git, "    on_complete: merge\n"));
    h.hook("orig", &format!("{}{FU_SHIP_ORIGIN}", fu_gate(&h, "orig")));
    h.hook("fu", &format!("{}echo fu-$SAKUSEN_TASK_ID > fu-$SAKUSEN_TASK_ID.txt\n", fu_gate(&h, "fu")));
    h.start_daemon();
    fu_create(&h, "o", "origin", &[], "origin input");
    fu_await_gate(&h, "orig");
    let branch = fu_str(&h, 1, "branch");
    if branch.is_empty() {
        fatalf!(h, "origin has no branch");
    }
    fu_create(&h, "f", "follow-up", &["--follow-up-of", "1"], "more");
    let planned = fu_str(&h, 2, "target_branch");
    if planned != branch {
        errorf!(h, "follow-up at creation: target_branch = {planned:?}, want the origin's {branch:?}");
    }
    fu_open(&h, "orig");
    h.wait_status_in(1, "completed", FU_WAIT);
    fu_await_gate(&h, "fu");
    if !fu_local_branch(&h, &branch) {
        errorf!(h, "the origin's branch {branch} was deleted while its follow-up is pending");
    }
    let wt = fu_str(&h, 1, "worktree_path");
    if !wt.is_empty() {
        errorf!(h, "the fast-tracked origin kept its worktree {wt:?}");
    }
    fu_open(&h, "fu");
    h.wait_status_in(2, "completed", FU_WAIT);
    if !push {
        if h.git(&["cat-file", "-e", &format!("{branch}:fu-2.txt")]).code != 0 {
            errorf!(h, "the follow-up's work is not on the local {branch}");
        }
        h.consistently(Duration::from_secs(2), &format!("unpushed branch {branch} kept"), || {
            fu_local_branch(&h, &branch)
        });
        return;
    }
    if h.git_in(&origin, &["cat-file", "-e", &format!("{branch}:fu-2.txt")]).code != 0 {
        errorf!(h, "the follow-up's work is not on origin's {branch}");
    }
    h.eventually(FU_WAIT, &format!("branch {branch} deleted after the last follow-up"), || {
        !fu_local_branch(&h, &branch)
    });
}
