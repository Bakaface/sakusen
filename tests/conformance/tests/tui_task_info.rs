#![allow(non_snake_case)]
mod tui_support;

use conformance::prelude::*;
use tui_support::*;

const PANE_MARKER: &str = "tui-pane-marker";
const LEGACY_MARKER: &str = "ti-legacy-session";
const SLUGGED_MARKER: &str = "ti-slugged-session";
const HOLD_STEP_HOOK: &str = r#"i=0
while [ ! -e "$HOME/tui-release-hold" ] && [ "$i" -lt 1200 ]; do
  sleep 0.05
  i=$((i+1))
done
"#;
/// A child's behaviour is chosen by the word in its rendered prompt.
const CHILD_HOOK: &str = r#"if grep -q cbad "$SAKUSEN_PROMPT_FILE"; then exit 1; fi
if grep -q bhold "$SAKUSEN_PROMPT_FILE"; then
  i=0
  while [ ! -e "$HOME/tui-release-hold" ] && [ "$i" -lt 1200 ]; do
    sleep 0.05
    i=$((i+1))
  done
fi
"#;
const SENTINEL_THEN_SLEEP: &str = r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '{"session_id":"sess-1"}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s).json"
exec sleep 120"#;

const WIDE: (u32, u32) = (200, 70);
const DAG_CHILD: &str = "  - name: child\n    on_complete: merge\n    retry: {max_attempts: 0}\n    steps:\n      - {name: cwork, prompt: \"{{task.input}}\"}\n";
const CHILD: &str =
    "  - name: child\n    retry: {max_attempts: 0}\n    steps:\n      - {name: cwork, prompt: \"{{task.input}}\"}\n";

fn ti_yaml(h: &H, top: &str, workflows: &str) -> String {
    let stub = &h.stub_path;
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\n  other: {{mode: headless, command: \"{stub}\"}}\n  rtm: {{mode: tmux, command: \"{stub}\", resume_command: \"{stub}\"}}\nsummarizer:\n  agent: stub\npoll_interval: 100ms\nmax_workers: 8\ngit:\n  base_branch: main\non_complete: none\n{top}workflows:\n{workflows}"
    )
}

fn ti_start(h: &H, workflows: &str) {
    h.write_config(&ti_yaml(h, "", workflows));
    h.hook("cwork", CHILD_HOOK);
    h.start_daemon();
}

fn ti_create(h: &H, title: &str, extra: &[&str]) -> i64 {
    ti_create_input(h, title, extra, "seeded input")
}

fn ti_create_input(h: &H, title: &str, extra: &[&str], input: &str) -> i64 {
    let mut args = vec!["create", "--title", title];
    args.extend_from_slice(extra);
    args.push(input);
    tui_task_id(h, &h.must_sakusen(&args))
}

/// Waits for `needle` on a fully painted frame: the footer is drawn last, so a
/// capture taken mid-repaint can show the needle without the rows after it.
fn ti_wait_frame(tui: &Tui<'_>, needle: &str) -> Screen {
    tui.wait_until(&format!("{needle} on a full frame"), |s| {
        s.contains(needle) && s.contains("k up")
    })
}

/// Opens task info for the only task on the list.
fn ti_open(tui: &Tui<'_>, title: &str) -> Screen {
    tui.wait_for(title);
    tui.keys(&["Enter"]);
    ti_wait_frame(tui, "Created:")
}

/// Opens task info for `id` when the list holds several tasks. The cursor
/// keeps its row while the list re-sorts under it, so a walk
/// that reopens the task it just saw has hit the last row and starts over
/// from the top.
fn ti_open_id(h: &H, tui: &Tui<'_>, id: i64, title: &str) -> Screen {
    tui.wait_for(title);
    let head = format!("#{id} {title}");
    tui.keys(&["g", "g"]);
    let mut previous = None;
    for _ in 0..40 {
        tui.keys(&["Enter"]);
        let s = ti_wait_frame(tui, "Created:");
        if s.contains(&head) {
            return s;
        }
        let opened = ti_opened_id(&s);
        tui.keys(&["Escape"]);
        tui.wait_gone("Created:");
        if opened.is_some() && opened == previous {
            tui.keys(&["g", "g"]);
        } else {
            tui.keys(&["j"]);
        }
        previous = opened;
    }
    fatalf!(h, "task #{id} not reachable on the list")
}

/// The ID in the task info header `#<id> <title>`.
fn ti_opened_id(s: &Screen) -> Option<i64> {
    s.lines().iter().find_map(|l| {
        let digits: String = ti_cell(l)
            .strip_prefix('#')?
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    })
}

/// A pane row without the task info box border.
fn ti_cell(line: &str) -> &str {
    line.trim_matches(|c| c == ' ' || c == '│')
}

/// The value of a grid row starting with `label`, after the label column's
/// padding.
fn ti_value<'a>(row: &'a str, label: &str) -> Option<&'a str> {
    let rest = ti_cell(row).strip_prefix(label)?;
    rest.starts_with(' ').then(|| rest.trim_start())
}

fn ti_row(s: &Screen, needle: &str) -> String {
    s.lines()
        .iter()
        .find(|l| l.contains(needle))
        .cloned()
        .unwrap_or_default()
}

fn ti_row_has(h: &H, s: &Screen, needle: &str, parts: &[&str]) {
    let row = ti_row(s, needle);
    for part in parts {
        if !row.contains(part) {
            errorf!(h, "row {needle:?} lacks {part:?}: {row:?}\n{}", s.text());
        }
    }
}

/// Requires a row starting with each label, in the given order.
fn ti_labels_in_order(h: &H, s: &Screen, labels: &[&str]) {
    ti_in_order(h, s, labels, |l, label| ti_cell(l).starts_with(label));
}

/// Requires a row containing each needle, in the given order. Graph branch
/// and child rows start with box-drawing connectors, so rows are matched by
/// `contains`.
fn ti_rows_in_order(h: &H, s: &Screen, needles: &[&str]) {
    ti_in_order(h, s, needles, |l, needle| l.contains(needle));
}

fn ti_in_order(h: &H, s: &Screen, needles: &[&str], matches: impl Fn(&str, &str) -> bool) {
    let mut from = 0;
    for needle in needles {
        let found = s
            .lines()
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, l)| matches(l, needle));
        match found {
            Some((i, _)) => from = i + 1,
            None => errorf!(h, "{needle:?} not found in order:\n{}", s.text()),
        }
    }
}

fn ti_session_name(h: &H, id: i64) -> String {
    let session = h
        .tmux_sessions()
        .into_iter()
        .find(|name| name.contains(&format!("-{id}-")));
    match session {
        Some(name) => name,
        None => fatalf!(h, "no session for task #{id}: {:?}", h.tmux_sessions()),
    }
}

fn ti_project(h: &H) -> String {
    h.project_dir
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .replace(['.', ':'], "_")
}

fn ti_session(h: &H, name: &str, marker: &str) {
    let script = format!("echo {marker}; exec sleep 120");
    let out = h.tmux(&["new-session", "-d", "-s", name, "--", "sh", "-c", &script]);
    if out.code != 0 {
        fatalf!(h, "new-session {name}: {}", out.stderr);
    }
}

fn ti_slugged(h: &H, id: i64) -> String {
    let task = h.task(id);
    let slug = task["slug"].as_str().unwrap_or_default().to_string();
    format!("{}-{id}-{slug}", ti_project(h))
}

