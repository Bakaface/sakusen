#![allow(non_snake_case)]
use conformance::harness::setup_fail;
use conformance::prelude::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const SCHED_WAIT: Duration = Duration::from_secs(45);
/// Keeps later poll passes out of a test, leaving only the startup pass.
const SCHED_HOUR: &str = "1h";
const SCHED_FAR_FUTURE: &str = "--not-before=2099-01-01T00:00:00Z";

const SCHED_DEFAULT_WORKFLOW: &str = "{name: w, steps: [{name: work, prompt: p}]}";
const SCHED_BAD_WORKFLOW: &str = "{name: bad, retry: {max_attempts: 0}, steps: [{name: boom, prompt: p}]}";
const SCHED_NO_WORKTREE: &str = "{name: nowt, worktree: false, steps: [{name: work, prompt: p}]}";
const SCHED_EXCLUSIVE: &str =
    "{name: excl, worktree: false, exclusive_workdir: true, steps: [{name: sync, prompt: p}]}";
const SCHED_CHILD: &str = "{name: child, steps: [{name: cwork, prompt: p}]}";
const SCHED_CHILD_BAD: &str = "{name: child-bad, retry: {max_attempts: 0}, steps: [{name: cboom, prompt: p}]}";

/// A stub-agent config polling every 100ms.
fn sched_yaml(h: &H, top: &str, workflows: &[&str]) -> String {
    sched_yaml_poll(h, "100ms", top, workflows)
}

/// Omits poll_interval when `poll` is empty and the git block when `top` brings
/// its own. Each workflow is a YAML flow mapping.
fn sched_yaml_poll(h: &H, poll: &str, top: &str, workflows: &[&str]) -> String {
    let stub = &h.stub_path;
    let mut b = format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\n  tm: {{mode: tmux, command: \"{stub}\"}}\n"
    );
    if !poll.is_empty() {
        b.push_str(&format!("poll_interval: {poll}\n"));
    }
    if !top.contains("git:") {
        b.push_str("git:\n  base_branch: main\n");
    }
    if !top.contains("on_complete:") {
        b.push_str("on_complete: none\n");
    }
    if !top.is_empty() {
        b.push_str(top);
        b.push('\n');
    }
    b.push_str("workflows:\n");
    for w in [SCHED_DEFAULT_WORKFLOW, SCHED_BAD_WORKFLOW]
        .iter()
        .chain(workflows)
    {
        b.push_str(&format!("  - {w}\n"));
    }
    b
}

/// Makes merges fail verification until `sched_verify_pass` is called.
fn sched_verify_top(h: &H) -> String {
    format!(
        "on_complete: merge\ngit:\n  base_branch: main\n  verify_command: test -f {}/verify-ok",
        h.root
    )
}

fn sched_verify_pass(h: &H) {
    h.write_file(&format!("{}/verify-ok", h.root), "ok\n");
}

fn sched_create(h: &H, extra: &[&str]) {
    let mut args = vec!["create", "--title", "t"];
    args.extend_from_slice(extra);
    args.push("input");
    h.must_sakusen(&args);
}

fn sched_create_in(h: &H, dir: &str, extra: &[&str]) {
    let mut args = vec!["create", "--title", "t"];
    args.extend_from_slice(extra);
    args.push("input");
    let out = h.sakusen_in(dir, &args);
    if out.code != 0 {
        setup_fail(&format!(
            "create in {dir}: exit {}\nstdout: {}\nstderr: {}",
            out.code, out.stdout, out.stderr
        ));
    }
}

fn sched_must_call(m: &Mcp, tool: &str, args: Value) -> String {
    let (text, is_err) = m.must_call(tool, args.clone());
    if is_err {
        setup_fail(&format!("{tool} {args}: {text}"));
    }
    text
}

fn sched_create_blocked(m: &Mcp, workflow: &str, blockers: &[i64]) {
    sched_must_call(
        m,
        "create_task",
        json!({"workflow": workflow, "title": "t", "input": "i", "blocked_by": blockers}),
    );
}

fn sched_gate(h: &H, kind: &str, id: i64, step: &str) -> String {
    format!("{}/gates/{kind}-{id}-{step}", h.root)
}

fn sched_hold_script(h: &H, tail: &str) -> String {
    let dir = format!("{}/gates", h.root);
    format!(
        r#"mkdir -p "{dir}"
touch "{dir}/started-$SAKUSEN_TASK_ID-$SAKUSEN_STEP"
i=0
while [ ! -e "{dir}/release-$SAKUSEN_TASK_ID-$SAKUSEN_STEP" ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done
{tail}"#
    )
}

/// Parks every run of the steps until `sched_release`.
fn sched_hold(h: &H, steps: &[&str]) {
    for step in steps {
        h.hook(step, &sched_hold_script(h, ""));
    }
}

/// Parks the step until `sched_release`, then fails it.
fn sched_hold_fail(h: &H, step: &str) {
    h.hook(step, &sched_hold_script(h, "exit 1"));
}

fn sched_release(h: &H, id: i64, step: &str) {
    h.write_file(&sched_gate(h, "release", id, step), "go\n");
}

fn sched_started(h: &H, id: i64, step: &str) -> bool {
    fs::metadata(sched_gate(h, "started", id, step)).is_ok()
}

fn sched_wait_started(h: &H, id: i64, step: &str) {
    h.eventually(
        SCHED_WAIT,
        &format!("task {id} step {step} to start"),
        || sched_started(h, id, step),
    );
}

/// Lists the started gates as `<task>-<step>`.
fn sched_started_names(h: &H) -> Vec<String> {
    let Ok(entries) = fs::read_dir(format!("{}/gates", h.root)) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("started-")
                .map(str::to_string)
        })
        .collect()
}

fn sched_wait_started_count(h: &H, n: usize) -> Vec<String> {
    h.eventually(SCHED_WAIT, &format!("{n} started steps"), || {
        sched_started_names(h).len() >= n
    });
    sched_started_names(h)
}

fn sched_release_name(h: &H, name: &str) {
    let parsed = name
        .split_once('-')
        .and_then(|(id, step)| id.parse::<i64>().ok().map(|id| (id, step)));
    let Some((id, step)) = parsed else {
        fatalf!(h, "bad gate name {name:?}");
    };
    sched_release(h, id, step);
}

fn sched_release_all(h: &H) {
    for name in sched_started_names(h) {
        sched_release_name(h, &name);
    }
}

fn sched_status(h: &H, id: i64) -> String {
    h.task(id)["status"].as_str().unwrap_or("").to_string()
}

fn sched_stays(h: &H, d: Duration, id: i64, status: &str) {
    h.consistently(d, &format!("task {id} stays {status}"), || {
        sched_status(h, id) == status
    });
}

/// Chains the 2 s `consistently` limit to cover a longer span.
fn sched_stays_for(h: &H, spans: usize, id: i64, status: &str) {
    for _ in 0..spans {
        sched_stays(h, Duration::from_secs(2), id, status);
    }
}

/// Task IDs in the order their steps launched.
fn sched_order(h: &H) -> Vec<i64> {
    h.stub_calls("step")
        .iter()
        .map(|c| {
            let raw = c.env.get("SAKUSEN_TASK_ID").map_or("", String::as_str);
            raw.parse::<i64>()
                .unwrap_or_else(|_| fatalf!(h, "stub call without task id: {c:?}"))
        })
        .collect()
}

fn sched_step_calls(h: &H, id: i64, step: &str) -> usize {
    h.stub_calls("step")
        .iter()
        .filter(|c| {
            c.step == step
                && c.env.get("SAKUSEN_TASK_ID").map(String::as_str) == Some(&id.to_string())
        })
        .count()
}

fn sched_now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn sched_days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn sched_civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Formats a Unix time in RFC3339 at a whole-hour offset from UTC.
fn sched_rfc3339(unix: i64, offset_hours: i64) -> String {
    let local = unix + offset_hours * 3600;
    let (y, mo, d) = sched_civil_from_days(local.div_euclid(86400));
    let secs = local.rem_euclid(86400);
    let (hh, mm, ss) = (secs / 3600, secs % 3600 / 60, secs % 60);
    let zone = if offset_hours == 0 {
        "Z".to_string()
    } else {
        let sign = if offset_hours < 0 { '-' } else { '+' };
        format!("{sign}{:02}:00", offset_hours.abs())
    };
    format!("{y:04}-{mo:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}{zone}")
}

