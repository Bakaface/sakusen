#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;

mod tui_support;
use tui_support::*;

const LIST: &str = "enter task info";
const FOLLOW: &str = "FOLLOW";
const NORMAL: &str = "NORMAL";
const LOG_END: &str = "=== Finalization completed ===";
const HELP_TITLE: &str = "Logs Help";

fn numbered_hook(n: u32) -> String {
    format!("printf 'logline-%04d\\n' $(seq 1 {n})")
}

/// A bounded wait for a gate file under `$HOME`, as shell.
fn gate(name: &str) -> String {
    format!(
        "i=0; while [ ! -e \"$HOME/{name}\" ] && [ \"$i\" -lt 1200 ]; do sleep 0.05; i=$((i+1)); done"
    )
}

fn release(h: &H, name: &str) {
    h.write_file(&format!("{}/{name}", h.home), "");
}

/// One running task that prints `stream-first`, then `stream-second` at the gate.
fn seed_streaming(h: &H, title: &str) -> i64 {
    tui_start(h);
    h.hook(
        "held",
        &format!(
            "printf 'filler-%04d\\n' $(seq 1 100)\necho stream-first\n{}\necho stream-second\n{}",
            gate("stream-go"),
            gate("stream-end")
        ),
    );
    tui_running(h, title)
}

fn open_logs<'a>(tui: Tui<'a>, title: &str) -> Tui<'a> {
    tui.wait_for(title);
    tui.keys(&["l"]);
    tui.wait_for(FOLLOW);
    tui
}

/// A completed 200-line task's log screen, at the end of the log.
fn long_log_tui(h: &H) -> Tui<'_> {
    tui_start(h);
    h.hook("implementing", &numbered_hook(200));
    tui_completed(h, "seeded");
    let tui = open_logs(h.tui(), "seeded");
    tui.wait_for(LOG_END);
    tui
}

fn wait_output_logged(h: &H, id: i64, text: &str) {
    let id = id.to_string();
    h.eventually(TUI_WAIT, "output reaches the task log", || {
        h.must_sakusen(&["logs", &id]).contains(text)
    });
}

/// The numbers of the `logline-NNNN` rows on screen, top to bottom.
fn shown(screen: &Screen) -> Vec<u32> {
    screen
        .lines()
        .iter()
        .filter_map(|l| l.split("logline-").nth(1)?.get(..4)?.parse().ok())
        .collect()
}

fn first_shown(h: &H, screen: &Screen) -> u32 {
    match shown(screen).first() {
        Some(n) => *n,
        None => fatalf!(h, "no log lines on screen:\n{}", screen.text()),
    }
}

fn wait_first_shown(tui: &Tui<'_>, what: &str, want: u32) -> Screen {
    tui.wait_until(what, |s| shown(s).first() == Some(&want))
}

fn wait_at_top(tui: &Tui<'_>) {
    tui.wait_until("log at the top", |s| shown(s).contains(&1));
}

fn viewport_rows(screen: &Screen) -> usize {
    screen.lines().iter().filter(|l| l.starts_with('│')).count()
}

fn row_of(h: &H, screen: &Screen, text: &str) -> usize {
    match screen.lines().iter().position(|l| l.contains(text)) {
        Some(row) => row,
        None => fatalf!(h, "{text:?} not on screen:\n{}", screen.text()),
    }
}

// `Loading logs...` and `Loading...` last only until the first response or size
// message, and `No task selected` needs a log screen with no task, which no key
// path reaches. An empty title is replaced by the daemon before any screen shows it.

