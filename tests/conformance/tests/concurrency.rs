#![allow(non_snake_case)]
use conformance::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

const CONC_WAIT: Duration = Duration::from_secs(45);
/// Keeps later poll passes out of a test, leaving only the startup pass.
const CONC_HOUR: &str = "1h";
const CONC_FAR_FUTURE: &str = "--not-before=2099-01-01T00:00:00Z";
const CONC_WORKFLOW: &str = "{name: w, steps: [{name: work, prompt: p}]}";

/// A stub-agent config. Each workflow is a YAML flow mapping.
fn conc_yaml(h: &H, poll: &str, top: &str, workflows: &[&str]) -> String {
    let stub = &h.stub_path;
    let mut b = format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\npoll_interval: {poll}\ngit:\n  base_branch: main\n"
    );
    if !top.contains("on_complete:") {
        b.push_str("on_complete: none\n");
    }
    if !top.is_empty() {
        b.push_str(top);
        b.push('\n');
    }
    b.push_str("workflows:\n");
    for w in workflows {
        b.push_str(&format!("  - {w}\n"));
    }
    b
}

/// Unwraps a joined thread, keeping the marker of a failure raised inside it.
fn conc_join<T>(joined: std::thread::Result<T>) -> T {
    match joined {
        Ok(v) => v,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

/// Runs `f(0..n)` on one thread each and returns the results in index order.
fn conc_burst<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let f = &f;
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..n).map(|i| s.spawn(move || f(i))).collect();
        handles
            .into_iter()
            .map(|handle| conc_join(handle.join()))
            .collect()
    })
}

fn conc_parse_id(text: &str) -> Option<i64> {
    let rest = text.split_once('#')?.1;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Fails the test unless `out` succeeded and names a task ID.
fn conc_id(h: &H, out: &Output) -> i64 {
    if out.code != 0 {
        fatalf!(
            h,
            "command failed: exit {} stderr {:?}",
            out.code,
            out.stderr
        );
    }
    match conc_parse_id(&out.stdout) {
        Some(id) => id,
        None => fatalf!(h, "no task ID in {:?}", out.stdout),
    }
}

fn conc_want_unique(h: &H, ids: &[i64]) {
    let unique: HashSet<_> = ids.iter().collect();
    if unique.len() != ids.len() {
        errorf!(h, "task IDs repeat: {ids:?}");
    }
}

fn conc_title(h: &H, id: i64) -> String {
    h.task(id)["title"].as_str().unwrap_or("").to_string()
}

fn conc_gates(h: &H) -> String {
    format!("{}/gates", h.root)
}

/// Parks each run of `step` until its release gate exists, keyed by task ID.
fn conc_hold(h: &H, step: &str) {
    conc_hold_then(h, step, "");
}

/// Like `conc_hold`, running `tail` once released.
fn conc_hold_then(h: &H, step: &str, tail: &str) {
    let dir = conc_gates(h);
    h.hook(
        step,
        &format!(
            r#"mkdir -p "{dir}"
touch "{dir}/started-$SAKUSEN_TASK_ID"
i=0
while [ ! -e "{dir}/release-$SAKUSEN_TASK_ID" ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done
{tail}
"#
        ),
    );
}

fn conc_release(h: &H, id: i64) {
    h.write_file(&format!("{}/release-{id}", conc_gates(h)), "go\n");
}

/// Task IDs whose held step has started.
fn conc_started(h: &H) -> HashSet<i64> {
    let Ok(entries) = fs::read_dir(conc_gates(h)) else {
        return HashSet::new();
    };
    entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("started-")
                .and_then(|id| id.parse().ok())
        })
        .collect()
}

fn conc_wait_started(h: &H, id: i64) {
    h.eventually(CONC_WAIT, &format!("task {id} to start"), || {
        conc_started(h).contains(&id)
    });
}