/// Parses an RFC3339 time into Unix milliseconds.
fn sched_parse_millis(raw: &str) -> Option<i64> {
    let field = |s: &str, a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    if raw.len() < 20 || raw.as_bytes()[10] != b'T' {
        return None;
    }
    let days = sched_days_from_civil(field(raw, 0, 4)?, field(raw, 5, 7)?, field(raw, 8, 10)?);
    let secs = field(raw, 11, 13)? * 3600 + field(raw, 14, 16)? * 60 + field(raw, 17, 19)?;
    let rest = &raw[19..];
    let zone_at = rest.find(['Z', '+', '-'])?;
    let millis = match rest[..zone_at].strip_prefix('.') {
        Some(frac) => format!("{frac:0<3}").get(..3)?.parse::<i64>().ok()?,
        None => 0,
    };
    let zone = &rest[zone_at..];
    let offset = if zone == "Z" {
        0
    } else {
        let magnitude = field(zone, 1, 3)? * 3600 + field(zone, 4, 6)? * 60;
        if zone.starts_with('-') {
            -magnitude
        } else {
            magnitude
        }
    };
    Some((days * 86400 + secs - offset) * 1000 + millis)
}

fn sched_time(h: &H, task: &Value, key: &str) -> i64 {
    let raw = task[key].as_str().unwrap_or("");
    sched_parse_millis(raw).unwrap_or_else(|| fatalf!(h, "{key} = {raw:?} is not RFC3339"))
}

fn sched_deps(h: &H, id: i64) -> Vec<String> {
    let out = h.sakusen(&["depends-on", "list", &id.to_string()]);
    if out.code != 0 {
        fatalf!(h, "depends-on list {id}: exit {}: {}", out.code, out.stderr);
    }
    if out.stdout.contains("has no dependencies") {
        return Vec::new();
    }
    let mut deps: Vec<String> = out.stdout.split_whitespace().map(str::to_string).collect();
    deps.sort();
    deps
}

fn sched_want_deps(h: &H, id: i64, want: &[&str]) {
    let got = sched_deps(h, id);
    if got != want {
        errorf!(h, "task {id} depends-on list = {got:?}, want {want:?}");
    }
}

fn sched_waits_on(h: &H, id: i64) -> Vec<i64> {
    h.task(id)["waits_on"]
        .as_array()
        .map(|ids| ids.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

fn sched_exists(h: &H, id: i64) -> bool {
    h.sakusen(&["tasks", &id.to_string(), "--json"]).code == 0
}

fn sched_want_err(h: &H, out: &Output, want: &str) {
    if out.code == 0 || !format!("{}{}", out.stdout, out.stderr).contains(want) {
        errorf!(
            h,
            "exit {}, want failure containing {want:?}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

fn sched_want_mcp_err(h: &H, text: &str, is_err: bool, want: &str) {
    if !is_err || !text.contains(want) {
        errorf!(
            h,
            "isError={is_err} text={text:?}, want error containing {want:?}"
        );
    }
}

fn sched_field(h: &H, id: i64, key: &str, want: &str) {
    let task = h.task(id);
    let got = task[key].as_str().unwrap_or("");
    if got != want {
        errorf!(h, "task {id} {key} = {got:?}, want {want:?}");
    }
}

fn sched_parallel_workflow(branches: &[&str]) -> String {
    let items: Vec<String> = branches
        .iter()
        .map(|b| format!("{{name: {b}, prompt: p}}"))
        .collect();
    format!(
        "{{name: par, steps: [{{name: g, parallel: {{isolation: worktree, branches: [{}]}}}}]}}",
        items.join(", ")
    )
}

fn sched_fanout(step: &str, nodes: &str, extra: &str) -> String {
    format!(
        "{{name: parent, steps: [{{name: {step}, fanout: {{{extra}nodes: [{nodes}]}}}}, {{name: after, prompt: p}}]}}"
    )
}

#[test]
fn TestSCHED_Poll_StartupPassOnlyWithLongInterval() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status(1, "pending");
    sched_stays(&h, Duration::from_millis(1500), 1, "pending");
    h.restart_daemon();
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Poll_DefaultIntervalIsFiveSeconds() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, "", "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    let limit = sched_time(&h, &h.task(1), "started_at") + 3500;

    sched_create(&h, &[]);
    h.wait_status(2, "pending");
    let remaining = limit - sched_now_millis();
    if remaining > 0 {
        let d = Duration::from_millis(remaining.min(2000) as u64);
        sched_stays(&h, d, 2, "pending");
    }
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Poll_IntervalReadAtDaemonStart() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_create(&h, &[]);
    h.wait_status(1, "pending");
    sched_stays(&h, Duration::from_secs(1), 1, "pending");
    h.restart_daemon();
    h.wait_status_in(1, "completed", SCHED_WAIT);
    sched_create(&h, &[]);
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Poll_GlobalIntervalAppliesWithoutProjectValue() {
    let h = H::new();
    h.write_global_config("poll_interval: 1h\n");
    h.write_config(&sched_yaml_poll(&h, "", "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status(1, "pending");
    sched_stays_for(&h, 3, 1, "pending");
}

#[test]
fn TestSCHED_Poll_ProjectIntervalOverridesGlobal() {
    let h = H::new();
    h.write_global_config("poll_interval: 1h\n");
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Claim_InitTaskIsNotEligible() {
    let h = H::new();
    let release = format!("{}/summarizer-release", h.root);
    let script = format!("{}/slow-summarizer.sh", h.root);
    h.write_file(
        &script,
        &format!(
            "#!/usr/bin/env bash\ncat > /dev/null\ni=0\nwhile [ ! -e \"{release}\" ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done\necho title\n"
        ),
    );
    if let Err(e) = fs::set_permissions(&script, fs::Permissions::from_mode(0o755)) {
        setup_fail(&format!("chmod {script}: {e}"));
    }
    h.write_config(&sched_yaml(&h, "summarizer:\n  agent: sum", &[]).replacen(
        "agents:\n",
        &format!("agents:\n  sum: {{mode: headless, command: \"{script}\"}}\n"),
        1,
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "input needing a generated title"]);
    sched_stays(&h, Duration::from_secs(1), 1, "init");
    if !h.stub_calls("step").is_empty() {
        errorf!(h, "step launched while task was in init");
    }
    h.write_file(&release, "go\n");
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Claim_ScansEveryProject() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    let other = h.add_project(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    sched_create_in(&h, &other, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    sched_field(&h, 1, "project_path", &other);
}

#[test]
fn TestSCHED_Order_PriorityThenAgeInOnePass() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "max_workers: 1", &[]));
    h.start_daemon();
    sched_create(&h, &["--priority", "low"]);
    sched_create(&h, &["--priority", "medium"]);
    sched_create(&h, &["--priority", "urgent"]);
    sched_create(&h, &["--priority", "high"]);
    let created = Instant::now();
    // Creation times need distinct seconds for the age tie-break to apply.
    h.eventually(
        Duration::from_secs(5),
        "clock to move past the earlier creations",
        || created.elapsed() > Duration::from_millis(1100),
    );
    sched_create(&h, &["--priority", "medium"]);
    for id in 1..=5 {
        h.wait_status(id, "pending");
    }
    h.restart_daemon();
    for id in 1..=5 {
        h.wait_status_in(id, "completed", SCHED_WAIT);
    }
    let got = sched_order(&h);
    if got != [3, 4, 2, 5, 1] {
        errorf!(h, "launch order = {got:?}, want [3, 4, 2, 5, 1]");
    }
}

#[test]
fn TestSCHED_Order_QueuedTasksRunFirstInFirstOut() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "max_workers: 1", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &["--priority", "low"]);
    sched_wait_started(&h, 1, "work");
    sched_create(&h, &["--priority", "low"]);
    h.wait_status_in(2, "running", SCHED_WAIT);
    sched_create(&h, &["--priority", "urgent"]);
    h.wait_status_in(3, "running", SCHED_WAIT);
    sched_release(&h, 2, "work");
    sched_release(&h, 3, "work");
    sched_release(&h, 1, "work");
    for id in 1..=3 {
        h.wait_status_in(id, "completed", SCHED_WAIT);
    }
    let got = sched_order(&h);
    if got != [1, 2, 3] {
        errorf!(h, "launch order = {got:?}, want [1, 2, 3]");
    }
}

#[test]
fn TestSCHED_Claim_ConcurrentStartsLaunchOnce() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status(1, "pending");

    let codes: Vec<i32> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| h.sakusen(&["start", "1"]).code))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap_or(-1))
            .collect()
    });
    if !codes.contains(&0) {
        errorf!(h, "no concurrent start succeeded: {codes:?}");
    }
    h.wait_status_in(1, "completed", SCHED_WAIT);
    let n = sched_step_calls(&h, 1, "work");
    if n != 1 {
        errorf!(h, "step launched {n} times, want 1");
    }
}