#[test]
fn TestTUILogs_LayoutAndFooters() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", &numbered_hook(200));
    tui_completed(&h, "layout title");
    let tui = open_logs(h.tui_with(TuiOpts::default().size(200, 40)), "layout title");
    let screen = tui.wait_for(LOG_END);

    let bar = row_of(&h, &screen, "作戦");
    let header = row_of(&h, &screen, "#1 layout title");
    let log = row_of(&h, &screen, "logline-");
    let footer = row_of(&h, &screen, FOLLOW);
    if !(bar < header && header < log && log < footer) {
        errorf!(h, "layout order wrong:\n{}", screen.text());
    }
    if !screen.lines()[bar + 1].is_empty() {
        errorf!(h, "no blank line under the title bar:\n{}", screen.text());
    }
    if footer != screen.lines().len() - 1
        && screen.lines()[footer + 1..].iter().any(|l| !l.is_empty())
    {
        errorf!(h, "rows below the footer:\n{}", screen.text());
    }
    for absent in ["Status:", "Priority:", "Workflow Progress"] {
        if screen.contains(absent) {
            errorf!(
                h,
                "log screen shows metadata {absent:?}:\n{}",
                screen.text()
            );
        }
    }
    let follow_hints = "FOLLOW esc normal mode · q back to list · ctrl+c stop · t tmux attach · e open log · / search · w wrap · ctrl+h help";
    if !screen.contains(follow_hints) {
        errorf!(h, "follow footer wrong:\n{}", screen.text());
    }
    if viewport_rows(&screen) != 33 {
        errorf!(
            h,
            "viewport rows = {}, want 33:\n{}",
            viewport_rows(&screen),
            screen.text()
        );
    }

    tui.keys(&["Escape"]);
    let screen = tui.wait_for(NORMAL);
    let normal_hints = "NORMAL gg top · G bottom · j down · k up · ctrl+d half down · ctrl+u half up · enter follow · t tmux attach · e open log · / search · w wrap · esc/q back · ctrl+h help";
    if !screen.contains(normal_hints) {
        errorf!(h, "normal footer wrong:\n{}", screen.text());
    }
    if screen.contains("ctrl+c") {
        errorf!(h, "normal footer hints the stop key:\n{}", screen.text());
    }
}

#[test]
fn TestTUILogs_WrappedTitleTakesViewportRows() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", &numbered_hook(200));
    let title = format!("wrapping {} tail", "word ".repeat(28).trim_end());
    tui_completed(&h, &title);
    let tui = open_logs(h.tui_with(TuiOpts::default().size(110, 24)), "wrapping");
    let screen = tui.wait_for(LOG_END);
    if !screen.contains(&format!("#1 {title}")) {
        errorf!(h, "wrapped title incomplete:\n{}", screen.text());
    }
    // Two title rows: 24 - (3 + 2) - 3.
    if viewport_rows(&screen) != 16 {
        errorf!(
            h,
            "viewport rows = {}, want 16:\n{}",
            viewport_rows(&screen),
            screen.text()
        );
    }
}

#[test]
fn TestTUILogs_LongLinesAreClipped() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", "printf 'clip-head-%0400d-clip-tail\\n' 0");
    tui_completed(&h, "clipped");
    let tui = open_logs(h.tui(), "clipped");
    let screen = tui.wait_for("clip-head-");
    if screen.contains("clip-tail") {
        errorf!(
            h,
            "line wider than the viewport not clipped:\n{}",
            screen.text()
        );
    }
    let rows: Vec<_> = screen
        .lines()
        .iter()
        .filter(|l| l.contains("0000"))
        .collect();
    if rows.len() != 1 {
        errorf!(
            h,
            "long line wrapped onto {} rows:\n{}",
            rows.len(),
            screen.text()
        );
    }
    if rows[0].chars().count() > 120 {
        errorf!(h, "row wider than the terminal: {:?}", rows[0]);
    }
}

#[test]
fn TestTUILogs_AlwaysOpensInFollow() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = open_logs(h.tui(), "seeded");
    tui.keys(&["Escape"]);
    tui.wait_for(NORMAL);
    tui.keys(&["Escape"]);
    tui.wait_for(LIST);
    tui.keys(&["l"]);
    tui.wait_for(FOLLOW);
    tui.keys(&["q"]);
    tui.wait_for(LIST);

    tui.keys(&["Enter"]);
    tui.wait_for("Workflow Progress");
    tui.keys(&["l"]);
    tui.wait_for(FOLLOW);
}

#[test]
fn TestTUILogs_FollowShowsNewOutput() {
    let h = H::new();
    let id = seed_streaming(&h, "streaming");
    let tui = open_logs(h.tui(), "streaming");
    tui.wait_for("stream-first");
    tui.consistently("later output absent", Duration::from_millis(300), |s| {
        !s.contains("stream-second")
    });
    release(&h, "stream-go");
    wait_output_logged(&h, id, "stream-second");
    let screen = tui.wait_for("stream-second");
    if !screen.contains("stream-first") {
        errorf!(h, "new output replaced what was held:\n{}", screen.text());
    }
    if !screen.contains(FOLLOW) {
        errorf!(h, "mode changed:\n{}", screen.text());
    }
    release(&h, "stream-end");
}

