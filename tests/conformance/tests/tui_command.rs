#![allow(non_snake_case)]
//! The TUI drops input that arrives as a multi-character burst, so command text
//! is typed one key at a time and each key waits for its echo.

use conformance::prelude::*;
use regex::Regex;

mod tui_support;
use tui_support::*;

const HELP_ROW: &str = "q quit";
const SETTLE: Duration = Duration::from_millis(300);
const DELETE_PROMPT: &str = r#"Delete #(\d+) "[^"]*"\? +y yes · n no"#;
const CONFIRM_KEYS: &str = "y yes · n no";
/// The start of the branch name, which survives the column's truncation.
const BRANCH: &str = "sakuse";

fn cmd_yaml(h: &H) -> String {
    let stub = &h.stub_path;
    format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: "{stub}"
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
routines:
  - name: morning-a
    workflow: alpha-one
  - name: morning-b
    workflow: alpha-one
  - name: evening
    workflow: alpha-one
workflows:
  - name: alpha-one
    description: "First alpha flow"
    steps:
      - name: one
        prompt: "One"
  - name: alpha-two
    steps:
      - name: two
        prompt: "Two"
  - name: beta
    steps:
      - name: three
        prompt: "Three"
  - name: secret-flow
    hidden: true
    steps:
      - name: four
        prompt: "Four"
  - name: pinned
    input: "fixed input"
    worktree: false
    steps:
      - name: five
        prompt: "Five"
"#
    )
}

fn cmd_start(h: &H) {
    h.write_config(&cmd_yaml(h));
    h.start_daemon();
}

fn line(text: &str) -> String {
    format!(":{text}█")
}

/// Types `more` onto a command line already holding `typed`.
fn cmd_extend(tui: &Tui<'_>, typed: &str, more: &str) {
    let mut text = typed.to_string();
    for c in more.chars() {
        let key = if c == ' ' {
            "Space".to_string()
        } else {
            c.to_string()
        };
        tui.keys(&[&key]);
        text.push(c);
        tui.wait_for(&line(&text));
    }
}

fn cmd_open(tui: &Tui<'_>) {
    tui.keys(&[":"]);
    tui.wait_for(&line(""));
}

fn cmd_type(tui: &Tui<'_>, text: &str) {
    cmd_open(tui);
    cmd_extend(tui, "", text);
}

fn cmd_run(tui: &Tui<'_>, text: &str) {
    cmd_type(tui, text);
    tui.keys(&["Enter"]);
    tui.wait_gone(&line(text));
}

fn dismiss_error(tui: &Tui<'_>) {
    tui.keys(&["Escape"]);
    tui.wait_gone("Error:");
    tui.wait_for(HELP_ROW);
}

fn expect_unknown(tui: &Tui<'_>, text: &str) {
    cmd_run(tui, text);
    tui.wait_for(&format!("Error: unknown command: {text}"));
    dismiss_error(tui);
}

fn expect_cursor(h: &H, tui: &Tui<'_>, want: i64) {
    tui.keys(&["d", "d"]);
    let screen = tui.wait_for_re(DELETE_PROMPT);
    let got: Option<i64> = Regex::new(DELETE_PROMPT)
        .ok()
        .and_then(|re| re.captures(&screen.text())?.get(1)?.as_str().parse().ok());
    tui.keys(&["n"]);
    tui.wait_gone("Delete #");
    if got != Some(want) {
        errorf!(h, "cursor is on {got:?}, want #{want}");
    }
}

#[test]
fn TestTUICommand_ReplacesHelpRowAndBackspaceCloses() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");
    tui.wait_for(HELP_ROW);

    cmd_open(&tui);
    tui.wait_gone(HELP_ROW);
    cmd_extend(&tui, "", "ab");
    tui.keys(&["BSpace"]);
    tui.wait_for(&line("a"));
    tui.keys(&["BSpace"]);
    tui.wait_gone(&line("a"));
    tui.wait_for(HELP_ROW);
    if tui.screen().contains(&line("")) {
        errorf!(h, "emptying by backspace left the command line open");
    }
}

#[test]
fn TestTUICommand_CtrlWDeletesWordAndCloses() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    cmd_type(&tui, "foo bar");
    tui.keys(&["C-w"]);
    tui.wait_for(&line("foo "));
    tui.keys(&["C-w"]);
    tui.wait_gone(&line("foo "));
    tui.wait_for(HELP_ROW);
}