fn conc_step_calls(h: &H, id: i64, step: &str) -> usize {
    let id = id.to_string();
    h.stub_calls("step")
        .iter()
        .filter(|c| c.step == step && c.env.get("SAKUSEN_TASK_ID") == Some(&id))
        .count()
}

/// Lines appended by hooks that saw a broken exclusion.
fn conc_violations(h: &H) -> String {
    fs::read_to_string(format!("{}/violations", h.root)).unwrap_or_default()
}

/// Holds one of `slots` atomic slots for a moment, logging a violation when
/// none is free.
fn conc_slot_script(h: &H, slots: usize) -> String {
    let root = &h.root;
    format!(
        r#"held=
for n in $(seq 1 {slots}); do
  if mkdir "{root}/slot-$n" 2>/dev/null; then held=$n; break; fi
done
if [ -z "$held" ]; then echo "$SAKUSEN_TASK_ID/$SAKUSEN_STEP" >> "{root}/violations"; exit 0; fi
sleep 0.2
rmdir "{root}/slot-$held"
"#
    )
}

#[test]
fn TestConc_Create_BurstRepliesMatchCallers() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    h.start_daemon();

    let ids = conc_burst(16, |i| {
        let title = format!("job-{i}");
        let out = h.sakusen(&["create", "--title", &title, CONC_FAR_FUTURE, "input"]);
        (out.code, conc_parse_id(&out.stdout))
    });
    let mut created = Vec::new();
    for (i, (code, id)) in ids.iter().enumerate() {
        let Some(id) = id.filter(|_| *code == 0) else {
            errorf!(h, "create {i}: exit {code}, id {id:?}");
            continue;
        };
        created.push(id);
        let title = conc_title(&h, id);
        if title != format!("job-{i}") {
            errorf!(h, "caller {i} was told task {id}, titled {title:?}");
        }
    }
    conc_want_unique(&h, &created);
}

#[test]
fn TestConc_Edit_ReadersSeeOwnWrites() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    h.start_daemon();
    for i in 1..=6 {
        h.must_sakusen(&["create", "--title", &format!("t{i}"), CONC_FAR_FUTURE, "x"]);
    }

    let mismatches = conc_burst(6, |i| {
        let id = (i + 1).to_string();
        let mut bad = Vec::new();
        for round in 0..4 {
            let title = format!("task-{id}-round-{round}");
            let edit = h.sakusen(&["edit", &id, "--title", &title]);
            let read = h.sakusen(&["tasks", &id, "--json"]);
            let got: Value = serde_json::from_str(&read.stdout).unwrap_or(Value::Null);
            if edit.code != 0 || got["title"] != json!(title) {
                bad.push(format!(
                    "task {id} round {round}: edit exit {} stderr {:?}, title {}",
                    edit.code, edit.stderr, got["title"]
                ));
            }
        }
        bad
    });
    for line in mismatches.into_iter().flatten() {
        errorf!(h, "{line}");
    }
}

#[test]
fn TestConc_MCP_SharedClientPairsReplies() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    h.start_daemon();
    for i in 1..=8 {
        h.must_sakusen(&[
            "create",
            "--title",
            &format!("job-{i}"),
            CONC_FAR_FUTURE,
            "x",
        ]);
    }
    let mcp = h.mcp();

    let replies = conc_burst(16, |i| {
        let id = (i % 8 + 1) as i64;
        (id, mcp.call("get_task", json!({"task_id": id})))
    });
    for (id, reply) in replies {
        let Ok((text, false)) = &reply else {
            errorf!(h, "get_task {id}: {reply:?}");
            continue;
        };
        let got: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let task = &got["task"];
        if task["id"] != json!(id) || task["title"] != json!(format!("job-{id}")) {
            errorf!(h, "get_task {id} answered with {text}");
        }
    }
}

