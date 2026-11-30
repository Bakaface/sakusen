#![allow(non_snake_case)]
use conformance::prelude::*;
use std::thread;
use std::time::Instant;

/// Longest wait for a running daemon's 30-second scheduler pass.
const ROUT_TICK: Duration = Duration::from_secs(36);
const ROUT_BROKEN_YAML: &str = "workflows: [\n";
const ROUT_NEVER: &str = "0 3 1 1 *";

/// A stub-agent config with the fixed workflows `w`, `other`, `needs` and
/// `boom`, and `routines` as the body of the `routines:` list.
fn rout_yaml(h: &H, top: &str, routines: &str) -> String {
    let stub = &h.stub_path;
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\n{top}workflows:\n  - {{name: w, steps: [{{name: work, prompt: \"Do work\"}}]}}\n  - {{name: other, steps: [{{name: tock, prompt: \"Tock\"}}]}}\n  - {{name: needs, steps: [{{name: fill, prompt: \"Fill {{{{task.input}}}}\"}}]}}\n  - {{name: boom, retry: {{max_attempts: 0}}, steps: [{{name: blast, prompt: \"Blast\"}}]}}\nroutines:\n{routines}"
    )
}

fn rout_start(h: &H, routines: &str) {
    h.write_config(&rout_yaml(h, "", routines));
    h.start_daemon();
    h.must_sakusen(&["routines", "list"]);
}

/// Lets `@every 1s` slots fall due without a scheduler pass in between.
fn rout_let_slots_pass(h: &H) {
    let started = Instant::now();
    h.eventually(Duration::from_secs(15), "slots elapse", || {
        started.elapsed() > Duration::from_millis(1300)
    });
}

/// Restarts so the startup pass sees every `@every 1s` slot as missed.
fn rout_catch_up(h: &H) {
    h.stop_daemon();
    rout_let_slots_pass(h);
    h.start_daemon();
}

/// Task IDs from `routines runs`, newest first.
fn rout_runs_in(h: &H, dir: &str, name: &str) -> Vec<i64> {
    let out = h.sakusen_in(dir, &["routines", "runs", name]);
    if out.code != 0 {
        fatalf!(h, "routines runs {name}: {} {}", out.stdout, out.stderr);
    }
    out.stdout
        .lines()
        .filter_map(|l| l.strip_prefix('#'))
        .filter_map(|l| l.split_whitespace().next())
        .filter_map(|id| id.parse().ok())
        .collect()
}

fn rout_runs(h: &H, name: &str) -> Vec<i64> {
    rout_runs_in(h, &h.project_dir, name)
}

fn rout_wait_runs(h: &H, name: &str, n: usize, d: Duration) {
    h.eventually(d, &format!("{name} has {n} runs"), || {
        rout_runs(h, name).len() >= n
    });
}

fn rout_stays_runs(h: &H, name: &str, n: usize) {
    h.consistently(
        Duration::from_secs(2),
        &format!("{name} stays at {n} runs"),
        || rout_runs(h, name).len() == n,
    );
}

/// Runs a routine by hand and returns the created task's ID.
fn rout_run(h: &H, args: &[&str]) -> i64 {
    let mut full = vec!["routines", "run"];
    full.extend_from_slice(args);
    let out = h.must_sakusen(&full);
    let id = out
        .split_once("task #")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|id| id.parse().ok());
    match id {
        Some(id) => id,
        None => fatalf!(h, "no task id in {out:?}"),
    }
}

/// The `list_routines` summary for `name`.
fn rout_summary(h: &H, name: &str) -> Value {
    let (text, is_err) = h.mcp().must_call("list_routines", json!({}));
    if is_err {
        fatalf!(h, "list_routines: {text}");
    }
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "list_routines JSON: {e}: {text}"),
    };
    let found = parsed["routines"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["name"] == name))
        .cloned();
    match found {
        Some(r) => r,
        None => fatalf!(h, "routine {name} not in {text}"),
    }
}

/// The `routines list` row for `name`, split on column gaps.
fn rout_row(h: &H, name: &str) -> Vec<String> {
    let out = h.must_sakusen(&["routines", "list"]);
    let row = out
        .lines()
        .find(|l| l.split_whitespace().next() == Some(name))
        .map(|l| {
            l.split("  ")
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(String::from)
                .collect()
        });
    match row {
        Some(r) => r,
        None => fatalf!(h, "routine {name} not listed:\n{out}"),
    }
}

/// Blocks the stub in `step` until `rout_release`.
fn rout_block(h: &H, step: &str) {
    h.hook(
        step,
        &format!(
            "while [ ! -f {r}/release ]; do sleep 0.05; done",
            r = h.root
        ),
    );
}

fn rout_step_calls(h: &H, step: &str) -> usize {
    h.stub_calls("").iter().filter(|c| c.step == step).count()
}

fn rout_wait_step(h: &H, step: &str, n: usize) {
    h.eventually(
        Duration::from_secs(15),
        &format!("{n} agents in {step}"),
        || rout_step_calls(h, step) >= n,
    );
}

fn rout_release(h: &H) {
    h.write_file(&format!("{}/release", h.root), "go\n");
}

fn rout_validate_fails(h: &H, routines: &str, want: &str) {
    h.write_config(&rout_yaml(h, "", routines));
    let out = h.sakusen(&["validate"]);
    let all = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !all.contains(want) {
        errorf!(
            h,
            "want failure containing {want:?}; exit {} output {all}",
            out.code
        );
    }
}

fn rout_validate_ok(h: &H, routines: &str) -> String {
    h.write_config(&rout_yaml(h, "", routines));
    let out = h.sakusen(&["validate"]);
    let all = format!("{}{}", out.stdout, out.stderr);
    if out.code != 0 {
        errorf!(h, "want valid; exit {} output {all}", out.code);
    }
    all
}

#[test]
fn TestROUT_Declaration_TriggerKindsShareWorkflow() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: sched, workflow: w, cadence: \"@daily\"}\n  - {name: chained, workflow: w, after: sched}\n  - {name: manual, workflow: w}\n  - {name: held, workflow: w, cadence: \"@daily\", paused: true}\n",
    );
    for (name, status) in [
        ("sched", "active"),
        ("chained", "active"),
        ("manual", "on-demand"),
        ("held", "paused"),
    ] {
        let row = rout_row(&h, name);
        if row[2] != "w" || row.last().map(String::as_str) != Some(status) {
            errorf!(
                h,
                "{name}: got row {row:?}, want workflow w status {status}"
            );
        }
        let id = rout_run(&h, &[name]);
        h.wait_status(id, "completed");
    }
}

#[test]
fn TestROUT_Declaration_ProjectListReplacesGlobalList() {
    let h = H::new();
    h.write_global_config(
        "workflows:\n  - {name: gw, steps: [{name: gs, prompt: p}]}\nroutines:\n  - {name: from-global, workflow: gw}\n",
    );
    rout_start(&h, "  - {name: from-project, workflow: w}\n");
    let out = h.must_sakusen(&["routines", "list"]);
    if !out.contains("from-project") || out.contains("from-global") {
        errorf!(h, "project list must replace the global one:\n{out}");
    }
}