#[test]
fn TestTUICommand_EscClosesWithoutRunning() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    cmd_type(&tui, "q");
    tui.keys(&["Escape"]);
    tui.wait_gone(&line("q"));
    tui.wait_for(HELP_ROW);
    tui.consistently("TUI stays open", SETTLE, |s| s.contains("row"));
}

#[test]
fn TestTUICommand_HistoryRecallsFailedCommandsAndDraft() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    cmd_run(&tui, "bogus");
    tui.wait_for("unknown command: bogus");
    dismiss_error(&tui);
    cmd_run(&tui, "1");

    cmd_type(&tui, "dr");
    tui.keys(&["Up"]);
    tui.wait_for(&line("1"));
    tui.keys(&["C-p"]);
    tui.wait_for(&line("bogus"));
    tui.keys(&["Down"]);
    tui.wait_for(&line("1"));
    tui.keys(&["C-n"]);
    tui.wait_for(&line("dr"));
}

#[test]
fn TestTUICommand_HistorySkipsConsecutiveRepeatsOnly() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    for text in ["11", "11", "22", "11"] {
        cmd_run(&tui, text);
    }
    cmd_open(&tui);
    for want in ["11", "22", "11"] {
        tui.keys(&["Up"]);
        tui.wait_for(&line(want));
    }
    // A kept repeat would make the fourth Up move, and Down land on 11.
    tui.keys(&["Up", "Down"]);
    tui.wait_for(&line("22"));
}

#[test]
fn TestTUICommand_HistoryKeepsLatestFifty() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    for n in 1..=51 {
        cmd_run(&tui, &n.to_string());
    }
    cmd_open(&tui);
    for n in (2..=51).rev() {
        tui.keys(&["Up"]);
        tui.wait_for(&line(&n.to_string()));
    }
    tui.keys(&["Up"]);
    tui.consistently("oldest entry was dropped", SETTLE, |s| {
        s.contains(&line("2")) && !s.contains(&line("1"))
    });
}

#[test]
fn TestTUICommand_TabCompletesCommandNameOnlyWhenExact() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    cmd_type(&tui, "RunT");
    tui.keys(&["Tab"]);
    tui.consistently("partial name stays", SETTLE, |s| s.contains(&line("RunT")));
    cmd_extend(&tui, "RunT", "ask");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunTask "));
    tui.keys(&["Escape"]);
    tui.wait_gone(&line("RunTask "));
    tui.wait_for(HELP_ROW);

    cmd_type(&tui, "RunRoutine");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunRoutine "));
}

#[test]
fn TestTUICommand_TabCompletesWorkflowNames() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);
    let reset = |text: &str| {
        tui.keys(&["Escape"]);
        tui.wait_gone(&line(text));
        tui.wait_for(HELP_ROW);
    };

    cmd_type(&tui, "RunTask b");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunTask beta"));
    reset("RunTask beta");

    cmd_type(&tui, "RunTask BE");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunTask beta"));
    reset("RunTask beta");

    cmd_type(&tui, "RunTask se");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunTask secret-flow"));
    reset("RunTask secret-flow");

    cmd_type(&tui, "RunTask al");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunTask alpha-"));
    tui.keys(&["Tab"]);
    tui.consistently("no longer prefix", SETTLE, |s| {
        s.contains(&line("RunTask alpha-"))
    });
    reset("RunTask alpha-");

    cmd_type(&tui, "RunTask zz");
    tui.keys(&["Tab"]);
    tui.consistently("no match", SETTLE, |s| s.contains(&line("RunTask zz")));
}

#[test]
fn TestTUICommand_TabCompletesRoutineNames() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    cmd_type(&tui, "RunRoutine e");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunRoutine evening"));
    tui.keys(&["Escape"]);
    tui.wait_gone(&line("RunRoutine evening"));
    tui.wait_for(HELP_ROW);

    cmd_type(&tui, "RunRoutine MO");
    tui.keys(&["Tab"]);
    tui.wait_for(&line("RunRoutine morning-"));
}