#[test]
fn TestSCHED_Workers_LimitSpansProjectsAndQueuedShowRunning() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "max_workers: 1", &[]));
    let other = h.add_project(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    sched_create_in(&h, &other, &[]);
    h.wait_status_in(2, "running", SCHED_WAIT);
    h.consistently(
        Duration::from_secs(1),
        "queued task's step does not launch",
        || !sched_started(&h, 2, "work"),
    );
    sched_release(&h, 1, "work");
    sched_wait_started(&h, 2, "work");
    sched_release(&h, 2, "work");
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Workers_DefaultLimitIsThree() {
    subtests(
        &[
            ("unset", ""),
            ("zero", "max_workers: 0"),
            ("negative", "max_workers: -1"),
        ],
        |&(_, top)| {
            let h = H::new();
            h.write_config(&sched_yaml(&h, top, &[]));
            sched_hold(&h, &["work"]);
            h.start_daemon();
            for _ in 0..4 {
                sched_create(&h, &[]);
            }
            h.eventually(SCHED_WAIT, "three steps to start", || {
                sched_started_names(&h).len() == 3
            });
            h.consistently(Duration::from_secs(1), "fourth task stays queued", || {
                sched_started_names(&h).len() == 3
            });
        },
    );
}

#[test]
fn TestSCHED_Workers_GlobalLimitApplies() {
    subtests(
        &[
            ("project-unset", ""),
            ("project-zero-falls-through", "max_workers: 0"),
        ],
        |&(_, top)| {
            let h = H::new();
            h.write_global_config("max_workers: 1\n");
            h.write_config(&sched_yaml(&h, top, &[]));
            sched_hold(&h, &["work"]);
            h.start_daemon();
            sched_create(&h, &[]);
            sched_wait_started(&h, 1, "work");
            sched_create(&h, &[]);
            h.wait_status_in(2, "running", SCHED_WAIT);
            h.consistently(Duration::from_secs(1), "second task stays queued", || {
                !sched_started(&h, 2, "work")
            });
        },
    );
}

#[test]
fn TestSCHED_Workers_LimitReadAtDaemonStart() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "max_workers: 1", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    h.write_config(&sched_yaml(&h, "max_workers: 2", &[]));
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    sched_create(&h, &[]);
    h.wait_status_in(2, "running", SCHED_WAIT);
    h.consistently(
        Duration::from_secs(1),
        "limit stays at the startup value",
        || !sched_started(&h, 2, "work"),
    );
}

#[test]
fn TestSCHED_Branches_GroupCompletesAtOneWorker() {
    let h = H::new();
    let par = sched_parallel_workflow(&["a", "b"]);
    h.write_config(&sched_yaml(&h, "max_workers: 1", &[&par]));
    sched_hold(&h, &["a", "b"]);
    h.start_daemon();
    sched_create(&h, &["-w", "par"]);
    let first = sched_wait_started_count(&h, 1);
    h.consistently(
        Duration::from_secs(1),
        "second branch waits for capacity",
        || sched_started_names(&h).len() == 1,
    );
    sched_release_name(&h, &first[0]);
    sched_wait_started_count(&h, 2);
    sched_release_all(&h);
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Branches_ExtraBranchesCountAgainstLimit() {
    let h = H::new();
    let par = sched_parallel_workflow(&["a", "b", "c"]);
    h.write_config(&sched_yaml(&h, "max_workers: 2", &[&par]));
    sched_hold(&h, &["a", "b", "c"]);
    h.start_daemon();
    sched_create(&h, &["-w", "par"]);
    let running = sched_wait_started_count(&h, 2);
    h.consistently(
        Duration::from_secs(1),
        "third branch waits for capacity",
        || sched_started_names(&h).len() == 2,
    );
    sched_release_name(&h, &running[0]);
    sched_wait_started_count(&h, 3);
    sched_release_all(&h);
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Branches_WaitingBranchBeatsQueuedTask() {
    let h = H::new();
    let par = sched_parallel_workflow(&["a", "b"]);
    h.write_config(&sched_yaml(&h, "max_workers: 1", &[&par]));
    sched_hold(&h, &["a", "b", "work"]);
    h.start_daemon();
    sched_create(&h, &["-w", "par"]);
    let first = sched_wait_started_count(&h, 1);
    sched_create(&h, &[]);
    h.wait_status_in(2, "running", SCHED_WAIT);
    sched_release_name(&h, &first[0]);
    sched_wait_started_count(&h, 2);
    h.consistently(
        Duration::from_secs(1),
        "queued task waits behind the branch",
        || !sched_started(&h, 2, "work"),
    );
    sched_release_all(&h);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    sched_wait_started(&h, 2, "work");
}

#[test]
fn TestSCHED_Branches_CancelledWaiterGivesUpItsPlace() {
    let h = H::new();
    let par = sched_parallel_workflow(&["a", "b", "c"]);
    h.write_config(&sched_yaml(&h, "max_workers: 2", &[&par]));
    sched_hold(&h, &["a", "b", "c", "work"]);
    h.start_daemon();
    sched_create(&h, &["-w", "par"]);
    sched_wait_started_count(&h, 2);
    sched_create(&h, &[]);
    h.wait_status_in(2, "running", SCHED_WAIT);
    h.must_sakusen(&["stop", "1"]);
    sched_wait_started(&h, 2, "work");
    let names = sched_started_names(&h);
    if names.len() != 3 {
        errorf!(
            h,
            "started gates = {names:?}, want the two running branches and task 2"
        );
    }
}

#[test]
fn TestSCHED_Priority_InvalidRejectedWithoutDaemon() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    let want = r#"invalid priority "bogus" (allowed: low, medium, high, urgent)"#;
    let out = h.sakusen(&["create", "--title", "t", "--priority", "bogus", "input"]);
    sched_want_err(&h, &out, want);
    let out = h.sakusen(&["edit", "1", "--priority", "bogus"]);
    sched_want_err(&h, &out, want);
}

#[test]
fn TestSCHED_Priority_AcceptsEveryLevel() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    for (i, level) in ["low", "medium", "high", "urgent"].iter().enumerate() {
        sched_create(&h, &["--priority", level]);
        sched_field(&h, i as i64 + 1, "priority", level);
    }
}

#[test]
fn TestSCHED_Priority_SuspendToolPathRemoved() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    let tools = h.mcp().must_list_tools();
    if tools.iter().any(|t| t == "create_tasks_and_wait") {
        errorf!(h, "create_tasks_and_wait still advertised: {tools:?}");
    }
}

#[test]
fn TestSCHED_Priority_ExplicitOrStoredDefault() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &["--priority", "high"]);
    sched_field(&h, 1, "priority", "high");
    sched_create(&h, &[]);
    sched_field(&h, 2, "priority", "medium");
    sched_must_call(
        &h.mcp(),
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "i", "priority": "bogus"}),
    );
    sched_field(&h, 3, "priority", "medium");
}

#[test]
fn TestSCHED_Priority_RoutineWithoutPriorityTakesDefault() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(
        &h,
        SCHED_HOUR,
        "routines:\n  - name: r\n    workflow: w",
        &[],
    ));
    h.start_daemon();
    h.must_sakusen(&["routines", "run", "r"]);
    sched_field(&h, 1, "priority", "medium");
}

#[test]
fn TestSCHED_Priority_DefaultPriorityAppliedAtCreation() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(
        &h,
        SCHED_HOUR,
        "default_priority: high",
        &[],
    ));
    h.start_daemon();
    sched_create(&h, &[]);
    sched_field(&h, 1, "priority", "high");
}

#[test]
fn TestSCHED_Priority_ChangeAllowedOnAnyStatus() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    h.must_sakusen(&["edit", "1", "--priority", "urgent"]);
    sched_field(&h, 1, "priority", "urgent");
}