#[test]
fn TestROUT_Declaration_DescriptionNotInPrompt() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w, description: DESC-MARKER}\n");
    let id = rout_run(&h, &["r"]);
    h.wait_status(id, "completed");
    let prompt = h.captured_prompt(id, "work");
    if prompt.contains("DESC-MARKER") {
        errorf!(h, "description reached the prompt:\n{prompt}");
    }
    let show = h.must_sakusen(&["routines", "show", "r"]);
    if !show.contains("DESC-MARKER") {
        errorf!(h, "description missing from show:\n{show}");
    }
}

#[test]
fn TestROUT_Validation_Errors() {
    subtests(
        &[
            ("  - {workflow: w}\n", "routines: entry 0 is missing a name"),
            (
                "  - {name: Bad_Name, workflow: w}\n",
                r#"routines: invalid name "Bad_Name" (must be kebab-case)"#,
            ),
            (
                "  - {name: a, workflow: w}\n  - {name: a, workflow: w}\n",
                r#"routines: duplicate name "a""#,
            ),
            (
                "  - {name: a}\n",
                "routine \"a\": `workflow` is required (routines are bindings: define steps under `workflows:`)",
            ),
            (
                "  - {name: a, workflow: nope}\n",
                r#"routine "a": referenced workflow "nope" does not exist"#,
            ),
            (
                "  - {name: a, workflow: w, cadence: \"@daily\", after: b}\n  - {name: b, workflow: w}\n",
                r#"routine "a": cadence and after are mutually exclusive"#,
            ),
            (
                "  - {name: a, workflow: w, cadence: garbage}\n",
                r#"routine "a": invalid cadence "garbage": "#,
            ),
            (
                "  - {name: a, workflow: w, priority: asap}\n",
                r#"routine "a": invalid priority "asap" (must be "low", "medium", "high", or "urgent")"#,
            ),
            (
                "  - {name: a, workflow: w, after: a}\n",
                r#"routine "a": after must name another routine, not itself"#,
            ),
            (
                "  - {name: a, workflow: w, after: ghost}\n",
                r#"routine "a": after references unknown routine "ghost""#,
            ),
            (
                "  - {name: a, workflow: w, after: b}\n  - {name: b, workflow: w, after: a}\n",
                r#"after chain forms a cycle through"#,
            ),
            (
                "  - {name: a, workflow: w, notifications: {notify_if: {step_context_contains: ghost, marker: X}}}\n",
                r#"routine "a": "#,
            ),
            (
                "  - {name: a, workflow: nope, cadence: garbage}\n",
                r#"referenced workflow "nope" does not exist"#,
            ),
        ],
        |&(routines, want)| {
            let h = H::new();
            rout_validate_fails(&h, routines, want);
        },
    );
}

#[test]
fn TestROUT_Validation_LegalTargets() {
    let h = H::new();
    h.write_file(
        ".sakusen/workflows/pooled.yml",
        "steps:\n  - name: compose\n    prompt: \"p\"\n",
    );
    h.write_file(
        ".sakusen/tracks/wiki/workflows/compose.yml",
        "steps:\n  - name: compose\n    prompt: \"p\"\n",
    );
    rout_validate_ok(
        &h,
        "  - {name: pool, workflow: pooled}\n  - {name: tracked, workflow: \"wiki:compose\"}\n  - {name: chained, workflow: w, after: pool}\n  - {name: ranked, workflow: w, priority: urgent}\n",
    );
}

#[test]
fn TestROUT_RejectedKeys() {
    subtests(
        &[
            (
                "steps: []",
                "routine field `steps` is not allowed: routines are bindings",
            ),
            (
                "agent: stub",
                "routine field `agent` is not allowed: routines are bindings",
            ),
            (
                "summarizer_prompt: x",
                "routine field `summarizer_prompt` is not allowed: routines are bindings",
            ),
            (
                "exclusive_workdir: true",
                "routine field `exclusive_workdir` is not allowed: routines are bindings",
            ),
            ("tmux: true", "routine field `tmux` was removed:"),
            ("print: true", "routine field `print` was removed:"),
        ],
        |&(key, want)| {
            let h = H::new();
            rout_validate_fails(&h, &format!("  - {{name: r, workflow: w, {key}}}\n"), want);
        },
    );
}

#[test]
fn TestROUT_RemovedPeriodicKey() {
    let h = H::new();
    let yaml = rout_yaml(
        &h,
        "periodic:\n  - {name: n, cadence: \"@daily\", workflow: w}\n",
        "  - {name: r, workflow: w}\n",
    );
    h.write_config(&yaml);
    let out = h.sakusen(&["validate"]);
    let all = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !all.contains("routines:") {
        errorf!(
            h,
            "want failure naming routines:; exit {} output {all}",
            out.code
        );
    }
    let list = h.sakusen(&["routines", "list"]);
    if list.code == 0 {
        errorf!(h, "a config with periodic: must not load:\n{}", list.stdout);
    }
}

#[test]
fn TestROUT_Pins_RoutineOverridesWorkflow() {
    let h = H::new();
    h.write_config(&format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{}\"}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nworkflows:\n  - {{name: pinned, target: main, input: wf-input, steps: [{{name: work, prompt: \"{{{{task.input}}}}\"}}]}}\nroutines:\n  - {{name: repin, workflow: pinned, branch: \"pin/{{{{task_id}}}}\", input: routine-input}}\n  - {{name: plain, workflow: pinned}}\n",
        h.stub_path
    ));
    h.start_daemon();
    let id = rout_run(&h, &["repin"]);
    h.wait_status(id, "completed");
    let t = h.task(id);
    if t["branch_name"] != "pin/{{task_id}}" {
        errorf!(h, "branch pin: got {}", t["branch_name"]);
    }
    if t["target_branch"] != "main" {
        errorf!(
            h,
            "workflow target must survive: got {}",
            t["target_branch"]
        );
    }
    if t["input"] != "routine-input" {
        errorf!(
            h,
            "routine input must beat workflow input: got {}",
            t["input"]
        );
    }
    let plain = rout_run(&h, &["plain"]);
    h.wait_status(plain, "completed");
    let t = h.task(plain);
    if t["input"] != "wf-input" {
        errorf!(
            h,
            "workflow input must apply without a pin: got {}",
            t["input"]
        );
    }
    if t["branch_name"] == "pin/{{task_id}}" {
        errorf!(h, "sibling routine inherited the pin: {}", t["branch_name"]);
    }
}

