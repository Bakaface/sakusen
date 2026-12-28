#![allow(non_snake_case)]
//! Cursor position is read back through the `dd` prompt, which names the row
//! under the cursor. It is a key press and an answer, with no styling involved.

use conformance::prelude::*;
use regex::Regex;

mod tui_support;
use tui_support::*;

const FULL_HELP_BAR: &str = "↑/k up · ↓/j down · enter task info · l logs · n new task · c continue · s stop · q quit · ctrl+h help";
const DELETE_PROMPT: &str = r#"Delete #(\d+) "[^"]*"\? +y yes · n no"#;
const CONFIRM_KEYS: &str = "y yes · n no";
const SETTLE: Duration = Duration::from_millis(300);

/// Presses `moves`, then reports which task the cursor is on.
fn cursor_after(h: &H, tui: &Tui<'_>, moves: &[&str]) -> i64 {
    let mut keys = moves.to_vec();
    keys.extend(["d", "d"]);
    tui.keys(&keys);
    let screen = tui.wait_for_re(DELETE_PROMPT);
    let id = Regex::new(DELETE_PROMPT)
        .ok()
        .and_then(|re| re.captures(&screen.text())?.get(1)?.as_str().parse().ok());
    tui.keys(&["n"]);
    tui.wait_gone("Delete #");
    match id {
        Some(id) => id,
        None => fatalf!(h, "no task id in prompt:\n{}", screen.text()),
    }
}

fn expect_cursor(h: &H, tui: &Tui<'_>, moves: &[&str], want: i64) {
    let got = cursor_after(h, tui, moves);
    if got != want {
        errorf!(h, "after {moves:?} cursor is on #{got}, want #{want}");
    }
}

/// `Goodbye!` is drawn on the alternate screen just before it is torn down, so
/// the exit status is what stays visible.
fn expect_clean_exit(h: &H, tui: &Tui<'_>) {
    let screen = tui.wait_exited();
    if !screen.contains("Pane is dead (status 0)") {
        errorf!(h, "TUI did not exit cleanly:\n{}", screen.text());
    }
}

#[test]
fn TestTUIListNav_MovesByRowAndStopsAtEnds() {
    let h = H::new();
    tui_start(&h);
    let rows = tui_seed_rows(&h, 3);
    let tui = h.tui();
    tui.wait_for("row-00");

    expect_cursor(&h, &tui, &["k"], rows[0]);
    expect_cursor(&h, &tui, &["j"], rows[1]);
    expect_cursor(&h, &tui, &["Down"], rows[2]);
    expect_cursor(&h, &tui, &["j"], rows[2]);
    expect_cursor(&h, &tui, &["Up"], rows[1]);
    expect_cursor(&h, &tui, &["k"], rows[0]);
    expect_cursor(&h, &tui, &["G"], rows[2]);
}

#[test]
fn TestTUIListNav_PagesByHalfVisibleRowsAndClamps() {
    let h = H::new();
    tui_start(&h);
    let rows = tui_seed_rows(&h, 12);
    let tui = h.tui_with(TuiOpts::default().size(120, 15));
    tui.wait_for("1-8/12");

    expect_cursor(&h, &tui, &["C-d"], rows[4]);
    expect_cursor(&h, &tui, &["NPage"], rows[8]);
    expect_cursor(&h, &tui, &["C-d"], rows[11]);
    expect_cursor(&h, &tui, &["C-u"], rows[7]);
    expect_cursor(&h, &tui, &["PPage"], rows[3]);
    expect_cursor(&h, &tui, &["C-u"], rows[0]);
}