fn ti_detach(h: &H, session: &str) {
    let out = h.tmux(&["detach-client", "-s", &format!("={session}")]);
    if out.code != 0 {
        fatalf!(h, "detach-client {session}: {}", out.stderr);
    }
}

fn ti_clients(h: &H) -> Vec<String> {
    h.tmux(&["list-clients", "-F", "#{client_session}"])
        .stdout
        .lines()
        .map(str::to_string)
        .collect()
}

fn ti_wait_client_on(h: &H, session: &str) {
    h.eventually(Duration::from_secs(20), "client on task session", || {
        ti_clients(h).iter().any(|c| c == session)
    });
}

#[test]
fn TestTUITaskInfo_AttachWithoutSessionIsError() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    let want = format!("no tmux session found for task #{id}");
    tui.wait_for(&want);
    tui.keys(&["x"]);
    tui.wait_for("Created:");
}

#[test]
fn TestTUITaskInfo_AttachFromLogScreenBothModes() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let want = format!("no tmux session found for task #{id}");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["l"]);
    tui.wait_for("seeded");
    tui.wait_for("FOLLOW");
    tui.keys(&["t"]);
    tui.wait_for(&want);
    // The key that clears the error still acts: esc leaves follow mode.
    tui.keys(&["Escape"]);
    tui.wait_gone(&want);
    tui.wait_gone("FOLLOW");
    tui.keys(&["t"]);
    tui.wait_for(&want);
}

#[test]
fn TestTUITaskInfo_AttachOutsideTmuxTakesOverThenReturns() {
    let h = H::new();
    tui_start(&h);
    let id = tui_tmux_held(&h, "seeded");
    let session = ti_session_name(&h, id);
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    tui.wait_for(PANE_MARKER);
    ti_detach(&h, &session);
    tui.wait_for("Created:");
    tui.wait_for(&format!("#{id} seeded"));
}

fn ti_switch_case(h: &H, top: &str) {
    tui_start_with(h, top);
    let id = tui_tmux_held(h, "seeded");
    let session = ti_session_name(h, id);
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    ti_wait_client_on(h, &session);
    tui.consistently("TUI keeps running", Duration::from_secs(1), |s| {
        s.contains("Created:")
    });
    if ti_clients(h).len() != 1 {
        errorf!(h, "switch added a client: {:?}", ti_clients(h));
    }
}

#[test]
fn TestTUITaskInfo_AttachInsideTmuxSwitchesByDefault() {
    let h = H::new();
    ti_switch_case(&h, "");
}

#[test]
fn TestTUITaskInfo_AttachInsideTmuxExplicitSwitch() {
    let h = H::new();
    ti_switch_case(&h, "tmux_nested_attach_behavior: switch\n");
}

/// The tmux shim strips `TMUX` from every call, so removal from the attach
/// environment cannot be told apart here; the second client proves the nesting.
#[test]
fn TestTUITaskInfo_AttachInsideTmuxNests() {
    let h = H::new();
    tui_start_with(&h, "tmux_nested_attach_behavior: nest\n");
    let id = tui_tmux_held(&h, "seeded");
    let session = ti_session_name(&h, id);
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    tui.wait_for(PANE_MARKER);
    let clients = ti_clients(&h);
    if !clients.iter().any(|c| c == "tui-viewer") || !clients.iter().any(|c| c == &session) {
        errorf!(h, "want viewer and nested clients, got {clients:?}");
    }
    ti_detach(&h, &session);
    tui.wait_for("Created:");
}

#[test]
fn TestTUITaskInfo_AttachSwitchFailureShowsError() {
    let h = H::new();
    tui_start(&h);
    tui_tmux_held(&h, "seeded");
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    ti_open(&tui, "seeded");
    ti_detach(&h, "tui-viewer");
    h.eventually(Duration::from_secs(20), "viewer gone", || {
        ti_clients(&h).is_empty()
    });
    tui.keys(&["t"]);
    tui.wait_for("failed to switch to tmux session:");
}

#[test]
fn TestTUITaskInfo_AttachPrefersSluggedSession() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    ti_session(&h, &ti_slugged(&h, id), SLUGGED_MARKER);
    ti_session(&h, &format!("{}-{id}", ti_project(&h)), LEGACY_MARKER);
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    tui.wait_for(SLUGGED_MARKER);
}

#[test]
fn TestTUITaskInfo_AttachFallsBackToBareSession() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    ti_session(&h, &format!("{}-{id}", ti_project(&h)), LEGACY_MARKER);
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    tui.wait_for(LEGACY_MARKER);
}

#[test]
fn TestTUITaskInfo_AttachMatchesExactNameOnly() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let longer = format!("{}-extra", ti_slugged(&h, id));
    ti_session(&h, &longer, SLUGGED_MARKER);
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    tui.wait_for(&format!("no tmux session found for task #{id}"));
    tui_expect_absent(&h, &tui.screen(), SLUGGED_MARKER);
}

fn ti_hibernated(h: &H) -> i64 {
    let steps =
        "  - name: resumable\n    steps:\n      - {name: a, agent: rtm, prompt: x, human: true}\n";
    h.write_global_config("tmux:\n  hibernate_after: 1s\n");
    h.write_config(&ti_yaml(h, "", steps));
    h.hook("a", SENTINEL_THEN_SLEEP);
    h.start_daemon();
    let id = ti_create(h, "seeded", &["--workflow", "resumable"]);
    h.wait_status(id, "tmux");
    h.eventually(Duration::from_secs(40), "session hibernated", || {
        h.tmux_sessions().is_empty()
    });
    id
}

#[test]
fn TestTUITaskInfo_AttachWakesMissingSession() {
    let h = H::new();
    ti_hibernated(&h);
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    tui_expect(&h, &s, "Hibernated:");
    ti_labels_in_order(&h, &s, &["Status:", "Hibernated:", "Workflow:"]);
    tui.keys(&["t"]);
    h.eventually(Duration::from_secs(30), "session woken", || {
        !h.tmux_sessions().is_empty()
    });
}

#[test]
fn TestTUITaskInfo_AttachWakeFailureShowsError() {
    let h = H::new();
    let id = ti_hibernated(&h);
    // The wake fails inside a live daemon: with the daemon down, each one-second
    // list refresh error would replace the wake error on screen.
    let worktree = h.task(id)["worktree_path"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if worktree.is_empty() {
        fatalf!(h, "task has no worktree path: {}", h.task(id));
    }
    if let Err(e) = std::fs::remove_dir_all(&worktree) {
        fatalf!(h, "remove worktree {worktree}: {e}");
    }
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    tui.wait_for(&format!(
        "failed to wake tmux session for task #{id}: failed to wake tmux session: worktree path does not exist: {worktree}"
    ));
}

#[test]
fn TestTUITaskInfo_AttachUsesTaskProjectInGlobalMode() {
    let h = H::new();
    tui_start(&h);
    let id = tui_tmux_held(&h, "seeded");
    let session = ti_session_name(&h, id);
    let other = h.add_project(&tui_yaml(&h, ""));
    let tui = h.tui_with(TuiOpts::default().cwd(&other).args(&["-g"]));
    ti_open(&tui, "seeded");
    tui.keys(&["t"]);
    tui.wait_for(PANE_MARKER);
    ti_detach(&h, &session);
    tui.wait_for("Created:");
}

/// The fetch-count clauses of the entry have no on-screen effect and are not
/// asserted: whether a no-fanout task requests children, and failed fetches.
#[test]
fn TestTUITaskInfo_RefreshesWhileOpen() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "seeded");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    tui_expect(&h, &s, &format!("#{id} seeded"));
    ti_row_has(&h, &s, "Status:", &["running"]);
    ti_row_has(&h, &s, "●  held", &["held"]);
    tui_release_hold(&h);
    let s = tui.wait_until("status completed", |s| {
        ti_row(s, "Status:").contains("completed")
    });
    ti_row_has(&h, &s, "✓  held", &["held"]);
}

