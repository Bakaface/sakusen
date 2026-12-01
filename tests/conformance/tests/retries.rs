#![allow(non_snake_case)]

use conformance::harness::setup_fail;
use conformance::prelude::*;
use regex::Regex;
use std::time::{SystemTime, UNIX_EPOCH};

const RT_WAIT: Duration = Duration::from_secs(45);
/// Short ceiling for waits a pass ends early, so a failed one fits the test budget.
const SHORT_WAIT: Duration = Duration::from_secs(15);

const OVERLOADED: &str =
    r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
/// Keeps a requeued task pending for the whole test.
const LONG_BACKOFF: &str = "retry: {backoff_min: 1m, backoff_max: 1m, quota_wait: 1h}";
const SHORT_BACKOFF: &str = "retry: {backoff_min: 1s, backoff_max: 1s}";
const ONE_STEP: [&str; 1] = ["{name: s, prompt: x}"];
const STAMP_RE: &str = r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ";

/// A project config whose headless `stub` agent runs workflow `w`. `top`
/// holds extra top-level keys.
fn rt_yaml(h: &H, top: &str, steps: &[&str]) -> String {
    let command = &h.stub_path;
    let steps: String = steps.iter().map(|s| format!("      - {s}\n")).collect();
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: {command:?}}}\npoll_interval: 100ms\ngit: {{base_branch: main}}\non_complete: none\n{top}\nworkflows:\n  - name: w\n    steps:\n{steps}"
    )
}

fn rt_start(h: &H, top: &str, steps: &[&str]) {
    h.write_config(&rt_yaml(h, top, steps));
    h.start_daemon();
}

fn rt_create(h: &H) {
    h.must_sakusen(&["create", "--title", "retry task", "retry task input"]);
}

/// Creates task 2 blocked by task 1.
fn rt_create_dependent(h: &H) {
    let (text, is_error) = h.mcp().must_call(
        "create_task",
        json!({"workflow": "w", "title": "dependent", "input": "i", "blocked_by": [1]}),
    );
    if is_error {
        setup_fail(&format!("create dependent: {text}"));
    }
}

/// Makes step `step` print the lines of `output` and exit 1 on its first
/// `runs` runs; later runs answer normally.
fn rt_fail_runs(h: &H, step: &str, runs: u32, output: &str) {
    let path = format!("{}/fail-{step}.txt", h.home);
    h.write_file(&path, &format!("{output}\n"));
    h.hook(
        step,
        &format!(
            "n=$(cat \"$HOME/runs-{step}\" 2>/dev/null || echo 0)\necho $((n + 1)) > \"$HOME/runs-{step}\"\nif [ \"$n\" -lt {runs} ]; then\n  cat {path:?}\n  exit 1\nfi\n"
        ),
    );
}

fn rt_fail_always(h: &H, step: &str, output: &str) {
    rt_fail_runs(h, step, 1000, output);
}

/// Runs of task 1's step `step`.
fn rt_runs(h: &H, step: &str) -> usize {
    h.stub_calls("step")
        .iter()
        .filter(|c| c.step == step && c.env.get("SAKUSEN_TASK_ID").map(String::as_str) == Some("1"))
        .count()
}

