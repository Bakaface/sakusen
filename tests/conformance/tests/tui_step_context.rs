#![allow(non_snake_case)]
//! Unreachable from a black-box TUI, so not asserted: temp-file creation and
//! write failures, an absent daemon client, a task without steps, and the
//! `· Step has not started yet.` body, since pending rows cannot be opened.
//! A `/` in a step name cannot be seeded either: such a step never runs.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use conformance::prelude::*;

mod tui_support;
use tui_support::*;

const SETTLE: Duration = Duration::from_millis(800);
const PICKER_HINT: &str = "j/k navigate · enter view · e edit · esc cancel";
const EMPTY_PICKER_HINT: &str = "1-9 quick select";
const HELP_CLOSE: &str = "Press ctrl+h or esc to close";
const RUNNING_BODY: &str = "⟳ Step in progress — context will be captured when it completes.";
const HOLD_GATE: &str = "step-context-release";
const BUSY_STARTED: &str = "step-context-busy";

/// One workflow per step shape the picker and viewer distinguish.
fn sc_start(h: &H) {
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: "{stub}"
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
workflows:
  - name: one
    steps:
      - name: my step
        prompt: "Only"
  - name: two
    steps:
      - name: first
        prompt: "First"
      - name: second
        prompt: "Second"
  - name: viewer
    steps:
      - name: prelude
        prompt: "Prelude"
      - name: my step
        prompt: "Viewed"
  - name: long
    steps:
      - name: prelude
        prompt: "Prelude"
      - name: scroll
        prompt: "Scroll"
  - name: wide
    steps:
      - name: prelude
        prompt: "Prelude"
      - name: wrap
        prompt: "Wrap"
  - name: holding
    steps:
      - name: busy
        prompt: "Busy"
  - name: mixed
    steps:
      - name: done
        prompt: "Done"
      - name: busy
        prompt: "Busy"
      - name: later
        prompt: "Later"
  - name: branching
    steps:
      - name: group
        parallel:
          branches:
            - {{name: good, prompt: "Good"}}
            - {{name: bad, prompt: "Bad"}}
"#
    ));
    h.respond("prelude", "prelude body\n");
    h.respond("my step", "only body\n");
    h.respond("first", "first body\n");
    h.respond("second", "second body\n");
    h.respond("done", "done body\n");
    h.respond("good", "good body\n");
    h.respond("scroll", &numbered_lines());
    h.respond("wrap", &"word ".repeat(100));
    h.hook(
        "busy",
        &format!(
            "touch \"$HOME/{BUSY_STARTED}\"\ni=0\nwhile [ ! -e \"$HOME/{HOLD_GATE}\" ] && [ \"$i\" -lt 1200 ]; do\n  sleep 0.05\n  i=$((i+1))\ndone\n"
        ),
    );
    h.hook("bad", "exit 1");
    h.start_daemon();
}

fn numbered_lines() -> String {
    (1..=100).map(|n| format!("line-{n:03}\n")).collect()
}

fn create(h: &H, title: &str, workflow: &str, status: &str) -> i64 {
    let id = tui_create(h, title, workflow, &[]);
    h.wait_status(id, status);
    id
}

fn release_hold(h: &H) {
    h.write_file(&format!("{}/{HOLD_GATE}", h.home), "");
}

fn open_info(tui: &Tui<'_>, title: &str) {
    tui.wait_for(title);
    tui.keys(&["Enter"]);
    tui.wait_for("Workflow Progress");
}

/// Seeds `mixed` with its first step done and its second held running.
fn create_mixed(h: &H, title: &str) {
    create(h, title, "mixed", "running");
    let started = format!("{}/{BUSY_STARTED}", h.home);
    h.eventually(TUI_WAIT, "busy step started", || {
        Path::new(&started).exists()
    });
}

/// Opens the viewer on the second step through the picker rather than the
/// single-step shortcut.
fn open_viewer(tui: &Tui<'_>, title: &str, step: &str) {
    open_info(tui, title);
    tui.keys(&["o", "a"]);
    tui.wait_for(PICKER_HINT);
    tui.keys(&["2"]);
    tui.wait_for(&format!("Step Context: {step}"));
}