#[test]
fn TestTUITaskInfo_DeletedTaskKeepsLastState() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    h.must_sakusen(&["delete", &id.to_string()]);
    tui.consistently("stays shown", Duration::from_secs(2), |s| {
        s.contains(&format!("#{id} seeded")) && s.contains("completed")
    });
}

#[test]
fn TestTUITaskInfo_UnknownWorkflowHasNoProgress() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    h.write_config(&ti_yaml(
        &h,
        "",
        "  - name: another\n    steps:\n      - {name: s, prompt: p}\n",
    ));
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    tui_expect_absent(&h, &s, "Workflow Progress");
    tui_expect(&h, &s, "Input");
}

const ITEMS_A: &str = r#"cd "$SAKUSEN_PROJECT_PATH"
printf '%s' '[{"slug":"aok","input":"aok"},{"slug":"bhold","input":"bhold"},{"slug":"cbad","input":"cbad"}]' | "$CONF_BIN" publish-items --step inv-a
"#;
const ITEMS_B: &str = r#"cd "$SAKUSEN_PROJECT_PATH"
printf '%s' '[{"slug":"zother","input":"zother"}]' | "$CONF_BIN" publish-items --step inv-b
"#;

fn ti_fan_workflows() -> String {
    format!(
        "  - name: parent-a\n    steps:\n      - {{name: inv-a, prompt: p}}\n      - name: units\n        fanout: {{from: inv-a, workflow: child}}\n  - name: parent-b\n    steps:\n      - {{name: inv-b, prompt: p}}\n      - name: units\n        fanout: {{from: inv-b, workflow: child}}\n{CHILD}"
    )
}

fn ti_start_fan(h: &H) -> i64 {
    ti_start(h, &ti_fan_workflows());
    h.hook("inv-a", ITEMS_A);
    h.hook("inv-b", ITEMS_B);
    let id = ti_create(h, "fan-a", &["--workflow", "parent-a"]);
    h.wait_status(id, "awaiting-children");
    id
}

fn ti_wait_fan_rows(tui: &Tui<'_>) -> Screen {
    tui.wait_until("fanout children settled", |s| {
        ti_row(s, " aok ").contains("completed")
            && ti_row(s, " cbad ").contains("failed")
            && ti_row(s, " bhold ").contains("running")
    })
}

#[test]
fn TestTUITaskInfo_FanoutChildrenKeptThenClearedOnTaskChange() {
    let h = H::new();
    ti_start_fan(&h);
    tui_release_hold(&h);
    let b = ti_create(&h, "fan-b", &["--workflow", "parent-b"]);
    h.wait_status(b, "completed");
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open_id(&h, &tui, 1, "fan-a");
    tui.wait_for(" aok ");
    tui.consistently("children stay", Duration::from_secs(2), |s| {
        s.contains(" aok ")
    });
    tui.keys(&["Escape"]);
    tui.wait_gone("Created:");
    ti_open_id(&h, &tui, b, "fan-b");
    let s = ti_wait_frame(&tui, " zother ");
    tui_expect_absent(&h, &s, " aok ");
}

#[test]
fn TestTUITaskInfo_MetadataFieldsInOrder() {
    let h = H::new();
    tui_start(&h);
    h.must_sakusen(&["tracks", "create", "sprint"]);
    ti_create(
        &h,
        "seeded",
        &[
            "--workflow",
            "simple",
            "--priority",
            "high",
            "--branch",
            "ti-template",
            "--target",
            "main",
            "--track",
            "sprint",
            "--not-before",
            "2099-01-01T00:00:00Z",
        ],
    );
    h.wait_status(1, "pending");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_labels_in_order(
        &h,
        &s,
        &[
            "#1 seeded",
            "Status:",
            "Priority:",
            "Branch:",
            "Target:",
            "Workflow:",
            "Track:",
            "Not before:",
            "Created:",
        ],
    );
    ti_row_has(&h, &s, "Priority:", &["high"]);
    ti_row_has(&h, &s, "Branch:", &["ti-template"]);
    tui_expect_absent(&h, &s, "(template:");
    ti_row_has(&h, &s, "Target:", &["main"]);
    ti_row_has(&h, &s, "Workflow:", &["simple"]);
    ti_row_has(&h, &s, "Track:", &["sprint"]);
    for absent in [
        "Hibernated:",
        "Checkout:",
        "Error:",
        "Blocked by:",
        "Attempts:",
        "Started:",
        "Completed:",
    ] {
        tui_expect_absent(&h, &s, absent);
    }
}

#[test]
fn TestTUITaskInfo_TimestampsAndBranchOfFinishedTask() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let branch = h.task(id)["branch"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_labels_in_order(
        &h,
        &s,
        &[
            "Status:",
            "Branch:",
            "Workflow:",
            "Created:",
            "Started:",
            "Completed:",
        ],
    );
    ti_row_has(&h, &s, "Branch:", &[&branch]);
    tui_expect_absent(&h, &s, "(template:");
    let ts = regex::Regex::new(r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}").expect("valid regex");
    for label in ["Created:", "Started:", "Completed:"] {
        if !ts.is_match(&ti_row(&s, label)) {
            errorf!(h, "{label} is not a timestamp: {:?}", ti_row(&s, label));
        }
    }
}

#[test]
fn TestTUITaskInfo_BranchShowsDifferingTemplate() {
    let h = H::new();
    tui_start(&h);
    let id = ti_create(
        &h,
        "seeded",
        &["--workflow", "simple", "--branch", "ti/{{task_id}}"],
    );
    h.wait_status(id, "completed");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    let branch = h.task(id)["branch"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let row = ti_row(&s, "Branch:");
    if !row.contains(&branch) || !row.contains("(template: ti/{{task_id}})") {
        errorf!(h, "branch row {row:?} (branch {branch:?})");
    }
}

#[test]
fn TestTUITaskInfo_NotBeforeUsesFullTimestamp() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    let row = ti_row(&s, "Not before:");
    let ts = regex::Regex::new(r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}").expect("valid regex");
    if !ts.is_match(&row) {
        errorf!(h, "Not before is not YYYY-MM-DD HH:MM:SS: {row:?}");
    }
}

const TI_OVERLOADED: &str =
    r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
const TI_FLAKY: &str = "  - name: flaky\n    steps:\n      - {name: flake, prompt: x}\n";

/// Step `flake` fails transiently on its first `fails` runs, then waits for
/// the hold file and succeeds.
fn ti_flaky_start(h: &H, retry: &str, fails: u32) -> i64 {
    h.write_config(&ti_yaml(h, &format!("retry: {retry}\n"), TI_FLAKY));
    h.hook(
        "flake",
        &format!(
            "n=$(cat \"$HOME/flake-runs\" 2>/dev/null || echo 0)\necho $((n + 1)) > \"$HOME/flake-runs\"\nif [ \"$n\" -lt {fails} ]; then\n  echo {TI_OVERLOADED:?}\n  exit 1\nfi\n{HOLD_STEP_HOOK}"
        ),
    );
    h.start_daemon();
    ti_create(h, "flaky", &["--workflow", "flaky"])
}