#[test]
fn TestROUT_Pins_ConsistencyErrors() {
    subtests(
        &[
            ("branch: a, checkout: b", r#"routine "r""#),
            ("worktree: false, branch: a", r#"routine "r""#),
            ("workdir: ../out", r#"routine "r""#),
        ],
        |&(pins, want)| {
            let h = H::new();
            rout_validate_fails(&h, &format!("  - {{name: r, workflow: w, {pins}}}\n"), want);
        },
    );
}

#[test]
fn TestROUT_Pins_WorktreeFalseAgainstIsolatedParallel() {
    let h = H::new();
    h.write_config(&format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{}\"}}\nworkflows:\n  - name: par\n    steps:\n      - name: fan\n        parallel:\n          isolation: worktree\n          branches:\n            - {{name: a, prompt: p}}\n            - {{name: b, prompt: p}}\nroutines:\n  - {{name: r, workflow: par, worktree: false}}\n",
        h.stub_path
    ));
    let out = h.sakusen(&["validate"]);
    let all = format!("{}{}", out.stdout, out.stderr);
    let want = r#"routine "r": workflow "par" parallel group "fan" sets isolation: worktree but the routine pins worktree: false"#;
    if out.code == 0 || !all.contains(want) {
        errorf!(h, "want {want:?}; exit {} output {all}", out.code);
    }
}

#[test]
fn TestROUT_Input_TriggeredRoutineMustSupplyIt() {
    subtests(
        &[
            (
                "  - {name: a, workflow: needs, cadence: \"@daily\"}\n",
                "but no input is set and the routine has a cadence",
            ),
            (
                "  - {name: u, workflow: w}\n  - {name: a, workflow: needs, after: u}\n",
                "but no input is set and the routine has an after trigger",
            ),
        ],
        |&(routines, want)| {
            let h = H::new();
            rout_validate_fails(&h, routines, want);
            let want_ref = "references {{task.input}}";
            let out = h.sakusen(&["validate"]);
            let all = format!("{}{}", out.stdout, out.stderr);
            if !all.contains(want_ref) || !all.contains(r#"routine "a""#) {
                errorf!(h, "want {want_ref:?} against routine a: {all}");
            }
        },
    );
}

#[test]
fn TestROUT_Input_OnDemandDemandsArgument() {
    let h = H::new();
    rout_start(&h, "  - {name: ask, workflow: needs}\n");
    let out = h.sakusen(&["routines", "run", "ask"]);
    let all = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !all.contains(r#"routine "ask" requires an input argument"#) {
        errorf!(
            h,
            "want requires-input failure; exit {} output {all}",
            out.code
        );
    }
    let blank = h.sakusen(&["routines", "run", "ask", ""]);
    if blank.code == 0 {
        errorf!(h, "empty input must count as none given: {}", blank.stdout);
    }
    let id = rout_run(&h, &["ask", "hello-input"]);
    h.wait_status(id, "completed");
    let prompt = h.captured_prompt(id, "fill");
    if !prompt.contains("hello-input") {
        errorf!(h, "input missing from prompt:\n{prompt}");
    }
}

#[test]
fn TestROUT_Input_NotRequiredRunsEmpty() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w}\n");
    let id = rout_run(&h, &["r"]);
    h.wait_status(id, "completed");
    if !h.task(id)["input"].as_str().unwrap_or("").is_empty() {
        errorf!(h, "want empty input, got {}", h.task(id)["input"]);
    }
}

#[test]
fn TestROUT_Cadence_Forms() {
    let h = H::new();
    rout_validate_ok(
        &h,
        "  - {name: a, workflow: w, cadence: \"0 3 * * *\"}\n  - {name: b, workflow: w, cadence: \"*/15 * * * *\"}\n  - {name: c, workflow: w, cadence: \"@every 5m\"}\n  - {name: d, workflow: w, cadence: \"@daily\"}\n",
    );
    rout_validate_fails(
        &h,
        "  - {name: a, workflow: w, cadence: garbage}\n",
        r#"invalid cadence "garbage""#,
    );
    rout_validate_fails(
        &h,
        "  - {name: a, workflow: w, cadence: \"0 0 3 * * *\"}\n",
        r#"invalid cadence "0 0 3 * * *""#,
    );
}

#[test]
fn TestROUT_NextFire_CronUsesDaemonLocalZone() {
    let h = H::with_env([("TZ", "Asia/Tokyo")]);
    rout_start(
        &h,
        &format!("  - {{name: r, workflow: w, cadence: \"{ROUT_NEVER}\"}}\n"),
    );
    let next = rout_summary(&h, "r")["next_fire_at"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if !next.ends_with("-12-31T18:00:00Z") {
        errorf!(h, "want 03:00 Tokyo on Jan 1 reported as UTC, got {next:?}");
    }
    let row = rout_row(&h, "r");
    if !row[3].ends_with("-01-01 03:00") {
        errorf!(h, "want local next fire in the list, got {row:?}");
    }
    let utc = h.sakusen_env([("TZ", "UTC")], &["routines", "list"]);
    let utc_row = utc
        .stdout
        .lines()
        .find(|l| l.split_whitespace().next() == Some("r"));
    if !utc_row.is_some_and(|l| l.contains("-12-31 18:00")) {
        errorf!(h, "want the list in the CLI's zone, got {}", utc.stdout);
    }
}

#[test]
fn TestROUT_NextFire_ImpossibleCronRejected() {
    let h = H::new();
    h.write_config(&rout_yaml(
        &h,
        "",
        "  - {name: r, workflow: w, cadence: \"0 0 31 2 *\"}\n",
    ));
    let out = h.sakusen(&["validate"]);
    if out.code == 0 {
        errorf!(
            h,
            "a cron expression that can never fire must be rejected: {}",
            out.stdout
        );
    }
}

#[test]
fn TestROUT_SubMinuteCadenceWarns() {
    let h = H::new();
    let out = rout_validate_ok(
        &h,
        "  - {name: fast, workflow: w, cadence: \"@every 10s\"}\n",
    );
    let want = r#"routine "fast": sub-minute cadence "@every 10s" is observed at the scheduler's ~30s tick resolution, not to the second"#;
    if !out.contains(want) {
        errorf!(h, "want warning {want:?}, got {out}");
    }
}

#[test]
fn TestROUT_Scheduler_TickFiresWithoutRestart() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w, cadence: \"@every 1s\"}\n");
    rout_wait_runs(&h, "r", 1, ROUT_TICK);
    rout_stays_runs(&h, "r", 1);
}

#[test]
fn TestROUT_Scheduler_SkipsUnregisteredProject() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let other = h.add_project(&rout_yaml(
        &h,
        "",
        "  - {name: r, workflow: w, cadence: \"@every 1s\"}\n",
    ));
    h.start_daemon();
    rout_catch_up(&h);
    h.consistently(
        Duration::from_secs(2),
        "no agent for an unregistered project",
        || rout_step_calls(&h, "work") == 0,
    );
    if !rout_runs_in(&h, &other, "r").is_empty() {
        errorf!(h, "an unregistered project must not fire");
    }
    rout_catch_up(&h);
    h.eventually(Duration::from_secs(20), "registered project fires", || {
        !rout_runs_in(&h, &other, "r").is_empty()
    });
}

