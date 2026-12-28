#![allow(non_snake_case)]
use conformance::prelude::*;
use std::fs;
use std::thread;
use std::time::Instant;

const WAIT: Duration = Duration::from_secs(20);
const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";
/// Fails a failed step at once instead of retrying it.
const NO_RETRY: &str = "retry: {max_attempts: 0}\n";

const SENTINEL_THEN_SLEEP: &str = r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '{"session_id":"sess-1"}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s).json"
exec sleep 120"#;

/// A stub-agent config with `top` as extra top-level YAML and these workflows:
/// `two` (steps a, b), `one` (step s), `alt` (step z), `tm` (a human tmux step),
/// `fan` (a published fanout over the `kid` workflow) and `hres` (step h on a
/// resumable headless agent).
fn db_yaml(h: &H, top: &str) -> String {
    let stub = &h.stub_path;
    format!(
        r#"default_agent: stub
agents:
  stub: {{mode: headless, command: "{stub}"}}
  tm: {{mode: tmux, command: "{stub}"}}
  rtm: {{mode: tmux, command: "{stub}", resume_command: "{stub}"}}
  hr: {{mode: headless, command: "{stub}", resume_command: "{stub}"}}
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
{top}workflows:
  - name: two
    steps:
      - {{name: a, prompt: "Do a", summarization_strategy: last_message}}
      - {{name: b, prompt: "Do b", summarization_strategy: last_message}}
  - name: one
    steps:
      - {{name: s, prompt: "Do s", summarization_strategy: last_message}}
  - name: alt
    steps:
      - {{name: z, prompt: "Do z", summarization_strategy: last_message}}
  - name: tm
    steps:
      - {{name: x, agent: rtm, prompt: "Do x", human: true}}
  - name: kid
    steps:
      - {{name: k, prompt: "Do k", summarization_strategy: last_message}}
  - name: fan
    steps:
      - {{name: inventory, prompt: "Publish", summarization_strategy: last_message}}
      - name: units
        fanout: {{from: inventory, workflow: kid}}
  - name: hres
    steps:
      - {{name: h, agent: hr, prompt: "Do h", summarization_strategy: last_message}}
"#
    )
}

fn db_start(h: &H, top: &str) {
    h.respond_default("done");
    h.write_config(&db_yaml(h, top));
    h.start_daemon();
}

fn db_create(h: &H, workflow: &str, extra: &[&str]) {
    let mut args = vec!["create", "--title", "t", "--slug", "s", "-w", workflow];
    args.extend_from_slice(extra);
    args.push("the input");
    h.must_sakusen(&args);
}

fn db_str(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

fn db_combined(out: &Output) -> String {
    format!("{}{}", out.stdout, out.stderr)
}

fn db_fails(h: &H, args: &[&str], want: &str) {
    let out = h.sakusen(args);
    if out.code == 0 || !db_combined(&out).contains(want) {
        errorf!(
            h,
            "{args:?}: want failure with {want:?}, got code {} {}",
            out.code,
            db_combined(&out)
        );
    }
}

/// Parks the step until `db_release`, marking arrival.
fn db_hold(h: &H, step: &str) {
    let root = &h.root;
    h.hook(
        step,
        &format!("touch {root}/started\nwhile [ ! -f {root}/release ]; do sleep 0.05; done\n"),
    );
}

fn db_wait_held(h: &H) {
    let started = format!("{}/started", h.root);
    h.eventually(WAIT, "held step started", || {
        fs::metadata(&started).is_ok()
    });
}

fn db_release(h: &H) {
    h.write_file(&format!("{}/release", h.root), "go\n");
}

fn db_get(h: &H, id: i64, flags: Value) -> Value {
    let mut args = json!({"task_id": id});
    if let (Some(a), Some(f)) = (args.as_object_mut(), flags.as_object()) {
        a.extend(f.clone());
    }
    let (text, is_err) = h.mcp().must_call("get_task", args);
    if is_err {
        fatalf!(h, "get_task {id}: {text}");
    }
    match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "get_task {id}: {e}: {text}"),
    }
}

fn db_outputs(h: &H, id: i64) -> Value {
    db_get(h, id, json!({"include_step_outputs": true}))["step_outputs"].clone()
}

fn db_step_status(h: &H, id: i64, name: &str) -> String {
    let view = db_get(h, id, json!({"include_steps": true}));
    view["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .find(|s| s["name"] == name)
        .map(|s| db_str(s, "status"))
        .unwrap_or_default()
}

/// `(name, path, tasks, active)` per row of `projects list`, in listed order.
fn db_projects(h: &H) -> Vec<(String, String, String, String)> {
    h.must_sakusen(&["projects", "list"])
        .lines()
        .skip(2)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() == 6).then(|| {
                (
                    f[1].to_string(),
                    f[2].to_string(),
                    f[4].to_string(),
                    f[5].to_string(),
                )
            })
        })
        .collect()
}

fn db_routine_runs(h: &H, name: &str) -> Vec<i64> {
    h.must_sakusen(&["routines", "runs", name])
        .lines()
        .filter_map(|l| l.strip_prefix('#'))
        .filter_map(|l| l.split_whitespace().next())
        .filter_map(|id| id.parse().ok())
        .collect()
}

fn db_routine(h: &H, name: &str) -> Value {
    let (text, is_err) = h.mcp().must_call("list_routines", json!({}));
    if is_err {
        fatalf!(h, "list_routines: {text}");
    }
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "list_routines: {e}: {text}"),
    };
    parsed["routines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|r| r["name"] == name)
        .unwrap_or(Value::Null)
}

fn db_listed_ids(h: &H) -> Vec<i64> {
    match h.sakusen_json(&["tasks"]).as_array() {
        Some(rows) => rows.iter().filter_map(|t| t["id"].as_i64()).collect(),
        None => Vec::new(),
    }
}

/// Reaches a human tmux step on task 1 with a recorded session.
fn db_paused_tmux(h: &H, top: &str) {
    h.hook("x", SENTINEL_THEN_SLEEP);
    db_start(h, top);
    db_create(h, "tm", &[]);
    h.wait_status(1, "tmux");
    h.eventually(WAIT, "session recorded", || {
        h.task(1)["latest_chat"]["session_id"] == "sess-1"
    });
}