fn rt_str(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn rt_int(v: &Value, key: &str) -> i64 {
    v[key].as_i64().unwrap_or(0)
}

/// Waits until task 1 is pending again with `attempts` counted retries.
fn rt_wait_requeued(h: &H, id: i32, attempts: i64) -> Value {
    let mut last = Value::Null;
    h.eventually(
        RT_WAIT,
        &format!("task {id} requeued with {attempts} attempt(s)"),
        || {
            last = h.task(id);
            rt_str(&last, "status") == "pending"
                && rt_int(&last, "step_attempts") == attempts
                && !rt_str(&last, "last_failure_class").is_empty()
        },
    );
    last
}

/// Polls the task until `cond` holds; `Err` carries the last reading.
fn rt_poll(h: &H, id: i32, d: Duration, cond: impl Fn(&Value) -> bool) -> Result<Value, Value> {
    let deadline = std::time::Instant::now() + d;
    loop {
        let v = h.task(id);
        if cond(&v) {
            return Ok(v);
        }
        if std::time::Instant::now() > deadline {
            return Err(v);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Waits until the task fails or is requeued with a class.
fn rt_wait_classified(h: &H, id: i32) -> Value {
    let cond = |v: &Value| {
        let status = rt_str(v, "status");
        status == "failed" || (status == "pending" && !rt_str(v, "last_failure_class").is_empty())
    };
    match rt_poll(h, id, RT_WAIT, cond) {
        Ok(v) => v,
        Err(last) => fatalf!(h, "task {id} neither failed nor requeued: {last}"),
    }
}

fn rt_log(h: &H, id: i32) -> String {
    h.sakusen(&["logs", &id.to_string()]).stdout
}

fn rt_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn rt_days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parses an RFC 3339 timestamp into Unix seconds.
fn rt_epoch(s: &str) -> Option<f64> {
    if s.len() < 20 || !s.is_char_boundary(19) {
        return None;
    }
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let secs = rt_days_from_civil(n(0, 4)?, n(5, 7)?, n(8, 10)?) * 86400
        + n(11, 13)? * 3600
        + n(14, 16)? * 60
        + n(17, 19)?;
    let mut rest = &s[19..];
    let mut frac = 0.0;
    if let Some(r) = rest.strip_prefix('.') {
        let end = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        frac = format!("0.{}", &r[..end]).parse().ok()?;
        rest = &r[end..];
    }
    let offset = if rest == "Z" {
        0
    } else {
        let sign = match rest.get(0..1)? {
            "+" => 1,
            "-" => -1,
            _ => return None,
        };
        sign * (rest.get(1..3)?.parse::<i64>().ok()? * 3600
            + rest.get(4..6)?.parse::<i64>().ok()? * 60)
    };
    Some((secs - offset) as f64 + frac)
}

/// Seconds from now until the task's `not_before`.
fn rt_not_before_in(h: &H, v: &Value) -> f64 {
    let raw = rt_str(v, "not_before");
    match rt_epoch(&raw) {
        Some(at) => at - rt_now(),
        None => fatalf!(h, "not_before {raw:?} is not an RFC 3339 time: {v}"),
    }
}

/// The `retrying at` stamp of a scheduled retry's error message.
fn rt_retry_stamp(h: &H, msg: &str) -> f64 {
    let re = Regex::new(&format!("; retrying at ({STAMP_RE})$")).unwrap();
    match re.captures(msg).and_then(|c| rt_epoch(&c[1])) {
        Some(at) => at,
        None => fatalf!(
            h,
            "error_message {msg:?} lacks a trailing `; retrying at <UTC stamp>`"
        ),
    }
}

fn rt_assert_class(h: &H, v: &Value, want: &str) {
    let got = rt_str(v, "last_failure_class");
    if got != want {
        errorf!(h, "last_failure_class = {got:?}, want {want:?}: {v}");
    }
}

const CASES_CLASSIFY_FROM_AGENT_OUTPUT: &[(&str, &str, &str)] = &[
    (
        "api-5xx",
        "API Error: 500 Internal server error",
        "transient",
    ),
    ("api-429", "API Error: 429 rate limited", "transient"),
    (
        "overloaded-error",
        r#"{"error":{"type":"overloaded_error"}}"#,
        "transient",
    ),
    (
        "rate-limit-error",
        r#"{"error":{"type":"rate_limit_error"}}"#,
        "transient",
    ),
    (
        "api-error-type",
        r#"{"type": "api_error", "message": "x"}"#,
        "transient",
    ),
    ("overloaded-line", "Overloaded", "transient"),
    (
        "too-many-requests",
        "HTTP 429 Too Many Requests",
        "transient",
    ),
    ("bad-gateway", "502 Bad Gateway", "transient"),
    ("unavailable", "503 Service Unavailable", "transient"),
    ("gateway-timeout", "504 Gateway Time-out", "transient"),
    ("econnreset", "Error: read ECONNRESET", "transient"),
    ("etimedout", "connect ETIMEDOUT 10.0.0.1:443", "transient"),
    ("hang-up", "Error: Socket hang up", "transient"),
    ("fetch-failed", "TypeError: fetch failed", "transient"),
    ("connection-error", "Connection error.", "transient"),
    ("request-timed-out", "Request timed out.", "transient"),
    ("usage-limit", "Claude AI usage limit reached", "quota"),
    ("five-hour", "5-hour limit reached", "quota"),
    ("hit-limit", "You've hit your limit", "quota"),
    ("hit-limit-curly", "You\u{2019}ve hit your limit", "quota"),
    ("spend-limit", "Monthly spend limit exceeded", "quota"),
    (
        "quota-beats-permanent",
        "usage limit reached\nCredit balance is too low",
        "quota",
    ),
    ("credit-low", "Credit balance is too low", "permanent"),
    (
        "credit-beats-transient",
        "Credit balance is too low\nAPI Error: 529 overloaded_error",
        "permanent",
    ),
    ("api-4xx", "API Error: 400 invalid request", "permanent"),
    (
        "prose",
        "We discussed the rate limit and the 429 handling",
        "permanent",
    ),
    ("plain", "boom", "permanent"),
];

const CASES_CLASSIFY_RESULT_FILE_AND_RAW_STREAM: &[(&str, &str)] = &[
    (
        "result-file",
        "printf '%s\\n' 'API Error: 503 upstream' > \"$SAKUSEN_RESULT_FILE\"\nexit 1\n",
    ),
    (
        "raw-stream",
        "printf '%s\\n' '{\"type\":\"assistant\"}' '{\"type\":\"result\",\"is_error\":true,\"result\":\"API Error: 529 overloaded\"}' > \"$SAKUSEN_RAW_STREAM\"\nexit 1\n",
    ),
];

const CASES_EXIT_ZERO_ERROR_RESULT_FAILS_STEP: &[(&str, &str, &str)] = &[
    ("api-error", "API Error: 529 overloaded", "transient"),
    ("usage-limit", "Claude usage limit reached", "quota"),
    ("five-hour", "5-hour limit reached", "quota"),
    ("hit-limit", "You've hit your limit", "quota"),
    ("overloaded", "Overloaded", "transient"),
];

/// (name, global keys, project keys, workflow keys, steps, wanted attempt display).
const CASES_POLICY_RESOLVES_PER_TIER: &[(&str, &str, &str, &str, &[&str], &str)] = &[
    ("defaults", "", "", "", &ONE_STEP, "(attempt 1/3)"),
    ("global", ", max_attempts: 7", "", "", &ONE_STEP, "(attempt 1/8)"),
    (
        "project-over-global",
        ", max_attempts: 7",
        "retry: {max_attempts: 6}",
        "",
        &ONE_STEP,
        "(attempt 1/7)",
    ),
    (
        "workflow-over-project",
        "",
        "retry: {max_attempts: 6}",
        "retry: {max_attempts: 4}",
        &ONE_STEP,
        "(attempt 1/5)",
    ),
    (
        "step-over-workflow",
        "",
        "",
        "retry: {max_attempts: 4}",
        &["{name: s, prompt: x, retry: {max_attempts: 3}}"],
        "(attempt 1/4)",
    ),
    (
        "group-over-workflow",
        "",
        "",
        "retry: {max_attempts: 4}",
        &["{name: g, retry: {max_attempts: 5}, parallel: {branches: [{name: s, prompt: x}, {name: t, prompt: y}]}}"],
        "(attempt 1/6)",
    ),
];

// Each hook stays active for 6 s, past the 4 s idle_timeout, with gaps of
// 0.25 s so a loaded machine cannot stretch one into a timeout.
const CASES_IDLE_ACTIVITY_KEEPS_STEP_ALIVE: &[(&str, &str)] = &[
    (
        "stdout",
        "for i in $(seq 48); do echo tick; sleep 0.25; done\n",
    ),
    (
        "blank-stdout",
        "for i in $(seq 48); do echo; sleep 0.25; done\n",
    ),
    (
        "stderr",
        "for i in $(seq 48); do echo tick >&2; sleep 0.25; done\n",
    ),
    (
        "raw-stream",
        "for i in $(seq 48); do echo '{}' >> \"$SAKUSEN_RAW_STREAM\"; sleep 0.25; done\n",
    ),
    (
        "result-file",
        "for i in $(seq 48); do echo partial >> \"$SAKUSEN_RESULT_FILE\"; sleep 0.25; done\n",
    ),
];

const CASES_IDLE_RESOLVES_PER_TIER: &[(&str, &str, &str, &str)] = &[
    (
        "zero-disables",
        "",
        "idle_timeout: 0s",
        "{name: s, prompt: x}",
    ),
    (
        "step-over-project",
        "",
        "idle_timeout: 2s",
        "{name: s, prompt: x, idle_timeout: 0s}",
    ),
    (
        "project-over-global",
        "idle_timeout: 2s\n",
        "idle_timeout: 1m",
        "{name: s, prompt: x}",
    ),
];

#[test]
fn TestRETRY_Classify_FromAgentOutput() {
    subtests(CASES_CLASSIFY_FROM_AGENT_OUTPUT, |&(name, output, want)| {
        let h = H::new();
        rt_fail_always(&h, "s", output);
        rt_start(&h, LONG_BACKOFF, &ONE_STEP);
        rt_create(&h);
        let v = rt_wait_classified(&h, 1);
        if rt_str(&v, "status") != "pending" {
            errorf!(
                h,
                "{name}: status = {}, want pending: {v}",
                rt_str(&v, "status")
            );
        }
        rt_assert_class(&h, &v, want);
    });
}

#[test]
fn TestRETRY_Classify_ResultFileAndRawStream() {
    subtests(
        CASES_CLASSIFY_RESULT_FILE_AND_RAW_STREAM,
        |&(name, hook)| {
            let h = H::new();
            h.hook("s", hook);
            rt_start(&h, LONG_BACKOFF, &ONE_STEP);
            rt_create(&h);
            let v = rt_wait_classified(&h, 1);
            if rt_str(&v, "status") != "pending" {
                errorf!(
                    h,
                    "{name}: status = {}, want pending: {v}",
                    rt_str(&v, "status")
                );
            }
            rt_assert_class(&h, &v, "transient");
        },
    );
}

#[test]
fn TestRETRY_Classify_EarlierAttemptOutputIgnored() {
    let h = H::new();
    // The first run fails transiently; the second fails with plain output,
    // which must not inherit the first run's error from the shared log.
    h.hook(
        "s",
        &format!(
            "n=$(cat \"$HOME/runs\" 2>/dev/null || echo 0)\necho $((n + 1)) > \"$HOME/runs\"\nif [ \"$n\" -eq 0 ]; then echo {OVERLOADED:?}; else echo plain failure; fi\nexit 1\n"
        ),
    );
    rt_start(
        &h,
        "retry: {backoff_min: 1s, backoff_max: 1s, max_attempts: 1}",
        &ONE_STEP,
    );
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    rt_assert_class(&h, &v, "permanent");
    if rt_runs(&h, "s") != 2 {
        errorf!(h, "step ran {} time(s), want 2", rt_runs(&h, "s"));
    }
}

#[test]
fn TestRETRY_ExitZero_ErrorResultFailsStep() {
    subtests(
        CASES_EXIT_ZERO_ERROR_RESULT_FAILS_STEP,
        |&(name, result, class)| {
            let h = H::new();
            h.respond("s", result);
            rt_start(&h, LONG_BACKOFF, &ONE_STEP);
            rt_create(&h);
            let v = rt_wait_classified(&h, 1);
            if rt_str(&v, "status") != "pending" {
                errorf!(
                    h,
                    "{name}: status = {}, want pending: {v}",
                    rt_str(&v, "status")
                );
            }
            rt_assert_class(&h, &v, class);
            let log = rt_log(&h, 1);
            let want = format!("step \"s\" returned an error result: {result}");
            if !log.contains(&want) {
                errorf!(h, "{name}: task log lacks {want:?}:\n{log}");
            }
        },
    );
}

#[test]
fn TestRETRY_ExitZero_RawStreamErrorFailsStep() {
    let h = H::new();
    h.hook(
        "s",
        "printf '%s\\n' '{\"type\":\"result\",\"is_error\":true,\"subtype\":\"error_during_execution\",\"result\":\"tool crashed\"}' > \"$SAKUSEN_RAW_STREAM\"\n",
    );
    h.respond("s", "a normal looking result");
    rt_start(&h, "retry: {max_attempts: 0}", &ONE_STEP);
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    rt_assert_class(&h, &v, "permanent");
    let err = rt_str(&v, "error_message");
    if !err.contains("step \"s\" returned an error result: tool crashed") {
        errorf!(
            h,
            "error_message = {err:?}, want the raw stream's result as the reason"
        );
    }
    let ctx = h.sakusen(&["step-context", "1", "--step", "s"]).stdout;
    if ctx.contains("a normal looking result") {
        errorf!(h, "an error result became the step context: {ctx:?}");
    }
}

#[test]
fn TestRETRY_ExitZero_OrdinaryResultsSucceed() {
    subtests(
        &[
            (
                "mentions-error",
                "The fix handles API Error: 529 responses".to_string(),
            ),
            (
                "longer-than-1024",
                format!("API Error: 529 {}", "x".repeat(1100)),
            ),
            ("raw-not-error", "done".to_string()),
        ],
        |(name, result)| {
            let h = H::new();
            h.respond("s", result);
            if *name == "raw-not-error" {
                h.hook(
                "s",
                "printf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"done\"}' > \"$SAKUSEN_RAW_STREAM\"\n",
            );
            }
            rt_start(&h, LONG_BACKOFF, &ONE_STEP);
            rt_create(&h);
            h.wait_status_in(1, "completed", RT_WAIT);
            let ctx = h.step_context(1, "s");
            if ctx.trim() != result.trim() {
                errorf!(h, "{name}: step context = {ctx:?}, want the result");
            }
        },
    );
}

#[test]
fn TestRETRY_Transient_RequeuedAtSameStep() {
    let h = H::new();
    rt_fail_always(&h, "s", OVERLOADED);
    rt_start(
        &h,
        LONG_BACKOFF,
        &["{name: a, prompt: x}", "{name: s, prompt: y}"],
    );
    rt_create(&h);
    rt_create_dependent(&h);
    let v = rt_wait_requeued(&h, 1, 1);

    rt_assert_class(&h, &v, "transient");
    if rt_str(&v, "current_step") != "s" || rt_int(&v, "step_index") != 1 {
        errorf!(
            h,
            "requeued at step {} index {}, want s at 1: {v}",
            rt_str(&v, "current_step"),
            rt_int(&v, "step_index")
        );
    }
    let err = rt_str(&v, "error_message");
    let re = Regex::new(&format!(
        r#"^transient failure in step "s" \(attempt 1/3\): .*overloaded_error.*; retrying at {STAMP_RE}$"#
    ))
    .unwrap();
    if !re.is_match(&err) {
        errorf!(h, "error_message = {err:?}, want {re}");
    }
    let in_secs = rt_not_before_in(&h, &v);
    if !(30.0..=60.5).contains(&in_secs) {
        errorf!(
            h,
            "not_before is {in_secs:.1}s away, want 48-60s (1m backoff with jitter)"
        );
    }
    let stamp = rt_retry_stamp(&h, &err);
    let nb = rt_epoch(&rt_str(&v, "not_before")).unwrap_or(0.0);
    if (stamp - nb).abs() > 1.0 {
        errorf!(h, "retrying-at stamp {stamp} differs from not_before {nb}");
    }
    let log = rt_log(&h, 1);
    if !Regex::new(&format!(
        r#"Step "s" failed \(transient, attempt 1/3\): .*; retrying at {STAMP_RE}"#
    ))
    .unwrap()
    .is_match(&log)
    {
        errorf!(h, "task log lacks the retry line:\n{log}");
    }
    h.consistently(Duration::from_secs(2), "dependent stays pending", || {
        rt_str(&h.task(2), "status") == "pending"
    });
    if rt_runs(&h, "a") != 1 || rt_runs(&h, "s") != 1 {
        errorf!(
            h,
            "runs a={} s={}, want 1 each before the backoff ends",
            rt_runs(&h, "a"),
            rt_runs(&h, "s")
        );
    }
}

#[test]
fn TestRETRY_Transient_RetryCompletesAndResetsAttempts() {
    let h = H::new();
    rt_fail_runs(&h, "s", 1, OVERLOADED);
    rt_start(
        &h,
        SHORT_BACKOFF,
        &["{name: a, prompt: x}", "{name: s, prompt: y}"],
    );
    rt_create(&h);
    rt_create_dependent(&h);
    h.wait_status_in(1, "completed", RT_WAIT);
    h.wait_status_in(2, "completed", RT_WAIT);
    let v = h.task(1);
    if rt_int(&v, "step_attempts") != 0
        || !rt_str(&v, "last_failure_class").is_empty()
        || !rt_str(&v, "error_message").is_empty()
    {
        errorf!(
            h,
            "after success step_attempts, last_failure_class and error_message must be cleared: {v}"
        );
    }
    if rt_runs(&h, "a") != 1 || rt_runs(&h, "s") != 2 {
        errorf!(
            h,
            "runs a={} s={}, want a=1 s=2",
            rt_runs(&h, "a"),
            rt_runs(&h, "s")
        );
    }
}

#[test]
fn TestRETRY_Backoff_DoublesPerAttempt() {
    let h = H::new();
    rt_fail_always(&h, "s", OVERLOADED);
    rt_start(&h, "retry: {backoff_min: 8s, backoff_max: 1h}", &ONE_STEP);
    rt_create(&h);
    let first = rt_not_before_in(&h, &rt_wait_requeued(&h, 1, 1));
    if !(3.0..=9.7).contains(&first) {
        errorf!(h, "first backoff {first:.1}s, want 6.4-9.6s");
    }
    let v = rt_wait_requeued(&h, 1, 2);
    let second = rt_not_before_in(&h, &v);
    if !(10.0..=19.3).contains(&second) {
        errorf!(h, "second backoff {second:.1}s, want 12.8-19.2s");
    }
    if !rt_str(&v, "error_message").contains("(attempt 2/3)") {
        errorf!(
            h,
            "error_message = {:?}, want attempt 2/3",
            rt_str(&v, "error_message")
        );
    }
}

#[test]
fn TestRETRY_Backoff_CappedAtBackoffMax() {
    let h = H::new();
    rt_fail_always(&h, "s", OVERLOADED);
    rt_start(&h, "retry: {backoff_min: 10s, backoff_max: 11s}", &ONE_STEP);
    rt_create(&h);
    let first = rt_not_before_in(&h, &rt_wait_requeued(&h, 1, 1));
    if first > 11.1 {
        errorf!(h, "first backoff {first:.1}s exceeds backoff_max 11s");
    }
    let second = rt_not_before_in(&h, &rt_wait_requeued(&h, 1, 2));
    if second > 11.1 {
        errorf!(h, "second backoff {second:.1}s exceeds backoff_max 11s");
    }
}

#[test]
fn TestRETRY_Transient_GivesUpAtMaxAttemptsAndCascades() {
    let h = H::new();
    rt_fail_always(&h, "s", OVERLOADED);
    rt_start(
        &h,
        "retry: {backoff_min: 1s, backoff_max: 1s, max_attempts: 2}",
        &ONE_STEP,
    );
    rt_create(&h);
    rt_create_dependent(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    let err = rt_str(&v, "error_message");
    if !err.starts_with("step \"s\" exited with code 1")
        || !err.ends_with("; giving up after 3 attempts")
    {
        errorf!(
            h,
            "error_message = {err:?}, want the step failure ending `; giving up after 3 attempts`"
        );
    }
    rt_assert_class(&h, &v, "transient");
    if rt_runs(&h, "s") != 3 {
        errorf!(h, "step ran {} time(s), want 3", rt_runs(&h, "s"));
    }
    let log = rt_log(&h, 1);
    if !Regex::new(r#"Step "s" failed \(transient, attempt 3/3\): .*; giving up"#)
        .unwrap()
        .is_match(&log)
    {
        errorf!(h, "task log lacks the giving-up line:\n{log}");
    }
    h.wait_status_in(2, "failed", RT_WAIT);
    let dep = rt_str(&h.task(2), "error_message");
    if !dep.starts_with("blocker task #1") {
        errorf!(
            h,
            "dependent error_message = {dep:?}, want the blocker cascade"
        );
    }
}

#[test]
fn TestRETRY_Permanent_RetriedThenGivesUp() {
    let h = H::new();
    rt_fail_always(&h, "s", "boom");
    rt_start(&h, SHORT_BACKOFF, &ONE_STEP);
    rt_create(&h);
    rt_create_dependent(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    rt_assert_class(&h, &v, "permanent");
    if rt_int(&v, "step_attempts") != 2 {
        errorf!(h, "step_attempts = {}, want 2", rt_int(&v, "step_attempts"));
    }
    let err = rt_str(&v, "error_message");
    if !err.starts_with("step \"s\" exited with code 1") || !err.ends_with("; giving up after 3 attempts") {
        errorf!(
            h,
            "error_message = {err:?}, want the step failure ending `; giving up after 3 attempts`"
        );
    }
    let log = rt_log(&h, 1);
    for want in [
        format!(r#"Step "s" failed \(permanent, attempt 1/3\): step "s" exited with code 1; retrying at {STAMP_RE}"#),
        format!(r#"Step "s" failed \(permanent, attempt 2/3\): step "s" exited with code 1; retrying at {STAMP_RE}"#),
        r#"Step "s" failed \(permanent, attempt 3/3\): step "s" exited with code 1; giving up"#.to_owned(),
    ] {
        if !Regex::new(&want).unwrap().is_match(&log) {
            errorf!(h, "task log lacks {want:?}:\n{log}");
        }
    }
    h.wait_status_in(2, "failed", RT_WAIT);
    if rt_runs(&h, "s") != 3 {
        errorf!(h, "step ran {} time(s), want 3", rt_runs(&h, "s"));
    }
}

#[test]
fn TestRETRY_Permanent_RequeueMessage() {
    let h = H::new();
    rt_fail_always(&h, "s", "boom");
    rt_start(&h, LONG_BACKOFF, &ONE_STEP);
    rt_create(&h);
    let v = rt_wait_requeued(&h, 1, 1);
    rt_assert_class(&h, &v, "permanent");
    let err = rt_str(&v, "error_message");
    let re = Regex::new(&format!(
        r#"^permanent failure in step "s" \(attempt 1/3\): step "s" exited with code 1; retrying at {STAMP_RE}$"#
    ))
    .unwrap();
    if !re.is_match(&err) {
        errorf!(h, "error_message = {err:?}, want {re}");
    }
}

#[test]
fn TestRETRY_Permanent_RetryCompletes() {
    let h = H::new();
    rt_fail_runs(&h, "s", 1, "boom");
    rt_start(&h, SHORT_BACKOFF, &ONE_STEP);
    rt_create(&h);
    h.wait_status_in(1, "completed", RT_WAIT);
    if rt_runs(&h, "s") != 2 {
        errorf!(h, "step ran {} time(s), want 2", rt_runs(&h, "s"));
    }
}

#[test]
fn TestRETRY_Quota_WaitsForParsedReset() {
    let h = H::new();
    let at = rt_now() as i64 + 2 * 3600;
    rt_fail_always(&h, "s", &format!("Claude AI usage limit reached|{at}"));
    rt_start(&h, LONG_BACKOFF, &ONE_STEP);
    rt_create(&h);
    let v = rt_wait_classified(&h, 1);
    rt_assert_class(&h, &v, "quota");
    if rt_str(&v, "status") != "pending" || rt_int(&v, "step_attempts") != 0 {
        errorf!(
            h,
            "a quota retry must requeue without counting an attempt: {v}"
        );
    }
    let nb = rt_epoch(&rt_str(&v, "not_before")).unwrap_or(0.0);
    if (nb - (at + 60) as f64).abs() > 1.0 {
        errorf!(
            h,
            "not_before = {}, want the reset {at} plus 60s",
            rt_str(&v, "not_before")
        );
    }
    let err = rt_str(&v, "error_message");
    if !Regex::new(&format!(r#"^quota failure in step "s" \(attempt 1/3\): .*usage limit reached.*; retrying at {STAMP_RE}$"#))
        .unwrap()
        .is_match(&err)
    {
        errorf!(h, "error_message = {err:?}");
    }
}

#[test]
fn TestRETRY_Quota_ParsedResetWaitsWithZeroQuotaWait() {
    let h = H::new();
    let at = rt_now() as i64 + 2 * 3600;
    rt_fail_always(&h, "s", &format!("Claude AI usage limit reached|{at}"));
    rt_start(&h, "retry: {backoff_min: 1s, backoff_max: 1s, quota_wait: \"0\"}", &ONE_STEP);
    rt_create(&h);
    let v = rt_wait_classified(&h, 1);
    rt_assert_class(&h, &v, "quota");
    if rt_str(&v, "status") != "pending" || rt_int(&v, "step_attempts") != 0 {
        errorf!(h, "a parsed reset must requeue without counting an attempt: {v}");
    }
    let nb = rt_epoch(&rt_str(&v, "not_before")).unwrap_or(0.0);
    if (nb - (at + 60) as f64).abs() > 1.0 {
        errorf!(h, "not_before = {}, want the reset {at} plus 60s", rt_str(&v, "not_before"));
    }
}

#[test]
fn TestRETRY_Quota_ResetClockAndClamps() {
    // Each epoch reset is an offset from now; none means no parseable reset.
    subtests(
        &[
            // The reset is in the past: retry one minute from now.
            ("past-reset", Some(-3600), 50.0, 61.0),
            // More than a day ahead: retry a day from now.
            ("far-reset", Some(3 * 86400), 86390.0, 86401.0),
            ("no-reset", None, 3590.0, 3601.0),
        ],
        |&(name, offset, lo, hi)| {
            let h = H::new();
            let output = match offset {
                Some(off) => format!("usage limit reached|{}", rt_now() as i64 + off),
                None => "You've hit your limit".to_string(),
            };
            rt_fail_always(&h, "s", &output);
            rt_start(&h, LONG_BACKOFF, &ONE_STEP);
            rt_create(&h);
            let v = rt_wait_classified(&h, 1);
            rt_assert_class(&h, &v, "quota");
            let in_secs = rt_not_before_in(&h, &v);
            if !(lo..=hi).contains(&in_secs) {
                errorf!(
                    h,
                    "{name}: not_before is {in_secs:.0}s away, want {lo}-{hi}s"
                );
            }
        },
    );
}

#[test]
fn TestRETRY_Quota_ClockResetInZone() {
    let h = H::new();
    rt_fail_always(&h, "s", "5-hour limit reached \u{2219} resets 3pm (UTC)");
    rt_start(&h, LONG_BACKOFF, &ONE_STEP);
    rt_create(&h);
    let v = rt_wait_classified(&h, 1);
    rt_assert_class(&h, &v, "quota");
    let nb = rt_epoch(&rt_str(&v, "not_before")).unwrap_or(0.0) as i64;
    let now = rt_now() as i64;
    let day = now.div_euclid(86400) * 86400;
    let mut want = day + 15 * 3600 + 60;
    if want - 60 <= now {
        want += 86400;
    }
    // A run straddling 15:00 UTC may legitimately pick either day.
    if nb != want && nb != want - 86400 {
        errorf!(
            h,
            "not_before = {}, want 15:01 UTC on the next 3pm reset",
            rt_str(&v, "not_before")
        );
    }
}

#[test]
fn TestRETRY_Quota_ZeroQuotaWaitRetriesAndCounts() {
    let h = H::new();
    rt_fail_always(&h, "s", "You've hit your limit");
    rt_start(
        &h,
        "retry: {backoff_min: 1s, backoff_max: 1s, quota_wait: 0s}",
        &ONE_STEP,
    );
    rt_create(&h);
    let v = rt_wait_requeued(&h, 1, 1);
    let in_secs = rt_not_before_in(&h, &v);
    if in_secs > 1.5 {
        errorf!(h, "not_before is {in_secs:.1}s away, want the 1s backoff");
    }
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    rt_assert_class(&h, &v, "quota");
    if rt_runs(&h, "s") != 3 {
        errorf!(h, "step ran {} time(s), want 3", rt_runs(&h, "s"));
    }
    let err = rt_str(&v, "error_message");
    if !err.ends_with("; giving up after 3 attempts") {
        errorf!(h, "error_message = {err:?}, want `; giving up after 3 attempts`");
    }
    let log = rt_log(&h, 1);
    if !Regex::new(r#"Step "s" failed \(quota, attempt 3/3\): .*; giving up"#)
        .unwrap()
        .is_match(&log)
    {
        errorf!(h, "task log lacks the giving-up line:\n{log}");
    }
}

#[test]
fn TestRETRY_Policy_ResolvesPerTier() {
    subtests(
        CASES_POLICY_RESOLVES_PER_TIER,
        |&(name, global, project, workflow, steps, want)| {
            let h = H::new();
            h.write_global_config(&format!(
                "retry: {{backoff_min: 1m, backoff_max: 1m{global}}}\n"
            ));
            rt_fail_always(&h, "s", OVERLOADED);
            let mut yaml = rt_yaml(&h, project, steps);
            if !workflow.is_empty() {
                yaml = yaml.replace("  - name: w\n", &format!("  - name: w\n    {workflow}\n"));
            }
            h.write_config(&yaml);
            h.start_daemon();
            rt_create(&h);
            let v = rt_wait_requeued(&h, 1, 1);
            let err = rt_str(&v, "error_message");
            if !err.contains(want) {
                errorf!(h, "{name}: error_message = {err:?}, want {want}");
            }
        },
    );
}

const ZERO: &str = "retry: {max_attempts: 0}";

/// (level, failure): `max_attempts: 0` set at one level, against one failure class.
const CASES_POLICY_ZERO_MAX_ATTEMPTS: &[(&str, &str)] = &[
    ("global", "transient"),
    ("global", "permanent"),
    ("global", "timeout"),
    ("project", "transient"),
    ("project", "permanent"),
    ("project", "timeout"),
    ("workflow", "transient"),
    ("workflow", "permanent"),
    ("workflow", "timeout"),
    ("step", "transient"),
    ("step", "permanent"),
    ("step", "timeout"),
];

#[test]
fn TestRETRY_Policy_ZeroMaxAttemptsNeverRetries() {
    subtests(CASES_POLICY_ZERO_MAX_ATTEMPTS, |&(level, class)| {
        let h = H::new();
        match class {
            "transient" => rt_fail_always(&h, "s", OVERLOADED),
            "permanent" => rt_fail_always(&h, "s", "boom"),
            _ => h.hook("s", "exec sleep 60\n"),
        }
        let timeout = if class == "timeout" { ", timeout: 2s" } else { "" };
        let step_retry = if level == "step" { format!(", {ZERO}") } else { String::new() };
        let step = format!("{{name: s, prompt: x{timeout}{step_retry}}}");
        // The other levels allow retries, so only the zero stops them.
        h.write_global_config(if level == "global" { "retry: {max_attempts: 0}\n" } else { "retry: {max_attempts: 3}\n" });
        let project = if level == "project" {
            "retry: {backoff_min: 1s, backoff_max: 1s, max_attempts: 0}"
        } else {
            SHORT_BACKOFF
        };
        let mut yaml = rt_yaml(&h, project, &[&step]);
        if level == "workflow" {
            yaml = yaml.replace("  - name: w\n", &format!("  - name: w\n    {ZERO}\n"));
        }
        h.write_config(&yaml);
        h.start_daemon();
        rt_create(&h);
        h.wait_status_in(1, "failed", RT_WAIT);
        let v = h.task(1);
        rt_assert_class(&h, &v, class);
        let err = rt_str(&v, "error_message");
        if !err.ends_with("; giving up after 1 attempts") {
            errorf!(h, "{level}/{class}: error_message = {err:?}, want `; giving up after 1 attempts`");
        }
        let log = rt_log(&h, 1);
        let want = format!("Step \"s\" failed ({class}, attempt 1/1): ");
        if !log.contains(&want) {
            errorf!(h, "{level}/{class}: task log lacks {want:?}:\n{log}");
        }
        if rt_runs(&h, "s") != 1 {
            errorf!(h, "{level}/{class}: step ran {} time(s), want 1", rt_runs(&h, "s"));
        }
    });
}

#[test]
fn TestRETRY_Policy_OneMaxAttemptRetriesOnce() {
    let h = H::new();
    rt_fail_always(&h, "s", "boom");
    rt_start(
        &h,
        SHORT_BACKOFF,
        &["{name: s, prompt: x, retry: {max_attempts: 1}}"],
    );
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let err = rt_str(&h.task(1), "error_message");
    if !err.ends_with("; giving up after 2 attempts") {
        errorf!(h, "error_message = {err:?}, want `; giving up after 2 attempts`");
    }
    if rt_runs(&h, "s") != 2 {
        errorf!(h, "step ran {} time(s), want 2", rt_runs(&h, "s"));
    }
}

#[test]
fn TestRETRY_Class_ClearedAtEachAttempt() {
    let h = H::new();
    h.write_file("sub/keep", "x\n");
    h.must_git(&["add", "sub/keep"]);
    h.must_git(&["commit", "-m", "add sub"]);
    // Run 1 removes the step's workdir and fails transiently, so the retry
    // fails to start: a failure that carries no class and must not be retried.
    h.hook(
        "s",
        &format!("rm -rf \"$SAKUSEN_WORKTREE/sub\"\necho {OVERLOADED:?}\nexit 1\n"),
    );
    h.write_config(
        &rt_yaml(&h, SHORT_BACKOFF, &ONE_STEP)
            .replace("  - name: w\n", "  - name: w\n    workdir: sub\n"),
    );
    h.start_daemon();
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    if !rt_str(&v, "last_failure_class").is_empty() {
        errorf!(
            h,
            "last_failure_class = {:?}, want none for an unclassified failure: {v}",
            rt_str(&v, "last_failure_class")
        );
    }
    if rt_int(&v, "step_attempts") != 1 {
        errorf!(
            h,
            "step_attempts = {}, want 1 kept from the earlier retry",
            rt_int(&v, "step_attempts")
        );
    }
    if rt_runs(&h, "s") != 1 {
        errorf!(h, "agent ran {} time(s), want 1", rt_runs(&h, "s"));
    }
}

fn rt_loop_steps(command: &str) -> Vec<String> {
    vec![format!(
        "{{name: s, prompt: x, loop: {{goto: s, max_iterations: 3, exit_condition: {{command: {command:?}}}}}}}"
    )]
}

#[test]
fn TestRETRY_LoopExit_RetriedThenExits() {
    let h = H::new();
    let cmd = "n=$(cat \"$HOME/gate\" 2>/dev/null || echo 0); echo $((n + 1)) > \"$HOME/gate\"; echo gate-run-$n; [ \"$n\" -ge 2 ] && exit 0; exit 3";
    let steps = rt_loop_steps(cmd);
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    rt_start(&h, SHORT_BACKOFF, &steps);
    rt_create(&h);
    h.wait_status_in(1, "completed", RT_WAIT);
    if rt_runs(&h, "s") != 1 {
        errorf!(
            h,
            "step ran {} time(s), want 1: a gate retry must not re-run the step",
            rt_runs(&h, "s")
        );
    }
    let log = rt_log(&h, 1);
    for want in [
        "exited 3 (want 0 to exit the loop or 1 to continue) (attempt 1/3), retrying in",
        "exited 3 (want 0 to exit the loop or 1 to continue) (attempt 2/3), retrying in",
        "exited 0, exiting loop",
        "gate-run-0",
    ] {
        if !log.contains(want) {
            errorf!(h, "task log lacks {want:?}:\n{log}");
        }
    }
}

#[test]
fn TestRETRY_LoopExit_FailsAfterThreeAttempts() {
    let h = H::new();
    let cmd =
        "n=$(cat \"$HOME/gate\" 2>/dev/null || echo 0); echo $((n + 1)) > \"$HOME/gate\"; exit 2";
    let steps = rt_loop_steps(cmd);
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    rt_start(&h, SHORT_BACKOFF, &steps);
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let err = rt_str(&h.task(1), "error_message");
    let want = format!(
        "step \"s\": loop exit command `{cmd}` exited 2 (want 0 to exit the loop or 1 to continue) (after 3 attempts)"
    );
    if !err.starts_with(&want) {
        errorf!(h, "error_message = {err:?}, want prefix {want:?}");
    }
    let runs = std::fs::read_to_string(format!("{}/gate", h.home)).unwrap_or_default();
    if runs.trim() != "3" {
        errorf!(h, "gate ran {:?} time(s), want 3", runs.trim());
    }
    if rt_runs(&h, "s") != 1 {
        errorf!(h, "step ran {} time(s), want 1", rt_runs(&h, "s"));
    }
}

/// Prints one line, then stays silent for `secs` seconds on the first run.
fn rt_hang_first_run(h: &H, step: &str, secs: u32) {
    h.hook(
        step,
        &format!(
            "n=$(cat \"$HOME/runs-{step}\" 2>/dev/null || echo 0)\necho $((n + 1)) > \"$HOME/runs-{step}\"\nif [ \"$n\" -eq 0 ]; then echo working; sleep {secs}; fi\n"
        ),
    );
}

#[test]
fn TestRETRY_Idle_SilentAgentStoppedAndRetried() {
    let h = H::new();
    rt_hang_first_run(&h, "s", 60);
    rt_start(
        &h,
        "retry: {backoff_min: 1m, backoff_max: 1m}\nidle_timeout: 2s",
        &ONE_STEP,
    );
    rt_create(&h);
    let v = rt_wait_requeued(&h, 1, 1);
    rt_assert_class(&h, &v, "transient");
    let err = rt_str(&v, "error_message");
    if !Regex::new(&format!(r#"^transient failure in step "s" \(attempt 1/3\): .*no agent output for 2s.*; retrying at {STAMP_RE}$"#))
        .unwrap()
        .is_match(&err)
    {
        errorf!(h, "error_message = {err:?}");
    }
    let log = rt_log(&h, 1);
    if !log.contains("Step \"s\": no agent output for 2s (idle timeout); stopping agent") {
        errorf!(h, "task log lacks the idle line:\n{log}");
    }
    if log.contains("wrote its result but kept running") {
        errorf!(h, "task log has the lingering-result line without a result:\n{log}");
    }
}

#[test]
fn TestRETRY_Idle_LingeringResultUsed() {
    let h = H::new();
    // The agent writes its result, then lingers silently without a raw stream.
    h.hook(
        "s",
        "echo 'lingering verdict' > \"$SAKUSEN_RESULT_FILE\"\necho working\nexec sleep 100\n",
    );
    // A failure would sit requeued for a minute, so completion proves the first attempt succeeded.
    rt_start(&h, &format!("{LONG_BACKOFF}\nidle_timeout: 2s"), &ONE_STEP);
    rt_create(&h);
    let v = rt_wait_classified_or_done(&h, 1);
    if rt_str(&v, "status") != "completed" {
        fatalf!(h, "status = {}, want completed: {v}", rt_str(&v, "status"));
    }
    let ctx = h.step_context(1, "s");
    if ctx.trim() != "lingering verdict" {
        errorf!(h, "step context = {ctx:?}, want the written result");
    }
    if rt_runs(&h, "s") != 1 {
        errorf!(h, "step ran {} time(s), want 1", rt_runs(&h, "s"));
    }
    let log = rt_log(&h, 1);
    for want in [
        "Step \"s\": no agent output for 2s (idle timeout); stopping agent",
        "Step \"s\": agent wrote its result but kept running, so it was stopped and its result used",
    ] {
        if !log.contains(want) {
            errorf!(h, "task log lacks {want:?}:\n{log}");
        }
    }
}

#[test]
fn TestRETRY_Idle_RetryCompletes() {
    let h = H::new();
    rt_hang_first_run(&h, "s", 60);
    // Long enough that a loaded machine's slow first output does not time out the healthy retry.
    rt_start(&h, &format!("{SHORT_BACKOFF}\nidle_timeout: 5s"), &ONE_STEP);
    rt_create(&h);
    h.wait_status_in(1, "completed", RT_WAIT);
    if rt_runs(&h, "s") != 2 {
        errorf!(h, "step ran {} time(s), want 2", rt_runs(&h, "s"));
    }
}

#[test]
fn TestRETRY_Idle_ActivityKeepsStepAlive() {
    subtests(CASES_IDLE_ACTIVITY_KEEPS_STEP_ALIVE, |&(name, hook)| {
        let h = H::new();
        h.hook("s", hook);
        // 12s of activity against an 8s idle timeout: the margin covers the
        // stub's and hook's first exec, which the timer counts from spawn.
        rt_start(&h, &format!("{LONG_BACKOFF}\nidle_timeout: 8s"), &ONE_STEP);
        rt_create(&h);
        let v = rt_wait_classified_or_done(&h, 1);
        if rt_str(&v, "status") != "completed" {
            errorf!(
                h,
                "{name}: status = {}, want completed: {v}",
                rt_str(&v, "status")
            );
        }
    });
}

fn rt_wait_classified_or_done(h: &H, id: i32) -> Value {
    let mut last = Value::Null;
    h.eventually(
        RT_WAIT,
        &format!("task {id} completed, failed or requeued"),
        || {
            last = h.task(id);
            let status = rt_str(&last, "status");
            status == "completed"
                || status == "failed"
                || (status == "pending" && !rt_str(&last, "last_failure_class").is_empty())
        },
    );
    last
}

#[test]
fn TestRETRY_Idle_ResolvesPerTier() {
    subtests(
        CASES_IDLE_RESOLVES_PER_TIER,
        |&(name, global, project, step)| {
            let h = H::new();
            h.write_global_config(global);
            h.hook("s", "echo working\nsleep 4\n");
            rt_start(&h, &format!("{LONG_BACKOFF}\n{project}"), &[step]);
            rt_create(&h);
            let v = rt_wait_classified_or_done(&h, 1);
            if rt_str(&v, "status") != "completed" {
                errorf!(
                    h,
                    "{name}: status = {}, want completed after a 4s silence: {v}",
                    rt_str(&v, "status")
                );
            }
        },
    );
}

#[test]
fn TestRETRY_Idle_WorkflowTierApplies() {
    let h = H::new();
    h.hook("s", "echo working\nsleep 30\n");
    h.write_config(
        &rt_yaml(&h, &format!("{LONG_BACKOFF}\nidle_timeout: 1m"), &ONE_STEP)
            .replace("  - name: w\n", "  - name: w\n    idle_timeout: 2s\n"),
    );
    h.start_daemon();
    rt_create(&h);
    let v = rt_wait_requeued(&h, 1, 1);
    if !rt_str(&v, "error_message").contains("no agent output for 2s") {
        errorf!(
            h,
            "error_message = {:?}, want the workflow's 2s idle timeout",
            rt_str(&v, "error_message")
        );
    }
}

#[test]
fn TestRETRY_Timeout_CountsAgainstMaxAttempts() {
    let h = H::new();
    h.hook("s", "exec sleep 60\n");
    rt_start(
        &h,
        "retry: {backoff_min: 1s, backoff_max: 1s, max_attempts: 1}",
        &["{name: s, prompt: x, timeout: 2s}"],
    );
    rt_create(&h);
    let seen = rt_wait_requeued(&h, 1, 1);
    rt_assert_class(&h, &seen, "timeout");
    let err = rt_str(&seen, "error_message");
    if !Regex::new(&format!(
        r#"^timeout in step "s" \(attempt 1/2\): .*; retrying at {STAMP_RE}$"#
    ))
    .unwrap()
    .is_match(&err)
    {
        errorf!(h, "error_message = {err:?}");
    }
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    rt_assert_class(&h, &v, "timeout");
    let err = rt_str(&v, "error_message");
    if !err.ends_with("; giving up after 2 attempts") || !err.contains("step timed out after 2s") {
        errorf!(
            h,
            "error_message = {err:?}, want the timeout ending `; giving up after 2 attempts`"
        );
    }
    if rt_runs(&h, "s") != 2 {
        errorf!(h, "step ran {} time(s), want 2", rt_runs(&h, "s"));
    }
    let log = rt_log(&h, 1);
    if !Regex::new(r#"Step "s" failed \(timeout, attempt 2/2\): .*; giving up"#)
        .unwrap()
        .is_match(&log)
    {
        errorf!(h, "task log lacks the giving-up line:\n{log}");
    }
}

#[test]
fn TestRETRY_MixedClasses_ShareOneBudget() {
    let h = H::new();
    let path = format!("{}/overloaded.txt", h.home);
    h.write_file(&path, &format!("{OVERLOADED}\n"));
    h.hook(
        "s",
        &format!(
            "n=$(cat \"$HOME/runs-s\" 2>/dev/null || echo 0)\necho $((n + 1)) > \"$HOME/runs-s\"\nif [ \"$n\" = 0 ]; then\n  cat {path:?}\n  exit 1\nfi\nexec sleep 60\n"
        ),
    );
    rt_start(
        &h,
        "retry: {backoff_min: 1s, backoff_max: 1s, max_attempts: 1}",
        &["{name: s, prompt: x, timeout: 5s}"],
    );
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    rt_assert_class(&h, &v, "timeout");
    let err = rt_str(&v, "error_message");
    if !err.ends_with("; giving up after 2 attempts") {
        errorf!(h, "error_message = {err:?}, want `; giving up after 2 attempts`");
    }
    if rt_runs(&h, "s") != 2 {
        errorf!(h, "step ran {} time(s), want 2", rt_runs(&h, "s"));
    }
    let log = rt_log(&h, 1);
    for want in [
        r#"Step "s" failed (transient, attempt 1/2): "#,
        r#"Step "s" failed (timeout, attempt 2/2): "#,
    ] {
        if !log.contains(want) {
            errorf!(h, "task log lacks {want:?}:\n{log}");
        }
    }
}

const GROUP: [&str; 1] = ["{name: g, parallel: {branches: [{name: s, prompt: x}, {name: t, prompt: y}]}}"];

#[test]
fn TestRETRY_Parallel_FailedBranchRetriedCompletedReused() {
    let h = H::new();
    rt_fail_runs(&h, "s", 1, "boom");
    rt_start(&h, SHORT_BACKOFF, &GROUP);
    rt_create(&h);
    h.wait_status_in(1, "completed", RT_WAIT);
    if rt_runs(&h, "s") != 2 || rt_runs(&h, "t") != 1 {
        errorf!(
            h,
            "branch runs s={} t={}, want s=2 t=1",
            rt_runs(&h, "s"),
            rt_runs(&h, "t")
        );
    }
    let log = rt_log(&h, 1);
    let want = format!(r#"Step "g" failed \(permanent, attempt 1/3\): .*; retrying at {STAMP_RE}"#);
    if !Regex::new(&want).unwrap().is_match(&log) {
        errorf!(h, "task log lacks {want:?}:\n{log}");
    }
}

#[test]
fn TestRETRY_Parallel_GivesUpAfterMaxAttempts() {
    let h = H::new();
    rt_fail_always(&h, "s", "boom");
    rt_start(&h, SHORT_BACKOFF, &GROUP);
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let v = h.task(1);
    rt_assert_class(&h, &v, "permanent");
    let err = rt_str(&v, "error_message");
    if !err.starts_with("parallel group \"g\"") || !err.ends_with("; giving up after 3 attempts") {
        errorf!(h, "error_message = {err:?}, want the group failure ending `; giving up after 3 attempts`");
    }
    if rt_runs(&h, "s") != 3 || rt_runs(&h, "t") != 1 {
        errorf!(
            h,
            "branch runs s={} t={}, want s=3 t=1",
            rt_runs(&h, "s"),
            rt_runs(&h, "t")
        );
    }
}

#[test]
fn TestRETRY_Timeout_DefaultRetriesTwice() {
    let h = H::new();
    h.hook("s", "exec sleep 60\n");
    rt_start(&h, SHORT_BACKOFF, &["{name: s, prompt: x, timeout: 2s}"]);
    rt_create(&h);
    h.wait_status_in(1, "failed", RT_WAIT);
    let err = rt_str(&h.task(1), "error_message");
    if !err.ends_with("; giving up after 3 attempts") {
        errorf!(h, "error_message = {err:?}, want `; giving up after 3 attempts`");
    }
    if rt_runs(&h, "s") != 3 {
        errorf!(h, "step ran {} time(s), want 3", rt_runs(&h, "s"));
    }
}

#[test]
fn TestRETRY_Show_AttemptsAndClassThroughGetTask() {
    let h = H::new();
    rt_fail_always(&h, "s", OVERLOADED);
    rt_start(&h, LONG_BACKOFF, &ONE_STEP);
    rt_create(&h);
    rt_wait_requeued(&h, 1, 1);
    let (text, is_error) = h.mcp().must_call("get_task", json!({"task_id": 1}));
    if is_error {
        fatalf!(h, "get_task: {text}");
    }
    let got: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let t = &got["task"];
    if rt_int(t, "step_attempts") != 1 || rt_str(t, "last_failure_class") != "transient" {
        errorf!(
            h,
            "get_task task = {t}, want step_attempts 1 and last_failure_class transient"
        );
    }
    if !rt_str(t, "error_message").starts_with("transient failure in step \"s\" (attempt 1/3)") {
        errorf!(
            h,
            "get_task error_message = {:?}",
            rt_str(t, "error_message")
        );
    }
}

#[test]
fn TestRETRY_Show_TaskShowPrintsRetryState() {
    let h = H::new();
    rt_fail_always(&h, "s", OVERLOADED);
    rt_start(&h, LONG_BACKOFF, &ONE_STEP);
    rt_create(&h);
    let v = rt_wait_requeued(&h, 1, 1);
    let out = h.must_sakusen(&["tasks", "1"]);
    if !out.contains("  Status:      pending") {
        errorf!(h, "task show lacks the pending status:\n{out}");
    }
    if !out.contains(&format!(
        "  Error:       {}",
        rt_str(&v, "error_message").lines().next().unwrap_or("")
    )) {
        errorf!(h, "task show lacks the retry error line:\n{out}");
    }
    let nb_line = Regex::new(r"(?m)^  Not before:  (\S+)$").unwrap();
    match nb_line.captures(&out).and_then(|c| rt_epoch(&c[1])) {
        Some(at) => {
            let nb = rt_epoch(&rt_str(&v, "not_before")).unwrap_or(0.0);
            if (at - nb).abs() > 1.0 {
                errorf!(h, "Not before: {at} differs from not_before {nb}");
            }
        }
        None => errorf!(h, "task show lacks a `Not before:` time:\n{out}"),
    }
    for absent in ["attempt", "Attempts"] {
        if out.lines().any(|l| l.trim_start().starts_with(absent)) {
            errorf!(h, "task show has an attempts line:\n{out}");
        }
    }
}

#[test]
fn TestRETRY_Headless_EndsPromptlyAfterResult() {
    let h = H::new();
    // The agent reports its result, then lingers silently without exiting.
    h.hook(
        "s",
        "echo 'all done' > \"$SAKUSEN_RESULT_FILE\"\nprintf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"all done\"}' > \"$SAKUSEN_RAW_STREAM\"\necho Done\nexec sleep 100\n",
    );
    rt_start(
        &h,
        "retry: {backoff_min: 1s, backoff_max: 1s}\nidle_timeout: 1m",
        &ONE_STEP,
    );
    rt_create(&h);
    if let Err(last) = rt_poll(&h, 1, SHORT_WAIT, |v| rt_str(v, "status") == "completed") {
        fatalf!(
            h,
            "step did not end within {SHORT_WAIT:?} of the agent reporting its result: {last}"
        );
    }
    let ctx = h.step_context(1, "s");
    if ctx.trim() != "all done" {
        errorf!(h, "step context = {ctx:?}, want the reported result");
    }
}

#[test]
fn TestRETRY_Idle_IdenticalRepeatRetried() {
    let h = H::new();
    h.hook("s", "echo stuck at the same place\nexec sleep 100\n");
    rt_start(
        &h,
        "retry: {backoff_min: 1s, backoff_max: 1s}\nidle_timeout: 2s",
        &ONE_STEP,
    );
    rt_create(&h);
    h.wait_status_in(1, "failed", Duration::from_secs(60));
    if rt_runs(&h, "s") != 3 {
        errorf!(
            h,
            "step ran {} time(s), want 3: an idle timeout repeating its output is retried like any other",
            rt_runs(&h, "s")
        );
    }
}