fn ti_wait_attempts(h: &H, id: i64, status: &str, attempts: i64) {
    h.eventually(TUI_WAIT, "retried task state", || {
        let v = h.task(id);
        v["status"] == status && v["step_attempts"].as_i64() == Some(attempts)
    });
}

#[test]
fn TestTUITaskInfo_AttemptsShowCountAndLastClass() {
    let h = H::new();
    let id = ti_flaky_start(&h, "{backoff_min: 1h, backoff_max: 1h}", 1000);
    ti_wait_attempts(&h, id, "pending", 1);
    let tui = h.tui();
    let s = ti_open(&tui, "flaky");
    let row = ti_row(&s, "Attempts:");
    if ti_value(&row, "Attempts:") != Some("1 (last: transient)") {
        errorf!(h, "attempts row {row:?}\n{}", s.text());
    }
    ti_labels_in_order(
        &h,
        &s,
        &[
            "Workflow:",
            "Error:",
            "Not before:",
            "Attempts:",
            "Created:",
        ],
    );
    let value_col = |label: &str, value: &str| ti_row(&s, label).find(value);
    let (attempts, workflow) = (
        value_col("Attempts:", "1 (last"),
        value_col("Workflow:", "flaky"),
    );
    if attempts.is_none() || attempts != workflow {
        errorf!(
            h,
            "Attempts value at {attempts:?}, Workflow value at {workflow:?}"
        );
    }
}

#[test]
fn TestTUITaskInfo_AttemptsWithoutClassWhileRetrying() {
    let h = H::new();
    let id = ti_flaky_start(&h, "{backoff_min: 1s, backoff_max: 1s}", 1);
    ti_wait_attempts(&h, id, "running", 1);
    let tui = h.tui();
    let s = ti_open(&tui, "flaky");
    let row = ti_row(&s, "Attempts:");
    if ti_value(&row, "Attempts:") != Some("1") {
        errorf!(h, "attempts row {row:?}\n{}", s.text());
    }
    tui_release_hold(&h);
    h.wait_status(id, "completed");
    tui.wait_gone("Attempts:");
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn ti_days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn ti_civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m,
        d,
    )
}

/// A UTC `YYYY-MM-DDTHH:MM:SS…Z` time shifted by `offset_secs`, as `YYYY-MM-DD HH:MM:SS`.
fn ti_shift_utc(h: &H, utc: &str, offset_secs: i64) -> String {
    let re = regex::Regex::new(r"^(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(\.\d+)?Z$")
        .expect("valid regex");
    let Some(c) = re.captures(utc) else {
        fatalf!(h, "not a UTC timestamp: {utc:?}")
    };
    let n = |i: usize| c[i].parse::<i64>().expect("digits");
    let secs =
        ti_days_from_civil(n(1), n(2), n(3)) * 86400 + n(4) * 3600 + n(5) * 60 + n(6) + offset_secs;
    let (y, mo, d) = ti_civil_from_days(secs.div_euclid(86400));
    let rem = secs.rem_euclid(86400);
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

#[test]
fn TestTUITaskInfo_TimestampsInTuiLocalZone() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let task = h.task(id);
    let tui = h.tui_with(TuiOpts::default().env("TZ", "Asia/Kolkata"));
    let s = ti_open(&tui, "seeded");
    for (label, key) in [
        ("Created:", "created_at"),
        ("Started:", "started_at"),
        ("Completed:", "completed_at"),
    ] {
        let utc = task[key].as_str().unwrap_or_default();
        let want = ti_shift_utc(&h, utc, 5 * 3600 + 1800);
        let row = ti_row(&s, label);
        if ti_value(&row, label) != Some(want.as_str()) {
            errorf!(h, "{label} row {row:?}, want {want:?} ({key} {utc})");
        }
    }
}

#[test]
fn TestTUITaskInfo_CheckoutField() {
    let h = H::new();
    tui_start(&h);
    h.must_git(&["branch", "ti-existing"]);
    ti_create(
        &h,
        "seeded",
        &[
            "--workflow",
            "simple",
            "--checkout",
            "ti-existing",
            "--not-before",
            "2099-01-01T00:00:00Z",
        ],
    );
    h.wait_status(1, "pending");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_row_has(&h, &s, "Checkout:", &["ti-existing"]);
}

#[test]
fn TestTUITaskInfo_StepAndErrorFields() {
    let h = H::new();
    tui_start(&h);
    tui_failed(&h, "seeded");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_row_has(&h, &s, "Step:", &["broken (1)"]);
    tui_expect(&h, &s, "Error:");
    ti_labels_in_order(&h, &s, &["Workflow:", "Step:", "Error:", "Created:"]);
}

#[test]
fn TestTUITaskInfo_LoopIterationAndBadge() {
    let h = H::new();
    let workflows = "  - name: looping\n    steps:\n      - {name: first, prompt: p, loop: {goto: first, max_iterations: 3}}\n";
    h.write_config(&ti_yaml(&h, "", workflows));
    h.hook(
        "first",
        &format!(
            "if [ -e \"$HOME/ti-second-pass\" ]; then\n{HOLD_STEP_HOOK}\nelse\n  touch \"$HOME/ti-second-pass\"\nfi\n"
        ),
    );
    h.start_daemon();
    let id = ti_create(&h, "seeded", &["--workflow", "looping"]);
    h.eventually(Duration::from_secs(30), "second iteration", || {
        h.task(id)["loop_iteration"].as_i64().unwrap_or(0) > 0
    });
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_row_has(&h, &s, "Step:", &["first (1) — loop iteration 1"]);
    ti_row_has(&h, &s, "●  first", &["↺ 1/3"]);
    tui_release_hold(&h);
}

#[test]
fn TestTUITaskInfo_BlockedBy() {
    let h = H::new();
    tui_start(&h);
    let first = tui_pending(&h, "one");
    let second = tui_pending(&h, "two");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "dep", "title": "dep", "workflow": "simple", "blocked_by": [first, second], "project_path": h.project_dir}),
    );
    if is_err {
        fatalf!(h, "create dependent: {text}");
    }
    let tui = h.tui();
    let s = ti_open_id(&h, &tui, 3, "dep");
    ti_row_has(&h, &s, "Blocked by:", &[&format!("#{first}, #{second}")]);
    ti_labels_in_order(&h, &s, &["Workflow:", "Blocked by:", "Created:"]);
}

#[test]
fn TestTUITaskInfo_WorkdirHeldBy() {
    let h = H::new();
    let workflows = "  - name: exclusive\n    exclusive_workdir: true\n    steps:\n      - {name: s, prompt: p}\n";
    h.write_config(&ti_yaml(&h, "", workflows));
    h.hook("s", HOLD_STEP_HOOK);
    h.start_daemon();
    let holder = ti_create(&h, "holder", &["--no-worktree", "--workflow", "exclusive"]);
    h.wait_status(holder, "running");
    let waiter = ti_create(&h, "waiter", &["--no-worktree", "--workflow", "exclusive"]);
    h.eventually(Duration::from_secs(10), "held by filled", || {
        h.task(waiter)["workdir_held_by"] == json!(holder)
    });
    let tui = h.tui();
    let s = ti_open_id(&h, &tui, waiter, "waiter");
    ti_row_has(&h, &s, "Workdir held by:", &[&format!("#{holder}")]);
    tui_release_hold(&h);
}