#[test]
fn TestDB_Location_OneDatabaseAcrossProjects() {
    let h = H::new();
    db_start(&h, "");
    let other = h.add_project(&db_yaml(&h, ""));
    db_create(&h, "one", &[]);
    let out = h.sakusen_in(
        &other,
        &["create", "--title", "t", "--slug", "o", "-w", "one", "x"],
    );
    if out.code != 0 {
        fatalf!(h, "create in other project: {}", db_combined(&out));
    }
    h.wait_status(1, "completed");
    h.wait_status(2, "completed");
    let check = |when: &str| {
        let (text, is_err) = h.mcp().must_call("list_tasks", json!({"all_projects": true}));
        if is_err || !text.contains(&h.project_dir) || !text.contains(&other) {
            errorf!(h, "{when}: listing lacks a project: {text}");
        }
    };
    check("before restart");
    h.restart_daemon();
    check("after restart");
}

#[test]
fn TestDB_Location_ListingCreatesDatabaseBeforeDaemon() {
    let h = H::new();
    h.respond_default("done");
    h.write_config(&db_yaml(&h, ""));
    if !db_listed_ids(&h).is_empty() {
        errorf!(h, "a fresh store listed tasks");
    }
    h.start_daemon();
    db_create(&h, "one", &[]);
    h.wait_status(1, "completed");
}

#[test]
fn TestDB_Location_BackfillCommandRemoved() {
    let h = H::new();
    h.write_config(&db_yaml(&h, ""));
    let out = h.sakusen(&["backfill-context"]);
    if out.code == 0 || !db_combined(&out).contains("unknown command") {
        errorf!(
            h,
            "backfill-context still runs: code {} {}",
            out.code,
            db_combined(&out)
        );
    }
}

#[test]
fn TestDB_Reopen_KeepsEveryRecordAcrossRestarts() {
    let h = H::new();
    db_start(&h, "");
    h.must_sakusen(&["tracks", "create", "Keep", "--context", "ctx"]);
    db_create(&h, "two", &["--track", "keep", "-p", "high"]);
    h.wait_status(1, "completed");
    let before = h.task(1);
    h.stop_daemon();
    h.start_daemon();
    h.kill_daemon();
    h.start_daemon();
    let after = h.task(1);
    for key in ["title", "input", "slug", "priority", "status", "track_id"] {
        if before[key] != after[key] {
            errorf!(h, "{key}: {} became {}", before[key], after[key]);
        }
    }
    if h.step_output(1, "a").trim() != "done" {
        errorf!(h, "step output lost: {:?}", h.step_output(1, "a"));
    }
    let track = h.sakusen_json(&["tracks", "show", "keep", "--json"]);
    if !track.to_string().contains("ctx") {
        errorf!(h, "track context lost: {track}");
    }
}

#[test]
fn TestDB_Project_SymlinkAliasSharesRecord() {
    let h = H::new();
    db_start(&h, "");
    let alias = format!("{}/alias", h.home);
    if let Err(e) = std::os::unix::fs::symlink(&h.project_dir, &alias) {
        fatalf!(h, "symlink: {e}");
    }
    db_create(&h, "one", &[]);
    h.wait_status(1, "completed");
    let out = h.sakusen_in(
        &alias,
        &["create", "--title", "t", "--slug", "a", "-w", "one", "x"],
    );
    if out.code != 0 {
        fatalf!(h, "create through alias: {}", db_combined(&out));
    }
    h.wait_status(2, "completed");
    let rows = db_projects(&h);
    if rows.len() != 1 || rows[0].1 != h.project_dir || rows[0].2 != "2" {
        errorf!(h, "aliases must share one project: {rows:?}");
    }
    if db_str(&h.task(2), "project_path") != h.project_dir {
        errorf!(h, "task stored the alias: {}", h.task(2));
    }
}

#[test]
fn TestDB_Project_SameNameDifferentPathsListedById() {
    let h = H::new();
    db_start(&h, "");
    let first = h.add_project(&db_yaml(&h, ""));
    let parent = format!("{}/elsewhere", h.root);
    if let Err(e) = fs::create_dir_all(&parent) {
        fatalf!(h, "mkdir: {e}");
    }
    let second = format!("{parent}/p1");
    h.must_git_in(&parent, &["clone", &first, &second]);
    let create = |dir: &str, slug: &str| {
        let out = h.sakusen_in(
            dir,
            &["create", "--title", "t", "--slug", slug, "-w", "one", "x"],
        );
        if out.code != 0 {
            fatalf!(h, "create in {dir}: {}", db_combined(&out));
        }
    };
    create(&first, "a");
    create(&second, "b");
    create(&second, "c");
    for id in 1..=3 {
        h.wait_status(id, "completed");
    }
    let rows: Vec<_> = db_projects(&h)
        .into_iter()
        .filter(|r| r.1 != h.project_dir)
        .collect();
    if rows.len() != 2
        || rows[0].0 != rows[1].0
        || rows[0].1 != first
        || rows[1].1 != second
        || rows[0].2 != "1"
        || rows[1].2 != "2"
        || rows[1].3 != "0"
    {
        errorf!(h, "projects: {rows:?}");
    }
}

#[test]
fn TestDB_Project_RemovalRefusedWhileTaskActive() {
    let h = H::new();
    db_start(&h, "");
    db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    h.wait_status(1, "pending");
    db_fails(
        &h,
        &["projects", "remove", &h.project_dir, "--yes"],
        "project has 1 active task(s): #1",
    );
    if h.task(1)["status"] != "pending" {
        errorf!(h, "refused removal changed the task: {}", h.task(1));
    }
    let rows = db_projects(&h);
    if rows.len() != 1 || rows[0].3 != "1" {
        errorf!(h, "project must stay with one active task: {rows:?}");
    }
}

#[test]
fn TestDB_Project_RemovalDeletesTasksTracksAndRoutines() {
    let h = H::new();
    db_start(&h, "");
    let doomed = h.add_project(&db_yaml(
        &h,
        "routines:\n  - {name: r, workflow: one}\n",
    ));
    for (args, what) in [
        (vec!["tracks", "create", "Doomed"], "track"),
        (vec!["routines", "run", "r"], "routine run"),
    ] {
        let out = h.sakusen_in(&doomed, &args);
        if out.code != 0 {
            fatalf!(h, "{what}: {}", db_combined(&out));
        }
    }
    h.wait_status(1, "completed");
    let out = h.sakusen(&["projects", "remove", &doomed, "--yes"]);
    if out.code != 0 {
        fatalf!(h, "remove: {}", db_combined(&out));
    }
    if h.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(h, "task survived project removal");
    }
    if db_projects(&h).iter().any(|r| r.1 == doomed) {
        errorf!(h, "project still listed");
    }
    let track = h.sakusen_in(&doomed, &["tracks", "show", "doomed", "--json"]);
    if track.code == 0 {
        errorf!(h, "track survived project removal: {}", track.stdout);
    }
    let runs = h.sakusen_in(&doomed, &["routines", "runs", "r"]);
    if runs.stdout.lines().any(|l| l.starts_with('#')) {
        errorf!(h, "routine runs survived: {}", runs.stdout);
    }
}