#[test]
fn TestTUILogs_NormalKeepsPositionThenEnterFollows() {
    let h = H::new();
    let id = seed_streaming(&h, "streaming");
    let tui = open_logs(h.tui(), "streaming");
    tui.wait_for("stream-first");
    tui.keys(&["Escape"]);
    tui.wait_for(NORMAL);
    release(&h, "stream-go");
    wait_output_logged(&h, id, "stream-second");
    tui.consistently(
        "normal mode holds the position across polls",
        Duration::from_millis(1500),
        |s| s.contains(NORMAL) && !s.contains("stream-second"),
    );
    tui.keys(&["Enter"]);
    tui.wait_for(FOLLOW);
    tui.wait_for("stream-second");
    release(&h, "stream-end");
}

#[test]
fn TestTUILogs_NavigationLeavesFollowAndEnterStays() {
    let h = H::new();
    let tui = long_log_tui(&h);
    tui.keys(&["Enter"]);
    tui.consistently("enter stays in follow", Duration::from_millis(300), |s| {
        s.contains(FOLLOW) && s.contains(LOG_END)
    });
    tui.keys(&["j"]);
    tui.wait_for(NORMAL);
}

#[test]
fn TestTUILogs_ScrollKeys() {
    let h = H::new();
    let tui = long_log_tui(&h);
    let base = first_shown(&h, &tui.screen());

    tui.keys(&["k"]);
    tui.wait_for(NORMAL);
    wait_first_shown(&tui, "k scrolls up one line", base - 1);
    tui.keys(&["j"]);
    wait_first_shown(&tui, "j scrolls down one line", base);

    for (up, down) in [("C-u", "C-d"), ("PPage", "NPage")] {
        tui.keys(&[up]);
        let moved = tui.wait_until("half page up", |s| {
            shown(s).first().is_some_and(|n| *n < base)
        });
        let distance = base - first_shown(&h, &moved);
        if !(10..=20).contains(&distance) {
            errorf!(
                h,
                "{up} moved {distance} lines, want half of 33:\n{}",
                moved.text()
            );
        }
        tui.keys(&[down]);
        wait_first_shown(&tui, "half page down returns", base);
    }

    tui.keys(&["g", "g"]);
    wait_at_top(&tui);
    tui.keys(&["G"]);
    tui.wait_for(LOG_END);
    if !tui.screen().contains(NORMAL) {
        errorf!(h, "G entered follow mode:\n{}", tui.screen().text());
    }
}

#[test]
fn TestTUILogs_SingleGChangesNothingAndHasNoTimeout() {
    let h = H::new();
    let tui = long_log_tui(&h);
    tui.keys(&["g"]);
    tui.consistently(
        "single g keeps the mode and position",
        Duration::from_millis(1500),
        |s| s.contains(FOLLOW) && s.contains(LOG_END),
    );
    tui.keys(&["g"]);
    tui.wait_for(NORMAL);
    wait_at_top(&tui);
}

#[test]
fn TestTUILogs_OtherKeyClearsPendingG() {
    let h = H::new();
    let tui = long_log_tui(&h);
    tui.keys(&["G"]);
    tui.wait_for(NORMAL);
    let base = first_shown(&h, &tui.screen());
    tui.keys(&["g", "k", "g"]);
    wait_first_shown(&tui, "k scrolled, clearing the pending g", base - 1);
    tui.consistently("no jump to the top", Duration::from_millis(300), |s| {
        !shown(s).contains(&1)
    });
    tui.keys(&["g"]);
    wait_at_top(&tui);
}

#[test]
fn TestTUILogs_EarlyHandledKeyKeepsPendingG() {
    let h = H::new();
    let tui = long_log_tui(&h);
    tui.keys(&["g", "C-h"]);
    tui.wait_for(HELP_TITLE);
    tui.keys(&["C-h"]);
    tui.wait_gone(HELP_TITLE);
    tui.keys(&["g"]);
    tui.wait_for(NORMAL);
    wait_at_top(&tui);
}