#[test]
fn TestTUITaskInfo_WaitingOnAndChildOrder() {
    let h = H::new();
    let parent = ti_start_fan(&h);
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open_id(&h, &tui, parent, "fan-a");
    let s = ti_wait_fan_rows(&tui);
    tui_expect(&h, &s, "Waiting on:");
    ti_row_has(&h, &s, "Waiting on:", &["#2, #3, #4"]);
    ti_labels_in_order(&h, &s, &["Workflow:", "Waiting on:", "Created:"]);
    ti_rows_in_order(&h, &s, &["✗ cbad", "● bhold", "✓ aok"]);
    ti_row_has(&h, &s, "⑂  units", &["1/3", "all"]);
    tui_release_hold(&h);
}

#[test]
fn TestTUITaskInfo_WorktreeOff() {
    let h = H::new();
    tui_start(&h);
    let id = ti_create(&h, "seeded", &["--workflow", "simple", "--no-worktree"]);
    h.wait_status(id, "completed");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_row_has(&h, &s, "Worktree:", &["off (runs in current directory)"]);
}

#[test]
fn TestTUITaskInfo_WorktreePathAndDetached() {
    let h = H::new();
    tui_start(&h);
    let id = tui_failed(&h, "seeded");
    h.must_sakusen(&["detach", &id.to_string()]);
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    let s = ti_open(&tui, "seeded");
    let path = h.task(id)["worktree_path"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if path.is_empty() {
        fatalf!(h, "task has no worktree path: {}", h.task(id));
    }
    ti_row_has(&h, &s, "Worktree:", &[&path, "[detached]"]);
}

#[test]
fn TestTUITaskInfo_WorkdirField() {
    let h = H::new();
    tui_start(&h);
    h.write_file(&format!("{}/sub/keep.txt", h.project_dir), "x");
    h.must_git(&["add", "sub"]);
    h.must_git(&["commit", "-m", "add sub"]);
    ti_create(
        &h,
        "seeded",
        &[
            "--workflow",
            "simple",
            "--workdir",
            "sub",
            "--not-before",
            "2099-01-01T00:00:00Z",
        ],
    );
    h.wait_status(1, "pending");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_row_has(&h, &s, "Workdir:", &["sub"]);
}

#[test]
fn TestTUITaskInfo_ContentWrapsFourColumnsNarrower() {
    let h = H::new();
    tui_start(&h);
    let input = "wrapword ".repeat(60);
    ti_create_input(
        &h,
        "seeded",
        &[
            "--not-before",
            "2099-01-01T00:00:00Z",
            "--workflow",
            "simple",
        ],
        input.trim(),
    );
    h.wait_status(1, "pending");
    let tui = h.tui_with(TuiOpts::default().size(80, 40));
    let s = ti_open(&tui, "seeded");
    let body: Vec<&String> = s
        .lines()
        .iter()
        .filter(|l| l.contains("wrapword"))
        .collect();
    if body.len() < 2 {
        errorf!(h, "input did not wrap:\n{}", s.text());
    }
    for line in body {
        if ti_cell(line).chars().count() > 76 {
            errorf!(h, "line wider than 76 columns: {line:?}");
        }
    }
}

#[test]
fn TestTUITaskInfo_ProgressIconsDuringAndAfterRun() {
    let h = H::new();
    let workflows = "  - name: three\n    steps:\n      - {name: alpha, prompt: p}\n      - {name: beta, prompt: p}\n      - {name: gamma, prompt: p}\n";
    h.write_config(&ti_yaml(&h, "", workflows));
    h.hook("beta", HOLD_STEP_HOOK);
    h.start_daemon();
    let id = ti_create(&h, "seeded", &["--workflow", "three"]);
    h.eventually(Duration::from_secs(20), "beta current", || {
        h.task(id)["current_step"] == "beta" && h.task(id)["status"] == "running"
    });
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    tui_expect(&h, &s, "Workflow Progress");
    ti_rows_in_order(&h, &s, &["✓  alpha", "●  beta", "○  gamma"]);
    tui_release_hold(&h);
    tui.wait_until("all steps done", |s| {
        ti_row(s, "Status:").contains("completed") && s.contains("✓  gamma")
    });
}

#[test]
fn TestTUITaskInfo_ProgressIconsByStatus() {
    let h = H::new();
    tui_start(&h);
    let cases: [(i64, &str, &str, &str); 3] = [
        (tui_failed(&h, "fails"), "fails", "✗  broken", "✗"),
        (
            tui_awaiting_approval(&h, "gates"),
            "gates",
            "✓  approve",
            // The gate opens once the step has finished, so the cursor is past it.
            "✓",
        ),
        (
            tui_merge_failed(&h, "merges"),
            "merges",
            "✓  unmergeable",
            "✓",
        ),
    ];
    let pending = tui_pending(&h, "waits");
    let tui = h.tui();
    for (id, title, row, icon) in cases {
        ti_open_id(&h, &tui, id, title);
        let s = ti_wait_frame(&tui, row);
        ti_row_has(&h, &s, row, &[icon]);
        tui.keys(&["Escape"]);
        tui.wait_gone("Created:");
    }
    let s = ti_open_id(&h, &tui, pending, "waits");
    ti_row_has(&h, &s, "○  implementing", &["○"]);
}

#[test]
fn TestTUITaskInfo_ProgressIconCurrentStepInTmux() {
    let h = H::new();
    tui_start(&h);
    tui_tmux_held(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    ti_wait_frame(&tui, "●  pane");
}

#[test]
fn TestTUITaskInfo_ProgressIconCurrentStepAwaitingChildren() {
    let h = H::new();
    let id = ti_start_fan(&h);
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open_id(&h, &tui, id, "fan-a");
    let s = ti_wait_frame(&tui, "⑂  units");
    tui_expect(&h, &s, "✓  inv-a");
    // The mini pipeline names the current step after its count.
    tui_expect(&h, &s, "1/2 units");
    tui_release_hold(&h);
}

/// `human` and `advance: explicit` cannot share a step, so their relative order
/// is never on screen.
#[test]
fn TestTUITaskInfo_ProgressSuffixesInOrder() {
    let h = H::new();
    let workflows = "  - name: suffixes\n    steps:\n      - {name: plain, prompt: p}\n      - {name: gate, human: true, agent: other, prompt: p}\n      - {name: manual, advance: explicit, agent: rtm, prompt: p}\n      - {name: again, agent: other, prompt: p, loop: {goto: plain, max_iterations: 2}}\n";
    h.write_config(&ti_yaml(&h, "", workflows));
    h.start_daemon();
    ti_create(
        &h,
        "seeded",
        &[
            "--workflow",
            "suffixes",
            "--not-before",
            "2099-01-01T00:00:00Z",
        ],
    );
    h.wait_status(1, "pending");
    let tui = h.tui_with(TuiOpts::default().size(120, 40));
    let s = ti_open(&tui, "seeded");
    ti_row_has(&h, &s, "○  gate", &["other", "human"]);
    ti_row_has(&h, &s, "○  manual", &["rtm", "advance explicit"]);
    ti_row_has(&h, &s, "○  again", &["other", "↺ ×2"]);
    let plain = ti_row(&s, "○  plain");
    if plain.is_empty() || ["stub", "other", "·"].iter().any(|p| plain.contains(p)) {
        errorf!(h, "cascaded agent or detail shown on plain step: {plain:?}");
    }
}

fn ti_parallel_workflows() -> &'static str {
    "  - name: par\n    steps:\n      - name: grp\n        parallel:\n          isolation: worktree\n          require: 1\n          branches:\n            - {name: done, prompt: p, agent: other}\n            - {name: hold, prompt: p}\n            - {name: bad, prompt: p}\n      - name: shared\n        agent: other\n        parallel:\n          branches:\n            - {name: sa, prompt: p}\n"
}

fn ti_parallel_config(h: &H) {
    h.write_config(&ti_yaml(h, "", ti_parallel_workflows()));
    h.hook("hold", HOLD_STEP_HOOK);
    h.hook("bad", "exit 1");
}

#[test]
fn TestTUITaskInfo_ParallelGroupBeforeStart() {
    let h = H::new();
    ti_parallel_config(&h);
    h.start_daemon();
    ti_create(
        &h,
        "seeded",
        &["--workflow", "par", "--not-before", "2099-01-01T00:00:00Z"],
    );
    h.wait_status(1, "pending");
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    let s = ti_open(&tui, "seeded");
    ti_row_has(&h, &s, "⑃  grp", &["0/3", "require 1", "isolated"]);
    ti_row_has(&h, &s, "⑃  shared", &["0/1", "require all"]);
    if ti_row(&s, "⑃  shared").contains("isolated") {
        errorf!(h, "shared group marked isolated: {:?}", ti_row(&s, "⑃  shared"));
    }
    ti_row_has(&h, &s, "○ done", &["other"]);
    ti_row_has(&h, &s, "○ sa", &["other"]);
    let plain = ti_row(&s, "○ hold");
    if plain.is_empty() || plain.contains("other") {
        errorf!(h, "hold branch row: {plain:?}");
    }
}

#[test]
fn TestTUITaskInfo_ParallelBranchStatesAndBadgeAfterDone() {
    let h = H::new();
    ti_parallel_config(&h);
    h.start_daemon();
    let id = ti_create(&h, "seeded", &["--workflow", "par"]);
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open(&tui, "seeded");
    let s = tui.wait_until("branches settled", |s| {
        s.contains("✓ done")
            && s.contains("● hold")
            && s.contains("✗ bad")
            && ti_row(s, "⑃  grp").contains("1/3")
    });
    // require 1 of 3, so the failed branch does not fail the group.
    ti_row_has(&h, &s, "✗ bad", &["tolerated"]);
    let row = ti_row(&s, "✓ done");
    if !row.contains('⎇') || !row.contains(&format!("-{}", "done")) {
        errorf!(h, "isolated branch row lacks worktree badge: {row:?}");
    }
    tui_release_hold(&h);
    h.wait_status(id, "completed");
    let s = tui.wait_until("group finished", |s| {
        ti_row(s, "Status:").contains("completed")
    });
    ti_row_has(&h, &s, "⑃  grp", &["2/3", "require 1", "isolated"]);
}

#[test]
fn TestTUITaskInfo_FanoutRowsCapAtTwenty() {
    let h = H::new();
    let items: Vec<String> = (0..22)
        .map(|i| format!("{{\"slug\":\"it{i:02}\",\"input\":\"plain\"}}"))
        .collect();
    let workflows = format!(
        "  - name: wide\n    steps:\n      - {{name: inv, prompt: p}}\n      - name: spread\n        fanout: {{from: inv, workflow: child}}\n{CHILD}"
    );
    ti_start(&h, &workflows);
    h.hook(
        "inv",
        &format!(
            "cd \"$SAKUSEN_PROJECT_PATH\"\nprintf '%s' '[{}]' | \"$CONF_BIN\" publish-items --step inv\n",
            items.join(",")
        ),
    );
    let id = ti_create(&h, "seeded", &["--workflow", "wide"]);
    h.wait_status_in(id, "completed", Duration::from_secs(120));
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open_id(&h, &tui, id, "seeded");
    let s = ti_wait_frame(&tui, "+2 more");
    ti_row_has(&h, &s, "⑂  spread", &["22/22", "all"]);
    let rows = s.lines().iter().filter(|l| l.contains(" it")).count();
    if rows != 20 {
        errorf!(h, "child rows = {rows}, want 20:\n{}", s.text());
    }
}

#[test]
fn TestTUITaskInfo_FanoutNodesPendingThenSpawned() {
    let h = H::new();
    let workflows = format!(
        "  - name: dag\n    steps:\n      - {{name: prep, prompt: p}}\n      - name: spread\n        fanout:\n          workflow: child\n          nodes:\n            - {{name: one, input: plain}}\n            - {{name: two, input: plain, needs: [one]}}\n            - {{name: three, input: plain, needs: [one, two]}}\n{DAG_CHILD}"
    );
    ti_start(&h, &workflows);
    h.hook("prep", HOLD_STEP_HOOK);
    let id = ti_create(&h, "seeded", &["--workflow", "dag"]);
    h.wait_status(id, "running");
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open(&tui, "seeded");
    let s = ti_wait_frame(&tui, "○ three");
    ti_row_has(&h, &s, "⑂  spread", &["0/3"]);
    let one = ti_row(&s, "○ one");
    if one.is_empty() || one.contains("needs") {
        errorf!(h, "root node row: {one:?}");
    }
    ti_row_has(&h, &s, "○ two", &["needs one"]);
    ti_row_has(&h, &s, "○ three", &["needs one, two"]);
    ti_rows_in_order(&h, &s, &["○ one", "○ two", "○ three"]);
    tui_release_hold(&h);
    h.wait_status_in(id, "completed", Duration::from_secs(60));
    let s = tui.wait_until("nodes done", |s| {
        ti_row(s, "⑂  spread").contains("3/3") && ti_row(s, " three ").contains("completed")
    });
    ti_row_has(&h, &s, "✓ one", &["completed"]);
}

#[test]
fn TestTUITaskInfo_FanoutNodeSkippedAfterFailedNeed() {
    let h = H::new();
    let workflows = format!(
        "  - name: dag\n    steps:\n      - name: spread\n        fanout:\n          workflow: child\n          nodes:\n            - {{name: broke, input: cbad}}\n            - {{name: dep, input: plain, needs: [broke]}}\n            - {{name: grand, input: plain, needs: [dep]}}\n{DAG_CHILD}"
    );
    ti_start(&h, &workflows);
    let id = ti_create(&h, "seeded", &["--workflow", "dag"]);
    h.wait_status_in(id, "failed", Duration::from_secs(60));
    let tui = h.tui_with(TuiOpts::default().size(WIDE.0, WIDE.1));
    ti_open_id(&h, &tui, id, "seeded");
    let s = ti_wait_frame(&tui, "⊘ dep");
    ti_row_has(&h, &s, "✗ broke", &["failed"]);
    ti_row_has(&h, &s, "⊘ dep", &["skipped"]);
    ti_row_has(&h, &s, "⊘ grand", &["skipped"]);
}

#[test]
fn TestTUITaskInfo_InputAndContextSections() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "seeded");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    ti_labels_in_order(&h, &s, &["Workflow Progress", "Input", "seeded input"]);
    tui_expect_absent(&h, &s, "Context");
    h.must_sakusen(&["edit", &id.to_string(), "--context", "ti context body"]);
    let s = ti_wait_frame(&tui, "ti context body");
    ti_labels_in_order(
        &h,
        &s,
        &["Input", "seeded input", "Context", "ti context body"],
    );
}