#[test]
fn TestROUT_Scheduler_FiresEarliestDueFirstThenAfters() {
    let h = H::new();
    let first = "  - {name: zeta, workflow: w, cadence: \"@every 1s\"}\n  - {name: up, workflow: other}\n  - {name: later-after, workflow: other, after: up}\n";
    rout_start(&h, first);
    rout_let_slots_pass(&h);
    h.write_config(&rout_yaml(
        &h,
        "",
        &format!("{first}  - {{name: alpha, workflow: w, cadence: \"@every 1s\"}}\n  - {{name: early-after, workflow: other, after: up}}\n"),
    ));
    h.must_sakusen(&["routines", "list"]);
    let up = rout_run(&h, &["up"]);
    h.wait_status(up, "completed");
    rout_catch_up(&h);
    for name in ["zeta", "alpha", "later-after", "early-after"] {
        rout_wait_runs(&h, name, 1, Duration::from_secs(20));
    }
    let id = |name| rout_runs(&h, name)[0];
    let order = [
        id("zeta"),
        id("alpha"),
        id("later-after"),
        id("early-after"),
    ];
    if !order.windows(2).all(|w| w[0] < w[1]) {
        errorf!(
            h,
            "want zeta, alpha, later-after, early-after in task order: {order:?}"
        );
    }
}

#[test]
fn TestROUT_Reconcile_AddedRoutineVisibleAndRunnable() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w}\n");
    let out = h.must_sakusen(&["routines", "runs", "r"]);
    if !out.contains("No runs yet for this routine.") {
        errorf!(h, "on-demand routine needs a stored record:\n{out}");
    }
    h.write_config(&rout_yaml(
        &h,
        "",
        "  - {name: r, workflow: w}\n  - {name: added, workflow: w}\n",
    ));
    let id = rout_run(&h, &["added"]);
    h.wait_status(id, "completed");
}

#[test]
fn TestROUT_Reconcile_NewRoutineDoesNotFireAtOnce() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w, cadence: \"@every 1h\"}\n");
    h.restart_daemon();
    rout_stays_runs(&h, "r", 0);
    let next = rout_summary(&h, "r")["next_fire_at"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if next.is_empty() {
        errorf!(h, "want a future next fire, got none");
    }
}

#[test]
fn TestROUT_Reconcile_EmptyPriorityUsesProjectDefault() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: r, workflow: w}\n  - {name: urgent, workflow: w, priority: urgent}\n",
    );
    let id = rout_run(&h, &["r"]);
    if h.task(id)["priority"] != "medium" {
        errorf!(
            h,
            "want the project default medium, got {}",
            h.task(id)["priority"]
        );
    }
    let id = rout_run(&h, &["urgent"]);
    if h.task(id)["priority"] != "urgent" {
        errorf!(
            h,
            "routine priority must apply, got {}",
            h.task(id)["priority"]
        );
    }
}

#[test]
fn TestROUT_Schedule_PreservedUntilCadenceChanges() {
    let h = H::new();
    let y = "  - {name: r, workflow: w, cadence: \"@every 1h\", description: one}\n";
    rout_start(&h, y);
    let next = rout_summary(&h, "r")["next_fire_at"].clone();
    rout_let_slots_pass(&h);
    h.write_config(&rout_yaml(
        &h,
        "",
        "  - {name: r, workflow: w, cadence: \"@every 1h\", description: two}\n",
    ));
    h.must_sakusen(&["routines", "list"]);
    let kept = rout_summary(&h, "r")["next_fire_at"].clone();
    if kept != next {
        errorf!(
            h,
            "unchanged cadence must keep the next fire: {next} then {kept}"
        );
    }
    h.write_config(&rout_yaml(
        &h,
        "",
        &format!("  - {{name: r, workflow: w, cadence: \"{ROUT_NEVER}\"}}\n"),
    ));
    h.must_sakusen(&["routines", "list"]);
    let moved = rout_summary(&h, "r")["next_fire_at"].clone();
    if moved == next {
        errorf!(h, "a changed cadence must recompute the next fire: {moved}");
    }
}

#[test]
fn TestROUT_Schedule_RemovalKeepsHistoryAndRevives() {
    let h = H::new();
    let with =
        "  - {name: keep, workflow: w}\n  - {name: gone, workflow: w, cadence: \"@every 1h\"}\n";
    rout_start(&h, with);
    let id = rout_run(&h, &["gone"]);
    h.wait_status(id, "completed");
    let first_next = rout_summary(&h, "gone")["next_fire_at"].clone();

    h.write_config(&rout_yaml(&h, "", "  - {name: keep, workflow: w}\n"));
    let list = h.must_sakusen(&["routines", "list"]);
    if list.contains("gone") {
        errorf!(h, "a removed routine must leave the list:\n{list}");
    }
    if rout_runs(&h, "gone") != [id] {
        errorf!(h, "run history must survive removal");
    }
    let show = h.sakusen(&["routines", "show", "gone"]);
    if show.code != 0 || !show.stdout.contains("gone") {
        errorf!(
            h,
            "a removed routine must stay addressable: {} {}",
            show.stdout,
            show.stderr
        );
    }

    rout_let_slots_pass(&h);
    h.write_config(&rout_yaml(&h, "", with));
    h.must_sakusen(&["routines", "list"]);
    if rout_runs(&h, "gone") != [id] {
        errorf!(h, "revival must keep the history");
    }
    if rout_summary(&h, "gone")["next_fire_at"] == first_next {
        errorf!(h, "revival must take a fresh schedule");
    }
}

#[test]
fn TestROUT_Schedule_GainingCadenceComputesRealFire() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w}\n");
    if rout_row(&h, "r")[3] != "-" {
        errorf!(h, "on-demand routine shows no next fire");
    }
    h.write_config(&rout_yaml(
        &h,
        "",
        &format!("  - {{name: r, workflow: w, cadence: \"{ROUT_NEVER}\"}}\n"),
    ));
    let row = rout_row(&h, "r");
    if !row[3].ends_with("-01-01 03:00") {
        errorf!(h, "want a computed next fire, got {row:?}");
    }
}

/// A project with routine `r` beside the main project. A broken config in the
/// directory that starts the daemon, or that the CLI runs from, would stop
/// either one, so broken-config tests address this project over MCP.
fn rout_side_project(h: &H, routines: &str) -> String {
    h.write_config(&simple_workflow_yaml(h));
    h.add_project(&rout_yaml(h, "", routines))
}

fn rout_break(h: &H, project: &str) {
    h.write_file(&format!("{project}/.sakusen.yml"), ROUT_BROKEN_YAML);
}

#[test]
fn TestROUT_BrokenConfig_RequestsKeepRoutines() {
    let h = H::new();
    let side = rout_side_project(&h, "  - {name: r, workflow: w}\n");
    h.start_daemon();
    let m = h.mcp();
    let (text, is_err) = m.must_call("list_routines", json!({"project_path": side}));
    if is_err {
        fatalf!(h, "list_routines: {text}");
    }
    let (text, is_err) = m.must_call("run_routine", json!({"name": "r", "project_path": side}));
    if is_err {
        fatalf!(h, "run_routine: {text}");
    }
    let task: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "run_routine JSON: {e}: {text}"),
    };
    // A config load racing the file write can cache the old file under the new
    // mtime (B-008), so the fired task must be done loading first.
    h.wait_status(task["id"].as_i64().unwrap_or_default(), "completed");
    rout_break(&h, &side);

    let (text, is_err) = m.must_call("list_routines", json!({"project_path": side}));
    if !is_err || !text.contains("failed to load project config: ") {
        errorf!(h, "list must surface the load error: isErr={is_err} {text}");
    }
    let (text, is_err) = m.must_call("run_routine", json!({"name": "r", "project_path": side}));
    if !is_err || !text.contains(r#"routine "r": failed to load config for "#) {
        errorf!(
            h,
            "run must fail with the load error: isErr={is_err} {text}"
        );
    }
}