#[test]
fn TestTUILogs_GotoBottomStopsFollowing() {
    let h = H::new();
    let id = seed_streaming(&h, "streaming");
    let tui = open_logs(h.tui(), "streaming");
    tui.wait_for("stream-first");
    tui.keys(&["G"]);
    tui.wait_for(NORMAL);
    release(&h, "stream-go");
    wait_output_logged(&h, id, "stream-second");
    tui.consistently(
        "later output does not move the view",
        Duration::from_millis(1500),
        |s| !s.contains("stream-second"),
    );
    release(&h, "stream-end");
}

#[test]
fn TestTUILogs_ArrowKeysScroll() {
    let h = H::new();
    let tui = long_log_tui(&h);
    let base = first_shown(&h, &tui.screen());
    tui.keys(&["Up"]);
    tui.wait_for(NORMAL);
    wait_first_shown(&tui, "up arrow scrolls up one line", base - 1);
    tui.keys(&["Down"]);
    wait_first_shown(&tui, "down arrow scrolls down one line", base);
}

#[test]
fn TestTUILogs_QLeavesFromBothModes() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = open_logs(h.tui(), "seeded");
    tui.keys(&["q"]);
    tui.wait_for(LIST);

    tui.keys(&["l"]);
    tui.wait_for(FOLLOW);
    tui.keys(&["Escape"]);
    tui.wait_for(NORMAL);
    tui.keys(&["q"]);
    tui.wait_for(LIST);
}

#[test]
fn TestTUILogs_EscNeedsTwoPressesFromFollow() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = open_logs(h.tui(), "seeded");
    tui.keys(&["Escape"]);
    let screen = tui.wait_for(NORMAL);
    if screen.contains(LIST) {
        errorf!(h, "first esc left the screen:\n{}", screen.text());
    }
    tui.keys(&["Escape"]);
    tui.wait_for(LIST);
}

#[test]
fn TestTUILogs_ReturnsToListWhenOpenedFromInfo() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["Enter"]);
    tui.wait_for("Workflow Progress");
    tui.keys(&["l"]);
    tui.wait_for(FOLLOW);
    tui.keys(&["q"]);
    let screen = tui.wait_for(LIST);
    if screen.contains("Workflow Progress") {
        errorf!(h, "q returned to task info:\n{}", screen.text());
    }
}

#[test]
fn TestTUILogs_StopConfirmationGatesKeys() {
    let h = H::new();
    let id = seed_streaming(&h, "stoppable");
    let tui = open_logs(h.tui(), "stoppable");
    let prompt = format!("Stop #{id} \"stoppable\"? y yes · n no");

    tui.keys(&["C-c"]);
    tui.wait_for(&prompt);
    tui.keys(&["j", "q", "t"]);
    tui.consistently("other keys are ignored", Duration::from_millis(400), |s| {
        s.contains(&prompt) && s.contains(FOLLOW)
    });
    tui.keys(&["n"]);
    tui.wait_gone(&prompt);

    tui.keys(&["C-c"]);
    tui.wait_for(&prompt);
    tui.keys(&["Escape"]);
    tui.wait_gone(&prompt);
    if h.task(id)["status"] != "running" {
        errorf!(
            h,
            "cancelled confirmation changed the task: {}",
            h.task(id)["status"]
        );
    }

    tui.keys(&["C-c"]);
    tui.wait_for(&prompt);
    tui.keys(&["y"]);
    tui.wait_gone(&prompt);
    h.eventually(TUI_WAIT, "task leaves running", || {
        h.task(id)["status"] != "running"
    });
    let screen = tui.wait_for("stoppable");
    if screen.contains("Pane is dead") {
        errorf!(h, "stop quit the application:\n{}", screen.text());
    }
}

#[test]
fn TestTUILogs_StopPromptIgnoresTaskStatus() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "done");
    let tui = open_logs(h.tui(), "done");
    tui.keys(&["C-c"]);
    tui.wait_for(&format!("Stop #{id} \"done\"? y yes · n no"));
}

#[test]
fn TestTUILogs_StopConfirmsOnTaskInfo() {
    let h = H::new();
    let id = seed_streaming(&h, "stoppable");
    let tui = h.tui();
    tui.wait_for("stoppable");
    tui.keys(&["Enter"]);
    tui.wait_for("Workflow Progress");
    let prompt = format!("Stop #{id} \"stoppable\"? y yes · n no");
    tui.keys(&["C-c"]);
    tui.wait_for(&prompt);
    tui.keys(&["q"]);
    tui.consistently(
        "prompt ignores other keys",
        Duration::from_millis(300),
        |s| s.contains(&prompt),
    );
    tui.keys(&["y"]);
    tui.wait_gone(&prompt);
    h.eventually(TUI_WAIT, "task leaves running", || {
        h.task(id)["status"] != "running"
    });
}