#[test]
fn TestSCHED_Priority_InvalidUpdateChangesNothing() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &["--priority", "low"]);
    let (text, is_err) = h
        .mcp()
        .must_call("update_task", json!({"task_id": 1, "priority": "bogus"}));
    sched_want_mcp_err(&h, &text, is_err, "invalid priority");
    sched_field(&h, 1, "priority", "low");
}

#[test]
fn TestSCHED_Priority_ChangeReordersWaitingTasks() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "max_workers: 1", &[]));
    h.start_daemon();
    sched_create(&h, &["--priority", "low"]);
    sched_create(&h, &["--priority", "low"]);
    h.wait_status(2, "pending");
    h.must_sakusen(&["edit", "2", "--priority", "urgent"]);
    h.restart_daemon();
    h.wait_status_in(1, "completed", SCHED_WAIT);
    h.wait_status_in(2, "completed", SCHED_WAIT);
    let got = sched_order(&h);
    if got != [2, 1] {
        errorf!(h, "launch order = {got:?}, want [2, 1]");
    }
}

#[test]
fn TestSCHED_NotBefore_InvalidValuesRejected() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    let m = h.mcp();
    for bad in ["2026-01-02", "2026-01-02T15:04:05", "+1h"] {
        let want = format!(
            r#"invalid not-before time "{bad}": expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00"#
        );
        let flag = format!("--not-before={bad}");
        let out = h.sakusen(&["create", "--title", "t", &flag, "input"]);
        sched_want_err(&h, &out, &format!("--not-before: {want}"));
        let (text, is_err) = m.must_call(
            "create_task",
            json!({"workflow": "w", "title": "t", "input": "i", "not_before": bad}),
        );
        sched_want_mcp_err(&h, &text, is_err, &want);
    }
    if sched_exists(&h, 1) {
        errorf!(h, "a task was created from an invalid not-before value");
    }
}

#[test]
fn TestSCHED_NotBefore_NormalizedToUTC() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &["--not-before=  2099-01-02T17:04:05+02:00  "]);
    sched_field(&h, 1, "not_before", "2099-01-02T15:04:05Z");
    sched_must_call(
        &h.mcp(),
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "i", "not_before": " 2099-01-02T10:04:05-05:00 "}),
    );
    sched_field(&h, 2, "not_before", "2099-01-02T15:04:05Z");
}

#[test]
fn TestSCHED_NotBefore_HoldsTaskUntilInstant() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    let at_secs = sched_now_millis() / 1000 + 4;
    let flag = format!("--not-before={}", sched_rfc3339(at_secs, -5));
    sched_create(&h, &[&flag]);
    h.wait_status(1, "pending");
    let remaining = at_secs * 1000 - sched_now_millis() - 1000;
    if remaining > 0 {
        let d = Duration::from_millis(remaining.min(2000) as u64);
        sched_stays(&h, d, 1, "pending");
    }
    h.wait_status_in(1, "completed", SCHED_WAIT);
    let started = sched_time(&h, &h.task(1), "started_at");
    if started < at_secs * 1000 {
        errorf!(
            h,
            "started at {started} ms, before not-before {} ms",
            at_secs * 1000
        );
    }
}

#[test]
fn TestSCHED_NotBefore_PastOffsetInstantIsEligible() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    // Later on the wall clock than now, but already past as an instant.
    let flag = format!(
        "--not-before={}",
        sched_rfc3339(sched_now_millis() / 1000 - 60, 10)
    );
    sched_create(&h, &[&flag]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_NotBefore_AndBlockerBothRequired() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    sched_must_call(
        &m,
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "i", "blocked_by": [1], "not_before": "2020-01-01T00:00:00Z"}),
    );
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_must_call(
        &m,
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "i", "not_before": "2099-01-01T00:00:00Z"}),
    );
    sched_must_call(
        &m,
        "update_task",
        json!({"task_id": 3, "add_blocked_by": [1]}),
    );
    sched_release(&h, 1, "work");
    h.wait_status_in(1, "completed", SCHED_WAIT);
    sched_release(&h, 2, "work");
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_stays(&h, Duration::from_secs(1), 3, "pending");
}

#[test]
fn TestSCHED_NotBefore_RetryClearsValue() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.hook("boom", "exit 1");
    h.start_daemon();
    sched_create(&h, &["-w", "bad", SCHED_FAR_FUTURE]);
    h.wait_status(1, "pending");
    h.must_sakusen(&["start", "1"]);
    h.wait_status_in(1, "failed", SCHED_WAIT);
    if h.task(1).get("not_before").is_none() {
        fatalf!(h, "not_before was cleared before the retry");
    }
    h.must_sakusen(&["retry", "1"]);
    if let Some(nb) = h.task(1).get("not_before") {
        errorf!(h, "not_before = {nb} after retry, want it cleared");
    }
    h.eventually(SCHED_WAIT, "the retried task to run again", || {
        sched_step_calls(&h, 1, "boom") == 2
    });
    h.wait_status_in(1, "failed", SCHED_WAIT);
}

#[test]
fn TestSCHED_NotBefore_SetReplaceClearOnPending() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &[]);
    h.wait_status(1, "pending");
    for at in ["2099-01-01T00:00:00Z", "2098-06-01T12:00:00Z"] {
        sched_must_call(&m, "update_task", json!({"task_id": 1, "not_before": at}));
        sched_field(&h, 1, "not_before", at);
    }
    sched_must_call(
        &m,
        "update_task",
        json!({"task_id": 1, "clear_not_before": true}),
    );
    let task = h.task(1);
    if !task["not_before"].is_null() {
        errorf!(h, "not_before after clear = {}", task["not_before"]);
    }
}

#[test]
fn TestSCHED_NotBefore_ChangeRejectedUnlessPending() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    let before = h.task(1)["not_before"].clone();

    let completed = "not_before can only be changed on a pending task (task #1 is completed)";
    let (text, is_err) = m.must_call(
        "update_task",
        json!({"task_id": 1, "not_before": "2099-01-01T00:00:00Z"}),
    );
    sched_want_mcp_err(&h, &text, is_err, completed);
    let (text, is_err) = m.must_call(
        "update_task",
        json!({"task_id": 1, "clear_not_before": true}),
    );
    sched_want_mcp_err(&h, &text, is_err, completed);
    let (text, is_err) = m.must_call(
        "update_task",
        json!({"task_id": 99, "not_before": "2099-01-01T00:00:00Z"}),
    );
    sched_want_mcp_err(
        &h,
        &text,
        is_err,
        "not_before can only be changed on a pending task (task #99 is not found)",
    );
    let after = h.task(1)["not_before"].clone();
    if after != before {
        errorf!(h, "not_before changed from {before} to {after}");
    }
}

#[test]
fn TestSCHED_Blockers_MergeFailedKeepsDependentPendingUntilRetried() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, &sched_verify_top(&h), &[]));
    h.hook(
        "boom",
        r#"echo "$SAKUSEN_TASK_ID" > "file-$SAKUSEN_TASK_ID.txt""#,
    );
    h.start_daemon();
    sched_create(&h, &["-w", "bad"]);
    h.wait_status_in(1, "merge-failed", SCHED_WAIT);
    sched_create_blocked(&h.mcp(), "w", &[1]);
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_verify_pass(&h);
    h.must_sakusen(&["retry-merge", "1"]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

/// Creates a task whose step commits a change, so it ends merge-failed while
/// `sched_verify_top` verification fails.
fn sched_merge_failed_yaml(h: &H) -> String {
    h.hook(
        "boom",
        r#"echo "$SAKUSEN_TASK_ID" > "file-$SAKUSEN_TASK_ID.txt""#,
    );
    sched_yaml(h, &sched_verify_top(h), &[])
}

fn sched_want_stranded(h: &H, id: i64, want: &str) {
    let (text, is_err) = h.mcp().must_call("get_task", json!({"task_id": id}));
    if is_err {
        fatalf!(h, "get_task {id}: {text}");
    }
    let got: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| fatalf!(h, "get_task {id}: decode JSON: {e}\nraw: {text}"));
    let reason = got["task"].get("stranded_reason");
    match (reason, want.is_empty()) {
        (None, true) => {}
        (Some(r), false) if r.as_str() == Some(want) => {}
        _ => errorf!(
            h,
            "get_task {id} stranded_reason = {reason:?}, want {want:?}"
        ),
    }
    let reason = h.task(id).get("stranded_reason").cloned();
    match (&reason, want.is_empty()) {
        (None, true) => {}
        (Some(r), false) if r.as_str() == Some(want) => {}
        _ => errorf!(
            h,
            "tasks {id} --json stranded_reason = {reason:?}, want {want:?}"
        ),
    }
    let out = h.must_sakusen(&["tasks", &id.to_string()]);
    let shown = out.lines().any(|l| l.starts_with("  Stranded:"));
    let line = format!("  Stranded:    {want}");
    if want.is_empty() && shown {
        errorf!(h, "tasks {id} shows a Stranded line:\n{}", out);
    } else if !want.is_empty() && !out.lines().any(|l| l == line) {
        errorf!(h, "tasks {id} output lacks {line:?}:\n{}", out);
    }
}