#[test]
fn TestDB_Track_OtherProjectsTrackNotAttachable() {
    let h = H::new();
    db_start(&h, "");
    let other = h.add_project(&db_yaml(&h, ""));
    let out = h.sakusen_in(&other, &["tracks", "create", "Theirs"]);
    if out.code != 0 {
        fatalf!(h, "track: {}", db_combined(&out));
    }
    let track = h.sakusen_in(&other, &["tracks", "show", "theirs", "--json"]);
    let id = serde_json::from_str::<Value>(&track.stdout)
        .ok()
        .and_then(|t| t["track"]["id"].as_i64())
        .unwrap_or(0)
        .to_string();
    db_fails(
        &h,
        &["create", "--title", "t", "-w", "one", "--track", &id, "x"],
        "belongs to a different project",
    );
}

#[test]
fn TestDB_Project_RemoveUnknownIsNotFound() {
    let h = H::new();
    db_start(&h, "");
    db_fails(
        &h,
        &["projects", "remove", "99", "--yes"],
        "no registered project with id 99",
    );
}

#[test]
fn TestDB_Task_IdsNeverReusedAfterDeletion() {
    let h = H::new();
    db_start(&h, "");
    db_create(&h, "one", &[]);
    db_create(&h, "one", &[]);
    h.wait_status(2, "completed");
    h.must_sakusen(&["delete", "2", "--yes"]);
    h.restart_daemon();
    db_create(&h, "one", &[]);
    if h.sakusen(&["tasks", "2", "--json"]).code == 0 {
        errorf!(h, "deleted id came back");
    }
    if h.task(3)["id"] != 3 {
        errorf!(h, "next id must be 3: {}", h.task(3));
    }
}

#[test]
fn TestDB_Task_DefaultsAndEditsPersist() {
    let h = H::new();
    db_start(&h, "");
    db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    h.wait_status(1, "pending");
    let task = h.task(1);
    if task["status"] != "pending" || task["priority"] != "medium" || task["input"] != "the input"
    {
        errorf!(h, "defaults: {task}");
    }
    h.must_sakusen(&[
        "edit", "1", "--title", "new title", "--input", "new input", "-p", "urgent", "-s",
        "new summary",
    ]);
    h.restart_daemon();
    let task = h.task(1);
    if task["title"] != "new title"
        || task["input"] != "new input"
        || task["priority"] != "urgent"
        || task["summary"] != "new summary"
    {
        errorf!(h, "edits lost across restart: {task}");
    }
}

#[test]
fn TestDB_Task_ListingPutsTmuxFirstThenNewest() {
    let h = H::new();
    db_paused_tmux(&h, "");
    db_create(&h, "one", &[]);
    h.wait_status(2, "completed");
    db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    let ids = db_listed_ids(&h);
    if ids != vec![1, 3, 2] {
        errorf!(h, "listing order: {ids:?}");
    }
}

#[test]
fn TestDB_Task_ReadsIncludeBlockers() {
    let h = H::new();
    db_start(&h, "");
    db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    let blocked = h.task(2)["blocked_by"].clone();
    if blocked != json!([1]) {
        errorf!(h, "duplicate edge must be a no-op: {blocked}");
    }
    let listed = h.sakusen_json(&["tasks"]);
    let row = listed
        .as_array()
        .and_then(|rows| rows.iter().find(|t| t["id"] == 2).cloned())
        .unwrap_or(Value::Null);
    if row["blocked_by"] != json!([1]) {
        errorf!(h, "listing lacks blockers: {row}");
    }
}

#[test]
fn TestDB_Placement_FieldsRoundTrip() {
    let h = H::new();
    db_start(&h, "");
    h.must_git(&["branch", "existing"]);
    db_create(
        &h,
        "one",
        &[
            "--not-before",
            FAR_FUTURE,
            "--branch",
            "tmpl/{{task.slug}}",
            "--target",
            "main",
            "--workdir",
            "sub/dir",
        ],
    );
    db_create(
        &h,
        "one",
        &["--not-before", FAR_FUTURE, "--checkout", "existing"],
    );
    db_create(&h, "one", &["--not-before", FAR_FUTURE, "--no-worktree"]);
    let first = h.task(1);
    if first["branch_name"] != "tmpl/{{task.slug}}"
        || first["target_branch"] != "main"
        || first["workdir"] != "sub/dir"
        || first["worktree"] != true
        || !first["worktree_path"].is_null()
    {
        errorf!(h, "placement: {first}");
    }
    if h.task(2)["checkout_branch"] != "existing" {
        errorf!(h, "checkout branch: {}", h.task(2));
    }
    if h.task(3)["worktree"] != false {
        errorf!(h, "no-worktree: {}", h.task(3));
    }
}

#[test]
fn TestDB_Placement_WorktreePathKeptAcrossRetryClearedOnCleanup() {
    let h = H::new();
    h.hook("s", "exit 7");
    db_start(&h, NO_RETRY);
    db_create(&h, "one", &[]);
    h.wait_status(1, "failed");
    let path = db_str(&h.task(1), "worktree_path");
    if path.is_empty() {
        fatalf!(h, "no worktree path: {}", h.task(1));
    }
    h.hook("s", "true");
    h.must_sakusen(&["retry", "1"]);
    h.wait_status(1, "completed");
    if db_str(&h.task(1), "worktree_path") != path {
        errorf!(h, "retry moved the worktree: {}", h.task(1));
    }
    h.must_sakusen(&["cleanup", "1"]);
    if !h.task(1)["worktree_path"].is_null() {
        errorf!(h, "cleanup left the path: {}", h.task(1));
    }
}

#[test]
fn TestDB_Progress_RetryRecordsItsOwnStart() {
    let h = H::new();
    h.hook("s", "exit 7");
    db_start(&h, NO_RETRY);
    db_create(&h, "one", &[]);
    h.wait_status(1, "failed");
    let failed = h.task(1);
    let first_start = db_str(&failed, "started_at");
    if first_start.is_empty() || db_str(&failed, "error_message").is_empty() {
        fatalf!(h, "failed run: {failed}");
    }
    h.hook("s", "true");
    h.must_sakusen(&["retry", "1"]);
    h.wait_status(1, "completed");
    let done = h.task(1);
    if db_str(&done, "started_at") == first_start
        || db_str(&done, "started_at").is_empty()
        || db_str(&done, "completed_at").is_empty()
        || !done["error_message"].is_null()
    {
        errorf!(h, "retried run: {done}, first start {first_start}");
    }
}