#[test]
fn TestTUILogs_FailedStopShowsInlineError() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "done");
    let tui = open_logs(h.tui(), "done");
    tui.keys(&["C-c"]);
    tui.wait_for(&format!("Stop #{id} \"done\"? y yes · n no"));
    h.kill_daemon();
    tui.wait_for("Press any key to continue.");
    tui.keys(&["y"]);
    let screen = tui.wait_for(&format!("Error: stop task {id}"));
    if !screen.contains(FOLLOW) {
        errorf!(h, "the error replaced the log screen:\n{}", screen.text());
    }
}

#[test]
fn TestTUILogs_HelpOverlayContents() {
    let h = H::new();
    let tui = long_log_tui(&h);
    tui.keys(&["C-h"]);
    let screen = tui.wait_for(HELP_TITLE);
    let order = [
        "Navigation",
        "gg",
        "G",
        "k",
        "j",
        "ctrl+u",
        "ctrl+d",
        "/",
        "n",
        "N",
        "Actions",
        "enter",
        "esc",
        "t",
        "e",
        "ctrl+c",
        "w",
        "General",
        "esc/q",
        "ctrl+h",
        "Press ctrl+h or esc to close",
    ];
    let text = screen.text();
    let mut at = 0;
    for want in order {
        match text[at..].find(want) {
            Some(i) => at += i + want.len(),
            None => fatalf!(h, "help missing {want:?} in order:\n{text}"),
        }
    }
    let last = screen.lines().iter().rev().find(|l| !l.is_empty());
    if last.map(String::as_str) != Some("  Press ctrl+h or esc to close") {
        errorf!(h, "last help line = {last:?}");
    }
    if screen.contains(FOLLOW) || screen.contains("logline-") {
        errorf!(h, "overlay is not full screen:\n{text}");
    }
}

#[test]
fn TestTUILogs_HelpClosesWithoutChangingMode() {
    let h = H::new();
    let tui = long_log_tui(&h);

    tui.keys(&["C-h"]);
    tui.wait_for(HELP_TITLE);
    tui.keys(&["j", "G", "Enter", "n"]);
    tui.consistently("other keys are ignored", Duration::from_millis(300), |s| {
        s.contains(HELP_TITLE)
    });
    tui.keys(&["q"]);
    tui.wait_for(FOLLOW);

    tui.keys(&["C-h"]);
    tui.wait_for(HELP_TITLE);
    tui.keys(&["Escape"]);
    tui.wait_for(FOLLOW);

    tui.keys(&["j"]);
    tui.wait_for(NORMAL);
    tui.keys(&["C-h"]);
    tui.wait_for(HELP_TITLE);
    tui.keys(&["Escape"]);
    tui.wait_for(NORMAL);
    tui.keys(&["C-h"]);
    tui.wait_for(HELP_TITLE);
    tui.keys(&["C-h"]);
    tui.wait_for(NORMAL);
}

#[test]
fn TestTUILogs_PollingContinuesUnderHelp() {
    let h = H::new();
    let id = seed_streaming(&h, "streaming");
    let tui = open_logs(h.tui(), "streaming");
    tui.wait_for("stream-first");
    tui.keys(&["C-h"]);
    tui.wait_for(HELP_TITLE);
    release(&h, "stream-go");
    wait_output_logged(&h, id, "stream-second");
    tui.consistently("overlay stays up", Duration::from_millis(1500), |s| {
        s.contains(HELP_TITLE)
    });
    tui.keys(&["q"]);
    let screen = tui.wait_gone(HELP_TITLE);
    if !screen.contains("stream-second") {
        errorf!(
            h,
            "output from while the overlay was open is missing:\n{}",
            screen.text()
        );
    }
    release(&h, "stream-end");
}

// Offsets, the once-per-second cadence, shrinking logs, overlapping requests and
// discarded responses for other tasks leave no distinct trace on screen.