#[test]
fn TestConc_MCP_ClientsCreateDistinctTasks() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    h.start_daemon();
    let clients: Vec<Mcp> = (0..4).map(|_| h.mcp()).collect();

    let replies = conc_burst(clients.len(), |c| {
        (0..3)
            .map(|n| {
                let title = format!("client-{c}-job-{n}");
                let args = json!({"title": title, "input": "x", "workflow": "w",
                    "not_before": "2099-01-01T00:00:00Z"});
                (title, clients[c].call("create_task", args))
            })
            .collect::<Vec<_>>()
    });
    let mut ids = Vec::new();
    for (title, reply) in replies.into_iter().flatten() {
        let Ok((text, false)) = &reply else {
            errorf!(h, "create_task {title}: {reply:?}");
            continue;
        };
        let got: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let Some(id) = got["id"].as_i64() else {
            errorf!(h, "create_task {title}: no id in {text}");
            continue;
        };
        ids.push(id);
        if conc_title(&h, id) != title {
            errorf!(h, "client wanting {title:?} was told task {id}");
        }
    }
    conc_want_unique(&h, &ids);
}

/// `sakusen daemon workers` stdout, or the empty string on a failure.
fn conc_workers(h: &H) -> String {
    let out = h.sakusen(&["daemon", "workers"]);
    if out.code == 0 { out.stdout } else { String::new() }
}

#[test]
fn TestConc_Workers_DaemonWorkersReportsSlotsInUse() {
    let h = H::new();
    let out = h.sakusen(&["daemon", "workers"]);
    if out.code != 1 || !out.stderr.contains("failed to connect to daemon") {
        errorf!(h, "no daemon: exit {}, stderr {:?}", out.code, out.stderr);
    }

    let yaml = conc_yaml(&h, "100ms", "max_workers: 2", &[CONC_WORKFLOW]);
    h.write_config(&yaml);
    let other = h.add_project(&yaml);
    conc_hold(&h, "work");
    h.start_daemon();
    let want = |n: usize| format!("{n}/2 workers\n");

    let got = conc_workers(&h);
    if got != want(0) {
        errorf!(h, "idle daemon: got {got:?}, want {:?}", want(0));
    }
    // The daemon keeps the limit it started with.
    h.write_config(&conc_yaml(&h, "100ms", "max_workers: 5", &[CONC_WORKFLOW]));
    let got = conc_workers(&h);
    if got != want(0) {
        errorf!(h, "after the config changed: got {got:?}, want {:?}", want(0));
    }

    let create = |dir: &str| conc_id(&h, &h.sakusen_in(dir, &["create", "--title", "t", "--no-worktree", "x"]));
    let a = create(&h.project_dir);
    conc_wait_started(&h, a);
    h.eventually(CONC_WAIT, "1/2 workers", || conc_workers(&h) == want(1));
    let b = create(&other);
    conc_wait_started(&h, b);
    h.eventually(CONC_WAIT, "2/2 workers", || conc_workers(&h) == want(2));
    let c = create(&h.project_dir);
    h.consistently(Duration::from_millis(500), "2/2 workers while a task queues", || {
        conc_workers(&h) == want(2)
    });

    conc_release(&h, a);
    conc_release(&h, b);
    conc_wait_started(&h, c);
    conc_release(&h, c);
    for id in [a, b, c] {
        h.wait_status_in(id, "completed", CONC_WAIT);
    }
    h.eventually(CONC_WAIT, "0/2 workers", || conc_workers(&h) == want(0));
}