#[test]
fn TestTUIListNav_WindowScrollsOnlyAsFarAsNeeded() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 12);
    let tui = h.tui_with(TuiOpts::default().size(120, 15));
    tui.wait_for("1-8/12");

    tui.keys(&["d", "d"]);
    tui.wait_for("1-7/12");
    tui.keys(&["n"]);
    tui.wait_for("1-8/12");

    tui.keys(&["j", "j", "j", "j", "j", "j", "j"]);
    tui.consistently("cursor still inside the window", SETTLE, |s| {
        s.contains("1-8/12")
    });
    tui.keys(&["j"]);
    tui.wait_for("2-9/12");
    tui.keys(&["k", "k", "k", "k", "k", "k", "k"]);
    tui.consistently("cursor still inside the window", SETTLE, |s| {
        s.contains("2-9/12")
    });
    tui.keys(&["k"]);
    tui.wait_for("1-8/12");
}

#[test]
fn TestTUIListNav_TinyTerminalKeepsOneVisibleRow() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 3);
    let tui = h.tui_with(TuiOpts::default().size(120, 7));
    tui.wait_for("1-1/3");
    tui.keys(&["C-d"]);
    tui.wait_for("2-2/3");
}

#[test]
fn TestTUIListNav_ActiveModesTakeKeysBeforeListBindings() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row-00");
    h.must_git(&["branch", "picker-branch"]);
    let tui = h.tui();
    tui.wait_for("row-00");

    let close = |gone: &str| {
        tui.keys(&["Escape"]);
        tui.wait_gone(gone);
        tui.wait_for("q quit");
    };

    tui.keys(&["/"]);
    tui.wait_for("/█");
    tui.keys(&["q"]);
    tui.wait_for("/q█");
    close("/q█");

    tui.keys(&[":"]);
    tui.wait_for(":█");
    tui.keys(&["q"]);
    tui.wait_for(":q█");
    close(":q█");

    tui.keys(&["b"]);
    tui.wait_for("Select Branch");
    tui.keys(&["q"]);
    tui.wait_for("filter: q");
    close("Select Branch");

    tui.keys(&["d", "d"]);
    tui.wait_for_re(DELETE_PROMPT);
    tui.keys(&["q", "j"]);
    tui.consistently("prompt keeps the keys", SETTLE, |s| s.contains(CONFIRM_KEYS));
    close(CONFIRM_KEYS);

    tui.keys(&["C-h"]);
    tui.wait_for("Press ctrl+h or esc to close");
    tui.keys(&["q"]);
    tui.consistently("help keeps the key", SETTLE, |s| {
        s.contains("Press ctrl+h or esc to close")
    });
    close("Press ctrl+h or esc to close");

    tui.wait_for("row-00");
}

#[test]
fn TestTUIListNav_ChordPrefixDoesNothingAlone() {
    let h = H::new();
    tui_start(&h);
    let rows = tui_seed_rows(&h, 2);
    let tui = h.tui();
    tui.wait_for("row-00");

    for prefix in ["d", "g", "o", "e"] {
        let which_key = format!("{prefix} → ");
        tui.keys(&[prefix]);
        tui.consistently("prefix alone keeps the footer", SETTLE, |s| {
            s.contains("q quit") && !s.contains(&which_key) && !s.contains(CONFIRM_KEYS)
        });
        tui.keys(&["z"]);
        tui.consistently("unknown second key is swallowed", SETTLE, |s| {
            s.contains("q quit") && !s.contains(CONFIRM_KEYS)
        });
    }
    expect_cursor(&h, &tui, &["g", "j"], rows[0]);
}

#[test]
fn TestTUIListNav_PendingChordSwallowsEscAndQuitKeys() {
    let h = H::new();
    tui_start(&h);
    let rows = tui_seed_rows(&h, 2);
    let tui = h.tui();
    tui.wait_for("row-00");

    for second in ["q", "C-c", "Escape"] {
        tui.keys(&["d", second]);
        tui.consistently("chord swallows the key", SETTLE, |s| {
            s.contains("q quit") && !s.contains(CONFIRM_KEYS)
        });
    }
    expect_cursor(&h, &tui, &["j"], rows[1]);
}