#[test]
fn TestSCHED_Stranded_MergeFailedBlockerReasonUntilMerged() {
    let h = H::new();
    h.write_config(&sched_merge_failed_yaml(&h));
    h.start_daemon();
    sched_create(&h, &["-w", "bad"]);
    h.wait_status_in(1, "merge-failed", SCHED_WAIT);
    sched_create_blocked(&h.mcp(), "w", &[1]);
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_want_stranded(
        &h,
        2,
        "blocker task #1 is merge-failed: retry its merge or remove the dependency",
    );
    sched_field(&h, 2, "error_message", "");
    sched_want_stranded(&h, 1, "");
    sched_verify_pass(&h);
    h.must_sakusen(&["retry-merge", "1"]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_want_stranded(&h, 2, "");
}

#[test]
fn TestSCHED_Stranded_ReasonFollowsDeletedBlockerAndRemovedEdge() {
    let h = H::new();
    h.write_config(&sched_merge_failed_yaml(&h));
    h.start_daemon();
    sched_create(&h, &["-w", "bad"]);
    sched_create(&h, &["-w", "bad"]);
    h.wait_status_in(1, "merge-failed", SCHED_WAIT);
    h.wait_status_in(2, "merge-failed", SCHED_WAIT);
    sched_create_blocked(&h.mcp(), "w", &[2, 1]);
    h.wait_status(3, "pending");
    sched_want_stranded(
        &h,
        3,
        "blocker tasks #1, #2 are merge-failed: retry their merges or remove the dependencies",
    );
    h.must_sakusen(&["delete", "--yes", "1"]);
    sched_want_stranded(
        &h,
        3,
        "blocker task #2 is merge-failed: retry its merge or remove the dependency",
    );
    sched_field(&h, 3, "status", "pending");
    sched_verify_pass(&h);
    h.must_sakusen(&["depends-on", "rm", "3", "2"]);
    sched_want_stranded(&h, 3, "");
    h.wait_status_in(3, "completed", SCHED_WAIT);
    sched_field(&h, 2, "status", "merge-failed");
}

#[test]
fn TestSCHED_Blockers_EdgePersistsAfterBlockerCompletes() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    sched_create_blocked(&h.mcp(), "w", &[1]);
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_release(&h, 1, "work");
    sched_wait_started(&h, 2, "work");
    sched_release(&h, 2, "work");
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_want_deps(&h, 2, &["1"]);
}

#[test]
fn TestSCHED_Blockers_CrossProjectEdgeGates() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    let other = h.add_project(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    sched_must_call(
        &h.mcp(),
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "i", "project_path": other, "blocked_by": [1]}),
    );
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_release(&h, 1, "work");
    sched_release(&h, 2, "work");
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Blockers_AddingEdgeTwiceIsNoOp() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    let want = "Task #2 now blocked by #1";
    for _ in 0..2 {
        let out = h.must_sakusen(&["depends-on", "add", "2", "1"]);
        if !out.contains(want) {
            errorf!(h, "output {out:?} missing {want:?}");
        }
    }
    sched_want_deps(&h, 2, &["1"]);
}

#[test]
fn TestSCHED_Blockers_CreateRejectsFailedBlocker() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.hook("boom", "exit 1");
    h.start_daemon();
    sched_create(&h, &["-w", "bad"]);
    h.wait_status_in(1, "failed", SCHED_WAIT);
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "i", "blocked_by": [1]}),
    );
    sched_want_mcp_err(&h, &text, is_err, "task #1 in blocked_by is failed");
    if sched_exists(&h, 2) {
        errorf!(h, "task created despite the failed blocker");
    }
}

#[test]
fn TestSCHED_Blockers_CreateDropsListWithUnknownBlocker() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "i", "blocked_by": [1, 99]}),
    );
    sched_want_mcp_err(&h, &text, is_err, "task #99 in blocked_by does not exist");
    if sched_exists(&h, 2) {
        errorf!(h, "task 2 was created despite the unknown blocker");
    }
}

#[test]
fn TestSCHED_Blockers_ExplicitAndReferencedMergeWithoutDuplicates() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    sched_wait_started(&h, 2, "work");
    sched_must_call(
        &m,
        "create_task",
        json!({"workflow": "w", "title": "t", "input": "{{tasks.1.context}} {{tasks.2.context}}", "blocked_by": [1]}),
    );
    sched_want_deps(&h, 3, &["1", "2"]);
}

#[test]
fn TestSCHED_Blockers_SuspendToolPathRemoved() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    let tools = h.mcp().must_list_tools();
    if tools.iter().any(|t| t == "create_tasks_and_wait") {
        errorf!(h, "create_tasks_and_wait still advertised: {tools:?}");
    }
}

#[test]
fn TestSCHED_TaskRefs_UnfinishedReferenceBlocks() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    h.must_sakusen(&["create", "--title", "t", "use {{tasks.1.context}}"]);
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_want_deps(&h, 2, &["1"]);
    sched_release(&h, 1, "work");
    sched_wait_started(&h, 2, "work");
}

#[test]
fn TestSCHED_TaskRefs_CompletedReferenceAddsNoBlocker() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    h.must_sakusen(&["create", "--title", "t", "use {{tasks.1.context}}"]);
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_want_deps(&h, 2, &[]);
}

#[test]
fn TestSCHED_TaskRefs_SelfReferenceAddsNoBlocker() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status(1, "pending");
    h.must_sakusen(&["edit", "1", "--input", "self {{tasks.1.context}}"]);
    sched_want_deps(&h, 1, &[]);
}

#[test]
fn TestSCHED_TaskRefs_InvalidReferencesRejected() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, &sched_verify_top(&h), &[]));
    let other = h.add_project(&sched_yaml(&h, "", &[]));
    h.hook(
        "boom",
        r#"echo x > "file-$SAKUSEN_TASK_ID.txt"; [ "$SAKUSEN_TASK_ID" != 1 ] || exit 1"#,
    );
    h.start_daemon();
    sched_create(&h, &["-w", "bad"]);
    h.wait_status_in(1, "failed", SCHED_WAIT);
    sched_create(&h, &["-w", "bad"]);
    h.wait_status_in(2, "merge-failed", SCHED_WAIT);
    sched_create_in(&h, &other, &[]);

    for (reference, want) in [
        (
            "{{tasks.99.context}}",
            "task #99 referenced in input does not exist",
        ),
        (
            "{{tasks.1.context}}",
            "task #1 referenced in input is failed",
        ),
        (
            "{{tasks.2.context}}",
            "task #2 referenced in input is merge-failed",
        ),
        (
            "{{tasks.3.context}}",
            "task #3 referenced in input belongs to another project",
        ),
        ("{{tasks.1.nonsense}}", "nonsense"),
    ] {
        let input = format!("use {reference}");
        let out = h.sakusen(&["create", "--title", "t", &input]);
        sched_want_err(&h, &out, want);
    }
    if sched_exists(&h, 4) {
        errorf!(h, "a task was created from a rejected reference");
    }
}

#[test]
fn TestSCHED_TaskRefs_EditAddsBlockerAndNeverRemovesIt() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    h.wait_status(3, "pending");

    h.must_sakusen(&["edit", "3", "--input", "use {{tasks.1.context}}"]);
    h.must_sakusen(&["edit", "3", "--context", "use {{tasks.2.context}}"]);
    h.must_sakusen(&["edit", "3", "--input", "no reference any more"]);
    sched_want_deps(&h, 3, &["1", "2"]);

    let out = h.sakusen(&["edit", "3", "--context", "use {{tasks.99.context}}"]);
    sched_want_err(&h, &out, "task #99 referenced in context does not exist");
}