#[test]
fn TestConc_Workers_BurstHoldsLimitAcrossProjects() {
    let h = H::new();
    let yaml = conc_yaml(&h, "100ms", "max_workers: 2", &[CONC_WORKFLOW]);
    h.write_config(&yaml);
    let other = h.add_project(&yaml);
    conc_hold(&h, "work");
    h.start_daemon();

    let total = 6;
    let ids = conc_burst(total, |i| {
        let dir = if i % 2 == 0 { &h.project_dir } else { &other };
        conc_id(
            &h,
            &h.sakusen_in(dir, &["create", "--title", "t", "--no-worktree", "x"]),
        )
    });
    conc_want_unique(&h, &ids);

    let mut released: Vec<i64> = Vec::new();
    while released.len() < total {
        let want = total.min(released.len() + 2);
        h.eventually(CONC_WAIT, &format!("{want} steps started"), || {
            conc_started(&h).len() >= want
        });
        h.consistently(
            Duration::from_millis(500),
            "no step starts beyond the worker limit",
            || conc_started(&h).len() <= want,
        );
        let next = conc_started(&h)
            .into_iter()
            .find(|id| !released.contains(id));
        let Some(next) = next else {
            fatalf!(h, "no unreleased step among {:?}", conc_started(&h));
        };
        conc_release(&h, next);
        released.push(next);
    }
    for id in ids {
        h.wait_status_in(id, "completed", CONC_WAIT);
        let n = conc_step_calls(&h, id, "work");
        if n != 1 {
            errorf!(h, "task {id}: step launched {n} times, want 1");
        }
    }
}

#[test]
fn TestConc_Lock_ExclusiveBurstNeverOverlaps() {
    let h = H::new();
    h.write_config(&conc_yaml(
        &h,
        "100ms",
        "max_workers: 4",
        &["{name: excl, worktree: false, exclusive_workdir: true, steps: [{name: sync, prompt: p}]}"],
    ));
    h.hook("sync", &conc_slot_script(&h, 1));
    h.start_daemon();

    let ids = conc_burst(4, |_| {
        conc_id(
            &h,
            &h.sakusen(&["create", "--title", "t", "-w", "excl", "x"]),
        )
    });
    for id in &ids {
        h.wait_status_in(id, "completed", CONC_WAIT);
    }
    let violations = conc_violations(&h);
    if !violations.is_empty() {
        errorf!(h, "exclusive tasks overlapped: {violations}");
    }
}

/// Starts are staggered because overlapping first-time `git worktree add` runs
/// in one repository can fail.
#[test]
fn TestConc_Worktrees_LiveTasksKeepDistinctCheckouts() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, "100ms", "max_workers: 6", &[CONC_WORKFLOW]));
    conc_hold(&h, "work");
    h.start_daemon();

    let mut ids = Vec::new();
    for i in 0..6 {
        let title = format!("job {i}");
        let id = conc_id(&h, &h.sakusen(&["create", "--title", &title, "x"]));
        conc_wait_started(&h, id);
        ids.push(id);
    }
    conc_want_unique(&h, &ids);
    let cwds: HashSet<String> = h.stub_calls("step").into_iter().map(|c| c.cwd).collect();
    if cwds.len() != ids.len() {
        errorf!(h, "want {} distinct checkouts, got {cwds:?}", ids.len());
    }
    if cwds.contains(&h.project_dir) {
        errorf!(h, "a task ran in the project root: {cwds:?}");
    }
    let branches: HashSet<String> = ids
        .iter()
        .map(|id| h.task(id)["branch"].as_str().unwrap_or("").to_string())
        .collect();
    if branches.len() != ids.len() || branches.contains("") {
        errorf!(h, "branches are not distinct: {branches:?}");
    }
    conc_burst(ids.len(), |i| conc_release(&h, ids[i]));
    for id in &ids {
        h.wait_status_in(id, "completed", CONC_WAIT);
    }
}