#[test]
fn TestDB_Status_RetryMergeOnlyFromMergeFailed() {
    let h = H::new();
    let ok = format!("{}/verify-ok", h.root);
    h.respond_default("done");
    let yaml = db_yaml(&h, "").replace(
        "on_complete: none\n",
        "on_complete: merge\n",
    );
    let yaml = yaml.replace(
        "  base_branch: main\n",
        &format!("  base_branch: main\n  verify_command: \"test -f {ok}\"\n"),
    );
    h.write_config(&yaml);
    h.start_daemon();
    db_create(&h, "one", &[]);
    h.wait_status(1, "merge-failed");
    let failed = h.task(1);
    if db_str(&failed, "error_message").is_empty() {
        errorf!(h, "merge-failed without message: {failed}");
    }
    h.write_file(&ok, "ok\n");
    h.must_sakusen(&["retry-merge", "1"]);
    h.wait_status(1, "completed");
    if !h.task(1)["error_message"].is_null() {
        errorf!(h, "merge retry kept the error: {}", h.task(1));
    }
    db_fails(&h, &["retry-merge", "1"], "not merge-failed");
    if h.task(1)["status"] != "completed" {
        errorf!(h, "rejected transition changed the task: {}", h.task(1));
    }
}

#[test]
fn TestDB_Reset_FullRetryDeletesAllStepRecords() {
    let h = H::new();
    h.hook("b", "exit 7");
    db_start(&h, NO_RETRY);
    db_create(&h, "two", &[]);
    h.wait_status(1, "failed");
    if db_outputs(&h, 1)["a"] != "done" {
        fatalf!(h, "outputs before retry: {}", db_outputs(&h, 1));
    }
    h.hook("b", "true");
    db_hold(&h, "a");
    h.must_sakusen(&["retry", "1"]);
    db_wait_held(&h);
    let held = h.task(1);
    if held["step_index"] != 0 {
        errorf!(h, "full retry must restart at the first step: {held}");
    }
    if db_outputs(&h, 1).get("a").is_some() {
        errorf!(h, "full retry kept a's output: {}", db_outputs(&h, 1));
    }
    db_release(&h);
    h.wait_status(1, "completed");
}

#[test]
fn TestDB_Reset_RetryAtStepKeepsEarlierOutputs() {
    let h = H::new();
    h.respond("a", "first-a");
    h.hook("b", "exit 7");
    db_start(&h, NO_RETRY);
    db_create(&h, "two", &[]);
    h.wait_status(1, "failed");
    h.hook("b", "true");
    h.must_sakusen(&["retry", "1", "--from-step", "b"]);
    h.wait_status(1, "completed");
    if h.step_output(1, "a").trim() != "first-a" {
        errorf!(h, "earlier output lost: {:?}", h.step_output(1, "a"));
    }
    let a_runs = h.stub_calls("step").iter().filter(|c| c.step == "a").count();
    if a_runs != 1 {
        errorf!(h, "step a ran {a_runs} times, want 1");
    }
}

#[test]
fn TestDB_Reset_ContinueReplacesWorkflowAndInput() {
    let h = H::new();
    db_start(&h, "");
    db_create(&h, "one", &[]);
    h.wait_status(1, "completed");
    h.must_sakusen(&["continue", "1", "-w", "alt", "--prompt", "second input"]);
    h.eventually(WAIT, "continue ran z", || {
        h.task(1)["status"] == "completed" && h.task(1)["workflow"] == "alt"
    });
    let task = h.task(1);
    if task["input"] != "second input" {
        errorf!(h, "input not replaced: {task}");
    }
    if db_outputs(&h, 1).get("s").is_some() {
        errorf!(h, "continue kept old step records: {}", db_outputs(&h, 1));
    }
    h.must_sakusen(&["continue", "1", "-w", "one"]);
    h.eventually(WAIT, "continue ran s", || {
        h.task(1)["status"] == "completed" && h.task(1)["workflow"] == "one"
    });
    if h.task(1)["input"] != "second input" {
        errorf!(h, "empty prompt replaced input: {}", h.task(1));
    }
}

#[test]
fn TestDB_Lists_ImagesAndCommitsRoundTrip() {
    let h = H::new();
    h.hook(
        "s",
        "echo work > work.txt\ngit add work.txt\ngit commit -q -m one\n",
    );
    h.respond_default("done");
    h.write_config(&db_yaml(&h, "").replace("on_complete: none", "on_complete: commit"));
    h.start_daemon();
    let image = format!("{}/shot.png", h.root);
    h.write_file(&image, "png\n");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({
            "input": "with images",
            "title": "t",
            "slug": "i",
            "workflow": "alt",
            "images": [image],
        }),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    h.wait_status(1, "completed");
    db_create(&h, "one", &[]);
    h.wait_status(2, "completed");
    let before = h.task(2);
    h.restart_daemon();
    let task = h.task(1);
    if task["images"] != json!([image]) {
        errorf!(h, "images: {task}");
    }
    let task = h.task(2);
    let commits = task["commits"].as_array().cloned().unwrap_or_default();
    if commits.is_empty() || commits.iter().any(|c| c.as_str().map(str::len) != Some(40)) {
        errorf!(h, "commits must list full hashes: {before}");
    }
    if task["commits"] != before["commits"] {
        errorf!(h, "commits changed across restart: {} {}", before, task);
    }
    let bare = h.task(2);
    if !bare["images"].is_null() {
        errorf!(h, "no images must read as absent: {bare}");
    }
}

#[test]
fn TestDB_Claim_PriorityOrderThenOldest() {
    let h = H::new();
    h.respond_default("done");
    h.write_config(
        &db_yaml(&h, "max_workers: 1\n").replace("poll_interval: 100ms", "poll_interval: 1h"),
    );
    h.start_daemon();
    for priority in ["low", "medium", "urgent", "high"] {
        db_create(&h, "one", &["-p", priority]);
    }
    let created = Instant::now();
    // Creation times need distinct seconds for the age tie-break to apply.
    h.eventually(WAIT, "clock past the earlier creations", || {
        created.elapsed() > Duration::from_millis(1100)
    });
    db_create(&h, "one", &["-p", "medium"]);
    h.restart_daemon();
    for id in 1..=5 {
        h.wait_status(id, "completed");
    }
    let order: Vec<String> = h
        .stub_calls("step")
        .iter()
        .map(|c| c.env.get("SAKUSEN_TASK_ID").cloned().unwrap_or_default())
        .collect();
    if order != ["3", "4", "2", "5", "1"] {
        errorf!(h, "claim order: {order:?}");
    }
}