/// Reports what the editor received and replaces the file with `new`.
fn recording_editor(h: &H, new: &str) -> String {
    let root = &h.root;
    h.fake_editor(&format!(
        "echo \"$1\" >> \"{root}/editor-paths\"\ncp \"$1\" \"{root}/editor-before\"\nprintf '%s' '{new}' > \"$1\"\n"
    ))
}

fn editor_paths(h: &H) -> Vec<String> {
    fs::read_to_string(format!("{}/editor-paths", h.root))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn editor_before(h: &H) -> String {
    fs::read_to_string(format!("{}/editor-before", h.root)).unwrap_or_default()
}

fn expect_temp_removed(h: &H, wanted_prefix: &str) {
    let paths = editor_paths(h);
    let Some(path) = paths.last() else {
        fatalf!(h, "editor never ran");
    };
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.starts_with(wanted_prefix) || !name.ends_with(".md") {
        errorf!(h, "temp file {name:?}, want {wanted_prefix}*.md");
    }
    if Path::new(path).exists() {
        errorf!(h, "temp file {path} was not removed");
    }
}

fn expect_in_order(h: &H, text: &str, parts: &[&str]) {
    let mut from = 0;
    for part in parts {
        match text[from..].find(part) {
            Some(at) => from += at + part.len(),
            None => errorf!(h, "{part:?} missing or out of order in:\n{text}"),
        }
    }
}

/// A viewport row without its border.
fn body_row(line: &str) -> &str {
    line.trim_matches(|c: char| c == '│' || c == ' ')
}

/// The number of the first `line-NNN` row on screen, 0 when none shows.
fn top_line(screen: &Screen) -> usize {
    screen
        .lines()
        .iter()
        .find_map(|l| body_row(l).strip_prefix("line-")?.parse().ok())
        .unwrap_or(0)
}

fn wait_top(tui: &Tui<'_>, what: &str, want: usize) {
    tui.wait_until(&format!("{what}: top line {want}"), |s| top_line(s) == want);
}

#[test]
fn TestTUIStepContext_FieldEditsSaveTrimmedAndReport() {
    let h = H::new();
    sc_start(&h);
    let id = create(&h, "seed-title", "one", "completed");
    h.must_sakusen(&["edit", &id.to_string(), "--context", "seed-context"]);
    let root = &h.root;
    let editor = h.fake_editor(&format!(
        "field=$(basename \"$1\" | cut -d- -f2)\necho \"$1\" >> \"{root}/editor-paths\"\ncp \"$1\" \"{root}/editor-before\"\nprintf '\\n  edited-%s  \\n\\n' \"$field\" > \"$1\"\n"
    ));
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_info(&tui, "seed-title");

    for (chord, field, before, message, prefix) in [
        (
            "d",
            "input",
            "seeded input",
            "Input updated",
            "sakusen-input-",
        ),
        (
            "c",
            "context",
            "seed-context",
            "Context updated",
            "sakusen-context-",
        ),
        (
            "t",
            "title",
            "seed-title",
            "Title updated",
            "sakusen-title-",
        ),
    ] {
        tui.keys(&["e", chord]);
        tui.wait_for(message);
        expect_temp_removed(&h, prefix);
        if editor_before(&h) != before {
            errorf!(h, "{field} editor got {:?}", editor_before(&h));
        }
        let got = h.task(id)[field].as_str().unwrap_or("").to_string();
        if got != format!("edited-{field}") {
            errorf!(h, "{field} = {got:?}");
        }
        tui.wait_gone(message);
    }
    tui.wait_for("edited-input");
}

#[test]
fn TestTUIStepContext_FieldEditorTakesOverTerminal() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "one", "completed");
    let gate = format!("{}/editor-gate", h.root);
    let editor = h.fake_editor(&format!(
        "echo FAKE-EDITOR-OPEN\nuntil [ -e \"{gate}\" ]; do sleep 0.05; done\n"
    ));
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_info(&tui, "seed-title");

    tui.keys(&["e", "t"]);
    let screen = tui.wait_for("FAKE-EDITOR-OPEN");
    if screen.contains("Workflow Progress") {
        errorf!(h, "TUI still drawn under the editor:\n{}", screen.text());
    }
    h.write_file(&gate, "");
    tui.wait_for("Workflow Progress");
}