/// The dispatch order in the entry cannot be seen: no input matches two commands.
#[test]
fn TestTUICommand_UnknownCommandShowsInlineError() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "visible-row");
    let tui = h.tui();
    tui.wait_for("visible-row");

    cmd_run(&tui, "bogus");
    let screen = tui.wait_for("Error: unknown command: bogus");
    if !screen.contains("visible-row") {
        errorf!(h, "the error replaced the list:\n{}", screen.text());
    }

    tui.keys(&[":"]);
    tui.wait_gone("Error:");
    tui.wait_for(&line(""));
}

#[test]
fn TestTUICommand_NamesAreCaseSensitive() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    for text in ["Q", "WQ", "runtask", "SET number", "NOH"] {
        expect_unknown(&tui, text);
    }
}

#[test]
fn TestTUICommand_TrimsTextAndIgnoresEmpty() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    cmd_open(&tui);
    tui.keys(&["Enter"]);
    tui.wait_gone(&line(""));
    tui.wait_for(HELP_ROW);

    cmd_run(&tui, " ");
    tui.consistently("blank text does nothing", SETTLE, |s| {
        s.contains("row") && !s.contains("Error:")
    });

    cmd_run(&tui, " bogus ");
    tui.wait_for("Error: unknown command: bogus");
    dismiss_error(&tui);

    cmd_run(&tui, " q ");
    let screen = tui.wait_exited();
    if !screen.contains("Pane is dead (status 0)") {
        errorf!(h, "surrounding spaces stopped q:\n{}", screen.text());
    }
}

/// Closing the daemon connection cannot be seen apart from the exit.
#[test]
fn TestTUICommand_QuitCommandsCloseTUI() {
    let h = H::new();
    tui_start(&h);
    for name in ["q", "qa", "qall", "wq", "wqa", "x", "xa", "xall"] {
        for text in [name.to_string(), format!("{name}!")] {
            let tui = h.tui();
            tui.wait_for(HELP_ROW);
            cmd_run(&tui, &text);
            let screen = tui.wait_exited();
            if !screen.contains("Pane is dead (status 0)") {
                errorf!(h, ":{text} did not exit cleanly:\n{}", screen.text());
            }
        }
    }
}

#[test]
fn TestTUICommand_GoToLineMovesCursor() {
    let h = H::new();
    tui_start(&h);
    let rows = tui_seed_rows(&h, 3);
    let tui = h.tui();
    tui.wait_for("row-00");

    cmd_run(&tui, "2");
    expect_cursor(&h, &tui, rows[1]);
    cmd_run(&tui, "+3");
    expect_cursor(&h, &tui, rows[2]);
    cmd_run(&tui, "1");
    expect_cursor(&h, &tui, rows[0]);
    cmd_run(&tui, "2");
    cmd_run(&tui, "99");
    expect_cursor(&h, &tui, rows[1]);
    cmd_run(&tui, "4");
    expect_cursor(&h, &tui, rows[1]);
}

#[test]
fn TestTUICommand_GoToLineRejectsNonPositiveAndHuge() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    for text in ["0", "-1", "99999999999999999999"] {
        expect_unknown(&tui, text);
    }
}

#[test]
fn TestTUICommand_RunTaskPickerFiltersAllWorkflows() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    cmd_run(&tui, "RunTask");
    let screen = tui.wait_for("Run Task");
    for want in ["alpha-one", "beta", "secret-flow", "First alpha flow"] {
        if !screen.contains(want) {
            errorf!(h, "picker lacks {want:?}:\n{}", screen.text());
        }
    }

    tui.keys(&["b"]);
    tui.wait_gone("alpha-one");
    tui.wait_for("beta");
    tui.keys(&["Enter"]);
    tui.wait_gone("Run Task");
    tui.wait_for("› new task");
    tui.wait_for("workflow ▸ beta");
}

#[test]
fn TestTUICommand_RunTaskNamedOpensComposerOnIt() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    cmd_run(&tui, "RunTask secret-flow");
    tui.wait_for("› new task");
    tui.wait_for("workflow ▸ secret-flow");
}

#[test]
fn TestTUICommand_RunTaskUnknownWorkflowFails() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    cmd_run(&tui, "RunTask nope");
    tui.wait_for("Error: unknown workflow: nope");
}