/// Each branch waits for all the others to start, so every worktree must be
/// provisioned while the first agents are already running.
#[test]
fn TestConc_Isolated_BranchesProvisionTogether() {
    let h = H::new();
    let names = ["b1", "b2", "b3", "b4", "b5", "b6"];
    let branches = names
        .map(|n| format!("{{name: {n}, prompt: x}}"))
        .join(", ");
    let workflow = format!(
        "{{name: g, steps: [{{name: fan, parallel: {{isolation: worktree, branches: [{branches}]}}}}]}}"
    );
    h.write_config(&conc_yaml(&h, "100ms", "max_workers: 8", &[&workflow]));
    let dir = format!("{}/rendezvous", h.root);
    for name in names {
        h.hook(
            name,
            &format!(
                r#"mkdir -p "{dir}"
touch "{dir}/$SAKUSEN_STEP"
i=0
until [ "$(ls "{dir}" | wc -l)" -ge {} ]; do
  i=$((i+1)); [ $i -lt 600 ] || exit 1; sleep 0.05
done
"#,
                names.len()
            ),
        );
    }
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "t", "-w", "g", "x"]);
    h.wait_status_in(1, "completed", CONC_WAIT);
    let cwds: HashSet<String> = h.stub_calls("step").into_iter().map(|c| c.cwd).collect();
    if cwds.len() != names.len() {
        errorf!(
            h,
            "want {} distinct branch checkouts, got {cwds:?}",
            names.len()
        );
    }
}

#[test]
fn TestConc_Isolated_GroupsFinishUnderTightLimit() {
    let h = H::new();
    let names = ["a", "b", "c"];
    let branches = names
        .map(|n| format!("{{name: {n}, prompt: x}}"))
        .join(", ");
    let workflow = format!(
        "{{name: g, steps: [{{name: fan, parallel: {{isolation: worktree, branches: [{branches}]}}}}]}}"
    );
    let yaml = conc_yaml(&h, "100ms", "max_workers: 2", &[&workflow]);
    h.write_config(&yaml);
    let repos = [
        h.project_dir.clone(),
        h.add_project(&yaml),
        h.add_project(&yaml),
    ];
    for name in names {
        h.hook(name, &conc_slot_script(&h, 2));
    }
    h.start_daemon();

    let ids = conc_burst(repos.len(), |i| {
        conc_id(
            &h,
            &h.sakusen_in(&repos[i], &["create", "--title", "t", "-w", "g", "x"]),
        )
    });
    for id in &ids {
        h.wait_status_in(id, "completed", CONC_WAIT);
    }
    let violations = conc_violations(&h);
    if !violations.is_empty() {
        errorf!(h, "more branches ran than max_workers allows: {violations}");
    }
    let calls = h.stub_calls("step").len();
    if calls != ids.len() * names.len() {
        errorf!(h, "{calls} branch runs, want {}", ids.len() * names.len());
    }
}

/// Three racers per repository is the most the merge attempt limit always
/// absorbs. All are running before any is released, so their merges overlap.
#[test]
fn TestConc_Merge_BurstsLandInEveryRepository() {
    let h = H::new();
    let yaml = conc_yaml(
        &h,
        "100ms",
        "max_workers: 6\non_complete: merge",
        &[CONC_WORKFLOW],
    );
    h.write_config(&yaml);
    let other = h.add_project(&yaml);
    conc_hold_then(&h, "work", "echo work > \"work-$SAKUSEN_TASK_ID.txt\"");
    h.start_daemon();

    let repos = [h.project_dir.clone(), other];
    let mut ids = Vec::new();
    // Rebases run outside the merge lock and a merge gets 3 attempts, so more
    // than two racers in one repository can legitimately end merge-failed.
    for i in 0..4 {
        let repo = &repos[i % 2];
        let title = format!("job {i}");
        let id = conc_id(&h, &h.sakusen_in(repo, &["create", "--title", &title, "x"]));
        conc_wait_started(&h, id);
        ids.push((repo, id));
    }
    conc_burst(ids.len(), |i| conc_release(&h, ids[i].1));
    for (repo, id) in &ids {
        h.wait_status_in(id, "completed", CONC_WAIT);
        let spec = format!("main:work-{id}.txt");
        if h.git_in(repo, &["cat-file", "-e", &spec]).code != 0 {
            errorf!(h, "task {id}: {spec} did not land in {repo}");
        }
    }
    for repo in &repos {
        let merges = h.must_git_in(repo, &["rev-list", "--merges", "main"]);
        if !merges.trim().is_empty() {
            errorf!(h, "{repo}: main is not linear: {merges}");
        }
    }
}