fn ti_scroll_setup(h: &H) -> u32 {
    tui_start(h);
    let input: Vec<String> = (1..=120).map(|i| format!("line-{i:03}")).collect();
    ti_create_input(
        h,
        "seeded",
        &[
            "--workflow",
            "simple",
            "--not-before",
            "2099-01-01T00:00:00Z",
        ],
        &input.join("\n"),
    );
    h.wait_status(1, "pending");
    24
}

fn ti_first_line(s: &Screen) -> i64 {
    s.lines()
        .iter()
        .find_map(|l| ti_cell(l).strip_prefix("line-"))
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

/// Sends `key` and waits for `want` to become the first visible numbered line.
fn ti_scroll_to(tui: &Tui<'_>, key: &str, want: i64) {
    tui.keys(&[key]);
    tui.wait_until(&format!("{key} lands on line {want}"), |s| {
        ti_first_line(s) == want
    });
}

#[test]
fn TestTUITaskInfo_ScrollKeys() {
    let h = H::new();
    let height = ti_scroll_setup(&h);
    let tui = h.tui_with(TuiOpts::default().size(120, height));
    ti_open(&tui, "seeded");
    tui.keys(&["G"]);
    let s = ti_wait_frame(&tui, "line-120");
    tui_expect_absent(&h, &s, "Status:");
    let bottom = ti_first_line(&s);

    for (up, down) in [("k", "j"), ("Up", "Down")] {
        ti_scroll_to(&tui, up, bottom - 1);
        ti_scroll_to(&tui, down, bottom);
    }
    for (up, down) in [("C-u", "C-d"), ("PPage", "NPage")] {
        tui.keys(&[up]);
        let s = tui.wait_until("half page up", |s| ti_first_line(s) < bottom - 1);
        let moved = bottom - ti_first_line(&s);
        if moved >= i64::from(height) - 2 {
            errorf!(h, "{up} moved {moved} lines, want about half a page");
        }
        ti_scroll_to(&tui, down, bottom);
    }
    tui.keys(&["g", "g"]);
    tui.wait_for("Status:");
}

const FOOTER: [&str; 16] = [
    "k up",
    "j down",
    "gg top",
    "G bottom",
    "l logs",
    "t tmux attach",
    "oa open step context",
    "ow open workflow YAML",
    "ea edit step ctx",
    "ed edit desc",
    "et edit title",
    "ec edit context",
    "yd copy desc",
    "yc copy context",
    "esc/q back",
    "ctrl+h help",
];

#[test]
fn TestTUITaskInfo_FooterListsKeysInOrder() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui_with(TuiOpts::default().size(300, 30));
    let s = ti_open(&tui, "seeded");
    let footer = ti_row(&s, "esc/q back");
    let mut from = 0;
    for hint in FOOTER {
        match footer[from..].find(hint) {
            Some(i) => from += i + hint.len(),
            None => errorf!(h, "footer lacks {hint:?} in order: {footer:?}"),
        }
    }
    for bound_elsewhere in ["ctrl+d", "ctrl+u", "ctrl+c"] {
        if footer.contains(bound_elsewhere) {
            errorf!(h, "footer shows {bound_elsewhere:?}: {footer:?}");
        }
    }
}