#[test]
fn TestROUT_BrokenConfig_SchedulerPassKeepsRoutines() {
    let h = H::new();
    let side = rout_side_project(&h, "  - {name: r, workflow: w}\n");
    h.start_daemon();
    h.mcp()
        .must_call("list_routines", json!({"project_path": side}));
    rout_break(&h, &side);
    h.restart_daemon();
    let (text, is_err) = h
        .mcp()
        .must_call("run_routine", json!({"name": "r", "project_path": side}));
    if !is_err || text.contains("was removed") || !text.contains("failed to load config") {
        errorf!(
            h,
            "broken config must not remove routines: isErr={is_err} {text}"
        );
    }
}

#[test]
fn TestROUT_SymlinkAliasFiresOnce() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: r, workflow: w, cadence: \"@every 1s\", worktree: false}\n",
    );
    let alias = format!("{}/alias", h.root);
    if let Err(e) = std::os::unix::fs::symlink(&h.project_dir, &alias) {
        fatalf!(h, "symlink: {e}");
    }
    h.must_sakusen(&["routines", "list"]);
    let out = h.sakusen_in(&alias, &["routines", "list"]);
    if out.code != 0 {
        fatalf!(h, "list through alias: {}", out.stderr);
    }
    rout_catch_up(&h);
    rout_wait_runs(&h, "r", 1, Duration::from_secs(20));
    rout_stays_runs(&h, "r", 1);
    h.wait_status(rout_runs(&h, "r")[0], "completed");
    if rout_step_calls(&h, "work") != 1 {
        errorf!(
            h,
            "want one agent spawn, got {}",
            rout_step_calls(&h, "work")
        );
    }
}

#[test]
fn TestROUT_Due_ManualAndAfterRoutinesNeverFire() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: up, workflow: w, cadence: \"@every 1h\"}\n  - {name: down, workflow: other, after: up}\n  - {name: manual, workflow: other}\n",
    );
    rout_catch_up(&h);
    rout_stays_runs(&h, "manual", 0);
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_Due_ComparedInUtcAcrossZones() {
    let h = H::with_env([("TZ", "America/Los_Angeles")]);
    rout_start(&h, "  - {name: r, workflow: w, cadence: \"@every 1h\"}\n");
    h.stop_daemon();
    let tokyo = thread::scope(|s| {
        let daemon = s.spawn(|| h.sakusen_env([("TZ", "Asia/Tokyo")], &["daemon", "start"]));
        let observed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            h.eventually(Duration::from_secs(20), "daemon reachable", || {
                h.sakusen(&["routines", "list"]).code == 0
            });
            rout_runs(&h, "r").len()
        }));
        h.sakusen(&["daemon", "stop"]);
        let _ = daemon.join();
        observed
    });
    match tokyo {
        Ok(0) => {}
        Ok(n) => errorf!(h, "a future slot must not be due in another zone: {n} runs"),
        Err(p) => std::panic::resume_unwind(p),
    }
}

#[test]
fn TestROUT_Claim_OverlapStillConsumesSlot() {
    let h = H::new();
    rout_block(&h, "work");
    rout_start(
        &h,
        "  - {name: r, workflow: w, cadence: \"@every 1s\"}\n  - {name: witness, workflow: other, cadence: \"@every 1s\"}\n",
    );
    let id = rout_run(&h, &["r"]);
    rout_wait_step(&h, "work", 1);
    if !rout_summary(&h, "r")["last_fired_at"].is_null() {
        errorf!(h, "a manual run must not stamp last-fired");
    }
    rout_wait_runs(&h, "witness", 1, ROUT_TICK);
    h.eventually(
        Duration::from_secs(5),
        "skipped slot stamps last-fired",
        || !rout_summary(&h, "r")["last_fired_at"].is_null(),
    );
    rout_stays_runs(&h, "r", 1);
    rout_release(&h);
    h.wait_status(id, "completed");
}

#[test]
fn TestROUT_Missed_ManySlotsFireOnceAtStartup() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w, cadence: \"@every 1s\"}\n");
    rout_catch_up(&h);
    rout_wait_runs(&h, "r", 1, Duration::from_secs(15));
    rout_stays_runs(&h, "r", 1);
    let summary = rout_summary(&h, "r");
    if summary["next_fire_at"].is_null() || summary["last_fired_at"].is_null() {
        errorf!(
            h,
            "fire must stamp last fired and move next fire: {summary}"
        );
    }
}

#[test]
fn TestROUT_Missed_AfterRoutineEvaluatedInStartupPass() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n",
    );
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "completed");
    h.restart_daemon();
    rout_wait_runs(&h, "down", 1, Duration::from_secs(15));
    h.restart_daemon();
    rout_stays_runs(&h, "down", 1);
}

#[test]
fn TestROUT_Overlap_ManualRunsIgnoreIt() {
    let h = H::new();
    rout_block(&h, "work");
    rout_start(&h, "  - {name: r, workflow: w}\n");
    rout_run(&h, &["r"]);
    rout_wait_step(&h, "work", 1);
    rout_run(&h, &["r"]);
    if rout_runs(&h, "r").len() != 2 {
        errorf!(h, "a manual run must not be skipped for overlap");
    }
    rout_release(&h);
}

#[test]
fn TestROUT_Overlap_AfterRoutineConsumesUpstreamRun() {
    let h = H::new();
    rout_block(&h, "tock");
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n",
    );
    let down = rout_run(&h, &["down"]);
    rout_wait_step(&h, "tock", 1);
    let up = rout_run(&h, &["up"]);
    h.wait_status(up, "completed");
    h.eventually(ROUT_TICK, "tick consumes the upstream run", || {
        rout_summary(&h, "down")["last_fired_at"].is_string()
    });
    if rout_step_calls(&h, "work") != 1 {
        errorf!(h, "the upstream ran {} times", rout_step_calls(&h, "work"));
    }
    rout_stays_runs(&h, "down", 1);
    rout_release(&h);
    h.wait_status(down, "completed");
    h.restart_daemon();
    rout_stays_runs(&h, "down", 1);
}

#[test]
fn TestROUT_FireTime_UsesCurrentConfig() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: r, workflow: w, cadence: \"@every 1s\", input: first}\n",
    );
    h.stop_daemon();
    h.write_config(&rout_yaml(
        &h,
        "",
        "  - {name: r, workflow: other, cadence: \"@every 1s\", input: second}\n",
    ));
    rout_let_slots_pass(&h);
    h.start_daemon();
    rout_wait_runs(&h, "r", 1, Duration::from_secs(15));
    let task = h.task(rout_runs(&h, "r")[0]);
    if task["input"] != "second" || task["workflow"] != "other" {
        errorf!(h, "the fire must use the edited config: {task}");
    }
}