#[test]
fn TestTUIListNav_GGJumpsToFirstRow() {
    let h = H::new();
    tui_start(&h);
    let rows = tui_seed_rows(&h, 3);
    let tui = h.tui();
    tui.wait_for("row-00");
    expect_cursor(&h, &tui, &["G"], rows[2]);
    expect_cursor(&h, &tui, &["g", "g"], rows[0]);
}

#[test]
fn TestTUIListNav_QuitKeysExit() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row-00");
    for key in ["q", "C-c"] {
        let tui = h.tui();
        tui.wait_for("row-00");
        tui.keys(&[key]);
        expect_clean_exit(&h, &tui);
    }
}

#[test]
fn TestTUIListNav_QuitFromRoutineScreen() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["P"]);
    tui.wait_gone("No tasks yet");
    tui.keys(&["q"]);
    expect_clean_exit(&h, &tui);
}

#[test]
fn TestTUIListNav_HelpOverlaySwallowsQuitKeys() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["C-h"]);
    tui.wait_for("Press ctrl+h or esc to close");
    tui.keys(&["q", "C-c", "n"]);
    tui.consistently("overlay keeps every other key", SETTLE, |s| {
        s.contains("Press ctrl+h or esc to close") && !s.contains("› new task")
    });
    tui.keys(&["C-h"]);
    tui.wait_gone("Press ctrl+h or esc to close");
    tui.wait_for("No tasks yet");
    tui.keys(&["C-h"]);
    tui.wait_for("Press ctrl+h or esc to close");
    tui.keys(&["Escape"]);
    tui.wait_gone("Press ctrl+h or esc to close");
    tui.wait_for("No tasks yet");
}

#[test]
fn TestTUIListNav_HelpBarListsBindings() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 2);
    let tui = h.tui();
    let screen = tui.wait_for(FULL_HELP_BAR);
    if Regex::new(r"· \d+-\d+/\d+").is_ok_and(|re| re.is_match(&screen.text())) {
        errorf!(
            h,
            "scroll position shown with every row visible:\n{}",
            screen.text()
        );
    }
}

#[test]
fn TestTUIListNav_HelpBarShowsScrollPosition() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 12);
    let tui = h.tui_with(TuiOpts::default().size(120, 15));
    tui.wait_for(&format!("{FULL_HELP_BAR} · 1-8/12"));
}

#[test]
fn TestTUIListNav_InputsReplaceHelpBarInPlace() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 2);
    let tui = h.tui();
    let list = tui.wait_for("q quit");
    let row_of = |lines: &[String], needle: &str| lines.iter().position(|l| l.contains(needle));
    let bar = row_of(list.lines(), "q quit");

    for (open, input) in [(":", ":█"), ("/", "/█")] {
        tui.keys(&[open]);
        let screen = tui.wait_for(input);
        if screen.contains("q quit") {
            errorf!(h, "{open} kept the help bar:\n{}", screen.text());
        }
        if row_of(screen.lines(), input) != bar {
            errorf!(
                h,
                "{open} input is not on the help bar row:\n{}",
                screen.text()
            );
        }
        tui.keys(&["Escape"]);
        tui.wait_for("q quit");
    }
}

