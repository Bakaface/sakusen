#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;
use std::time::Instant;

mod tui_support;
use tui_support::*;

const NEVER: &str = "0 3 1 1 *";
const BROKEN_YAML: &str = "workflows: [\n";
const LIST_FOOTER: &str =
    "↑/↓ navigate · enter runs · space pause/resume · r run now · esc back";
const RUNS_FOOTER: &str = "↑/↓ navigate · esc back";
const INPUT_HINT: &str = "enter run · ctrl+j new line · esc cancel";
const LONG_NAME: &str = "a-routine-name-beyond-twenty";

/// The `ran routine` status is cleared by the next refresh, so one capture can
/// miss it. Each attempt fires again and watches for this long.
const STATUS_WATCH: Duration = Duration::from_secs(3);
const STATUS_ATTEMPTS: usize = 6;

fn rt_yaml(h: &H, routines: &str) -> String {
    let stub = &h.stub_path;
    let section = if routines.is_empty() {
        String::new()
    } else {
        format!("routines:\n{routines}")
    };
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nworkflows:\n  - {{name: w, steps: [{{name: work, prompt: \"Do work\"}}]}}\n  - {{name: a-long-workflow-name, steps: [{{name: long, prompt: \"Long\"}}]}}\n  - {{name: needs, steps: [{{name: fill, prompt: \"Fill {{{{task.input}}}}\"}}]}}\n{section}"
    )
}

fn rt_start(h: &H, routines: &str) {
    h.write_config(&rt_yaml(h, routines));
    h.start_daemon();
}

/// One active scheduled routine and one on-demand routine.
fn rt_start_pair(h: &H) {
    rt_start(
        h,
        &format!(
            "  - {{name: nightly, workflow: w, cadence: \"{NEVER}\"}}\n  - {{name: manual, workflow: w, description: \"Run by hand\"}}\n"
        ),
    );
}

fn rt_start_ask(h: &H) {
    rt_start(h, "  - {name: ask, workflow: needs}\n");
}

fn rt_open_list(tui: &Tui<'_>) {
    tui.keys(&["P"]);
    tui.wait_for(" Routines ");
}

/// Opens the routine list and waits until `name` is loaded.
fn rt_open_with(tui: &Tui<'_>, name: &str) -> Screen {
    rt_open_list(tui);
    tui.wait_for(name)
}

fn rt_selected(s: &Screen) -> String {
    s.lines()
        .iter()
        .find(|l| l.starts_with("> "))
        .cloned()
        .unwrap_or_default()
}

fn rt_wait_selected(tui: &Tui<'_>, name: &str) -> Screen {
    let prefix = format!("> {name}");
    tui.wait_until(&format!("{name} selected"), |s| {
        rt_selected(s).starts_with(&prefix)
    })
}

fn rt_row(s: &Screen, name: &str) -> String {
    s.lines()
        .iter()
        .find(|l| l.get(2..).is_some_and(|rest| rest.starts_with(name)))
        .cloned()
        .unwrap_or_default()
}

/// Selects `name` on the routine list with `j`, assuming it is below the cursor
/// or under it.
fn rt_select(tui: &Tui<'_>, name: &str) {
    let prefix = format!("> {name}");
    for _ in 0..10 {
        if rt_selected(&tui.screen()).starts_with(&prefix) {
            return;
        }
        let before = rt_selected(&tui.screen());
        tui.keys(&["j"]);
        tui.wait_until("cursor moved", |s| rt_selected(s) != before);
    }
    rt_wait_selected(tui, name);
}

fn rt_run_ids(h: &H, name: &str) -> Vec<i64> {
    h.must_sakusen(&["routines", "runs", name])
        .lines()
        .filter_map(|l| l.strip_prefix('#'))
        .filter_map(|l| l.split_whitespace().next())
        .filter_map(|id| id.parse().ok())
        .collect()
}

fn rt_wait_runs(h: &H, name: &str, n: usize) {
    h.eventually(
        Duration::from_secs(20),
        &format!("{name} has {n} runs"),
        || rt_run_ids(h, name).len() >= n,
    );
}

fn rt_list_row(h: &H, name: &str) -> String {
    h.must_sakusen(&["routines", "list"])
        .lines()
        .find(|l| l.split_whitespace().next() == Some(name))
        .unwrap_or_default()
        .to_string()
}

/// Repeats `fire` until a capture catches the `ran routine` status.
fn rt_see_ran_status<'a>(h: &H, tui: &Tui<'a>, name: &str, mut fire: impl FnMut()) {
    let status = format!("ran routine \"{name}\"");
    for _ in 0..STATUS_ATTEMPTS {
        fire();
        let started = Instant::now();
        let screen = tui.wait_until("status or end of watch", |s| {
            s.contains(&status) || started.elapsed() > STATUS_WATCH
        });
        if screen.contains(&status) {
            return;
        }
    }
    fatalf!(h, "status {status:?} never seen\n{}", tui.screen().text());
}

/// Opens the input form of `ask` through the palette.
fn rt_open_ask(tui: &Tui<'_>) {
    tui_palette(tui, "RunRoutine ask");
    tui.wait_for(" run routine · ask ");
    tui.wait_for(INPUT_HINT);
}

#[test]
fn TestTUIRoutines_ListEmpty() {
    let h = H::new();
    rt_start(&h, "");

    let tui = h.tui();
    rt_open_list(&tui);
    let s = tui
        .wait_for("No routines. Add them under the top-level routines: section of .sakusen.yml.");
    if !s.lines().iter().any(|l| l == "  esc back") {
        errorf!(h, "want the footer `  esc back`:\n{}", s.text());
    }
    if s.contains(LIST_FOOTER) {
        errorf!(
            h,
            "empty list must not show the navigation footer:\n{}",
            s.text()
        );
    }
}

#[test]
fn TestTUIRoutines_ListColumns() {
    let h = H::new();
    rt_start(
        &h,
        &format!(
            "  - {{name: nightly, workflow: w, cadence: \"{NEVER}\"}}\n  - {{name: frozen, workflow: w, cadence: \"{NEVER}\", paused: true}}\n  - {{name: follow, workflow: w, after: nightly}}\n  - {{name: manual, workflow: w}}\n  - {{name: {LONG_NAME}, workflow: a-long-workflow-name}}\n"
        ),
    );

    let tui = h.tui();
    let s = rt_open_with(&tui, "nightly");
    for header in ["NAME", "CADENCE", "WORKFLOW", "NEXT FIRE", "STATUS"] {
        if !s.contains(header) {
            errorf!(h, "missing column {header}:\n{}", s.text());
        }
    }
    if !s.contains(LIST_FOOTER) {
        errorf!(h, "missing footer:\n{}", s.text());
    }
    if s.lines().iter().filter(|l| l.starts_with("> ")).count() != 1 {
        errorf!(h, "want exactly one selected row:\n{}", s.text());
    }

    let scheduled = Regex::new(r"\b\d{2}-\d{2} \d{2}:\d{2}\b").expect("valid regex");
    let nightly = rt_row(&s, "nightly");
    if !nightly.contains(NEVER) || !nightly.contains("active") || !scheduled.is_match(&nightly) {
        errorf!(h, "scheduled row: {nightly:?}");
    }
    let frozen = rt_row(&s, "frozen");
    if !frozen.contains("paused") {
        errorf!(h, "paused row: {frozen:?}");
    }
    let follow = rt_row(&s, "follow");
    if !follow.contains("after nightly") || !follow.contains("active") {
        errorf!(h, "after-triggered row: {follow:?}");
    }
    let cells: Vec<String> = rt_row(&s, "manual")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if cells != ["manual", "-", "w", "-", "on-demand"] {
        errorf!(h, "on-demand row cells: {cells:?}");
    }
    let long = rt_row(&s, "a-routine-name-beyo");
    if !long.contains("a-routine-name-beyo…") || !long.contains("a-long-workflow…") {
        errorf!(h, "long values must be cut with an ellipsis: {long:?}");
    }
}

#[test]
fn TestTUIRoutines_ListIsNotPolled() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "nightly");
    h.must_sakusen(&["routines", "pause", "nightly"]);
    tui.consistently("list keeps its loaded state", Duration::from_secs(2), |s| {
        rt_row(s, "nightly").contains("active")
    });
    tui.keys(&["Escape"]);
    tui.wait_gone(" Routines ");
    rt_open_list(&tui);
    tui.wait_until("reopened list shows paused", |s| {
        rt_row(s, "nightly").contains("paused")
    });
}

#[test]
fn TestTUIRoutines_ListLoadFailureLeavesLoading() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    h.write_file(&format!("{}/.sakusen.yml", h.project_dir), BROKEN_YAML);
    tui.keys(&["P"]);
    expect_inline_error(&h, &tui, " Routines ");
    tui.keys(&["j"]);
    tui.wait_for(" Routines ");
    tui.wait_for("loading…");
    tui.consistently("loading remains", Duration::from_millis(1500), |s| {
        s.contains("loading…")
    });
}