#[test]
fn TestROUT_FireTime_BrokenConfigFiresNothing() {
    let h = H::new();
    let side = rout_side_project(&h, "  - {name: r, workflow: w, cadence: \"@every 1s\"}\n");
    h.start_daemon();
    h.mcp()
        .must_call("list_routines", json!({"project_path": side}));
    rout_break(&h, &side);
    rout_catch_up(&h);
    h.consistently(
        Duration::from_secs(2),
        "no fire while the config is broken",
        || rout_step_calls(&h, "work") == 0,
    );
}

#[test]
fn TestROUT_Fire_CreatesLinkedTaskToCompletion() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h).replace(
        "workflows:",
        "routines:\n  - {name: nightly, workflow: simple, cadence: \"0 3 1 1 *\"}\nworkflows:",
    ));
    h.start_daemon();
    let out = h.must_sakusen(&["routines", "run", "nightly"]);
    if !out.starts_with("Ran routine nightly → task #") || !out.contains("(nightly @ ") {
        errorf!(h, "unexpected run output: {out}");
    }
    let id = rout_runs(&h, "nightly")[0];
    h.wait_status(id, "completed");
    h.assert_merged(id);
    let task = h.task(id);
    if task["workflow"] != "simple" {
        errorf!(h, "want workflow simple, got {}", task["workflow"]);
    }
    let title = task["title"].as_str().unwrap_or("").to_string();
    let stamp = title.strip_prefix("nightly @ ").unwrap_or("");
    let shape = regex::Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(Z|[+-]\d\d:\d\d)$").unwrap();
    if !shape.is_match(stamp) {
        errorf!(h, "want <name> @ <RFC3339>, got {title:?}");
    }
    if rout_summary(&h, "nightly")["last_task_id"] != json!(id) {
        errorf!(h, "the new task must become the most recent");
    }
    if !rout_summary(&h, "nightly")["last_fired_at"].is_null() {
        errorf!(h, "a manual run leaves last-fired alone");
    }
}

#[test]
fn TestROUT_Delete_MostRecentRunSucceeds() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w}\n");
    let id = rout_run(&h, &["r"]);
    h.wait_status(id, "completed");
    let out = h.sakusen(&["delete", &id.to_string(), "--yes"]);
    if out.code != 0 {
        fatalf!(
            h,
            "deleting the most recent run must succeed: {} {}",
            out.stdout,
            out.stderr
        );
    }
    if !rout_summary(&h, "r")["last_task_id"].is_null() {
        errorf!(h, "deletion must clear the routine's reference");
    }
}

#[test]
fn TestROUT_Pause_MessagesAndErrors() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: c, workflow: w, cadence: \"@daily\"}\n  - {name: a, workflow: w, after: c}\n  - {name: od, workflow: w}\n",
    );
    for name in ["c", "a"] {
        let out = h.must_sakusen(&["routines", "pause", name]);
        if out.trim() != format!("Routine {name} is now paused") {
            errorf!(h, "pause {name}: {out:?}");
        }
        let out = h.must_sakusen(&["routines", "resume", name]);
        if out.trim() != format!("Routine {name} is now active") {
            errorf!(h, "resume {name}: {out:?}");
        }
    }
    let out = h.sakusen(&["routines", "pause", "od"]);
    if out.code == 0
        || !out
            .stderr
            .contains(r#"routine "od" has no cadence or after trigger; nothing to pause"#)
    {
        errorf!(h, "pause on-demand: {} {}", out.stdout, out.stderr);
    }
    let want = format!(
        "no routine \"ghost\" in {} (check the `routines:` list in .sakusen.yml)",
        h.project_dir
    );
    for sub in ["pause", "resume", "show", "runs", "run"] {
        let out = h.sakusen(&["routines", sub, "ghost"]);
        if out.code == 0 || !out.stderr.contains(&want) {
            errorf!(h, "{sub} ghost: {} {}", out.stdout, out.stderr);
        }
    }
}

#[test]
fn TestROUT_Pause_RemovedRoutineStillPausable() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: keep, workflow: w}\n  - {name: gone, workflow: w, cadence: \"@daily\"}\n",
    );
    h.write_config(&rout_yaml(&h, "", "  - {name: keep, workflow: w}\n"));
    h.must_sakusen(&["routines", "list"]);
    let out = h.must_sakusen(&["routines", "pause", "gone"]);
    if !out.contains("Routine gone is now paused") {
        errorf!(h, "pause removed: {out:?}");
    }
    let out = h.must_sakusen(&["routines", "resume", "gone"]);
    if !out.contains("Routine gone is now active") {
        errorf!(h, "resume removed: {out:?}");
    }
}

#[test]
fn TestROUT_Pause_StopsFiresAndResumeCatchesUp() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: w, cadence: \"@every 1s\"}\n");
    let before = rout_summary(&h, "r")["next_fire_at"].clone();
    h.must_sakusen(&["routines", "pause", "r"]);
    if rout_summary(&h, "r")["next_fire_at"] != before {
        errorf!(h, "pausing must leave the next fire alone");
    }
    rout_catch_up(&h);
    rout_stays_runs(&h, "r", 0);
    h.must_sakusen(&["routines", "resume", "r"]);
    rout_catch_up(&h);
    rout_wait_runs(&h, "r", 1, Duration::from_secs(15));
    rout_stays_runs(&h, "r", 1);
}

#[test]
fn TestROUT_Pause_PausedRoutineRunsManually() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: r, workflow: w, cadence: \"@daily\", paused: true}\n",
    );
    let id = rout_run(&h, &["r"]);
    h.wait_status(id, "completed");
    if !rout_summary(&h, "r")["paused"].as_bool().unwrap_or(false) {
        errorf!(h, "a manual run must not unpause");
    }
}

#[test]
fn TestROUT_Pause_AfterRoutineDoesNotFire() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up, paused: true}\n",
    );
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "completed");
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_PausedConfig_InteractiveSurvivesUntilDeclaredChange() {
    let h = H::new();
    let paused = |desc: &str, p: bool| {
        format!(
            "  - {{name: r, workflow: w, cadence: \"@daily\", paused: {p}, description: {desc}}}\n"
        )
    };
    rout_start(&h, &paused("a", true));
    if rout_row(&h, "r").last().map(String::as_str) != Some("paused") {
        errorf!(h, "a new routine starts as declared");
    }
    h.must_sakusen(&["routines", "resume", "r"]);
    h.write_config(&rout_yaml(&h, "", &paused("b", true)));
    if rout_row(&h, "r").last().map(String::as_str) != Some("active") {
        errorf!(
            h,
            "interactive resume must survive an unchanged declaration"
        );
    }
    h.write_config(&rout_yaml(&h, "", &paused("c", false)));
    if rout_row(&h, "r").last().map(String::as_str) != Some("active") {
        errorf!(h, "changing the declaration applies");
    }
    h.must_sakusen(&["routines", "pause", "r"]);
    h.write_config(&rout_yaml(&h, "", &paused("d", false)));
    if rout_row(&h, "r").last().map(String::as_str) != Some("paused") {
        errorf!(h, "interactive pause must survive an unchanged declaration");
    }
    h.write_config(&rout_yaml(&h, "", &paused("e", true)));
    if rout_row(&h, "r").last().map(String::as_str) != Some("paused") {
        errorf!(h, "declaring paused must pause");
    }
    h.write_config(&rout_yaml(&h, "", &paused("f", false)));
    if rout_row(&h, "r").last().map(String::as_str) != Some("active") {
        errorf!(h, "changing the declaration must take effect");
    }
}