#[test]
fn TestTUIListNav_HelpOverlayListsAllGroups() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui_with(TuiOpts::default().size(120, 70));
    tui.wait_for("No tasks yet");
    tui.keys(&["C-h"]);
    let screen = tui.wait_for("Press ctrl+h or esc to close");
    for want in [
        " Help ",
        "Navigation",
        "↑/k up",
        "↓/j down",
        "ctrl+u page up",
        "ctrl+d page down",
        "gg top",
        "G bottom",
        ":n go to line",
        "/ search forward",
        "? search backward",
        "n next match",
        "N prev match",
        "enter task info",
        "l logs",
        "space fold/unfold",
        "za toggle fold",
        "zo/zc open/close fold",
        "zO/zC open/close subtree",
        "zA toggle subtree",
        "zM fold all",
        "zR unfold all",
        "zx reset folds",
        "zj/zk next/prev parent",
        "[z parent",
        "]z subtree end",
        "Actions",
        "n new task",
        "N new blocking task",
        "b branch task",
        "alt+b branch view",
        "P routines",
        "W workflows",
        "s stop",
        "r retry",
        "M retry merge",
        "R revert",
        "c continue",
        "p set priority",
        "dd delete",
        "t tmux attach",
        "D detach branch",
        "A attach branch",
        "oa open step output",
        "ow open workflow YAML",
        "ea edit step output",
        "ed edit desc",
        "et edit title",
        "ec edit summary",
        "ctrl+r refresh",
        "Visual mode",
        "V visual mode",
        "esc leave visual mode",
        "d/dd delete selected",
        "s stop selected",
        "r retry selected",
        "M retry merge selected",
        "R revert selected",
        "p set priority of selected",
        "General",
        "esc back",
        "q quit",
        "ctrl+h help",
    ] {
        if !screen.contains(want) {
            errorf!(h, "help overlay lacks {want:?}:\n{}", screen.text());
        }
    }
}

/// Opens the branch picker in a project with no other branch to pick.
fn raise_error(tui: &Tui<'_>) {
    tui.keys(&["b"]);
    tui.wait_for("Error: no local branches found");
}

#[test]
fn TestTUIListNav_InlineErrorClearedByAnyKeyWhichStillActs() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 2);
    let tui = h.tui();
    tui.wait_for("row-00");

    raise_error(&tui);
    let screen = tui.screen();
    let last = screen.lines().iter().rposition(|l| !l.trim().is_empty());
    let error = screen.lines().iter().position(|l| Regex::new(r"^  Error: \S").is_ok_and(|re| re.is_match(l)));
    if error.is_none() || error != last {
        errorf!(h, "the error is not the last row:\n{}", screen.text());
    }
    if !screen.contains("q quit") || !screen.contains("row-00") {
        errorf!(h, "the error replaced the list:\n{}", screen.text());
    }

    tui.keys(&[":"]);
    tui.wait_gone("Error:");
    tui.wait_for(":█");
}

#[test]
fn TestTUIListNav_InlineErrorExpiresOnItsOwn() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 1);
    let tui = h.tui();
    tui.wait_for("row-00");

    raise_error(&tui);
    tui.consistently("the error stays a while", Duration::from_millis(2000), |s| {
        s.contains("Error: no local branches found")
    });
    tui.wait_gone("Error:");
    tui.wait_for("q quit");
}

#[test]
fn TestTUIListNav_HelpOverlayFitsAndScrolls() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui_with(TuiOpts::default().size(80, 24));
    tui.wait_for("No tasks yet");
    tui.keys(&["C-h"]);
    let screen = tui.wait_for("Press ctrl+h or esc to close");
    let header = screen.lines().first().cloned().unwrap_or_default();
    if !header.contains("作戦") || !header.contains("Help") || !screen.contains("Navigation") {
        errorf!(h, "overlay lost its header or first group:\n{}", screen.text());
    }
    let last = screen.lines().last().cloned().unwrap_or_default();
    if !last.contains("Press ctrl+h or esc to close") || !last.contains("j/k scroll") {
        errorf!(h, "the close line is not the last row:\n{}", screen.text());
    }
    if screen.contains("ctrl+h help") {
        errorf!(h, "the whole overlay fits at 80x24:\n{}", screen.text());
    }

    tui.keys(&["j"; 60]);
    let end = tui.wait_for("ctrl+h help");
    if !end.contains("General") || end.lines().first() != Some(&header) {
        errorf!(h, "scrolled overlay lost its header or last group:\n{}", end.text());
    }
    tui.keys(&["k"; 60]);
    tui.wait_for("Navigation");
    tui.keys(&["q"]);
    tui.consistently("overlay keeps the key", SETTLE, |s| s.contains("Press ctrl+h or esc to close"));
    tui.keys(&["Escape"]);
    tui.wait_gone("Press ctrl+h or esc to close");
    tui.wait_for("No tasks yet");
}