#[test]
fn TestTUIStepContext_FieldEditFallsBackToVi() {
    let h = H::new();
    sc_start(&h);
    let id = create(&h, "seed-title", "one", "completed");
    let vi = format!("{}/vi", h.bin_dir);
    h.write_file(&vi, "#!/bin/bash\nprintf 'from-vi' > \"$1\"\n");
    if let Err(e) = fs::set_permissions(&vi, fs::Permissions::from_mode(0o755)) {
        fatalf!(h, "chmod {vi}: {e}");
    }
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", ""));
    open_info(&tui, "seed-title");

    tui.keys(&["e", "d"]);
    tui.wait_for("Input updated");
    if h.task(id)["input"] != "from-vi" {
        errorf!(h, "input = {}", h.task(id)["input"]);
    }
}

#[test]
fn TestTUIStepContext_EmptyFieldEditCancelsSilently() {
    let h = H::new();
    sc_start(&h);
    let id = create(&h, "seed-title", "one", "completed");
    let editor = recording_editor(&h, "   \n");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_info(&tui, "seed-title");

    tui.keys(&["e", "d"]);
    h.eventually(TUI_WAIT, "editor ran", || !editor_paths(&h).is_empty());
    tui.wait_for("Workflow Progress");
    tui.consistently("no update message", SETTLE, |s| !s.contains("updated"));
    expect_temp_removed(&h, "sakusen-input-");
    if h.task(id)["input"] != "seeded input" {
        errorf!(h, "input = {}", h.task(id)["input"]);
    }
}

#[test]
fn TestTUIStepContext_FieldEditorFailureShowsError() {
    let h = H::new();
    sc_start(&h);
    let id = create(&h, "seed-title", "one", "completed");
    let root = &h.root;
    let editor = h.fake_editor(&format!(
        "echo \"$1\" >> \"{root}/editor-paths\"\nprintf 'unsaved' > \"$1\"\nexit 3\n"
    ));
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_info(&tui, "seed-title");

    tui.keys(&["e", "d"]);
    tui.wait_for("editor exited with error: exit status 3");
    expect_temp_removed(&h, "sakusen-input-");
    if h.task(id)["input"] != "seeded input" {
        errorf!(h, "input = {}", h.task(id)["input"]);
    }
}

// No task being shown cannot be reached: task info needs a selected task.
#[test]
fn TestTUIStepContext_CopiesInputAndContext() {
    let h = H::new();
    sc_start(&h);
    let id = create(&h, "seed-title", "one", "completed");
    h.must_sakusen(&["edit", &id.to_string(), "--context", "seed-context"]);
    let tui = h.tui();
    open_info(&tui, "seed-title");
    tui.wait_for("seed-context");

    tui.keys(&["y", "d"]);
    tui.wait_for("Copied input to clipboard");
    if h.clipboard() != "seeded input" {
        errorf!(h, "clipboard after yd = {:?}", h.clipboard());
    }
    tui.wait_gone("Copied input to clipboard");

    tui.keys(&["y", "c"]);
    tui.wait_for("Copied context to clipboard");
    if h.clipboard() != "seed-context" {
        errorf!(h, "clipboard after yc = {:?}", h.clipboard());
    }
}

#[test]
fn TestTUIStepContext_CopyOfEmptyValueDoesNothing() {
    let h = H::new();
    sc_start(&h);
    // A finished task gets a context from its run, so stay ahead of the run.
    h.must_sakusen(&[
        "create",
        "--title",
        "seed-title",
        "--workflow",
        "one",
        "--not-before",
        "2099-01-01T00:00:00Z",
        "seeded input",
    ]);
    h.wait_status(1, "pending");
    let tui = h.tui();
    open_info(&tui, "seed-title");

    tui.keys(&["y", "c"]);
    tui.consistently("no copy message", SETTLE, |s| !s.contains("Copied"));
    if !h.clipboard().is_empty() {
        errorf!(h, "clipboard = {:?}", h.clipboard());
    }
}

#[test]
fn TestTUIStepContext_CopyFailureShowsError() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "one", "completed");
    let tui = h.tui_with(TuiOpts::default().env("PATH", format!("{}/no-such-dir", h.root)));
    open_info(&tui, "seed-title");

    tui.keys(&["y", "d"]);
    tui.wait_for("clipboard: ");
    if !h.clipboard().is_empty() {
        errorf!(h, "clipboard = {:?}", h.clipboard());
    }
}