#[test]
fn TestTUIRoutines_ListNeedsProject() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    tui.keys(&["P"]);
    tui.consistently("routine list stays closed", Duration::from_secs(1), |s| {
        !s.contains(" Routines ")
    });
}

#[test]
fn TestTUIRoutines_ListNavigationStopsAtEnds() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    let s = rt_open_with(&tui, "nightly");
    let first = rt_selected(&s);
    let first = first
        .trim_start_matches("> ")
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    let last = if first == "manual" {
        "nightly"
    } else {
        "manual"
    };

    tui.keys(&["k"]);
    tui.consistently("top stays selected", Duration::from_millis(400), |s| {
        rt_selected(s).starts_with(&format!("> {first}"))
    });
    tui.keys(&["j"]);
    rt_wait_selected(&tui, last);
    tui.keys(&["Down"]);
    tui.consistently("bottom stays selected", Duration::from_millis(400), |s| {
        rt_selected(s).starts_with(&format!("> {last}"))
    });
    tui.keys(&["k"]);
    rt_wait_selected(&tui, &first);
    tui.keys(&["Down"]);
    rt_wait_selected(&tui, last);
    tui.keys(&["Up"]);
    rt_wait_selected(&tui, &first);
}

#[test]
fn TestTUIRoutines_ListEscReturnsToTasks() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    let list = tui.wait_for("No tasks yet");
    if list.contains(" Routines ") {
        errorf!(h, "task list shows routines:\n{}", list.text());
    }
    rt_open_with(&tui, "nightly");
    tui.keys(&["Escape"]);
    tui.wait_gone(" Routines ");
    tui.wait_for("No tasks yet");
}