#[test]
fn TestTUIListNav_HelpOverlaySearchScrollsToMatch() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui_with(TuiOpts::default().size(80, 24));
    tui.wait_for("No tasks yet");
    tui.keys(&["C-h"]);
    let screen = tui.wait_for("Press ctrl+h or esc to close");
    if screen.contains("zR unfold all") {
        errorf!(h, "the match is on screen before searching:\n{}", screen.text());
    }
    tui.text("/unfold");
    tui.wait_for("/unfold█");
    tui.keys(&["Enter"]);
    let found = tui.wait_for("/unfold [1/");
    if !found.contains("zR unfold all") {
        errorf!(h, "search did not scroll to the match:\n{}", found.text());
    }
    let last = found.lines().last().cloned().unwrap_or_default();
    if !last.contains("/unfold [1/") {
        errorf!(h, "the search is not on the close line:\n{}", found.text());
    }
}

#[test]
fn TestTUIListNav_DismissingErrorWithQQuits() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 2);
    let tui = h.tui();
    tui.wait_for("row-00");
    raise_error(&tui);
    tui.keys(&["q"]);
    tui.wait_exited();
}

#[test]
fn TestTUIListNav_ErrorOverridesHelpOverlay() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["C-h"]);
    tui.wait_for("Press ctrl+h or esc to close");
    h.kill_daemon();
    let screen = tui.wait_for("Press any key to continue.");
    if screen.contains("Press ctrl+h or esc to close") {
        errorf!(h, "help overlay drawn over the error:\n{}", screen.text());
    }
}

#[test]
fn TestTUIListNav_StatusMessageTakesARowAndExpires() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 12);
    let editor = h.fake_editor("echo renamed-title > \"$1\"");
    let tui = h.tui_with(TuiOpts::default().size(120, 15).env("EDITOR", editor));
    tui.wait_for("1-8/12");

    tui.keys(&["e", "t"]);
    let screen = tui.wait_for("Title updated");
    if !screen.contains("1-7/12") {
        errorf!(h, "status message did not take a row:\n{}", screen.text());
    }
    tui.wait_gone("Title updated");
    tui.wait_for("1-8/12");
}

// The per-message tick counts stay untested: they need a clock on the redraw.
// Routine and dialog screens cannot be reached with a status showing, since the
// key that opens them clears it.

#[test]
fn TestTUIListNav_KeyPressClearsStatusAndStillActs() {
    let h = H::new();
    tui_start(&h);
    tui_seed_rows(&h, 1);
    let editor = h.fake_editor("echo renamed-title > \"$1\"");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("row-00");

    tui.keys(&["e", "t"]);
    tui.wait_for("Title updated");
    tui.keys(&[":"]);
    let screen = tui.wait_for(":█");
    if screen.contains("Title updated") {
        errorf!(h, "status survived the key press:\n{}", screen.text());
    }
}

#[test]
fn TestTUIListNav_ConfirmPromptKeys() {
    let h = H::new();
    tui_start(&h);
    let rows = tui_seed_rows(&h, 2);
    let id = rows[0];
    let prompt = format!("Delete #{id} \"row-01\"? {CONFIRM_KEYS}");
    let tui = h.tui();
    tui.wait_for("row-00");

    tui.keys(&["d", "d"]);
    tui.wait_for(&prompt);
    tui.keys(&["j", "x"]);
    tui.consistently("other keys are ignored", SETTLE, |s| s.contains(&prompt));
    tui.keys(&["n"]);
    tui.wait_gone(&prompt);

    tui.keys(&["d", "d"]);
    tui.wait_for(&prompt);
    tui.keys(&["Escape"]);
    tui.wait_gone(&prompt);
    tui.wait_for("row-00");

    tui.keys(&["d", "d"]);
    tui.wait_for(&prompt);
    tui.keys(&["y"]);
    tui.wait_gone(&prompt);
    tui.wait_gone("row-01");
}