#[test]
fn TestTUIStepContext_SingleStepViewOpensWithoutPicker() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "one", "completed");
    let tui = h.tui();
    open_info(&tui, "seed-title");

    tui.keys(&["o", "a"]);
    let screen = tui.wait_until("step opened", |s| {
        s.contains("only body") || s.contains(EMPTY_PICKER_HINT)
    });
    if screen.contains(EMPTY_PICKER_HINT) || !screen.contains("Step Context: my step") {
        errorf!(h, "want the step context screen:\n{}", screen.text());
    }
}

#[test]
fn TestTUIStepContext_SingleStepEditLeavesNoPicker() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "one", "completed");
    let editor = recording_editor(&h, "edited body");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_info(&tui, "seed-title");

    tui.keys(&["e", "a"]);
    h.eventually(TUI_WAIT, "context saved", || {
        h.step_context(1, "my step") == "edited body"
    });
    let screen = tui.wait_until("editor returned", |s| {
        s.contains("Workflow Progress") || s.contains(EMPTY_PICKER_HINT)
    });
    if screen.contains(EMPTY_PICKER_HINT) {
        errorf!(h, "empty picker left open:\n{}", screen.text());
    }
}

#[test]
fn TestTUIStepContext_PickerListsRowsAndSkipsPending() {
    let h = H::new();
    sc_start(&h);
    create_mixed(&h, "seed-title");
    let tui = h.tui();
    open_info(&tui, "seed-title");

    tui.keys(&["o", "a"]);
    let screen = tui.wait_for(PICKER_HINT);
    for want in [
        "Step Context",
        "✓ done",
        "⟳ busy (running)",
        "· later (pending)",
    ] {
        if !screen.contains(want) {
            errorf!(h, "picker lacks {want:?}:\n{}", screen.text());
        }
    }
    tui.wait_for_re(r"completed (just now|\dm ago) · \d+ B");

    tui.keys(&["j"]);
    tui.wait_for("in progress");
    tui.keys(&["j"]);
    tui.consistently("cursor stays off the pending row", SETTLE, |s| {
        s.contains("in progress")
    });

    tui.keys(&["Enter"]);
    tui.wait_for(RUNNING_BODY);
    tui.wait_for("Step Context: busy");
    release_hold(&h);
}

#[test]
fn TestTUIStepContext_PickerWithNothingOpenableStaysPut() {
    let h = H::new();
    sc_start(&h);
    let out = h.must_sakusen(&[
        "create",
        "--title",
        "seed-title",
        "--workflow",
        "two",
        "--not-before",
        "2099-01-01T00:00:00Z",
        "seeded input",
    ]);
    if !out.contains('#') {
        fatalf!(h, "create output: {out:?}");
    }
    h.wait_status(1, "pending");
    let tui = h.tui();
    open_info(&tui, "seed-title");

    tui.keys(&["o", "a"]);
    tui.wait_for("· first (pending)");
    tui.keys(&["Enter"]);
    tui.consistently("enter ignored on a pending row", SETTLE, |s| {
        s.contains("· first (pending)")
    });
    tui.keys(&["Escape"]);
    tui.wait_gone("· first (pending)");
    tui.wait_for("Workflow Progress");
}

#[test]
fn TestTUIStepContext_PickerKeepsChordActionAndKeys() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "two", "completed");
    let editor = recording_editor(&h, "picker edit");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_info(&tui, "seed-title");

    tui.keys(&["e", "a"]);
    tui.wait_for(PICKER_HINT);
    tui.keys(&["Enter"]);
    h.eventually(TUI_WAIT, "enter edited after ea", || {
        h.step_context(1, "first") == "picker edit"
    });
    tui.wait_gone(PICKER_HINT);
    tui.wait_for("Workflow Progress");

    tui.keys(&["o", "a"]);
    tui.wait_for(PICKER_HINT);
    tui.keys(&["j", "e"]);
    h.eventually(TUI_WAIT, "e edited after oa", || {
        h.step_context(1, "second") == "picker edit"
    });
    tui.wait_gone(PICKER_HINT);
    tui.wait_for("Workflow Progress");

    tui.keys(&["e", "a"]);
    tui.wait_for(PICKER_HINT);
    tui.keys(&["v"]);
    tui.wait_for("Step Context: first");
    tui.wait_for("picker edit");
}