#[test]
fn TestSCHED_DependsOn_ArgumentErrors() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    let cases: [(&[&str], &str); 5] = [
        (&["x", "1"], "invalid task ID: x"),
        (&["1", "y"], "invalid blocked-by ID: y"),
        (&["1", "1"], "a task cannot depend on itself"),
        (&["0", "1"], "task id is required"),
        (&["1", "0"], "blocked-by id is required"),
    ];
    for verb in ["add", "rm"] {
        for (args, want) in cases {
            let mut full = vec!["depends-on", verb];
            full.extend_from_slice(args);
            sched_want_err(&h, &h.sakusen(&full), want);
        }
        let usage: [&[&str]; 2] = [&["1"], &["1", "2", "3"]];
        for args in usage {
            let mut full = vec!["depends-on", verb];
            full.extend_from_slice(args);
            if h.sakusen(&full).code == 0 {
                errorf!(
                    h,
                    "depends-on {verb} {args:?}: exit 0, want a usage failure"
                );
            }
        }
    }
}

#[test]
fn TestSCHED_DependsOn_RemoveAndDaemonErrors() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    let want = "Task #2 no longer blocked by #1";
    for _ in 0..2 {
        let out = h.must_sakusen(&["depends-on", "rm", "2", "1"]);
        if !out.contains(want) {
            errorf!(h, "output {out:?} missing {want:?}");
        }
    }
    let out = h.sakusen(&["depends-on", "add", "2", "99"]);
    sched_want_err(&h, &out, "update dependency for task 2: ");
}

#[test]
fn TestSCHED_DependsOn_ListOutput() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    let out = h.must_sakusen(&["depends-on", "list", "3"]);
    if !out.contains("Task #3 has no dependencies") {
        errorf!(h, "empty list output = {out:?}");
    }
    h.must_sakusen(&["depends-on", "add", "3", "1"]);
    h.must_sakusen(&["depends-on", "add", "3", "2"]);
    sched_want_deps(&h, 3, &["1", "2"]);
    let out = h.sakusen(&["depends-on", "list", "x"]);
    sched_want_err(&h, &out, "invalid task ID: x");
}

#[test]
fn TestSCHED_UpdateDeps_MissingTasksAndCycle() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    let (text, is_err) = m.must_call("update_task", json!({"task_id": 99, "add_blocked_by": [1]}));
    sched_want_mcp_err(&h, &text, is_err, "task #99 not found");
    let (text, is_err) = m.must_call("update_task", json!({"task_id": 1, "add_blocked_by": [99]}));
    sched_want_mcp_err(&h, &text, is_err, "task #99 not found");

    sched_must_call(
        &m,
        "update_task",
        json!({"task_id": 2, "add_blocked_by": [1]}),
    );
    sched_must_call(
        &m,
        "update_task",
        json!({"task_id": 3, "add_blocked_by": [2]}),
    );
    let (text, is_err) = m.must_call("update_task", json!({"task_id": 1, "add_blocked_by": [3]}));
    sched_want_mcp_err(
        &h,
        &text,
        is_err,
        "adding this dependency would create a cycle",
    );
    sched_want_deps(&h, 1, &[]);

    sched_must_call(
        &m,
        "update_task",
        json!({"task_id": 2, "remove_blocked_by": [1]}),
    );
    sched_want_deps(&h, 2, &[]);
}

#[test]
fn TestSCHED_UpdateDeps_AllowedOnAnyStatus() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    sched_create(&h, &[]);
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_must_call(
        &h.mcp(),
        "update_task",
        json!({"task_id": 1, "add_blocked_by": [2]}),
    );
    sched_want_deps(&h, 1, &["2"]);
}

#[test]
fn TestSCHED_Blockers_AddingFailedBlockerRejected() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.hook("boom", "exit 1");
    h.start_daemon();
    sched_create(&h, &["-w", "bad"]);
    h.wait_status_in(1, "failed", SCHED_WAIT);
    sched_create(&h, &[SCHED_FAR_FUTURE]);
    h.wait_status(2, "pending");
    if h.sakusen(&["depends-on", "add", "2", "1"]).code == 0 {
        errorf!(h, "depends-on add accepted an already failed blocker");
    }
    sched_want_deps(&h, 2, &[]);
}

#[test]
fn TestSCHED_Cascade_FailsDependentsTransitively() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold_fail(&h, "boom");
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &["-w", "bad"]);
    sched_wait_started(&h, 1, "boom");
    sched_create_blocked(&m, "w", &[1]);
    sched_create_blocked(&m, "w", &[2]);
    h.wait_status(3, "pending");
    sched_release(&h, 1, "boom");
    h.wait_status_in(1, "failed", SCHED_WAIT);
    h.wait_status_in(2, "failed", SCHED_WAIT);
    h.wait_status_in(3, "failed", SCHED_WAIT);
    sched_field(&h, 2, "error_message", "blocker task #1 failed");
    sched_field(&h, 3, "error_message", "blocker task #2 failed");

    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "failed", SCHED_WAIT);
    sched_stays(&h, Duration::from_secs(1), 2, "failed");
    let calls = h.stub_calls("step");
    if calls.len() != 2 {
        errorf!(
            h,
            "stub calls = {calls:?}, want only the blocker's two runs"
        );
    }
}

#[test]
fn TestSCHED_Cascade_StopsAtStartedDependent() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold_fail(&h, "boom");
    sched_hold(&h, &["work"]);
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &["-w", "bad"]);
    sched_wait_started(&h, 1, "boom");
    sched_create_blocked(&m, "w", &[1]);
    sched_create_blocked(&m, "w", &[2]);
    h.wait_status(3, "pending");
    h.must_sakusen(&["start", "2"]);
    sched_wait_started(&h, 2, "work");
    sched_release(&h, 1, "boom");
    h.wait_status_in(1, "failed", SCHED_WAIT);
    sched_stays(&h, Duration::from_secs(1), 2, "running");
    sched_stays(&h, Duration::from_secs(1), 3, "pending");
}

#[test]
fn TestSCHED_Cascade_ShutdownSweepDoesNotCascade() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    sched_create_blocked(&h.mcp(), "w", &[1]);
    h.wait_status(2, "pending");
    // stop_daemon returns once the old daemon has exited, so its shutdown
    // handling is complete before anything below is read.
    h.restart_daemon();
    let status = sched_status(&h, 1);
    if status != "pending" && status != "running" {
        errorf!(
            h,
            "blocker status = {status:?} after restart, want pending or running"
        );
    }
    sched_field(&h, 2, "status", "pending");
    sched_field(&h, 2, "error_message", "");
    h.eventually(SCHED_WAIT, "the blocker to resume its step", || {
        sched_step_calls(&h, 1, "work") == 2
    });
    sched_field(&h, 2, "status", "pending");
    sched_release(&h, 1, "work");
    h.wait_status_in(1, "completed", SCHED_WAIT);
    sched_wait_started(&h, 2, "work");
    sched_release(&h, 2, "work");
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_ManualStart_BypassesGates() {
    let h = H::new();
    h.write_config(&sched_yaml(
        &h,
        "max_workers: 8",
        &[SCHED_NO_WORKTREE, SCHED_EXCLUSIVE],
    ));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    let m = h.mcp();
    sched_create(&h, &["-w", "nowt"]);
    sched_wait_started(&h, 1, "work");

    sched_create_blocked(&m, "w", &[1]);
    h.wait_status(2, "pending");
    h.must_sakusen(&["start", "2"]);
    sched_wait_started(&h, 2, "work");

    sched_create(&h, &[SCHED_FAR_FUTURE]);
    h.wait_status(3, "pending");
    h.must_sakusen(&["start", "3"]);
    sched_wait_started(&h, 3, "work");

    sched_create(&h, &["-w", "excl"]);
    h.eventually(SCHED_WAIT, "lock wait to be visible", || {
        !h.task(4)["workdir_held_by"].is_null()
    });
    h.must_sakusen(&["start", "4"]);
    h.wait_status_in(4, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_ManualStart_RespectsWorkerLimit() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "max_workers: 1", &[]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &[]);
    sched_wait_started(&h, 1, "work");
    sched_create(&h, &[SCHED_FAR_FUTURE]);
    h.wait_status(2, "pending");
    h.must_sakusen(&["start", "2"]);
    h.wait_status_in(2, "running", SCHED_WAIT);
    h.consistently(
        Duration::from_secs(1),
        "started task queues behind the limit",
        || !sched_started(&h, 2, "work"),
    );
    sched_release(&h, 1, "work");
    sched_wait_started(&h, 2, "work");
}