#[test]
fn TestTUIRoutines_ListEnterOpensRuns() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "manual");
    rt_select(&tui, "manual");
    tui.keys(&["Enter"]);
    tui.wait_for(" Runs: manual ");
}

#[test]
fn TestTUIRoutines_ListQuitKeys() {
    subtests(&[("q", "q"), ("ctrl+c", "C-c")], |&(_, key)| {
        let h = H::new();
        rt_start_pair(&h);

        let tui = h.tui();
        rt_open_with(&tui, "nightly");
        tui.keys(&[key]);
        tui.wait_exited();
    });
}

#[test]
fn TestTUIRoutines_ListSpaceTogglesPause() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "nightly");
    rt_select(&tui, "nightly");
    tui.keys(&["Space"]);
    tui.wait_until("row shows paused", |s| {
        rt_row(s, "nightly").contains("paused")
    });
    let row = rt_list_row(&h, "nightly");
    if !row.contains("paused") {
        errorf!(h, "daemon state after pause: {row:?}");
    }
    tui.keys(&["Space"]);
    tui.wait_until("row shows active", |s| {
        rt_row(s, "nightly").contains("active")
    });
    let row = rt_list_row(&h, "nightly");
    if row.contains("paused") {
        errorf!(h, "daemon state after resume: {row:?}");
    }
}