#[test]
fn TestTUIStepContext_EditOfNonEditableStepRefused() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "holding", "running");
    let editor = recording_editor(&h, "never");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_info(&tui, "seed-title");

    tui.keys(&["e", "a"]);
    tui.wait_for("⟳ busy (running)");
    tui.keys(&["Enter"]);
    tui.wait_for(r#"step "busy" is not editable yet"#);
    if !editor_paths(&h).is_empty() {
        errorf!(h, "editor opened for a running step");
    }
    release_hold(&h);
}

#[test]
fn TestTUIStepContext_PickerShowsBranchRows() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "branching", "failed");
    let tui = h.tui();
    open_info(&tui, "seed-title");

    tui.keys(&["o", "a"]);
    tui.wait_for(PICKER_HINT);
    let screen = tui.wait_for("(failed)");
    for want in ["└ good", "✗ └ bad (failed)"] {
        if !screen.contains(want) {
            errorf!(h, "picker lacks {want:?}:\n{}", screen.text());
        }
    }
}

#[test]
fn TestTUIStepContext_StepLoadFailureShowsError() {
    let h = H::new();
    sc_start(&h);
    let id = create(&h, "seed-title", "two", "completed");
    let tui = h.tui();
    open_info(&tui, "seed-title");

    // The load fails inside a live daemon: with the daemon down, each one-second
    // list refresh error would replace the load error on screen.
    h.must_sakusen(&["delete", "--yes", &id.to_string()]);
    h.eventually(TUI_WAIT, "task deleted", || {
        h.sakusen(&["tasks", &id.to_string()]).code != 0
    });
    tui.keys(&["o", "a"]);
    tui.wait_for("failed to get task steps: failed to get task:");
}

#[test]
fn TestTUIStepContext_ShowsCapturedBodyAndFooter() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let tui = h.tui();
    open_viewer(&tui, "seed-title", "my step");
    let screen = tui.wait_for("only body");

    expect_in_order(
        &h,
        &screen.text(),
        &[
            "Step Context: my step",
            "only body",
            "gg top",
            "G bottom",
            "j down",
            "k up",
            "ctrl+d half down",
            "ctrl+u half up",
            "e edit context",
            "esc/q back",
            "ctrl+h help",
        ],
    );
}

#[test]
fn TestTUIStepContext_WrapsToWidthMinusFour() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "wide", "completed");
    let tui = h.tui_with(TuiOpts::default().size(60, 30));
    open_viewer(&tui, "seed-title", "wrap");
    let screen = tui.wait_for("word word");

    let rows: Vec<&String> = screen
        .lines()
        .iter()
        .filter(|l| l.contains("word"))
        .collect();
    if rows.len() < 2 {
        errorf!(h, "body did not wrap:\n{}", screen.text());
    }
    for row in rows {
        if body_row(row).chars().count() > 56 {
            errorf!(h, "row wider than width minus four: {row:?}");
        }
    }
}

#[test]
fn TestTUIStepContext_RunningPlaceholderIsSnapshotAndHidesEdit() {
    let h = H::new();
    sc_start(&h);
    create_mixed(&h, "seed-title");
    let tui = h.tui();
    open_viewer(&tui, "seed-title", "busy");
    let screen = tui.wait_for(RUNNING_BODY);
    if screen.contains("e edit context") {
        errorf!(h, "edit hint on a running step:\n{}", screen.text());
    }

    release_hold(&h);
    h.wait_status(1, "completed");
    tui.consistently("body stays a snapshot", SETTLE, |s| {
        s.contains(RUNNING_BODY)
    });
}

#[test]
fn TestTUIStepContext_CompletedWithoutContextPlaceholder() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let editor = recording_editor(&h, "");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    // A stub step always captures something, so an empty save seeds the state.
    open_viewer(&tui, "seed-title", "my step");
    tui.wait_for("only body");
    tui.keys(&["e"]);
    tui.wait_until("empty save applied", |s| {
        s.contains("Step Context: my step") && !s.contains("e edit context")
    });
    tui.keys(&["q"]);
    tui.wait_gone("Step Context:");
    open_info(&tui, "seed-title");

    tui.keys(&["o", "a"]);
    tui.wait_for("✗ my step (empty)");
    tui.keys(&["j"]);
    tui.wait_for("no context captured");
    tui.keys(&["Enter"]);
    tui.wait_for("Step Context: my step");
    let screen = tui.wait_for("(no context captured for this step)");
    if screen.contains("e edit context") {
        errorf!(h, "edit hint without context:\n{}", screen.text());
    }
}