#[test]
fn TestDB_Claim_NotBeforeStoredUtcAndHonored() {
    let h = H::new();
    db_start(&h, "");
    db_create(
        &h,
        "one",
        &["--not-before", "2099-01-01T02:00:00+02:00"],
    );
    db_create(&h, "one", &["--not-before", "2020-01-01T00:00:00Z"]);
    h.wait_status(2, "completed");
    let held = h.task(1);
    if held["not_before"] != FAR_FUTURE {
        errorf!(h, "not_before must read back in UTC: {held}");
    }
    h.consistently(Duration::from_secs(1), "held task stays pending", || {
        h.task(1)["status"] == "pending"
    });
}

#[test]
fn TestDB_Claim_WaitsForEveryBlockerToComplete() {
    let h = H::new();
    db_hold(&h, "a");
    h.respond_default("done");
    h.write_config(&db_yaml(&h, "").replace("poll_interval: 100ms", "poll_interval: 1h"));
    h.start_daemon();
    db_create(&h, "two", &[]);
    db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    db_create(&h, "alt", &[]);
    h.must_sakusen(&["depends-on", "add", "3", "2"]);
    h.must_sakusen(&["depends-on", "add", "3", "1"]);
    h.must_sakusen(&["depends-on", "rm", "3", "2"]);
    h.restart_daemon();
    db_wait_held(&h);
    h.consistently(Duration::from_secs(1), "blocked task stays pending", || {
        h.task(3)["status"] == "pending"
    });
    db_release(&h);
    h.wait_status(1, "completed");
    h.restart_daemon();
    h.wait_status(3, "completed");
}

#[test]
fn TestDB_Hibernation_MarkerSetThenClearedByStatusChange() {
    let h = H::new();
    h.write_global_config("tmux:\n  hibernate_after: 1s\n");
    db_paused_tmux(&h, "");
    let marker = || -> Value {
        let (text, _) = h
            .mcp()
            .must_call("list_tasks", json!({"all_projects": true}));
        serde_json::from_str::<Value>(&text).unwrap_or(Value::Null)["tasks"][0]["hibernated_at"]
            .clone()
    };
    h.eventually(WAIT, "marker set", || !marker().is_null());
    if h.task(1)["status"] != "tmux" {
        errorf!(h, "hibernation changed the status: {}", h.task(1));
    }
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    h.wait_status(1, "completed");
    if !marker().is_null() {
        errorf!(h, "marker survived leaving tmux");
    }
}

#[test]
fn TestDB_Dependency_RejectsSelfAndCycles() {
    let h = H::new();
    db_start(&h, "");
    for _ in 0..3 {
        db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    }
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    h.must_sakusen(&["depends-on", "add", "3", "2"]);
    db_fails(
        &h,
        &["depends-on", "add", "1", "3"],
        "adding this dependency would create a cycle",
    );
    db_fails(
        &h,
        &["depends-on", "add", "1", "1"],
        "a task cannot depend on itself",
    );
    if !h.task(1)["blocked_by"].is_null() {
        errorf!(h, "rejected edge stored: {}", h.task(1));
    }
}

#[test]
fn TestDB_Dependency_FailureCascadesTransitively() {
    let h = H::new();
    let root = &h.root;
    h.hook(
        "a",
        &format!(
            "touch {root}/started\nwhile [ ! -f {root}/release ]; do sleep 0.05; done\nexit 7\n"
        ),
    );
    db_start(&h, NO_RETRY);
    db_create(&h, "two", &[]);
    db_wait_held(&h);
    for _ in 0..3 {
        db_create(&h, "alt", &["--not-before", FAR_FUTURE]);
    }
    h.must_sakusen(&["depends-on", "add", "3", "2"]);
    h.must_sakusen(&["depends-on", "add", "4", "3"]);
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    db_release(&h);
    h.wait_status(1, "failed");
    for (id, blocker) in [(2, 1), (3, 2), (4, 3)] {
        h.wait_status(id, "failed");
        let message = db_str(&h.task(id), "error_message");
        if message != format!("blocker task #{blocker} failed") {
            errorf!(h, "task {id}: {message:?}");
        }
    }
    let ran = h.stub_calls("step").iter().filter(|c| c.step != "a").count();
    if ran != 0 {
        errorf!(h, "cascaded tasks must never run: {ran} calls");
    }
}

#[test]
fn TestDB_Dependency_MergeFailedBlockerDoesNotCascade() {
    let h = H::new();
    h.respond_default("done");
    let yaml = db_yaml(&h, "")
        .replace("on_complete: none\n", "on_complete: merge\n")
        .replace(
            "  base_branch: main\n",
            "  base_branch: main\n  verify_command: \"false\"\n",
        );
    h.write_config(&yaml);
    h.start_daemon();
    db_create(&h, "one", &[]);
    db_create(&h, "alt", &["--not-before", FAR_FUTURE]);
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    h.wait_status(1, "merge-failed");
    h.consistently(Duration::from_secs(1), "dependent stays pending", || {
        h.task(2)["status"] == "pending"
    });
}

#[test]
fn TestDB_Fanout_EdgesAndChildIdentity() {
    let h = H::new();
    h.hook(
        "inventory",
        r#"f="$(mktemp)"
cat > "$f" <<'JSON'
[{"slug":"one","title":"t1","input":"i1"},{"slug":"two","title":"t2","input":"i2"}]
JSON
cd "$SAKUSEN_PROJECT_PATH"
"$CONF_BIN" publish-items --file "$f" >/dev/null
"#,
    );
    db_hold(&h, "k");
    db_start(&h, "");
    db_create(&h, "fan", &[]);
    h.wait_status(1, "awaiting-children");
    let waits = h.task(1)["waits_on"].clone();
    if waits != json!([2, 3]) {
        fatalf!(h, "wait edges in id order: {waits}");
    }
    let parent = db_get(&h, 1, json!({}));
    let task = &parent["task"];
    let items = &task["published_items"]["inventory"];
    if items.as_array().map(Vec::len) != Some(2) {
        errorf!(h, "published items: {task}");
    }
    let kids = task["fanout_children"].as_array().cloned().unwrap_or_default();
    let slugs: Vec<&str> = kids.iter().filter_map(|c| c["slug"].as_str()).collect();
    if slugs != ["one", "two"] || kids[0]["attempts"] != 0 {
        errorf!(h, "children: {kids:?}");
    }
    let origin = db_get(&h, 2, json!({}))["task"]["fanout_parent"].clone();
    if origin["task_id"] != 1 || origin["step"] != "units" || origin["item"] != "one" {
        errorf!(h, "origin: {origin}");
    }
    db_release(&h);
    h.wait_status(1, "completed");
    if !h.task(1)["waits_on"].is_null() {
        errorf!(h, "edges survive resume: {}", h.task(1));
    }
    h.restart_daemon();
    let reloaded = db_get(&h, 1, json!({}));
    if reloaded["task"]["published_items"]["inventory"] != *items {
        errorf!(h, "published items lost: {}", reloaded["task"]);
    }
    h.must_sakusen(&["delete", "1", "--yes"]);
    if h.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(h, "parent survived delete");
    }
    let child = db_get(&h, 2, json!({}));
    if !child["task"]["fanout_parent"].is_null() {
        errorf!(h, "child keeps a deleted parent: {}", child["task"]);
    }
}