/// The message itself is checked by `TestTUIRoutines_OnDemandSpaceMessageVisible`.
#[test]
fn TestTUIRoutines_ListSpaceLeavesOnDemandAlone() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "manual");
    rt_select(&tui, "manual");
    tui.keys(&["Space"]);
    tui.consistently("on-demand row unchanged", Duration::from_secs(1), |s| {
        rt_row(s, "manual").contains("on-demand") && !s.contains("Error:")
    });
}

#[test]
fn TestTUIRoutines_ListRunNowFires() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "manual");
    rt_select(&tui, "manual");
    tui.keys(&["r"]);
    rt_wait_runs(&h, "manual", 1);
    tui.wait_for(" Routines ");
    tui.wait_for("manual");
}

#[test]
fn TestTUIRoutines_OnDemandSpaceMessageVisible() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "manual");
    rt_select(&tui, "manual");
    tui.keys(&["Space"]);
    tui.wait_for("routine \"manual\" is on-demand — nothing to pause");
}

#[test]
fn TestTUIRoutines_RunNowMessageVisible() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "manual");
    rt_select(&tui, "manual");
    tui.keys(&["r"]);
    tui.wait_for("ran routine \"manual\"");
}

#[test]
fn TestTUIRoutines_RunsEmpty() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "manual");
    rt_select(&tui, "manual");
    tui.keys(&["Enter"]);
    tui.wait_for(" Runs: manual ");
    let s = tui.wait_for("No runs yet for this routine.");
    if !s.lines().iter().any(|l| l == "  esc back") {
        errorf!(h, "want the footer `  esc back`:\n{}", s.text());
    }
}

// Routine runs always carry a generated title and a step once started, so the
// empty-title fallback and the `-` step are not reachable from the screen.

#[test]
fn TestTUIRoutines_RunsRowsAndKeys() {
    let h = H::new();
    rt_start(&h, &format!("  - {{name: {LONG_NAME}, workflow: w}}\n"));
    h.must_sakusen(&["routines", "run", LONG_NAME]);
    h.must_sakusen(&["routines", "run", LONG_NAME]);
    rt_wait_runs(&h, LONG_NAME, 2);
    for id in rt_run_ids(&h, LONG_NAME) {
        h.wait_status(id, "completed");
    }

    let tui = h.tui();
    rt_open_with(&tui, "a-routine-name-beyo");
    tui.keys(&["Enter"]);
    tui.wait_for(&format!(" Runs: {LONG_NAME} "));
    let s = tui.wait_for(RUNS_FOOTER);
    for header in ["ID", "STATUS", "STEP", "TITLE"] {
        if !s.contains(header) {
            errorf!(h, "missing column {header}:\n{}", s.text());
        }
    }
    let top = rt_selected(&s);
    let cells: Vec<&str> = top.trim_start_matches("> ").split_whitespace().collect();
    if cells.len() < 4
        || !cells[0].starts_with('#')
        || cells[1] != "completed"
        || cells[2] != "work"
    {
        fatalf!(h, "run row: {top:?}");
    }
    let title = cells[3..].join(" ");
    if !title.ends_with('…') || title.chars().count() != 40 {
        errorf!(h, "title must be cut at 40 with an ellipsis: {title:?}");
    }

    tui.keys(&["k"]);
    tui.consistently("top run stays selected", Duration::from_millis(400), |s| {
        rt_selected(s) == top
    });
    tui.keys(&["j"]);
    let second = tui.wait_until("cursor moves down", |s| rt_selected(s) != top);
    let bottom = rt_selected(&second);
    tui.keys(&["Down"]);
    tui.consistently(
        "bottom run stays selected",
        Duration::from_millis(400),
        |s| rt_selected(s) == bottom,
    );
    tui.keys(&["Up"]);
    tui.wait_until("cursor moves up", |s| rt_selected(s) == top);

    tui.keys(&["Enter"]);
    tui.consistently("enter opens nothing", Duration::from_millis(500), |s| {
        s.contains(&format!(" Runs: {LONG_NAME} ")) && s.contains(RUNS_FOOTER)
    });
}