#[test]
fn TestTUIStepContext_FailedBranchPlaceholder() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "branching", "failed");
    let tui = h.tui();
    open_info(&tui, "seed-title");

    tui.keys(&["o", "a"]);
    tui.wait_for("✗ └ bad (failed)");
    tui.wait_for(PICKER_HINT);
    tui.keys(&["G", "Enter"]);
    tui.wait_for("✗ Branch failed — no context was captured. See the task log for the reason.");
    tui.wait_for("Step Context: bad");
}

#[test]
fn TestTUIStepContext_ScrollKeysMoveViewport() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "long", "completed");
    let tui = h.tui_with(TuiOpts::default().size(120, 24));
    open_viewer(&tui, "seed-title", "scroll");
    let screen = tui.wait_for("line-001");
    let visible = screen
        .lines()
        .iter()
        .filter(|l| body_row(l).starts_with("line-"))
        .count();
    let half = visible / 2;

    tui.keys(&["j"]);
    wait_top(&tui, "j", 2);
    tui.keys(&["Down"]);
    wait_top(&tui, "down", 3);
    tui.keys(&["k"]);
    wait_top(&tui, "k", 2);
    tui.keys(&["Up"]);
    wait_top(&tui, "up", 1);

    tui.keys(&["C-d"]);
    wait_top(&tui, "ctrl+d", 1 + half);
    tui.keys(&["NPage"]);
    wait_top(&tui, "pgdown", 1 + 2 * half);
    tui.keys(&["C-u"]);
    wait_top(&tui, "ctrl+u", 1 + half);
    tui.keys(&["PPage"]);
    wait_top(&tui, "pgup", 1);

    tui.keys(&["G"]);
    tui.wait_for("line-100");
    tui.keys(&["g", "g"]);
    wait_top(&tui, "gg", 1);
}

#[test]
fn TestTUIStepContext_PendingGClearedByOtherKeysOnly() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "long", "completed");
    let tui = h.tui_with(TuiOpts::default().size(120, 24));
    open_viewer(&tui, "seed-title", "scroll");
    tui.wait_for("line-001");
    tui.keys(&["j", "j", "j"]);
    wait_top(&tui, "setup", 4);

    tui.keys(&["g", "j", "g"]);
    wait_top(&tui, "j clears the pending g", 5);
    tui.consistently("single g does not jump", SETTLE, |s| top_line(s) == 5);

    tui.keys(&["g"]);
    wait_top(&tui, "second g completes", 1);
    tui.keys(&["j", "j"]);
    wait_top(&tui, "setup", 3);

    tui.keys(&["g", "C-h"]);
    tui.wait_for("Step Context Help");
    tui.keys(&["C-h"]);
    tui.wait_gone("Step Context Help");
    tui.keys(&["g"]);
    wait_top(&tui, "ctrl+h leaves the g pending", 1);
}

#[test]
fn TestTUIStepContext_LeavingGoesToTaskList() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let tui = h.tui();
    for key in ["Escape", "q"] {
        open_viewer(&tui, "seed-title", "my step");
        tui.wait_for("only body");
        tui.keys(&[key]);
        tui.wait_gone("Step Context:");
        let screen = tui.wait_for("seed-title");
        if screen.contains("Workflow Progress") {
            errorf!(h, "{key} landed on task info:\n{}", screen.text());
        }
    }
}

#[test]
fn TestTUIStepContext_CtrlCDoesNothing() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let tui = h.tui();
    open_viewer(&tui, "seed-title", "my step");
    tui.wait_for("only body");

    tui.keys(&["C-c"]);
    tui.consistently("still on step context", SETTLE, |s| s.contains("only body"));
}

#[test]
fn TestTUIStepContext_EditSavesExactlyAndUpdatesViewer() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let editor = recording_editor(&h, "  new text  \n");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_viewer(&tui, "seed-title", "my step");
    tui.wait_for("only body");

    tui.keys(&["e"]);
    h.eventually(TUI_WAIT, "context saved", || {
        h.step_context(1, "my step") == "  new text  \n"
    });
    tui.wait_for("new text");
    tui.wait_gone("only body");
    expect_temp_removed(&h, "sakusen-step-my_step-");
    if !editor_before(&h).contains("only body") {
        errorf!(h, "editor got {:?}", editor_before(&h));
    }
    tui.wait_for("e edit context");
}