#[test]
fn TestDB_Steps_FailedStepStaysRunning() {
    let h = H::new();
    h.respond("a", "orig");
    h.hook("b", "exit 7");
    db_start(&h, NO_RETRY);
    db_create(&h, "two", &[]);
    h.wait_status(1, "failed");
    if db_step_status(&h, 1, "b") != "running" {
        errorf!(h, "ordinary failed step: {}", db_step_status(&h, 1, "b"));
    }
    if db_outputs(&h, 1).get("b").is_some() {
        errorf!(h, "only completed steps list outputs: {}", db_outputs(&h, 1));
    }
    let empty = h.sakusen(&["step-output", "1", "--step", "nope"]);
    if !empty.stdout.trim().is_empty() {
        errorf!(h, "missing step must read empty: {}", empty.stdout);
    }
}

#[test]
fn TestDB_Steps_RunningOutputReplacedAndAppended() {
    let h = H::new();
    db_hold(&h, "a");
    db_start(&h, "");
    db_create(&h, "two", &[]);
    db_wait_held(&h);
    let mcp = h.mcp();
    let write = |output: &str, mode: &str| {
        let (text, is_err) = mcp.must_call(
            "update_step_output",
            json!({"task_id": 1, "step_name": "a", "output": output, "mode": mode}),
        );
        if is_err || text != "ok" {
            errorf!(h, "update_step_output {mode}: {is_err} {text}");
        }
    };
    write("old", "replace");
    write("first", "replace");
    write("second", "append");
    db_release(&h);
    h.wait_status(1, "completed");
    if h.step_output(1, "a").trim() != "first\nsecond" {
        errorf!(h, "output: {:?}", h.step_output(1, "a"));
    }
}

#[test]
fn TestDB_Chat_LatestSessionRecordedAndDroppedByRetry() {
    let h = H::new();
    let log = format!("{}/seen", h.root);
    h.hook(
        "x",
        &format!(
            "printf '%s\\n' \"${{SAKUSEN_SESSION_ID-none}}\" >> {log}\n{SENTINEL_THEN_SLEEP}"
        ),
    );
    db_start(&h, "");
    db_create(&h, "tm", &[]);
    h.wait_status(1, "tmux");
    h.eventually(WAIT, "session recorded", || {
        h.task(1)["latest_chat"]["session_id"] == "sess-1"
    });
    let chat = h.task(1)["latest_chat"].clone();
    if chat["step_name"] != "x" {
        errorf!(h, "chat: {chat}");
    }
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    h.wait_status(1, "completed");
    h.must_sakusen(&["continue", "1", "-w", "tm"]);
    h.eventually(WAIT, "second spawn", || {
        fs::read_to_string(&log)
            .map(|s| s.lines().count() == 2)
            .unwrap_or(false)
    });
    let seen = fs::read_to_string(&log).unwrap_or_default();
    if seen.lines().nth(1) != Some("none") {
        errorf!(h, "a reset resumed a deleted chat: {seen:?}");
    }
}

#[test]
fn TestDB_Track_CreationRules() {
    let h = H::new();
    db_start(&h, "");
    db_fails(&h, &["tracks", "create", "   "], "track name is required");
    db_fails(
        &h,
        &["tracks", "create", "123"],
        r#"track slug "123" cannot be purely numeric (numeric references resolve as track IDs)"#,
    );
    h.must_sakusen(&["tracks", "create", "Dup"]);
    db_fails(
        &h,
        &["tracks", "create", "Dup"],
        r#"track "dup" already exists in this scope"#,
    );
    h.must_sakusen(&["tracks", "create", "Only"]);
    db_fails(
        &h,
        &["tracks", "create", "G2", "--global", "--parent", "2"],
        "belongs to a different project",
    );
    db_fails(
        &h,
        &["tracks", "create", "X", "--parent", "9999"],
        "track #9999 not found",
    );
    h.must_sakusen(&["tracks", "create", "T0"]);
    for i in 1..10 {
        let (name, parent) = (format!("T{i}"), format!("t{}", i - 1));
        h.must_sakusen(&["tracks", "create", &name, "--parent", &parent]);
    }
    db_fails(
        &h,
        &["tracks", "create", "T10", "--parent", "t9"],
        "track chain would exceed max depth 10",
    );
}

#[test]
fn TestDB_Track_ContextModesAndScopeResolution() {
    let h = H::new();
    db_start(&h, "");
    h.must_sakusen(&["tracks", "create", "Shared", "--global", "-c", "global"]);
    h.must_sakusen(&["tracks", "create", "Shared"]);
    let local = h.sakusen_json(&["tracks", "show", "shared", "--json"]);
    if local["track"]["project_id"].is_null() {
        errorf!(h, "project track must shadow the global one: {local}");
    }
    h.must_sakusen(&["tracks", "set-context", "shared", "first", "--append"]);
    h.must_sakusen(&["tracks", "set-context", "shared", "second", "--append"]);
    let track = h.sakusen_json(&["tracks", "show", "shared", "--json"]);
    if !db_str(&track, "rendered_context").contains("first\n\nsecond") {
        errorf!(h, "append: {track}");
    }
    h.must_sakusen(&["tracks", "set-context", "shared", "only"]);
    let track = h.sakusen_json(&["tracks", "show", "shared", "--json"]);
    let rendered = db_str(&track, "rendered_context");
    if !rendered.contains("only") || rendered.contains("first") {
        errorf!(h, "replace: {track}");
    }
}

#[test]
fn TestDB_Routine_InteractivePauseSurvivesReconcileUntilConfigChanges() {
    let h = H::new();
    let routines = |paused: bool| {
        format!(
            "routines:\n  - {{name: r, workflow: one, cadence: \"@daily\", paused: {paused}}}\n  - {{name: od, workflow: one}}\n"
        )
    };
    db_start(&h, &routines(false));
    h.must_sakusen(&["routines", "list"]);
    h.must_sakusen(&["routines", "pause", "r"]);
    h.restart_daemon();
    h.must_sakusen(&["routines", "list"]);
    if db_routine(&h, "r")["paused"] != true {
        errorf!(h, "interactive pause lost: {}", db_routine(&h, "r"));
    }
    h.write_config(&db_yaml(&h, &routines(true)));
    h.must_sakusen(&["routines", "list"]);
    h.write_config(&db_yaml(&h, &routines(false)));
    h.must_sakusen(&["routines", "list"]);
    if db_routine(&h, "r")["paused"] != false {
        errorf!(h, "declared change must win: {}", db_routine(&h, "r"));
    }
    let manual = db_routine(&h, "od");
    if manual.is_null() || manual["paused"] != false {
        errorf!(h, "cadence-less routine keeps a record: {manual}");
    }
}