#[test]
fn TestTUIRoutines_RunsEscReloadsList() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_open_with(&tui, "nightly");
    rt_select(&tui, "nightly");
    tui.keys(&["Enter"]);
    tui.wait_for(" Runs: nightly ");
    h.must_sakusen(&["routines", "pause", "nightly"]);
    tui.keys(&["Escape"]);
    tui.wait_for(" Routines ");
    tui.wait_until("reloaded row shows paused", |s| {
        rt_row(s, "nightly").contains("paused")
    });
}

#[test]
fn TestTUIRoutines_RunsQuitKeys() {
    subtests(&[("q", "q"), ("ctrl+c", "C-c")], |&(_, key)| {
        let h = H::new();
        rt_start_pair(&h);

        let tui = h.tui();
        rt_open_with(&tui, "manual");
        rt_select(&tui, "manual");
        tui.keys(&["Enter"]);
        tui.wait_for(" Runs: manual ");
        tui.keys(&[key]);
        tui.wait_exited();
    });
}

#[test]
fn TestTUIRoutines_RunNowNeedingInputOpensPrompt() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_open_with(&tui, "ask");
    tui.keys(&["r"]);
    tui.wait_for(" run routine · ask ");
    tui.wait_for(INPUT_HINT);
    let runs = rt_run_ids(&h, "ask");
    if !runs.is_empty() {
        errorf!(h, "fired before the input was given: {runs:?}");
    }
}

#[test]
fn TestTUIRoutines_PaletteFiresAndSetsStatus() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    rt_see_ran_status(&h, &tui, "manual", || {
        tui_palette(&tui, "RunRoutine manual")
    });
    rt_wait_runs(&h, "manual", 1);
}

#[test]
fn TestTUIRoutines_RoutineAddedAfterStartShowsUnknown() {
    let h = H::new();
    rt_start(&h, "");

    // The TUI holds the config it started with, while the list comes from the daemon.
    let tui = h.tui();
    h.write_file(
        &format!("{}/.sakusen.yml", h.project_dir),
        &rt_yaml(&h, "  - {name: late, workflow: w}\n"),
    );
    rt_open_with(&tui, "late");
    tui.keys(&["r"]);
    tui.wait_for("unknown routine: late");
}

#[test]
fn TestTUIRoutines_FireFailureShowsError() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    h.write_file(&format!("{}/.sakusen.yml", h.project_dir), BROKEN_YAML);
    tui_palette(&tui, "RunRoutine manual");
    expect_inline_error(&h, &tui, "q quit");
}

/// Waits for an error on the last non-blank row with `screen` still shown.
fn expect_inline_error(h: &H, tui: &Tui<'_>, screen: &str) {
    let s = tui.wait_for("Error:");
    let rows = s.lines();
    let last = rows.iter().rposition(|l| !l.trim().is_empty());
    if last.is_none_or(|i| !rows[i].trim_start().starts_with("Error:")) {
        errorf!(h, "the error is not the last row:\n{}", s.text());
    }
    if !s.contains(screen) {
        errorf!(h, "the error replaced {screen:?}:\n{}", s.text());
    }
}

#[test]
fn TestTUIRoutines_InputFormHasOnlyInput() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_open_ask(&tui);
    tui.keys(&["Tab"]);
    tui.keys(&["BTab"]);
    tui.keys(&["M-w"]);
    tui.consistently("form stays input-only", Duration::from_millis(500), |s| {
        s.contains(" run routine · ask ")
            && s.contains(INPUT_HINT)
            && !s.contains("Title")
            && !s.contains("Workflow")
            && !s.contains("› new task")
    });
}

#[test]
fn TestTUIRoutines_InputFormCtrlHEditsText() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_open_ask(&tui);
    tui.text("abcd");
    tui.wait_for("abcd");
    tui.keys(&["C-h"]);
    tui.wait_gone("abcd");
    let s = tui.wait_for("abc");
    if !s.contains(INPUT_HINT) {
        errorf!(h, "ctrl+h must not leave the form:\n{}", s.text());
    }
}