#[test]
fn TestROUT_After_WaitsForRunningUpstream() {
    let h = H::new();
    rout_block(&h, "work");
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n  - {name: witness, workflow: boom, cadence: \"@every 1s\"}\n",
    );
    let up = rout_run(&h, &["up"]);
    rout_wait_step(&h, "work", 1);
    rout_wait_runs(&h, "witness", 1, ROUT_TICK);
    rout_stays_runs(&h, "down", 0);
    rout_release(&h);
    h.wait_status(up, "completed");
    h.restart_daemon();
    rout_wait_runs(&h, "down", 1, Duration::from_secs(15));
}

#[test]
fn TestROUT_After_FailedUpstreamConsumedWithoutFiring() {
    let h = H::new();
    h.hook("blast", "exit 1");
    rout_start(
        &h,
        "  - {name: up, workflow: boom}\n  - {name: down, workflow: other, after: up}\n",
    );
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "failed");
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
    if rout_summary(&h, "down")["last_fired_at"].is_string() {
        errorf!(h, "a failed upstream run must not stamp last-fired");
    }
}

#[test]
fn TestROUT_After_RemovedUpstreamFiresNothing() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n",
    );
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "completed");
    h.write_config(&rout_yaml(&h, "", "  - {name: down, workflow: other}\n"));
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_After_SupersededCompletedRunStillFires() {
    let h = H::new();
    let marker = format!("{}/block", h.root);
    let release = format!("{}/release", h.root);
    h.hook(
        "work",
        &format!("if [ -f {marker} ]; then while [ ! -f {release} ]; do sleep 0.05; done; fi"),
    );
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n  - {name: witness, workflow: boom, cadence: \"@every 1s\"}\n",
    );
    let first = rout_run(&h, &["up"]);
    h.wait_status(first, "completed");
    h.write_file(&marker, "x\n");
    rout_run(&h, &["up"]);
    rout_wait_step(&h, "work", 2);
    // Releases the agent even on failure, so teardown does not wait out the hook.
    let fired = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rout_wait_runs(&h, "down", 1, ROUT_TICK);
    }));
    rout_release(&h);
    if let Err(p) = fired {
        std::panic::resume_unwind(p);
    }
}

#[test]
fn TestROUT_Baseline_EarlierUpstreamRunIsConsumed() {
    let h = H::new();
    rout_start(&h, "  - {name: up, workflow: w}\n");
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "completed");
    h.write_config(&rout_yaml(
        &h,
        "",
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n",
    ));
    h.must_sakusen(&["routines", "list"]);
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_Baseline_ChangedUpstreamIsConsumed() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: a, workflow: w}\n  - {name: b, workflow: w}\n  - {name: down, workflow: other, after: a}\n",
    );
    let id = rout_run(&h, &["b"]);
    h.wait_status(id, "completed");
    h.write_config(&rout_yaml(&h, "", "  - {name: a, workflow: w}\n  - {name: b, workflow: w}\n  - {name: down, workflow: other, after: b}\n"));
    h.must_sakusen(&["routines", "list"]);
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_Baseline_RevivalConsumesUpstreamRun() {
    let h = H::new();
    let full = "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n";
    rout_start(&h, full);
    h.write_config(&rout_yaml(&h, "", "  - {name: up, workflow: w}\n"));
    h.must_sakusen(&["routines", "list"]);
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "completed");
    h.write_config(&rout_yaml(&h, "", full));
    h.must_sakusen(&["routines", "list"]);
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_Baseline_ResumeSkipsRunsFinishedWhilePaused() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n",
    );
    h.must_sakusen(&["routines", "pause", "down"]);
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "completed");
    h.must_sakusen(&["routines", "resume", "down"]);
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_Baseline_ConfigUnpauseSkipsFinishedRuns() {
    let h = H::new();
    let at = |p: bool| {
        format!(
            "  - {{name: up, workflow: w}}\n  - {{name: down, workflow: other, after: up, paused: {p}}}\n"
        )
    };
    rout_start(&h, &at(true));
    let id = rout_run(&h, &["up"]);
    h.wait_status(id, "completed");
    h.write_config(&rout_yaml(&h, "", &at(false)));
    h.must_sakusen(&["routines", "list"]);
    h.restart_daemon();
    rout_stays_runs(&h, "down", 0);
}

#[test]
fn TestROUT_Baseline_ResumeKeepsRunInProgress() {
    let h = H::new();
    rout_block(&h, "work");
    rout_start(
        &h,
        "  - {name: up, workflow: w}\n  - {name: down, workflow: other, after: up}\n",
    );
    h.must_sakusen(&["routines", "pause", "down"]);
    let id = rout_run(&h, &["up"]);
    rout_wait_step(&h, "work", 1);
    h.must_sakusen(&["routines", "resume", "down"]);
    rout_release(&h);
    h.wait_status(id, "completed");
    h.restart_daemon();
    rout_wait_runs(&h, "down", 1, Duration::from_secs(15));
}

#[test]
fn TestROUT_Addressing_RegistersUnknownProject() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let other = h.add_project(&rout_yaml(&h, "", "  - {name: fresh, workflow: w}\n"));
    h.start_daemon();
    let out = h.sakusen_in(&other, &["routines", "show", "fresh"]);
    if out.code != 0 || !out.stdout.contains("fresh") {
        errorf!(
            h,
            "first address must register and reconcile: {} {}",
            out.stdout,
            out.stderr
        );
    }
}

#[test]
fn TestROUT_Manual_LeavesScheduleAlone() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: r, workflow: w, cadence: \"@every 1h\", input: own}\n",
    );
    let before = rout_summary(&h, "r");
    let id = rout_run(&h, &["r", "explicit"]);
    h.wait_status(id, "completed");
    let after = rout_summary(&h, "r");
    if after["next_fire_at"] != before["next_fire_at"] {
        errorf!(h, "manual run moved next fire");
    }
    if !after["last_fired_at"].is_null() {
        errorf!(h, "manual run stamped last-fired");
    }
    if h.task(id)["input"] != "explicit" {
        errorf!(h, "explicit input must override: {}", h.task(id)["input"]);
    }
    let own = rout_run(&h, &["r", ""]);
    if h.task(own)["input"] != "own" {
        errorf!(h, "empty input counts as none: {}", h.task(own)["input"]);
    }
}