#[test]
fn TestTUILogs_ReopenLoadsWholeLog() {
    let h = H::new();
    let id = seed_streaming(&h, "streaming");
    let tui = open_logs(h.tui(), "streaming");
    tui.wait_for("stream-first");
    tui.keys(&["q"]);
    tui.wait_for(LIST);
    release(&h, "stream-go");
    wait_output_logged(&h, id, "stream-second");
    tui.keys(&["l"]);
    tui.wait_for(FOLLOW);
    let screen = tui.wait_for("stream-second");
    if !screen.contains("stream-first") {
        errorf!(h, "reopened log lost earlier lines:\n{}", screen.text());
    }
    release(&h, "stream-end");
}

#[test]
fn TestTUILogs_EmptyLogKeepsPolling() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "not started");
    let tui = open_logs(h.tui(), "not started");
    tui.consistently(
        "empty log screen stays up",
        Duration::from_millis(1500),
        |s| s.contains(FOLLOW) && !s.contains("Error:") && !s.contains("logline-"),
    );
}

#[test]
fn TestTUILogs_ControlSequencesRemovedFromDisplayOnly() {
    let h = H::new();
    tui_start(&h);
    h.hook(
        "implementing",
        r"printf 'csi-\033[38;5;123mcolored\033[0m-end\n'
printf 'osc-\033]0;title\007-end\n'
printf 'set-\033(B-end\n'
printf 'cr-\rret-end\n'",
    );
    tui_completed(&h, "dirty");
    let copy = format!("{}/editor-copy", h.home);
    // Copied then renamed, so the copy appears only once it holds every byte.
    let editor = h.fake_editor(&format!(
        "cp \"$1\" \"{copy}.tmp\"\nmv \"{copy}.tmp\" \"{copy}\""
    ));
    let tui = open_logs(
        h.tui_with(TuiOpts::default().env("EDITOR", editor)),
        "dirty",
    );
    let screen = tui.wait_for("csi-colored-end");
    for want in ["osc--end", "set--end", "cr-ret-end"] {
        if !screen.contains(want) {
            errorf!(h, "cleaned line {want:?} missing:\n{}", screen.text());
        }
    }
    if screen.styled().contains("38;5;123") {
        errorf!(h, "log line kept its colour:\n{:?}", screen.styled());
    }

    tui.keys(&["e"]);
    h.eventually(TUI_WAIT, "editor saw the log", || {
        std::fs::metadata(&copy).is_ok()
    });
    let raw = std::fs::read_to_string(&copy).unwrap_or_default();
    if !raw.contains("\u{1b}[38;5;123m") || !raw.contains("\u{1b}]0;title\u{7}") {
        errorf!(h, "log file lost its original bytes:\n{raw:?}");
    }
}

#[test]
fn TestTUILogs_InlineErrorThenKeyStillActs() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "not started");
    let tui = open_logs(h.tui(), "not started");
    tui.keys(&["e"]);
    let screen = tui.wait_for("Error: no log file found for this task");
    if !screen.contains(FOLLOW) {
        errorf!(h, "the error replaced the log screen:\n{}", screen.text());
    }
    tui.keys(&["C-h"]);
    tui.wait_gone("Error:");
    tui.wait_for(HELP_TITLE);
}

#[test]
fn TestTUILogs_FailedFetchErrorRecurs() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = open_logs(h.tui(), "seeded");
    h.kill_daemon();
    tui.wait_for("Error:");
    tui.keys(&["j"]);
    tui.wait_gone("Error:");
    tui.wait_for("Error:");
}

// The stop action sets no status message, so the clipboard chord on task info is
// the message source. A key press and an expiry look the same once the message
// has gone, so the key-press clause is only exercised, not told apart.

#[test]
fn TestTUILogs_StatusMessageExpiresAndClears() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["Enter"]);
    tui.wait_for("Workflow Progress");

    tui.keys(&["y", "d"]);
    let screen = tui.wait_for("Copied input to clipboard");
    let bottom = screen.lines().iter().rev().find(|l| !l.is_empty());
    if !bottom.is_some_and(|l| l.contains("Copied input to clipboard")) {
        errorf!(
            h,
            "status message not on the bottom line:\n{}",
            screen.text()
        );
    }
    tui.wait_gone("Copied input to clipboard");

    tui.keys(&["y", "d"]);
    tui.wait_for("Copied input to clipboard");
    tui.keys(&["j"]);
    tui.wait_gone("Copied input to clipboard");
}