#[test]
fn TestTUITaskInfo_BackKeysReturnToList() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    for back in ["q", "Escape"] {
        ti_open(&tui, "seeded");
        tui.keys(&[back]);
        tui.wait_gone("Created:");
        tui.wait_for("seeded");
    }
}

#[test]
fn TestTUITaskInfo_LogsOpenFollowThenLeaveToList() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", "echo ti-log-marker");
    tui_completed(&h, "seeded");
    let tui = h.tui();
    let s = ti_open(&tui, "seeded");
    tui_expect_absent(&h, &s, "ti-log-marker");
    tui.keys(&["l"]);
    tui.wait_gone("Created:");
    tui.wait_for("FOLLOW");
    tui.wait_for("ti-log-marker");
    tui.keys(&["q"]);
    tui.wait_gone("FOLLOW");
    let s = ti_wait_frame(&tui, "seeded");
    tui_expect_absent(&h, &s, "Created:");
}

fn ti_help_open(tui: &Tui<'_>) {
    tui.keys(&["C-h"]);
    tui.wait_for("Task Info Help");
}

#[test]
fn TestTUITaskInfo_HelpOverlay() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    ti_help_open(&tui);
    let s = tui.screen();
    for group in [
        "Navigation",
        "Actions",
        "General",
        "ctrl+u",
        "ctrl+d",
        "ctrl+c",
        "stop",
        "open workflow YAML",
    ] {
        tui_expect(&h, &s, group);
    }
    let last = s.lines().iter().rfind(|l| !l.trim().is_empty());
    if last.map(|l| l.trim()) != Some("Press ctrl+h or esc to close") {
        errorf!(h, "last line of help: {last:?}");
    }

    tui.keys(&["l"]);
    tui.consistently("other keys ignored", Duration::from_millis(600), |s| {
        s.contains("Task Info Help")
    });

    for close in ["C-h", "Escape", "q"] {
        if !tui.screen().contains("Task Info Help") {
            ti_help_open(&tui);
        }
        tui.keys(&[close]);
        tui.wait_gone("Task Info Help");
        tui.wait_for("Created:");
    }
}

#[test]
fn TestTUITaskInfo_ConfirmTakesKeysBeforeHelp() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["C-c"]);
    let prompt = format!("Stop #{id} \"seeded\"? y yes · n no");
    tui.wait_for(&prompt);
    tui.keys(&["C-h"]);
    tui.consistently("prompt keeps the key", Duration::from_secs(1), |s| {
        s.contains(&prompt) && !s.contains("Task Info Help")
    });
    tui.keys(&["n"]);
    tui.wait_gone(&prompt);
    tui_release_hold(&h);
}

#[test]
fn TestTUITaskInfo_SelectorTakesKeysBeforeHelp() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["o", "a"]);
    tui.wait_for("Step Context");
    tui.keys(&["C-h"]);
    tui.consistently("selector keeps the key", Duration::from_secs(1), |s| {
        s.contains("Step Context") && !s.contains("Task Info Help")
    });
    tui.keys(&["Escape"]);
    tui.wait_gone("Step Context");
    tui.wait_for("Created:");
}

#[test]
fn TestTUITaskInfo_ChordPrefixesDoNothingAlone() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    for prefix in ["g", "o", "e", "y"] {
        tui.keys(&[prefix]);
        tui.consistently("nothing changes", Duration::from_millis(400), |s| {
            s.contains("Created:") && s.contains("Status:")
        });
        // A non-chord follow-up clears the pending prefix without acting.
        tui.keys(&["x"]);
    }
    tui_expect(&h, &tui.screen(), "Created:");
}

#[test]
fn TestTUITaskInfo_UnmatchedChordKeyIsConsumed() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");

    tui.keys(&["e", "q"]);
    tui.consistently("q consumed", Duration::from_millis(600), |s| {
        s.contains("Created:")
    });

    tui.keys(&["y", "C-c"]);
    let stop = format!("Stop #{id} \"seeded\"?");
    tui.consistently("ctrl+c consumed", Duration::from_millis(600), |s| {
        !s.contains(&stop)
    });

    tui.keys(&["q"]);
    tui.wait_gone("Created:");
    tui_release_hold(&h);
}