#[test]
fn TestROUT_Manual_RemovedRoutineRejected() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: keep, workflow: w}\n  - {name: gone, workflow: w}\n",
    );
    h.write_config(&rout_yaml(&h, "", "  - {name: keep, workflow: w}\n"));
    h.must_sakusen(&["routines", "list"]);
    let out = h.sakusen(&["routines", "run", "gone"]);
    let want = r#"routine "gone" was removed from .sakusen.yml; re-add it before running"#;
    if out.code == 0 || !out.stderr.contains(want) {
        errorf!(h, "want {want:?}: {} {}", out.stdout, out.stderr);
    }
}

#[test]
fn TestROUT_Manual_McpReturnsTask() {
    let h = H::new();
    rout_start(&h, "  - {name: r, workflow: needs}\n");
    let (text, is_err) = h
        .mcp()
        .must_call("run_routine", json!({"name": "r", "input": "from-mcp"}));
    if is_err {
        fatalf!(h, "run_routine: {text}");
    }
    let task: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "run_routine JSON: {e}: {text}"),
    };
    if task["id"].as_i64().is_none() || task["input"] != "from-mcp" {
        errorf!(h, "want the created task, got {task}");
    }
    let (text, is_err) = h.mcp().must_call("run_routine", json!({"name": "r"}));
    if !is_err || !text.contains("requires an input argument") {
        errorf!(h, "want the daemon error, got isErr={is_err} {text}");
    }
}

#[test]
fn TestROUT_List_TableAndOrdering() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: zed, workflow: w, cadence: \"0 3 1 1 *\"}\n  - {name: down, workflow: w, after: zed}\n  - {name: alpha, workflow: other}\n",
    );
    let list = h.must_sakusen(&["routines", "list"]);
    let bare = h.must_sakusen(&["routines"]);
    if list != bare {
        errorf!(
            h,
            "routines with no subcommand differs:\n{list}\nvs\n{bare}"
        );
    }
    let lines: Vec<&str> = list.lines().collect();
    let header: Vec<&str> = lines[0]
        .split("  ")
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect();
    if header
        != [
            "NAME",
            "CADENCE",
            "WORKFLOW",
            "NEXT FIRE",
            "LAST FIRE",
            "STATUS",
        ]
    {
        errorf!(h, "header: {header:?}");
    }
    if !lines[1].starts_with("----") {
        errorf!(h, "want a dashed second line: {:?}", lines[1]);
    }
    let order: Vec<&str> = lines[2..]
        .iter()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    if order != ["alpha", "down", "zed"] {
        errorf!(h, "want name order: {order:?}");
    }
    let alpha = rout_row(&h, "alpha");
    if alpha[1] != "-" || alpha[3] != "-" || alpha[4] != "-" || alpha[5] != "on-demand" {
        errorf!(h, "on-demand row: {alpha:?}");
    }
    let down = rout_row(&h, "down");
    if down[3] != "after zed" {
        errorf!(h, "after row: {down:?}");
    }
    let (text, is_err) = h.mcp().must_call("list_routines", json!({}));
    if is_err || !text.contains("\"alpha\"") {
        errorf!(h, "list_routines: isErr={is_err} {text}");
    }
}

#[test]
fn TestROUT_List_EmptyMessage() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let out = h.must_sakusen(&["routines", "list"]);
    if out.trim() != "No routines. Add them under the top-level routines: section of .sakusen.yml."
    {
        errorf!(h, "empty list: {out:?}");
    }
}

#[test]
fn TestROUT_Show_Fields() {
    let h = H::new();
    let long = "x".repeat(80);
    rout_start(
        &h,
        &format!(
            "  - {{name: full, workflow: w, description: \"Rebuild the wiki\", cadence: \"{ROUT_NEVER}\", input: {long}, priority: high}}\n  - {{name: down, workflow: other, after: full}}\n  - {{name: ask, workflow: needs}}\n"
        ),
    );
    let out = h.must_sakusen(&["routines", "show", "full"]);
    let labels: Vec<&str> = out.lines().filter_map(|l| l.split(':').next()).collect();
    let want = [
        "Name",
        "Description",
        "Workflow",
        "Cadence",
        "Input",
        "Requires input",
        "Priority",
        "Status",
        "Next fire",
        "Last fire",
    ];
    if labels != want {
        errorf!(h, "labels: {labels:?}\n{out}");
    }
    if out.contains(&long) || !out.contains(&"x".repeat(57)) {
        errorf!(h, "input must be cut to 60 characters:\n{out}");
    }
    let id = rout_run(&h, &["full"]);
    let out = h.must_sakusen(&["routines", "show", "full"]);
    if !out.contains(&format!("#{id}")) {
        errorf!(h, "want Last task #{id}:\n{out}");
    }
    let out = h.must_sakusen(&["routines", "show", "down"]);
    if !out.contains("After:") || out.contains("Cadence:") || !out.contains("(project default)") {
        errorf!(h, "after show:\n{out}");
    }
    let out = h.must_sakusen(&["routines", "show", "ask"]);
    let line = out
        .lines()
        .find(|l| l.starts_with("Requires input"))
        .unwrap_or("");
    if !line.ends_with("yes") {
        errorf!(h, "requires input: {line:?}");
    }
}

#[test]
fn TestROUT_Runs_NewestFirstAndFiltered() {
    let h = H::new();
    rout_start(
        &h,
        "  - {name: r, workflow: w}\n  - {name: other, workflow: w}\n",
    );
    let a = rout_run(&h, &["r"]);
    h.wait_status(a, "completed");
    let b = rout_run(&h, &["r"]);
    h.wait_status(b, "completed");
    let out = h.must_sakusen(&["routines", "runs", "r"]);
    let header: Vec<&str> = out
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    if header != ["ID", "STATUS", "STEP", "TITLE"] {
        errorf!(h, "want the task table: {out}");
    }
    if rout_runs(&h, "r") != [b, a] {
        errorf!(h, "want newest first: {out}");
    }
    let other = rout_run(&h, &["other"]);
    h.wait_status(other, "completed");
    let rid = h.task(a)["periodic_id"].as_i64().unwrap_or(0).to_string();
    let filtered = h.must_sakusen(&["tasks", "--routine-id", &rid]);
    if !filtered.contains(&format!("#{a}")) || filtered.contains(&format!("#{other}")) {
        errorf!(h, "--routine-id filter:\n{filtered}");
    }
}

#[test]
fn TestROUT_Notifications_RoutineOverridesFirst() {
    let h = H::new();
    let top = "notifications:\n  enabled: true\n  on_complete: true\n";
    let routines = "  - {name: quiet, workflow: w, notifications: {on_complete: false}}\n  - {name: loud, workflow: w}\n";
    h.write_config(&rout_yaml(&h, top, routines));
    h.start_daemon();
    let quiet = rout_run(&h, &["quiet"]);
    h.wait_status(quiet, "completed");
    h.consistently(
        Duration::from_secs(2),
        "routine override suppresses",
        || h.notifications().is_empty(),
    );
    let loud = rout_run(&h, &["loud"]);
    h.wait_status(loud, "completed");
    h.eventually(
        Duration::from_secs(10),
        "routine without override notifies",
        || !h.notifications().is_empty(),
    );
}