#[test]
fn TestConc_Continue_RacingRunsNextStepOnce() {
    let h = H::new();
    h.write_config(&conc_yaml(
        &h,
        "100ms",
        "",
        &["{name: w, steps: [{name: a, prompt: x, human: true}, {name: b, prompt: y}]}"],
    ));
    conc_hold(&h, "b");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "-w", "w", "x"]);
    h.wait_status_in(1, "awaiting-approval", CONC_WAIT);

    let outs = conc_burst(8, |_| h.sakusen(&["continue", "1"]));
    if !outs.iter().any(|o| o.code == 0) {
        errorf!(h, "no concurrent continue succeeded: {outs:?}");
    }
    conc_wait_started(&h, 1);
    conc_release(&h, 1);
    h.wait_status_in(1, "completed", CONC_WAIT);
    let n = conc_step_calls(&h, 1, "b");
    if n != 1 {
        errorf!(h, "next step launched {n} times, want 1");
    }
}

#[test]
fn TestConc_Stop_RacingStopsFreeTheSlotOnce() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, "100ms", "max_workers: 1", &[CONC_WORKFLOW]));
    conc_hold(&h, "work");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "first", "x"]);
    conc_wait_started(&h, 1);
    h.must_sakusen(&["create", "--title", "second", "x"]);
    h.wait_status_in(2, "running", CONC_WAIT);

    let outs = conc_burst(8, |_| h.sakusen(&["stop", "1"]));
    if !outs.iter().any(|o| o.code == 0) {
        errorf!(h, "no concurrent stop succeeded: {outs:?}");
    }
    for out in outs.iter().filter(|o| o.code != 0) {
        if !out.stderr.contains("agent not found") {
            errorf!(h, "unexpected stop failure: {out:?}");
        }
    }
    h.wait_status_in(1, "failed", CONC_WAIT);
    conc_wait_started(&h, 2);
    conc_release(&h, 2);
    h.wait_status_in(2, "completed", CONC_WAIT);
    let n = conc_step_calls(&h, 2, "work");
    if n != 1 {
        errorf!(h, "queued task launched {n} times, want 1");
    }
}

#[test]
fn TestConc_Wait_EveryWatcherWakes() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, "100ms", "", &[CONC_WORKFLOW]));
    conc_hold(&h, "work");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "x"]);
    conc_wait_started(&h, 1);
    let clients: Vec<Mcp> = (0..3).map(|_| h.mcp()).collect();
    let finished = AtomicUsize::new(0);

    let (cli, mcp) = std::thread::scope(|s| {
        let cli: Vec<_> = (0..6)
            .map(|_| {
                s.spawn(|| {
                    let out = h.sakusen(&["wait", "1", "--timeout", "40s"]);
                    finished.fetch_add(1, Ordering::SeqCst);
                    out
                })
            })
            .collect();
        let mcp: Vec<_> = clients
            .iter()
            .map(|client| {
                s.spawn(|| {
                    let reply = client.call(
                        "wait_for_task_status",
                        json!({"task_ids": [1], "timeout_seconds": 40}),
                    );
                    finished.fetch_add(1, Ordering::SeqCst);
                    reply
                })
            })
            .collect();
        h.consistently(
            Duration::from_secs(1),
            "watchers block while the task runs",
            || finished.load(Ordering::SeqCst) == 0,
        );
        conc_release(&h, 1);
        let cli: Vec<Output> = cli.into_iter().map(|t| conc_join(t.join())).collect();
        let mcp: Vec<_> = mcp.into_iter().map(|t| conc_join(t.join())).collect();
        (cli, mcp)
    });
    for out in cli {
        if out.code != 0 || !out.stdout.contains("completed") {
            errorf!(h, "cli watcher: {out:?}");
        }
    }
    for reply in mcp {
        match &reply {
            Ok((text, false)) if text.contains("completed") => {}
            _ => errorf!(h, "mcp watcher: {reply:?}"),
        }
    }
}