#[test]
fn TestTUICommand_RunTaskPinnedCreatesAtOnce() {
    let h = H::new();
    cmd_start(&h);
    let tui = h.tui();
    tui.wait_for(HELP_ROW);

    cmd_run(&tui, "RunTask pinned");
    h.wait_status(1, "completed");
    let screen = tui.wait_for("fixed input");
    if screen.contains("› new task") {
        errorf!(h, "a pinned workflow opened the form:\n{}", screen.text());
    }
}

#[test]
fn TestTUICommand_RunTaskWithoutDaemonFails() {
    let h = H::new();
    h.write_config(&cmd_yaml(&h));
    let tui = h.tui();

    cmd_run(&tui, "RunTask");
    tui.wait_for("Error: not connected to daemon");
}

#[test]
fn TestTUICommand_VerbStopStopsTask() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    cmd_run(&tui, &format!("stop {id}"));
    tui.consistently("no error", SETTLE, |s| !s.contains("Error:"));
    h.wait_status(id, "failed");
    tui_release_hold(&h);
}

#[test]
fn TestTUICommand_VerbDeleteRemovesRow() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "doomed-row");
    let tui = h.tui();
    tui.wait_for("doomed-row");

    cmd_run(&tui, &format!("delete {id}"));
    tui.consistently("no error", SETTLE, |s| !s.contains("Error:"));
    tui.wait_gone("doomed-row");
}

#[test]
fn TestTUICommand_VerbEditUpdatesRowAndShowsMessage() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "before-edit");
    let tui = h.tui();
    tui.wait_for("before-edit");

    cmd_run(&tui, &format!("edit {id} title=after-edit"));
    tui.consistently("no error", SETTLE, |s| !s.contains("Error:"));
    tui.wait_for("after-edit");
    tui.wait_for(&format!("Task #{id} updated"));
}

#[test]
fn TestTUICommand_VerbArgumentErrors() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    cmd_run(&tui, "stop");
    tui.wait_for("Error: expected a task id");
    dismiss_error(&tui);
    cmd_run(&tui, "stop abc");
    tui.wait_for(r#"Error: invalid task id "abc""#);
}

#[test]
fn TestTUICommand_VerbWithoutDaemonFails() {
    let h = H::new();
    h.write_config(&cmd_yaml(&h));
    let tui = h.tui();

    cmd_run(&tui, "stop 1");
    tui.wait_for("Error: not connected to daemon");
}

#[test]
fn TestTUICommand_SetNumberControlsLineNumbers() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "older-row");
    tui_pending(&h, "top-row");
    let tui = h.tui();
    tui.wait_for("top-row");

    let numbered = |s: &Screen| row_line(s, "top-row").trim_start().starts_with("1 ");
    tui.consistently("numbers hidden by default", SETTLE, |s| !numbered(s));
    cmd_run(&tui, "set number");
    tui.wait_until("numbers shown", numbered);
    cmd_run(&tui, "set nonumber");
    tui.wait_until("numbers hidden", |s| !numbered(s));
    cmd_run(&tui, "set number!");
    tui.wait_until("numbers toggled on", numbered);
}

#[test]
fn TestTUICommand_SetFinishedFiltersList() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "open-row");
    tui_completed(&h, "done-row");
    let tui = h.tui();
    tui.wait_for("done-row");

    cmd_run(&tui, "set nofinished");
    tui.wait_gone("done-row");
    tui.wait_for("open-row");
    cmd_run(&tui, "set finished");
    tui.wait_for("done-row");
    cmd_run(&tui, "set finished!");
    tui.wait_gone("done-row");
}

#[test]
fn TestTUICommand_SetBranchAndTargetShowColumns() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "branched-row");
    let tui = h.tui();
    tui.wait_for("branched-row");

    tui.consistently("no target by default", SETTLE, |s| {
        !row_line(s, "branched-row").contains("main")
    });
    cmd_run(&tui, "set target");
    tui.wait_until("target column", |s| row_line(s, "branched-row").contains("main"));
    cmd_run(&tui, "set notarget");
    tui.wait_until("no target column", |s| {
        !row_line(s, "branched-row").contains("main")
    });

    cmd_run(&tui, "set branch");
    tui.wait_until("branch column", |s| row_line(s, "branched-row").contains(BRANCH));
    cmd_run(&tui, "set nobranch");
    tui.wait_until("no branch column", |s| {
        !row_line(s, "branched-row").contains(BRANCH)
    });
    tui_release_hold(&h);
}