#[test]
fn TestTUIStepContext_SaveReportsStatus() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let editor = recording_editor(&h, "new text");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_viewer(&tui, "seed-title", "my step");
    tui.wait_for("only body");

    tui.keys(&["e"]);
    tui.wait_for(r#"step "my step" context saved · already-run steps won't see this"#);
}

#[test]
fn TestTUIStepContext_EmptySaveClearsContext() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let editor = recording_editor(&h, "");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_viewer(&tui, "seed-title", "my step");
    tui.wait_for("only body");

    tui.keys(&["e"]);
    // The editor also blanks the screen, so wait for the viewer to return.
    let screen = tui.wait_until("viewer back with a blank body", |s| {
        s.contains("Step Context: my step")
            && !s.contains("only body")
            && !s.contains("e edit context")
    });
    if screen.contains("(no context captured") {
        errorf!(h, "empty save showed the placeholder:\n{}", screen.text());
    }
    tui.keys(&["e"]);
    tui.wait_for("step context not editable");
    if editor_paths(&h).len() != 1 {
        errorf!(h, "editor reopened: {:?}", editor_paths(&h));
    }
}

#[test]
fn TestTUIStepContext_EditKeyRefusedWhenNotEditable() {
    let h = H::new();
    sc_start(&h);
    create_mixed(&h, "seed-title");
    let editor = recording_editor(&h, "never");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_viewer(&tui, "seed-title", "busy");
    tui.wait_for(RUNNING_BODY);

    tui.keys(&["e"]);
    tui.wait_for("step context not editable");
    if !editor_paths(&h).is_empty() {
        errorf!(h, "editor opened for a running step");
    }
    release_hold(&h);
}

#[test]
fn TestTUIStepContext_EditorFailureKeepsContext() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let root = &h.root;
    let editor = h.fake_editor(&format!(
        "echo \"$1\" >> \"{root}/editor-paths\"\nprintf 'unsaved' > \"$1\"\nexit 4\n"
    ));
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    open_viewer(&tui, "seed-title", "my step");
    tui.wait_for("only body");

    tui.keys(&["e"]);
    tui.wait_for("editor exited with error: exit status 4");
    tui.keys(&["Enter"]);
    tui.wait_for("only body");
    expect_temp_removed(&h, "sakusen-step-my_step-");
    if !h.step_context(1, "my step").contains("only body") {
        errorf!(h, "context = {:?}", h.step_context(1, "my step"));
    }
}

#[test]
fn TestTUIStepContext_HelpOverlayGroupsAndKeys() {
    let h = H::new();
    sc_start(&h);
    create(&h, "seed-title", "viewer", "completed");
    let tui = h.tui();
    open_viewer(&tui, "seed-title", "my step");
    tui.wait_for("only body");

    for close in ["C-h", "Escape", "q"] {
        tui.keys(&["C-h"]);
        let screen = tui.wait_for(HELP_CLOSE);
        expect_in_order(
            &h,
            &screen.text(),
            &[
                "Step Context Help",
                "Navigation",
                "Actions",
                "edit context",
                "General",
                HELP_CLOSE,
            ],
        );

        tui.keys(&["j", "e", "G"]);
        tui.consistently("other keys ignored", SETTLE, |s| s.contains(HELP_CLOSE));

        tui.keys(&[close]);
        tui.wait_gone(HELP_CLOSE);
        tui.wait_for("only body");
        tui.wait_for("Step Context: my step");
    }
}

#[test]
fn TestTUIStepContext_HelpOmitsActionsWhenNotEditable() {
    let h = H::new();
    sc_start(&h);
    create_mixed(&h, "seed-title");
    let tui = h.tui();
    open_viewer(&tui, "seed-title", "busy");
    tui.wait_for(RUNNING_BODY);

    tui.keys(&["C-h"]);
    let screen = tui.wait_for(HELP_CLOSE);
    expect_in_order(
        &h,
        &screen.text(),
        &["Step Context Help", "Navigation", "General"],
    );
    if screen.contains("Actions") || screen.contains("edit context") {
        errorf!(
            h,
            "Actions group on a non-editable step:\n{}",
            screen.text()
        );
    }
    release_hold(&h);
}