#[test]
fn TestDB_Routine_RemovalKeepsRunsAndReappearanceRestoresThem() {
    let h = H::new();
    let declared = "routines:\n  - {name: r, workflow: one}\n";
    db_start(&h, declared);
    h.must_sakusen(&["routines", "run", "r"]);
    h.wait_status(1, "completed");
    let linked = db_routine(&h, "r");
    if linked["last_task_id"] != 1 {
        errorf!(h, "latest run: {linked}");
    }
    h.write_config(&db_yaml(&h, ""));
    h.must_sakusen(&["routines", "list"]);
    if !db_routine(&h, "r").is_null() {
        errorf!(h, "removed routine still listed");
    }
    if h.task(1)["status"] != "completed" {
        errorf!(h, "run lost with its routine: {}", h.task(1));
    }
    h.write_config(&db_yaml(&h, declared));
    h.must_sakusen(&["routines", "list"]);
    if db_routine_runs(&h, "r") != vec![1] {
        errorf!(h, "history not restored: {:?}", db_routine_runs(&h, "r"));
    }
    h.must_sakusen(&["routines", "run", "r"]);
    h.wait_status(2, "completed");
    if db_routine_runs(&h, "r") != vec![2, 1] {
        errorf!(h, "runs newest first: {:?}", db_routine_runs(&h, "r"));
    }
}

#[test]
fn TestDB_RoutineClaim_MissedSlotsFireOnceAtStartup() {
    let h = H::new();
    db_start(&h, "routines:\n  - {name: r, workflow: one, cadence: \"@every 1s\"}\n");
    h.must_sakusen(&["routines", "list"]);
    h.stop_daemon();
    let stopped = Instant::now();
    h.eventually(WAIT, "slots elapse", || {
        stopped.elapsed() > Duration::from_millis(1300)
    });
    h.start_daemon();
    h.eventually(WAIT, "catch-up fire", || db_routine_runs(&h, "r").len() == 1);
    h.consistently(Duration::from_millis(500), "one fire per pass", || {
        db_routine_runs(&h, "r").len() == 1
    });
}

#[test]
fn TestDB_RoutineClaim_AfterConsumesUpstreamRunOnce() {
    let h = H::new();
    db_start(&h, "routines:\n  - {name: up, workflow: one}\n");
    h.must_sakusen(&["routines", "run", "up"]);
    h.wait_status(1, "completed");
    h.write_config(&db_yaml(
        &h,
        "routines:\n  - {name: up, workflow: one}\n  - {name: down, workflow: alt, after: up}\n",
    ));
    h.must_sakusen(&["routines", "list"]);
    h.restart_daemon();
    h.consistently(Duration::from_secs(2), "earlier run does not fire", || {
        db_routine_runs(&h, "down").is_empty()
    });
    h.must_sakusen(&["routines", "run", "up"]);
    h.wait_status(2, "completed");
    h.restart_daemon();
    h.eventually(WAIT, "completion fires once", || {
        db_routine_runs(&h, "down").len() == 1
    });
    h.restart_daemon();
    h.consistently(Duration::from_secs(2), "consumed run stays consumed", || {
        db_routine_runs(&h, "down").len() == 1
    });
}

#[test]
fn TestDB_Delete_RemovesDependentRecords() {
    let h = H::new();
    db_start(&h, "");
    db_create(&h, "two", &[]);
    h.wait_status(1, "completed");
    db_create(&h, "one", &["--not-before", FAR_FUTURE]);
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    h.must_sakusen(&["delete", "1", "--yes"]);
    if h.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(h, "task survived delete");
    }
    if !h.task(2)["blocked_by"].is_null() {
        errorf!(h, "edge survived delete: {}", h.task(2));
    }
    let (text, is_err) = h
        .mcp()
        .must_call("get_task", json!({"task_id": 1, "include_step_outputs": true}));
    if !is_err || text.contains("done") {
        errorf!(h, "step records survived delete: {is_err} {text}");
    }
}

#[test]
fn TestDB_Delete_RoutineLatestRunClearsReference() {
    let h = H::new();
    db_start(&h, "routines:\n  - {name: r, workflow: one}\n");
    h.must_sakusen(&["routines", "run", "r"]);
    h.wait_status(1, "completed");
    let out = h.sakusen(&["delete", "1", "--yes"]);
    if out.code != 0 {
        fatalf!(h, "delete latest run: {}", db_combined(&out));
    }
    if h.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(h, "task survived delete");
    }
    if !db_routine(&h, "r")["last_task_id"].is_null() {
        errorf!(h, "reference survived: {}", db_routine(&h, "r"));
    }
}

#[test]
fn TestDB_Time_RoutineDueComparedInUtc() {
    let h = H::with_env([("TZ", "America/Los_Angeles")]);
    db_start(
        &h,
        "routines:\n  - {name: r, workflow: one, cadence: \"@every 1h\"}\n",
    );
    h.must_sakusen(&["routines", "list"]);
    h.stop_daemon();
    let observed = thread::scope(|s| {
        let daemon = s.spawn(|| h.sakusen_env([("TZ", "Asia/Tokyo")], &["daemon", "start"]));
        let observed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            h.eventually(WAIT, "daemon reachable", || {
                h.sakusen(&["routines", "list"]).code == 0
            });
            let mut stayed = true;
            h.consistently(Duration::from_secs(2), "future slot stays future", || {
                stayed = db_routine_runs(&h, "r").is_empty();
                true
            });
            stayed
        }));
        h.sakusen(&["daemon", "stop"]);
        let _ = daemon.join();
        observed
    });
    match observed {
        Ok(true) => {}
        Ok(false) => errorf!(h, "a future slot fired after the zone changed"),
        Err(p) => std::panic::resume_unwind(p),
    }
}

#[test]
fn TestDB_Time_StoredTimesReadBackInUtc() {
    let h = H::with_env([("TZ", "Asia/Tokyo")]);
    db_start(&h, "");
    db_create(&h, "one", &[]);
    h.wait_status(1, "completed");
    let t = h.task(1);
    for key in ["created_at", "started_at", "completed_at"] {
        let v = db_str(&t, key);
        if !v.ends_with('Z') {
            errorf!(h, "{key} = {v:?}, want a UTC time under a +09:00 zone");
        }
    }
}