#[test]
fn TestTUICommand_SetBranchviewTurnsOnBranchOnly() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "branched-row");
    let tui = h.tui();
    tui.wait_for("branched-row");

    cmd_run(&tui, "set branchview");
    tui.wait_until("branch column on", |s| {
        row_line(s, "branched-row").contains(BRANCH)
    });
    cmd_run(&tui, "set nobranchview");
    tui.consistently("branch column stays", SETTLE, |s| {
        row_line(s, "branched-row").contains(BRANCH)
    });
    tui_release_hold(&h);
}

#[test]
fn TestTUICommand_SetInvalidFormsFail() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    expect_unknown(&tui, "set");
    for arg in ["bogus", "number=3", "invbogus"] {
        cmd_run(&tui, &format!("set {arg}"));
        tui.wait_for(&format!("Error: unknown option: {arg}"));
        dismiss_error(&tui);
    }
}

#[test]
fn TestTUICommand_SetAnimationToggles() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");
    let spinning = |s: &Screen| {
        let r = row_line(s, "row");
        r.contains("held") && spinner_frame(r).is_some()
    };
    let still = |s: &Screen| row_line(s, "row").contains("● held") && spinner_frame(row_line(s, "row")).is_none();

    tui.wait_until("running row spins", spinning);
    cmd_run(&tui, "set noanimation");
    tui.wait_until("static glyph", still);
    tui.consistently("stays static without an error", SETTLE, |s| {
        still(s) && !s.contains("Error:")
    });
    cmd_run(&tui, "set animation!");
    tui.wait_until("toggled back on", spinning);
    cmd_run(&tui, "set animation!");
    tui.wait_until("toggled off", still);
    cmd_run(&tui, "set animation");
    tui.wait_until("turned on", spinning);
    tui_release_hold(&h);
}

#[test]
fn TestTUICommand_SetActivityToggles() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");
    let header = |s: &Screen| s.lines().iter().find(|l| l.contains("Status")).cloned();
    let shown = |s: &Screen| header(s).is_some_and(|l| l.contains("Activity"));
    let hidden = |s: &Screen| header(s).is_some_and(|l| !l.contains("Activity"));

    tui.wait_until("Activity column shown", shown);
    cmd_run(&tui, "set noactivity");
    tui.wait_until("Activity column hidden", hidden);
    tui.consistently("stays hidden without an error", SETTLE, |s| {
        hidden(s) && !s.contains("Error:")
    });
    cmd_run(&tui, "set activity!");
    tui.wait_until("toggled back on", shown);
    cmd_run(&tui, "set activity!");
    tui.wait_until("toggled off", hidden);
    cmd_run(&tui, "set activity");
    tui.wait_until("turned on", shown);
    tui_release_hold(&h);
}

/// `n` steps through matches while a search is active and opens the form once `:noh` ends it.
#[test]
fn TestTUICommand_NohClearsSearchMatches() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 2);
    let tui = h.tui();
    tui.wait_for("row-00");

    for noh in ["noh", "nohlsearch"] {
        tui.keys(&["/"]);
        tui.wait_for("/█");
        tui.keys(&["r"]);
        tui.wait_for("/r");
        tui.keys(&["Enter"]);
        tui.wait_for("n next match");
        tui.keys(&["n"]);
        tui.consistently("n navigates matches", SETTLE, |s| !s.contains("› new task"));

        // `:` already ends the active search, so `:noh` leaves nothing to clear.
        cmd_run(&tui, noh);
        tui.wait_for(HELP_ROW);
        tui.keys(&["n"]);
        tui.wait_for("› new task");
        tui.keys(&["Escape"]);
        tui.wait_gone("› new task");
        tui.wait_for(HELP_ROW);
    }
}

#[test]
fn TestTUICommand_ConfirmYesStopsTask() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    tui.keys(&["s"]);
    tui.wait_for(&format!("Stop #{id} \"row\"? {CONFIRM_KEYS}"));
    tui.keys(&["y"]);
    tui.wait_gone(CONFIRM_KEYS);
    h.wait_status(id, "failed");
    tui_release_hold(&h);
}