// A failing tmux session check and the empty-list fallback project are not
// separable on screen from a check that found nothing, so they are left out.

#[test]
fn TestTUIListNav_PollingPicksUpCliChangesWithoutKeys() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "row-00");
    let tui = h.tui();
    tui.wait_for("row-00");

    h.must_sakusen(&["edit", &id.to_string(), "--title", "renamed-by-cli"]);
    tui.wait_for("renamed-by-cli");
    tui_pending(&h, "added-by-cli");
    tui.wait_for("added-by-cli");
}

#[test]
fn TestTUIListNav_PollingShowsTmuxIndicator() {
    let h = H::new();
    tui_start(&h);
    tui_tmux_held(&h, "paned");
    let tui = h.tui();
    tui.wait_for("paned");
    tui.wait_until("tmux indicator on the row", |s| {
        s.contains("[wip]") || s.contains("[T]")
    });
}

#[test]
fn TestTUIListNav_PollingTracksLiveTmuxSession() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "sessioned");
    let project = h
        .project_dir
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .replace(['.', ':'], "_");
    let name = format!("{project}-{id}");
    let out = h.tmux(&["new-session", "-d", "-s", &name, "sleep 120"]);
    if out.code != 0 {
        fatalf!(h, "start session {name}: {}", out.stderr);
    }
    let tui = h.tui();
    tui.wait_for("sessioned");
    tui.wait_until("marker for the live session", |s| {
        s.contains("[wip]") || s.contains("[T]")
    });

    // The private server exits with its last session, so the next check sees
    // no server at all.
    h.tmux(&["kill-session", "-t", &format!("={name}")]);
    tui.wait_until("marker gone once the session ends", |s| {
        s.contains("sessioned") && !s.contains("[wip]") && !s.contains("[T]")
    });
}

#[test]
fn TestTUIListNav_LogsScreenFetchesNewLines() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "holding");
    let tui = h.tui();
    tui.wait_for("holding");
    tui.keys(&["l"]);
    tui.wait_gone("q quit");
    tui_release_hold(&h);
    tui.wait_for("=== Step held finished");
}

#[test]
fn TestTUIListNav_PollingResumesAfterFailedRefresh() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "row-00");
    let tui = h.tui();
    tui.wait_for("row-00");

    h.kill_daemon();
    tui.wait_for("Press any key to continue.");
    h.start_daemon();
    tui.keys(&["z"]);
    tui.wait_gone("Press any key to continue.");
    tui_pending(&h, "added-after-restart");
    tui.wait_for("added-after-restart");
}

#[test]
fn TestTUIListNav_RefreshShowsEffectiveStatusChange() {
    let h = H::new();
    tui_start(&h);
    let id = tui_tmux_held(&h, "paned");
    h.eventually(TUI_WAIT, "pane reported idle", || {
        h.task(id)["tmux_activity"] == json!("idle")
    });
    let tui = h.tui();
    tui.wait_for("[T]");
    tui.wait_until("paned row shows a running glyph", |s| {
        s.lines().iter().any(|l| l.contains("paned") && l.contains(RUNNING_GLYPHS))
    });

    // Flipping the step to human changes only the effective status and the
    // human-step flag: status, step and activity stay as they were.
    let human = tui_yaml(&h, "").replace(
        "agent: tm\n        prompt: \"Pane step\"",
        "agent: tm\n        human: true\n        prompt: \"Pane step\"",
    );
    h.write_config(&human);
    h.eventually(TUI_WAIT, "daemon reports the step as human", || {
        h.task(id)["effective_status"] == json!("awaiting-approval")
    });
    tui.wait_for("◆");
}