#[test]
fn TestSCHED_ManualStart_RejectsOtherStatuses() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    let out = h.sakusen(&["start", "1"]);
    sched_want_err(&h, &out, "task is not startable (status: completed)");
}

#[test]
fn TestSCHED_ManualStart_AcceptsAwaitingApprovalAndTmux() {
    let h = H::new();
    h.write_config(&sched_yaml(
        &h,
        "",
        &[
            "{name: gate, steps: [{name: work, prompt: p}, {name: approve, human: true, prompt: h}]}",
            "{name: tmuxw, agent: tm, steps: [{name: tstep, prompt: p}]}",
        ],
    ));
    h.start_daemon();
    sched_create(&h, &["-w", "gate"]);
    h.wait_status_in(1, "awaiting-approval", SCHED_WAIT);
    let out = h.sakusen(&["start", "1"]);
    if out.code != 0 {
        errorf!(
            h,
            "start on awaiting-approval: exit {}: {}",
            out.code,
            out.stderr
        );
    }
    sched_create(&h, &["-w", "tmuxw"]);
    h.wait_status_in(2, "tmux", SCHED_WAIT);
    let out = h.sakusen(&["start", "2"]);
    if out.code != 0 {
        errorf!(h, "start on tmux: exit {}: {}", out.code, out.stderr);
    }
}

#[test]
fn TestSCHED_Suspend_ParentFreesSlotForChildren() {
    let h = H::new();
    let parent = sched_fanout(
        "fan",
        "{name: a, workflow: child, input: i}, {name: b, workflow: child, input: i}, {name: c, workflow: child, input: i}",
        "",
    );
    h.write_config(&sched_yaml(&h, "max_workers: 1", &[&parent, SCHED_CHILD]));
    sched_hold(&h, &["cwork"]);
    h.start_daemon();
    sched_create(&h, &["-w", "parent"]);
    h.wait_status_in(1, "awaiting-children", SCHED_WAIT);
    h.eventually(SCHED_WAIT, "first child to run", || {
        !sched_started_names(&h).is_empty()
    });

    let waiting = sched_waits_on(&h, 1);
    if waiting.len() != 3 {
        fatalf!(h, "waits_on = {waiting:?}, want three children");
    }
    sched_stays(&h, Duration::from_secs(1), 1, "awaiting-children");
    let n = sched_step_calls(&h, 1, "after");
    if n != 0 {
        errorf!(
            h,
            "parent advanced while suspended: {n} calls of the next step"
        );
    }

    for &id in &waiting {
        sched_wait_started(&h, id, "cwork");
        sched_release(&h, id, "cwork");
        h.wait_status_in(id, "completed", SCHED_WAIT);
    }
    h.wait_status_in(1, "completed", SCHED_WAIT);
    let n = sched_step_calls(&h, 1, "after");
    if n != 1 {
        errorf!(h, "next step ran {n} times, want 1");
    }
    let got = sched_waits_on(&h, 1);
    if !got.is_empty() {
        errorf!(h, "waits_on after resume = {got:?}, want none");
    }
}

#[test]
fn TestSCHED_Suspend_SurvivesRestartAndResumesOnLaterPass() {
    // A one-hour poll limits every evaluation to a startup pass, so each restart
    // is exactly one pass and no child is running when the daemon stops.
    let h = H::new();
    let parent = sched_fanout("fan", "{name: a, workflow: child, input: i}", "");
    h.write_config(&sched_yaml_poll(
        &h,
        SCHED_HOUR,
        "",
        &[&parent, SCHED_CHILD],
    ));
    h.start_daemon();
    sched_create(&h, &["-w", "parent"]);
    h.wait_status(1, "pending");
    h.restart_daemon();
    h.wait_status_in(1, "awaiting-children", SCHED_WAIT);
    h.wait_status(2, "pending");

    h.restart_daemon();
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_stays(&h, Duration::from_secs(1), 1, "awaiting-children");

    // The startup pass evaluates startable tasks before suspended parents.
    h.restart_daemon();
    h.wait_status_in(1, "pending", SCHED_WAIT);

    h.restart_daemon();
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Resume_FailedChildDoesNotFailParent() {
    let h = H::new();
    let parent = sched_fanout(
        "fan",
        "{name: a, workflow: child, input: i}, {name: b, workflow: child-bad, input: i}",
        "require: any, ",
    );
    h.write_config(&sched_yaml(
        &h,
        "",
        &[&parent, SCHED_CHILD, SCHED_CHILD_BAD],
    ));
    h.hook("cboom", "exit 1");
    h.start_daemon();
    sched_create(&h, &["-w", "parent"]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    let mut statuses = [sched_status(&h, 2), sched_status(&h, 3)];
    statuses.sort();
    if statuses != ["completed", "failed"] {
        errorf!(
            h,
            "child statuses = {statuses:?}, want one completed and one failed"
        );
    }
}

#[test]
fn TestSCHED_Resume_NodesFanoutResumesOnAnyTerminalChild() {
    let h = H::new();
    let parent = sched_fanout(
        "fan",
        "{name: a, workflow: mchild, input: i}, {name: b, workflow: mchild, input: i}, {name: c, workflow: mchild, input: i, needs: [a]}",
        "",
    );
    h.write_config(&sched_yaml(
        &h,
        "",
        &[
            &parent,
            "{name: mchild, on_complete: merge, steps: [{name: cwork, prompt: p}]}",
        ],
    ));
    sched_hold(&h, &["cwork"]);
    h.start_daemon();
    sched_create(&h, &["-w", "parent"]);
    h.wait_status_in(1, "awaiting-children", SCHED_WAIT);
    sched_wait_started(&h, 2, "cwork");
    sched_wait_started(&h, 3, "cwork");
    if sched_exists(&h, 4) {
        fatalf!(h, "node c spawned before its dependency finished");
    }
    sched_release(&h, 2, "cwork");
    h.eventually(
        SCHED_WAIT,
        "node c to spawn while node b still runs",
        || sched_exists(&h, 4),
    );
    let got = sched_status(&h, 3);
    if got != "running" {
        errorf!(h, "node b status = {got:?}, want running");
    }
    sched_release(&h, 3, "cwork");
    sched_wait_started(&h, 4, "cwork");
    sched_release(&h, 4, "cwork");
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Resume_FromFanoutWaitsForEveryChild() {
    let h = H::new();
    h.write_config(&sched_yaml(
        &h,
        "",
        &[
            "{name: parent, steps: [{name: pub, prompt: p}, {name: fan, fanout: {from: pub, workflow: child}}, {name: after, prompt: p}]}",
            SCHED_CHILD,
        ],
    ));
    h.hook(
        "pub",
        r#"printf '%s' '[{"slug":"one","title":"One","input":"i"},{"slug":"two","title":"Two","input":"i"}]' > items.json
"$CONF_BIN" publish-items --file items.json >/dev/null
rm items.json"#,
    );
    sched_hold(&h, &["cwork"]);
    h.start_daemon();
    sched_create(&h, &["-w", "parent"]);
    h.wait_status_in(1, "awaiting-children", SCHED_WAIT);
    sched_wait_started(&h, 2, "cwork");
    sched_wait_started(&h, 3, "cwork");
    sched_release(&h, 2, "cwork");
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_stays(&h, Duration::from_secs(1), 1, "awaiting-children");
    sched_release(&h, 3, "cwork");
    h.wait_status_in(1, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Delete_BlockerUnblocksDependent() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[]));
    h.start_daemon();
    sched_create(&h, &[SCHED_FAR_FUTURE]);
    h.wait_status(1, "pending");
    sched_create_blocked(&h.mcp(), "w", &[1]);
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    h.must_sakusen(&["delete", "--yes", "1"]);
    h.wait_status_in(2, "completed", SCHED_WAIT);
    sched_want_deps(&h, 2, &[]);
}

#[test]
fn TestSCHED_Delete_DependentRemovesItsEdges() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[]));
    h.start_daemon();
    sched_create(&h, &[]);
    sched_create(&h, &[]);
    h.must_sakusen(&["depends-on", "add", "2", "1"]);
    h.must_sakusen(&["delete", "--yes", "1"]);
    sched_want_deps(&h, 2, &[]);
}