#[test]
fn TestTUILogs_EditorOpensTheRealLogFile() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let arg_file = format!("{}/editor-arg", h.home);
    let editor = h.fake_editor(&format!(
        "echo \"$1\" > \"{arg_file}\"\necho in-fake-editor\necho edited-via-editor >> \"$1\"\nread -r _"
    ));
    let tui = open_logs(
        h.tui_with(TuiOpts::default().env("EDITOR", editor)),
        "seeded",
    );
    tui.keys(&["e"]);
    tui.wait_for("in-fake-editor");
    if tui.screen().contains(FOLLOW) {
        errorf!(
            h,
            "editor did not take over the terminal:\n{}",
            tui.screen().text()
        );
    }
    tui.keys(&["Enter"]);
    tui.wait_for(FOLLOW);

    let arg = std::fs::read_to_string(&arg_file).unwrap_or_default();
    if !arg
        .trim_end()
        .ends_with(&format!("/.sakusen/logs/{id}/task.log"))
    {
        errorf!(h, "editor opened {arg:?}");
    }
    let logs = h.must_sakusen(&["logs", &id.to_string()]);
    if !logs.contains("edited-via-editor") {
        errorf!(h, "editor edited a copy, log is:\n{logs}");
    }
}

#[test]
fn TestTUILogs_EmptyEditorFallsBackToVi() {
    let h = H::new();
    tui_start(&h);
    h.hook(
        "implementing",
        &format!(
            "printf '#!/bin/bash\\necho vi-fallback-ran\\nread -r _\\n' > \"{bin}/vi\"\nchmod +x \"{bin}/vi\"",
            bin = h.bin_dir
        ),
    );
    tui_completed(&h, "seeded");
    let tui = open_logs(h.tui_with(TuiOpts::default().env("EDITOR", "")), "seeded");
    tui.keys(&["e"]);
    tui.wait_for("vi-fallback-ran");
    tui.keys(&["Enter"]);
    tui.wait_for(FOLLOW);
}

#[test]
fn TestTUILogs_EditorFailureShowsError() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let editor = h.fake_editor("exit 3");
    let tui = open_logs(
        h.tui_with(TuiOpts::default().env("EDITOR", editor)),
        "seeded",
    );
    tui.keys(&["e"]);
    tui.wait_for("Error: editor exited with error:");
}

// A terminal resize cannot be driven through the harness, so the resize behaviour
// is left out.

#[test]
fn TestTUILogs_SwitchingTaskClearsLines() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", "echo marker-of-the-first-task");
    tui_completed(&h, "first");
    h.hook("implementing", "echo marker-of-the-second-task");
    tui_completed(&h, "second");
    let tui = h.tui();
    tui.wait_for("second");

    tui.keys(&["l"]);
    tui.wait_for(FOLLOW);
    tui.wait_for("marker-of-the-second-task");
    tui.keys(&["q"]);
    tui.wait_for(LIST);
    tui.keys(&["j", "l"]);
    tui.wait_for(FOLLOW);
    let screen = tui.wait_for("marker-of-the-first-task");
    if screen.contains("marker-of-the-second-task") {
        errorf!(h, "previous task's lines still shown:\n{}", screen.text());
    }
}

#[test]
fn TestTUILogs_HeaderFollowsTitleUpdates() {
    let h = H::new();
    let id = seed_streaming(&h, "before rename");
    let tui = open_logs(h.tui(), "before rename");
    tui.wait_for(&format!("#{id} before rename"));
    h.mcp().must_call(
        "update_task",
        json!({"task_id": id, "title": "after rename"}),
    );
    tui.wait_for(&format!("#{id} after rename"));
    release(&h, "stream-go");
    release(&h, "stream-end");
}

#[test]
fn TestTUILogs_WrapToggleShowsWholeLine() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", "printf 'clip-head-%0400d-clip-tail\\n' 0");
    tui_completed(&h, "wrapped");
    let tui = open_logs(h.tui(), "wrapped");
    tui.wait_for("clip-head-");
    tui.keys(&["w"]);
    let screen = tui.wait_for("clip-tail");
    let rows = screen.lines().iter().filter(|l| l.contains("0000")).count();
    if rows < 2 {
        errorf!(h, "wrapped line takes {rows} rows:\n{}", screen.text());
    }
    if !screen.contains("FOLLOW wrap") {
        errorf!(h, "footer does not show wrap:\n{}", screen.text());
    }
    tui.keys(&["w"]);
    tui.wait_gone("clip-tail");
}