#[test]
fn TestTUIRoutines_InputFormCtrlJAddsLine() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_open_ask(&tui);
    tui.text("first-line");
    tui.wait_for("first-line");
    tui.keys(&["C-j"]);
    tui.text("second-line");
    let s = tui.wait_for("second-line");
    let row = |needle: &str| s.lines().iter().position(|l| l.contains(needle));
    if row("first-line").is_none() || row("first-line") == row("second-line") {
        errorf!(h, "want two rows:\n{}", s.text());
    }
}

#[test]
fn TestTUIRoutines_InputFormRejectsEmpty() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_open_ask(&tui);
    tui.keys(&["Enter"]);
    let s = tui.wait_for("input required");
    if !s.contains(" run routine · ask ") {
        errorf!(h, "form must stay open:\n{}", s.text());
    }
    let runs = rt_run_ids(&h, "ask");
    if !runs.is_empty() {
        errorf!(h, "empty input ran the routine: {runs:?}");
    }
}

#[test]
fn TestTUIRoutines_InputFormRunsWithTrimmedInput() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_see_ran_status(&h, &tui, "ask", || {
        rt_open_ask(&tui);
        tui.text("  spaced input  ");
        tui.wait_for("spaced input");
        tui.keys(&["Enter"]);
        tui.wait_gone(INPUT_HINT);
    });
    rt_wait_runs(&h, "ask", 1);
    let ids = rt_run_ids(&h, "ask");
    let input = h.task(ids[0])["input"].clone();
    if input != "spaced input" {
        errorf!(h, "task input {input:?}, want the trimmed text");
    }
    tui.wait_gone(" run routine · ask ");
}

#[test]
fn TestTUIRoutines_InputFormEscCancels() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_open_ask(&tui);
    tui.text("abandoned");
    tui.wait_for("abandoned");
    tui.keys(&["Escape"]);
    tui.wait_gone(" run routine · ask ");
    tui.wait_for("No tasks yet");
    let runs = rt_run_ids(&h, "ask");
    if !runs.is_empty() {
        errorf!(h, "esc ran the routine: {runs:?}");
    }
}

#[test]
fn TestTUIRoutines_InputFormCtrlGUsesEditor() {
    let h = H::new();
    rt_start_ask(&h);
    let editor = h.fake_editor("printf 'from the editor' > \"$1\"\n");

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    rt_open_ask(&tui);
    tui.keys(&["C-g"]);
    let s = tui.wait_for("from the editor");
    if !s.contains(" run routine · ask ") {
        errorf!(h, "editor must return to the form:\n{}", s.text());
    }
}

// "no config loaded" is unreachable: the CLI refuses to start the TUI when the
// config fails to load, so a running TUI always holds one.

#[test]
fn TestTUIRoutines_PalettePickerFiltersAndRuns() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    tui_palette(&tui, "RunRoutine");
    tui.wait_for("Run Routine");
    tui.keys(&["Down"]);
    let s = tui.wait_for("Run by hand");
    if !s.contains("nightly") || !s.contains("manual") {
        errorf!(h, "picker must list every routine:\n{}", s.text());
    }
    tui_type(&tui, "manu");
    tui.wait_gone("nightly");
    tui.keys(&["Enter"]);
    rt_wait_runs(&h, "manual", 1);
}

#[test]
fn TestTUIRoutines_PaletteNoRoutines() {
    let h = H::new();
    rt_start(&h, "");

    let tui = h.tui();
    tui_palette(&tui, "RunRoutine");
    tui.wait_for("no routines configured");
}

#[test]
fn TestTUIRoutines_PaletteUnknownName() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui();
    tui_palette(&tui, "RunRoutine nosuch");
    tui.wait_for("unknown routine: nosuch");
}

#[test]
fn TestTUIRoutines_PaletteNeedsProject() {
    let h = H::new();
    rt_start_pair(&h);

    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    tui_palette(&tui, "RunRoutine manual");
    tui.wait_for("not connected to daemon");
}

#[test]
fn TestTUIRoutines_PaletteOpensInputMode() {
    let h = H::new();
    rt_start_ask(&h);

    let tui = h.tui();
    rt_open_ask(&tui);
    let runs = rt_run_ids(&h, "ask");
    if !runs.is_empty() {
        errorf!(h, "fired before the input was given: {runs:?}");
    }
}