#[test]
fn TestDB_Retry_CountersPersistAndClearOnManualRetry() {
    let h = H::new();
    let first = format!("{}/first-run-done", h.root);
    h.hook(
        "s",
        &format!("if [ ! -f {first} ]; then echo 'API Error: 529 overloaded'; exit 1; fi\n"),
    );
    db_start(
        &h,
        "retry: {max_attempts: 1, backoff_min: 1s, backoff_max: 1s}\n",
    );
    db_create(&h, "one", &[]);
    h.wait_status(1, "failed");
    let t = h.task(1);
    if t["step_attempts"] != 1 || t["last_failure_class"] != "transient" {
        errorf!(h, "after the attempts ran out: {t}");
    }
    if !db_str(&t, "error_message").contains("giving up after 2 attempts") {
        errorf!(h, "error message: {t}");
    }
    h.write_file(&first, "");
    h.must_sakusen(&["retry", "1"]);
    h.wait_status(1, "completed");
    let t = h.task(1);
    if !t["step_attempts"].is_null() || !t["last_failure_class"].is_null() {
        errorf!(h, "counters survived a manual retry: {t}");
    }
}

#[test]
fn TestDB_HeadlessChat_HiddenFromLatestChatAndRestartMarked() {
    let h = H::new();
    let failed = format!("{}/h-failed", h.root);
    h.hook(
        "h",
        &format!("if [ ! -f {failed} ]; then touch {failed}; exit 1; fi\n"),
    );
    db_start(&h, NO_RETRY);
    db_create(&h, "hres", &[]);
    h.wait_status(1, "failed");
    let logs = h.must_sakusen(&["logs", "1"]);
    if !logs.contains("=== Step h: starting fresh agent session (no recorded session) ===") {
        errorf!(h, "first run did not record a session: {logs}");
    }
    if !h.task(1)["latest_chat"].is_null() {
        errorf!(
            h,
            "a headless session is reported as the latest chat: {}",
            h.task(1)
        );
    }
    h.must_sakusen(&["retry", "1"]);
    h.wait_status(1, "completed");
    let logs = h.must_sakusen(&["logs", "1"]);
    if !logs.contains("=== Step h: starting fresh agent session (explicit restart) ===") {
        errorf!(h, "retry left no restart marker: {logs}");
    }
    if !h.task(1)["latest_chat"].is_null() {
        errorf!(h, "latest chat after retry: {}", h.task(1));
    }
}

#[test]
fn TestDB_AgentProcess_RecordedGroupStoppedAfterCrash() {
    let h = H::new();
    let first = format!("{}/first-run", h.root);
    h.hook(
        "s",
        &format!("if [ ! -f {first} ]; then touch {first}; sleep 90; fi\n"),
    );
    db_start(&h, "");
    db_create(&h, "one", &[]);
    let needle = format!("{}/responses/step-s.hook.sh", h.root);
    // The hook has marked its first run, so it is past exec and the rerun
    // after the restart returns at once.
    h.eventually(WAIT, "agent running", || {
        std::path::Path::new(&first).exists() && !h.processes_mentioning(&needle).is_empty()
    });
    h.kill_daemon();
    if h.processes_mentioning(&needle).is_empty() {
        fatalf!(
            h,
            "the agent died with the daemon, so nothing is left to reap"
        );
    }
    h.start_daemon();
    h.eventually(WAIT, "orphaned agent stopped", || {
        h.processes_mentioning(&needle).is_empty()
    });
    h.wait_status(1, "completed");
}

#[test]
fn TestDB_Verify_NoteAndFixMarkerReported() {
    let h = H::new();
    h.hook("s", "echo work > work.txt\n");
    h.respond_default("done");
    h.write_config(
        &db_yaml(&h, "")
            .replace("on_complete: none", "on_complete: merge")
            .replace(
                "  base_branch: main\n",
                "  base_branch: main\n  verify_command: \"false\"\n  verify_on_failure: fix_task\n  verify_fix_workflow: alt\n",
            ),
    );
    h.start_daemon();
    db_create(&h, "one", &[]);
    h.wait_status(1, "completed");
    let merged = h.task(1);
    let note = db_str(&merged, "verify_note");
    if !note.starts_with("Verify note: `false`") || !note.contains("Fix task: #2") {
        errorf!(h, "verify note: {merged}");
    }
    if !merged["verify_fix_for"].is_null() {
        errorf!(h, "merged task marked as a fix task: {merged}");
    }
    h.eventually(WAIT, "fix task created", || {
        h.sakusen(&["tasks", "2", "--json"]).code == 0
    });
    let fix = h.task(2);
    if fix["verify_fix_for"] != 1 || fix["workflow"] != "alt" {
        errorf!(h, "fix task: {fix}");
    }
}

const DYN_FIRST: &str =
    "steps:\n  - {name: d1, prompt: go, summarization_strategy: last_message}\n";
const DYN_SECOND: &str =
    "steps:\n  - {name: d2, prompt: go, summarization_strategy: last_message}\n";

#[test]
fn TestDB_DynamicWorkflow_StoredWithTaskAndReplacedBeforeStart() {
    let h = H::new();
    db_start(&h, "");
    let mcp = h.mcp();
    let (text, is_err) = mcp.must_call(
        "create_task",
        json!({"title": "dyn", "slug": "dyn", "input": "go", "workflow_yaml": DYN_FIRST, "not_before": FAR_FUTURE}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    h.wait_status(1, "pending");
    if h.task(1)["workflow"] != "dynamic:1" {
        errorf!(h, "workflow name: {}", h.task(1));
    }
    let (text, is_err) = mcp.must_call(
        "update_task",
        json!({"task_id": 1, "workflow_yaml": DYN_SECOND}),
    );
    if is_err {
        fatalf!(h, "replace before start: {text}");
    }
    let (text, is_err) = mcp.must_call(
        "update_task",
        json!({"task_id": 1, "clear_not_before": true}),
    );
    if is_err {
        fatalf!(h, "clear not_before: {text}");
    }
    h.wait_status(1, "completed");
    let steps: Vec<String> = h.stub_calls("step").into_iter().map(|c| c.step).collect();
    if steps != vec!["d2".to_string()] {
        errorf!(h, "ran steps {steps:?}, want the replaced definition only");
    }
    let copy = fs::read_to_string(format!("{}/.sakusen/logs/1/workflow.yml", h.project_dir))
        .unwrap_or_default();
    if copy != DYN_SECOND {
        errorf!(h, "stored definition {copy:?}, want {DYN_SECOND:?}");
    }
}