#[test]
fn TestTUILogs_SearchJumpsAndCycles() {
    let h = H::new();
    let tui = long_log_tui(&h);
    tui.keys(&["/"]);
    tui.wait_for("/█");
    tui.text("logline-000");
    tui.wait_for("/logline-000█");
    tui.keys(&["Enter"]);
    let screen = wait_first_shown(&tui, "first match at the top", 1);
    if !screen.contains("NORMAL /logline-000 [1/9]") {
        errorf!(h, "footer lacks the match indicator:\n{}", screen.text());
    }
    tui.keys(&["n"]);
    let screen = wait_first_shown(&tui, "n moves to the second match", 2);
    tui_expect(&h, &screen, "[2/9]");
    tui.keys(&["N"]);
    wait_first_shown(&tui, "N moves back", 1);
    tui.keys(&["N"]);
    let screen = wait_first_shown(&tui, "N wraps round to the last match", 9);
    tui_expect(&h, &screen, "[9/9]");
    tui.keys(&["n"]);
    let screen = wait_first_shown(&tui, "n wraps round to the first match", 1);
    tui_expect(&h, &screen, "[1/9]");
    tui.keys(&["Escape"]);
    tui.wait_gone("[1/9]");
    tui.wait_for(NORMAL);
    tui.keys(&["Escape"]);
    tui.wait_for(LIST);
}

fn styled_row_of(h: &H, screen: &Screen, text: &str) -> String {
    let row = row_of(h, screen, text);
    screen.styled().lines().nth(row).unwrap_or_default().to_string()
}

#[test]
fn TestTUILogs_StepMarkersTimestampsAndErrorsStyled() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", "echo 'Error: boom-marker'");
    tui_completed(&h, "styled");
    let tui = open_logs(h.tui_with(TuiOpts::default().env("COLORTERM", "truecolor")), "styled");
    let screen = tui.wait_for(LOG_END);
    let marker = styled_row_of(&h, &screen, "=== Step");
    if !has_colour(&marker, 38, STRONG) || !sgr_has_attribute(&marker, 1) {
        errorf!(h, "step marker not strong: {marker:?}");
    }
    let stamp = Regex::new(r"│ \[\d\d:\d\d:\d\d\] ===").expect("valid stamp regex");
    if !stamp.is_match(&screen.lines()[row_of(&h, &screen, "=== Step")]) || !has_colour(&marker, 38, SUBTLE) {
        errorf!(h, "marker row lacks a subtle timestamp: {marker:?}");
    }
    if has_colour(&marker, 38, DANGER) {
        errorf!(h, "a passing step marker is in danger: {marker:?}");
    }
    let error = styled_row_of(&h, &screen, "Error: boom-marker");
    if !has_colour(&error, 38, DANGER) {
        errorf!(h, "error line not in danger: {error:?}");
    }
}

#[test]
fn TestTUILogs_FailedExitMarkerStyled() {
    let h = H::new();
    tui_start(&h);
    tui_failed(&h, "broke");
    let tui = open_logs(h.tui_with(TuiOpts::default().env("COLORTERM", "truecolor")), "broke");
    let screen = tui.wait_for("(exit=1)");
    let marker = styled_row_of(&h, &screen, "(exit=1)");
    if !has_colour(&marker, 38, DANGER) {
        errorf!(h, "failed exit marker not in danger: {marker:?}");
    }
}

#[test]
fn TestTUILogs_WideCharactersKeepTheBorder() {
    for (width, height) in [(80, 24), (120, 40)] {
        let h = H::new();
        tui_start(&h);
        h.hook("implementing", "printf '日本語のログ🚀%.0s' $(seq 1 40); echo");
        tui_completed(&h, "wide");
        let tui = open_logs(h.tui_with(TuiOpts::default().size(width, height)), "wide");
        let screen = tui.wait_for("日本語のログ");
        let row = &screen.lines()[row_of(&h, &screen, "日本語のログ")];
        if !row.ends_with('│') {
            errorf!(h, "{width}x{height}: wide row lost its right border: {row:?}");
        }
    }
}