#[test]
fn TestConc_Track_RacingCreateHasOneWinner() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    h.start_daemon();

    let outs = conc_burst(8, |_| h.sakusen(&["tracks", "create", "Same"]));
    let winners = outs.iter().filter(|o| o.code == 0).count();
    if winners != 1 {
        errorf!(h, "{winners} creates succeeded, want 1: {outs:?}");
    }
    for out in outs.iter().filter(|o| o.code != 0) {
        if !out.stderr.contains("already exists in this scope") {
            errorf!(h, "unexpected loser error: {out:?}");
        }
    }
}

#[test]
fn TestConc_Project_RacingFirstUseSharesOneRow() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    let other = h.add_project(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    let alias = format!("{}/alias", h.root);
    if let Err(e) = std::os::unix::fs::symlink(&other, &alias) {
        fatalf!(h, "symlink: {e}");
    }
    h.start_daemon();

    let ids = conc_burst(8, |i| {
        let dir = if i % 2 == 0 { &other } else { &alias };
        conc_id(
            &h,
            &h.sakusen_in(dir, &["create", "--title", "t", CONC_FAR_FUTURE, "x"]),
        )
    });
    conc_want_unique(&h, &ids);
    for id in &ids {
        let path = h.task(id)["project_path"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if path != other {
            errorf!(h, "task {id}: project_path {path:?}, want {other:?}");
        }
    }
    let rows = h.must_sakusen(&["projects"]);
    let n = rows.lines().filter(|l| l.contains(&other)).count();
    if n != 1 {
        errorf!(h, "project listed {n} times, want 1:\n{rows}");
    }
    if rows.contains(&alias) {
        errorf!(h, "alias registered as its own project:\n{rows}");
    }
}

#[test]
fn TestConc_Routine_ManualRunsEachCreateATask() {
    let h = H::new();
    let top = "routines:\n  - {name: r, input: go, workflow: w}";
    h.write_config(&conc_yaml(&h, CONC_HOUR, top, &[CONC_WORKFLOW]));
    h.start_daemon();

    let ids = conc_burst(6, |_| conc_id(&h, &h.sakusen(&["routines", "run", "r"])));
    conc_want_unique(&h, &ids);
    for id in &ids {
        if h.task(id)["workflow"] != json!("w") {
            errorf!(h, "task {id}: {}", h.task(id));
        }
    }
}

#[test]
fn TestConc_Kill_AcknowledgedCreatesSurvive() {
    let h = H::new();
    h.write_config(&conc_yaml(&h, CONC_HOUR, "", &[CONC_WORKFLOW]));
    h.start_daemon();
    let acked = AtomicUsize::new(0);

    let acknowledged = std::thread::scope(|s| {
        let writers: Vec<_> = (0..4)
            .map(|w| {
                let acked = &acked;
                let h = &h;
                s.spawn(move || {
                    let mut done = Vec::new();
                    for n in 0..40 {
                        let title = format!("w{w}-{n}");
                        let out = h.sakusen(&["create", "--title", &title, CONC_FAR_FUTURE, "x"]);
                        let Some(id) = conc_parse_id(&out.stdout).filter(|_| out.code == 0) else {
                            break;
                        };
                        acked.fetch_add(1, Ordering::SeqCst);
                        done.push((id, title));
                    }
                    done
                })
            })
            .collect();
        h.eventually(CONC_WAIT, "some creates acknowledged", || {
            acked.load(Ordering::SeqCst) >= 8
        });
        h.kill_daemon();
        writers
            .into_iter()
            .flat_map(|t| conc_join(t.join()))
            .collect::<Vec<_>>()
    });

    h.start_daemon();
    for (id, title) in acknowledged {
        let got = conc_title(&h, id);
        if got != title {
            errorf!(h, "task {id}: title {got:?} after kill, want {title:?}");
        }
    }
}