#[test]
fn TestTUICommand_ConfirmNoAndEscCancel() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    for key in ["n", "Escape"] {
        tui.keys(&["s"]);
        tui.wait_for(&format!("Stop #{id} \"row\"? {CONFIRM_KEYS}"));
        tui.keys(&[key]);
        tui.wait_gone(CONFIRM_KEYS);
        tui.wait_for(HELP_ROW);
    }
    h.wait_status(id, "running");
    tui_release_hold(&h);
}

#[test]
fn TestTUICommand_ConfirmIgnoresOtherKeys() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "row");
    let tui = h.tui();
    tui.wait_for("row");

    tui.keys(&["s"]);
    tui.wait_for(CONFIRM_KEYS);
    tui.keys(&["Y", "N", "j", "q"]);
    tui.consistently("prompt stays", SETTLE, |s| s.contains(CONFIRM_KEYS));
    h.wait_status(id, "running");
    tui.keys(&["n"]);
    tui.wait_gone(CONFIRM_KEYS);
    tui_release_hold(&h);
}

#[test]
fn TestTUICommand_ConfirmTakesKeysOnLogsAndInfo() {
    subtests(&[("logs", "l"), ("info", "Enter")], |&(_, open)| {
        let h = H::new();
        tui_start(&h);
        let id = tui_running(&h, "row");
        let tui = h.tui();
        tui.wait_for("row");

        tui.keys(&[open]);
        tui.wait_gone(HELP_ROW);
        tui.keys(&["C-c"]);
        tui.wait_for(&format!("Stop #{id} \"row\"? {CONFIRM_KEYS}"));
        tui.keys(&["q", "Y"]);
        tui.consistently("prompt keeps the keys", SETTLE, |s| s.contains(CONFIRM_KEYS));
        tui.keys(&["n"]);
        tui.wait_gone(CONFIRM_KEYS);
        h.wait_status(id, "running");
        tui_release_hold(&h);
    });
}

#[test]
fn TestTUICommand_ConfirmPromptNamesEachAction() {
    subtests(
        &[
            ("Continue", &["c"][..]),
            ("Finalize", &["c"][..]),
            ("Delete", &["d", "d"][..]),
            ("Revert", &["R"][..]),
            ("Retry merge", &["M"][..]),
        ],
        |&(verb, keys)| {
            let h = H::new();
            tui_start(&h);
            let id = match verb {
                "Continue" => tui_awaiting_approval(&h, "row"),
                "Finalize" => tui_tmux_held(&h, "row"),
                "Delete" => tui_pending(&h, "row"),
                "Revert" => tui_completed(&h, "row"),
                _ => tui_merge_failed(&h, "row"),
            };
            let tui = h.tui();
            tui.wait_for("row");
            tui.keys(keys);
            tui.wait_for(&format!("{verb} #{id} \"row\"? {CONFIRM_KEYS}"));
            tui.keys(&["n"]);
            tui.wait_gone(CONFIRM_KEYS);
        },
    );
}

/// The advance prompt needs a tmux step with another step after it.
#[test]
fn TestTUICommand_ConfirmPromptAdvance() {
    let h = H::new();
    let yaml = tui_yaml(&h, "").replace(
        "workflows:\n",
        "workflows:\n  - name: two-pane\n    steps:\n      - name: pane\n        agent: tm\n        prompt: \"Pane step\"\n      - name: after\n        prompt: \"After\"\n",
    );
    h.write_config(&yaml);
    h.hook("pane", "echo tui-pane-marker; exec sleep 120");
    h.start_daemon();
    h.must_sakusen(&[
        "create",
        "--title",
        "row",
        "--workflow",
        "two-pane",
        "input",
    ]);
    h.wait_status(1, "tmux");
    let tui = h.tui();
    tui.wait_for("row");

    tui.keys(&["c"]);
    tui.wait_for(&format!("Advance #1 \"row\"? {CONFIRM_KEYS}"));
    tui.keys(&["n"]);
    tui.wait_gone(CONFIRM_KEYS);
}

#[test]
fn TestTUICommand_ConfirmYesDeletesRow() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "doomed-row");
    let tui = h.tui();
    tui.wait_for("doomed-row");

    tui.keys(&["d", "d"]);
    tui.wait_for_re(DELETE_PROMPT);
    tui.keys(&["y"]);
    tui.wait_gone("doomed-row");
}