#[test]
fn TestTUITaskInfo_PendingChordShowsWhichKey() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");

    for (prefix, line) in [
        ("y", "y → d copy desc · c copy context"),
        ("e", "e → a edit step ctx · d edit desc · t edit title · c edit context"),
        ("o", "o → a open step context · w open workflow YAML"),
        ("g", "g → g top"),
    ] {
        tui.keys(&[prefix]);
        let screen = tui.wait_for(line);
        if screen.contains("k up") {
            errorf!(h, "{prefix}: the which-key did not replace the footer:\n{}", screen.text());
        }
        tui.keys(&["z"]);
        tui.wait_gone(line);
        tui.wait_for("k up");
    }
    tui.keys(&["d"]);
    tui.consistently("d starts no chord", Duration::from_millis(400), |s| !s.contains(" → "));
    tui_release_hold(&h);
}

#[test]
fn TestTUITaskInfo_ChordCompletesAcrossDelayAndHelp() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");

    tui.keys(&["y"]);
    tui.consistently("chord stays pending", Duration::from_secs(1), |s| {
        s.contains("Created:")
    });
    ti_help_open(&tui);
    tui.keys(&["C-h"]);
    tui.wait_gone("Task Info Help");
    tui.keys(&["d"]);
    tui.wait_for("Copied input to clipboard");
    if h.clipboard().trim() != "seeded input" {
        errorf!(h, "clipboard = {:?}", h.clipboard());
    }
}

#[test]
fn TestTUITaskInfo_EveryChordFires() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "seeded");
    h.must_sakusen(&["edit", &id.to_string(), "--context", "ti context body"]);
    let calls = format!("{}/ti-editor-calls", h.root);
    let editor = h.fake_editor(&format!("basename \"$1\" >> '{calls}'\n"));
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    ti_open(&tui, "seeded");

    tui.keys(&["y", "c"]);
    tui.wait_for("Copied context to clipboard");
    if h.clipboard().trim() != "ti context body" {
        errorf!(h, "clipboard = {:?}", h.clipboard());
    }
    for (chord, file) in [
        (["e", "d"], "sakusen-input-"),
        (["e", "t"], "sakusen-title-"),
        (["e", "c"], "sakusen-context-"),
    ] {
        tui.keys(&chord);
        h.eventually(Duration::from_secs(20), "editor ran", || {
            std::fs::read_to_string(&calls).is_ok_and(|s| s.contains(file))
        });
        tui.wait_for("Created:");
    }
    tui.keys(&["o", "a"]);
    tui.wait_for("Step Context");
    tui.keys(&["Escape"]);
    tui.wait_gone("j/k navigate");
    tui.keys(&["e", "a"]);
    tui.wait_for("Step Context");
}

#[test]
fn TestTUITaskInfo_LogScreenHasNoTaskInfoChords() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["l"]);
    tui.wait_for("FOLLOW");
    tui.keys(&["y", "d"]);
    tui.keys(&["o", "a"]);
    tui.consistently("no chord fires", Duration::from_secs(1), |s| {
        !s.contains("Copied input") && !s.contains("Step Context")
    });
    if !h.clipboard().is_empty() {
        errorf!(h, "log screen copied: {:?}", h.clipboard());
    }
}

#[test]
fn TestTUITaskInfo_StepContextScreenHasNoTaskInfoChords() {
    let h = H::new();
    let workflows = "  - name: two\n    steps:\n      - {name: first, prompt: p}\n      - {name: second, prompt: p}\n";
    h.write_config(&ti_yaml(&h, "", workflows));
    h.respond_default("ti captured context");
    h.start_daemon();
    let id = ti_create(&h, "seeded", &["--workflow", "two"]);
    h.wait_status(id, "completed");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["o", "a"]);
    tui.wait_for("j/k navigate");
    tui.keys(&["Enter"]);
    tui.wait_for("Step Context: first");
    tui.keys(&["y", "d"]);
    tui.consistently("no chord fires", Duration::from_secs(1), |s| {
        !s.contains("Copied input")
    });
    if !h.clipboard().is_empty() {
        errorf!(h, "step context screen copied: {:?}", h.clipboard());
    }
}

const TI_DYN_YAML: &str = "steps:\n  - name: ti-dyn-step\n    prompt: \"ti dynamic prompt\"\n";

/// A pending task created over MCP with its own workflow YAML.
fn ti_dynamic_pending(h: &H) -> i64 {
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({
            "title": "dyn",
            "input": "dyn input",
            "workflow_yaml": TI_DYN_YAML,
            "not_before": "2099-01-01T00:00:00Z",
        }),
    );
    let id = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v["id"].as_i64());
    match id {
        Some(id) if !is_err => {
            h.wait_status(id, "pending");
            id
        }
        _ => fatalf!(h, "create_task with workflow_yaml: {text}"),
    }
}

#[test]
fn TestTUITaskInfo_OpenWorkflowShowsDynamicYaml() {
    let h = H::new();
    tui_start(&h);
    let id = ti_dynamic_pending(&h);
    let name = format!("dynamic:{id}");
    let tui = h.tui();
    let s = ti_open(&tui, "dyn");
    ti_row_has(&h, &s, "Workflow:", &[&name]);
    tui.keys(&["o", "w"]);
    let s = tui.wait_for(&format!("Workflow YAML: {name}"));
    let s = if s.contains("ctrl+h help") {
        s
    } else {
        tui.wait_for("ctrl+h help")
    };
    for line in [
        "steps:",
        "- name: ti-dyn-step",
        "prompt: \"ti dynamic prompt\"",
    ] {
        tui_expect(&h, &s, line);
    }
    for absent in ["Created:", "Step Context:", "e edit context"] {
        tui_expect_absent(&h, &s, absent);
    }
    tui.keys(&["e"]);
    tui.wait_for("step context not editable");
    tui.keys(&["q"]);
    tui.wait_gone("Workflow YAML");
    let s = tui.wait_for("dyn");
    tui_expect_absent(&h, &s, "Created:");
}

#[test]
fn TestTUITaskInfo_OpenWorkflowOnNamedWorkflowTask() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "seeded");
    let tui = h.tui();
    ti_open(&tui, "seeded");
    tui.keys(&["o", "w"]);
    tui.wait_for("task has no dynamic workflow");
    let s = tui.screen();
    tui_expect(&h, &s, "Created:");
    tui_expect_absent(&h, &s, "Workflow YAML");
}

#[test]
fn TestTUITaskInfo_StepContextHeadingAfterWorkflowYaml() {
    let h = H::new();
    let workflows = "  - name: two\n    steps:\n      - {name: first, prompt: p}\n      - {name: second, prompt: p}\n";
    h.write_config(&ti_yaml(&h, "", workflows));
    h.start_daemon();
    let named = ti_create(&h, "seeded", &["--workflow", "two"]);
    h.wait_status(named, "completed");
    let id = ti_dynamic_pending(&h);
    let tui = h.tui();
    ti_open_id(&h, &tui, id, "dyn");
    tui.keys(&["o", "w"]);
    tui.wait_for(&format!("Workflow YAML: dynamic:{id}"));
    tui.keys(&["q"]);
    tui.wait_gone("Workflow YAML");
    ti_open_id(&h, &tui, named, "seeded");
    tui.keys(&["o", "a"]);
    tui.wait_for("j/k navigate");
    tui.keys(&["Enter"]);
    let s = tui.wait_for("Step Context: first");
    tui_expect_absent(&h, &s, "Workflow YAML");
}