#[test]
fn TestSCHED_Delete_WaitedChildReleasesParent() {
    let h = H::new();
    let parent = sched_fanout("fan", "{name: a, workflow: child, input: i}", "");
    h.write_config(&sched_yaml(&h, "", &[&parent, SCHED_CHILD]));
    sched_hold(&h, &["cwork"]);
    h.start_daemon();
    sched_create(&h, &["-w", "parent"]);
    h.wait_status_in(1, "awaiting-children", SCHED_WAIT);
    sched_wait_started(&h, 2, "cwork");
    sched_stays(&h, Duration::from_secs(1), 1, "awaiting-children");
    h.must_sakusen(&["delete", "--yes", "2"]);
    h.eventually(
        SCHED_WAIT,
        "parent to be re-evaluated without the deleted child",
        || {
            let waiting = sched_waits_on(&h, 1);
            sched_status(&h, 1) != "awaiting-children"
                || (!waiting.is_empty() && !waiting.contains(&2))
        },
    );
}

#[test]
fn TestSCHED_Lock_WaitsForPausedHolderThenStarts() {
    let h = H::new();
    h.write_config(&sched_yaml(
        &h,
        "",
        &[
            "{name: session, worktree: false, steps: [{name: work, prompt: p}, {name: approve, human: true, prompt: h}]}",
            SCHED_EXCLUSIVE,
        ],
    ));
    h.start_daemon();
    sched_create(&h, &["-w", "session"]);
    h.wait_status_in(1, "awaiting-approval", SCHED_WAIT);
    sched_create(&h, &["-w", "excl"]);
    h.eventually(SCHED_WAIT, "task 2 to report its holder", || {
        h.task(2)["workdir_held_by"].as_i64() == Some(1)
    });
    if h.task(1).get("workdir_held_by").is_some() {
        errorf!(h, "holder reports workdir_held_by");
    }
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    h.must_sakusen(&["continue", "1"]);
    h.wait_status_in(1, "completed", SCHED_WAIT);
    h.wait_status_in(2, "completed", SCHED_WAIT);
    if h.task(2).get("workdir_held_by").is_some() {
        errorf!(h, "workdir_held_by still set after the task started");
    }
}

#[test]
fn TestSCHED_Lock_WaitRecordDroppedWhenTaskStopsBeingEligible() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[SCHED_NO_WORKTREE, SCHED_EXCLUSIVE]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &["-w", "nowt"]);
    sched_wait_started(&h, 1, "work");
    sched_create(&h, &["-w", "excl"]);
    h.eventually(SCHED_WAIT, "task 2 to report its holder", || {
        h.task(2)["workdir_held_by"].as_i64() == Some(1)
    });
    sched_must_call(
        &h.mcp(),
        "update_task",
        json!({"task_id": 2, "not_before": "2099-01-01T00:00:00Z"}),
    );
    h.eventually(SCHED_WAIT, "wait record to be dropped", || {
        h.task(2).get("workdir_held_by").is_none()
    });
}

#[test]
fn TestSCHED_Lock_TmuxSessionHolds() {
    let h = H::new();
    h.write_config(&sched_yaml(
        &h,
        "",
        &[
            "{name: tmuxw, worktree: false, agent: tm, steps: [{name: tstep, prompt: p}]}",
            SCHED_EXCLUSIVE,
        ],
    ));
    // The session stays up with no step-done sentinel until released.
    h.hook(
        "tstep",
        &sched_hold_script(
            &h,
            r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '{}\n' > "$SAKUSEN_DONE_DIR/.tmp-$$"
mv "$SAKUSEN_DONE_DIR/.tmp-$$" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-1.json"
exec sleep 120"#,
        ),
    );
    h.start_daemon();
    sched_create(&h, &["-w", "tmuxw"]);
    h.wait_status_in(1, "tmux", SCHED_WAIT);
    sched_wait_started(&h, 1, "tstep");
    sched_create(&h, &["-w", "excl"]);
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_field(&h, 1, "status", "tmux");
    sched_release(&h, 1, "tstep");
    h.wait_status_in(1, "completed", SCHED_WAIT);
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Lock_NonOptedInTasksNeverWait() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[SCHED_NO_WORKTREE]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &["-w", "nowt"]);
    sched_wait_started(&h, 1, "work");
    sched_create(&h, &["-w", "nowt"]);
    sched_wait_started(&h, 2, "work");
}

#[test]
fn TestSCHED_Lock_NonOptedInHolderBlocksExclusive() {
    let h = H::new();
    h.write_config(&sched_yaml(&h, "", &[SCHED_NO_WORKTREE, SCHED_EXCLUSIVE]));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &["-w", "nowt"]);
    sched_wait_started(&h, 1, "work");
    sched_create(&h, &["-w", "excl"]);
    h.wait_status(2, "pending");
    sched_stays(&h, Duration::from_secs(1), 2, "pending");
    sched_release(&h, 1, "work");
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Lock_ExclusiveWithWorktreeDoesNotWait() {
    let h = H::new();
    h.write_config(&sched_yaml(
        &h,
        "",
        &[
            SCHED_NO_WORKTREE,
            "{name: wtex, exclusive_workdir: true, steps: [{name: sync, prompt: p}]}",
        ],
    ));
    sched_hold(&h, &["work"]);
    h.start_daemon();
    sched_create(&h, &["-w", "nowt"]);
    sched_wait_started(&h, 1, "work");
    sched_create(&h, &["-w", "wtex"]);
    h.wait_status_in(2, "completed", SCHED_WAIT);
}

#[test]
fn TestSCHED_Lock_NonHoldersDoNotBlock() {
    subtests(
        &[
            "worktree-task",
            "other-project",
            "pending-task",
            "terminal-task",
        ],
        |&name| {
            let h = H::new();
            h.write_config(&sched_yaml(&h, "", &[SCHED_NO_WORKTREE, SCHED_EXCLUSIVE]));
            let other = h.add_project(&sched_yaml(&h, "", &[SCHED_NO_WORKTREE]));
            sched_hold(&h, &["work"]);
            h.start_daemon();
            match name {
                "worktree-task" => {
                    sched_create(&h, &[]);
                    sched_wait_started(&h, 1, "work");
                }
                "other-project" => {
                    sched_create_in(&h, &other, &["-w", "nowt"]);
                    sched_wait_started(&h, 1, "work");
                }
                "pending-task" => {
                    sched_create(&h, &["-w", "nowt", SCHED_FAR_FUTURE]);
                    h.wait_status(1, "pending");
                }
                _ => {
                    sched_release(&h, 1, "work");
                    sched_create(&h, &["-w", "nowt"]);
                    h.wait_status_in(1, "completed", SCHED_WAIT);
                }
            }
            sched_create(&h, &["-w", "excl"]);
            h.wait_status_in(2, "completed", SCHED_WAIT);
        },
    );
}

#[test]
fn TestSCHED_Lock_OnlyOneWaiterStartsPerPass() {
    let h = H::new();
    h.write_config(&sched_yaml_poll(&h, SCHED_HOUR, "", &[SCHED_EXCLUSIVE]));
    sched_hold(&h, &["sync"]);
    h.start_daemon();
    sched_create(&h, &["-w", "excl"]);
    sched_create(&h, &["-w", "excl"]);
    h.wait_status(2, "pending");
    h.restart_daemon();
    h.eventually(SCHED_WAIT, "one waiter to start", || {
        sched_started_names(&h).len() == 1
    });
    h.consistently(Duration::from_secs(1), "second waiter holds back", || {
        sched_started_names(&h).len() == 1
    });
    sched_release(&h, 1, "sync");
    sched_release(&h, 2, "sync");
    let names = sched_started_names(&h);
    let first_id: i64 = names[0]
        .split('-')
        .next()
        .and_then(|id| id.parse().ok())
        .unwrap_or_else(|| fatalf!(h, "bad gate name {:?}", names[0]));
    let second_id = 3 - first_id;
    h.wait_status_in(first_id, "completed", SCHED_WAIT);
    let got = sched_status(&h, second_id);
    if got != "pending" {
        errorf!(
            h,
            "second waiter status = {got:?}, want pending until the next pass"
        );
    }
    h.restart_daemon();
    h.wait_status_in(second_id, "completed", SCHED_WAIT);
}
