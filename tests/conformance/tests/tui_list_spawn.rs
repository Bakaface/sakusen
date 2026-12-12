#![allow(non_snake_case)]
use conformance::prelude::*;

mod tui_support;
use tui_support::*;

const BAR: &str = "█";
const NO_CHANGE: Duration = Duration::from_millis(700);

fn styled_row<'a>(screen: &'a Screen, title: &str) -> &'a str {
    screen
        .styled()
        .lines()
        .find(|line| line.contains(title))
        .unwrap_or("")
}

/// The cursor is only visible as bold text on the select background.
fn is_selected(screen: &Screen, title: &str) -> bool {
    let row = styled_row(screen, title);
    (row.contains("\u{1b}[1m") || row.contains("\u{1b}[1;")) && row.contains("48;")
}

/// A row stands out as the cursor (a background) or a search match (underlined).
fn is_highlighted(screen: &Screen, title: &str) -> bool {
    let row = styled_row(screen, title);
    row.contains("48;") || sgr_has_attribute(row, 4)
}

fn wait_selected(tui: &Tui<'_>, title: &str) -> Screen {
    tui.wait_until(&format!("{title} selected"), |s| is_selected(s, title))
}

fn wait_row_highlight(tui: &Tui<'_>, title: &str, on: bool) -> Screen {
    tui.wait_until(&format!("{title} highlight {on}"), |s| {
        is_highlighted(s, title) == on
    })
}

/// Returns `titles` in the order they appear on screen, top to bottom.
fn on_screen_order(h: &H, screen: &Screen, titles: &[&str]) -> Vec<String> {
    let mut rows: Vec<(usize, String)> = Vec::new();
    for title in titles {
        match screen.lines().iter().position(|l| l.contains(title)) {
            Some(i) => rows.push((i, title.to_string())),
            None => fatalf!(h, "{title} not on screen:\n{}", screen.text()),
        }
    }
    rows.sort();
    rows.into_iter().map(|(_, title)| title).collect()
}

fn wait_for_task(h: &H, id: i64) {
    h.eventually(TUI_WAIT, &format!("task #{id} exists"), || {
        h.sakusen(&["tasks", &id.to_string(), "--json"]).code == 0
    });
}

fn type_input(tui: &Tui<'_>, sigil: &str, text: &str) {
    tui.keys(&[sigil]);
    tui.wait_for(&format!("{sigil}{BAR}"));
    tui_type(tui, text);
    tui.wait_for(&format!("{sigil}{text}{BAR}"));
}

fn submit_input(tui: &Tui<'_>, sigil: &str, text: &str) {
    type_input(tui, sigil, text);
    tui.keys(&["Enter"]);
    tui.wait_gone(&format!("{sigil}{text}{BAR}"));
}

fn three_tasks(h: &H) -> [&'static str; 3] {
    tui_start(h);
    tui_pending(h, "alpha-one");
    tui_pending(h, "beta-two");
    tui_pending(h, "alpha-three");
    ["alpha-one", "beta-two", "alpha-three"]
}

fn stay_on_empty_list(tui: &Tui<'_>) {
    tui.consistently("list unchanged", NO_CHANGE, |s| {
        s.contains("No tasks yet") && !s.contains("Error:") && !s.contains("› new task")
    });
}

/// A config with a fully pinned workflow listed first.
fn pinned_yaml(h: &H) -> String {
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
workflows:
  - name: pinned
    input: "pinned input"
    worktree: false
    steps:
      - name: implementing
        prompt: "Implement the task"
  - name: simple
    steps:
      - name: implementing
        prompt: "Implement the task"
"#
    )
}

fn no_merge_start(h: &H) {
    h.write_config(&tui_yaml(h, "").replace("on_complete: merge", "on_complete: none"));
    h.start_daemon();
}

/// Stops the daemon and waits for the failed refresh to reach the error screen,
/// so it cannot replace the error the next key produces.
fn lose_daemon(h: &H, tui: &Tui<'_>) {
    h.stop_daemon();
    tui.wait_for("Error:");
}

fn session_named_for(h: &H, id: i64) -> String {
    let needle = format!("-{id}-");
    let suffix = format!("-{id}");
    let found = h
        .tmux_sessions()
        .into_iter()
        .find(|s| s != "tui-viewer" && (s.contains(&needle) || s.ends_with(&suffix)));
    match found {
        Some(session) => session,
        None => fatalf!(h, "no session for task #{id}: {:?}", h.tmux_sessions()),
    }
}

fn client_sessions(h: &H) -> String {
    h.tmux(&["list-clients", "-F", "#{client_session}"]).stdout
}

// Attach. The refresh after a detach is indistinguishable from the regular
// poll, so only the list reappearing is asserted.

#[test]
fn TestTUIListSpawn_Attach_NoSelectionDoesNothing() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["t"]);
    stay_on_empty_list(&tui);
}

#[test]
fn TestTUIListSpawn_Attach_MissingSessionReportsError() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "finished");
    let tui = h.tui();
    tui.wait_for("finished");
    tui.keys(&["t"]);
    tui.wait_for(&format!("no tmux session found for task #{id}"));
}

#[test]
fn TestTUIListSpawn_Attach_OutsideTmuxAttachesUntilDetach() {
    let h = H::new();
    tui_start(&h);
    tui_tmux_held(&h, "held");
    let tui = h.tui();
    tui.wait_for("held");
    tui.keys(&["t"]);
    tui.wait_for("tui-pane-marker");
    tui.keys(&["C-b", "d"]);
    tui.wait_gone("tui-pane-marker");
    tui.wait_for("held");
}

#[test]
fn TestTUIListSpawn_Attach_MissingSessionWithTmuxStatusWakes() {
    let h = H::new();
    tui_start(&h);
    let id = tui_tmux_held(&h, "held");
    let session = session_named_for(&h, id);
    h.tmux(&["kill-session", "-t", &format!("={session}")]);
    let tui = h.tui();
    tui.wait_for("held");
    tui.keys(&["t"]);
    tui.wait_gone("held");
    h.eventually(TUI_WAIT, "session recreated", || {
        h.tmux_sessions().contains(&session)
    });
}

#[test]
fn TestTUIListSpawn_Attach_WakeFailureReportsError() {
    let h = H::new();
    tui_start(&h);
    let id = tui_tmux_held(&h, "held");
    let session = session_named_for(&h, id);
    let tui = h.tui();
    tui.wait_for("held");
    lose_daemon(&h, &tui);
    // Killed only once the daemon is gone: a live daemon restores a vanished
    // tmux session, and the TUI would then attach to it.
    h.tmux(&["kill-session", "-t", &format!("={session}")]);
    tui.keys(&["t"]);
    tui.wait_for(&format!("failed to wake tmux session for task #{id}: "));
}

#[test]
fn TestTUIListSpawn_Attach_InsideTmuxSwitchesByDefault() {
    let h = H::new();
    tui_start(&h);
    let id = tui_tmux_held(&h, "held");
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    tui.wait_for("held");
    let session = session_named_for(&h, id);
    tui.keys(&["t"]);
    h.eventually(TUI_WAIT, "client switched to the task session", || {
        client_sessions(&h).contains(&session)
    });
    tui.consistently("TUI keeps running", NO_CHANGE, |s| {
        s.contains("held") && !s.contains("tui-pane-marker")
    });
}

#[test]
fn TestTUIListSpawn_Attach_SwitchFailureReportsError() {
    let h = H::new();
    tui_start(&h);
    tui_tmux_held(&h, "held");
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    tui.wait_for("held");
    h.tmux(&["detach-client", "-s", "tui-viewer"]);
    h.eventually(TUI_WAIT, "viewer client gone", || {
        client_sessions(&h).trim().is_empty()
    });
    tui.keys(&["t"]);
    tui.wait_for("failed to switch to tmux session: ");
}

#[test]
fn TestTUIListSpawn_Attach_InsideTmuxNestRunsUntilDetach() {
    let h = H::new();
    tui_start_with(&h, "tmux_nested_attach_behavior: nest\n");
    tui_tmux_held(&h, "held");
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    tui.wait_for("held");
    tui.keys(&["t"]);
    tui.wait_for("tui-pane-marker");
    if client_sessions(&h).lines().count() != 2 {
        errorf!(h, "clients: {:?}", client_sessions(&h));
    }
    tui.keys(&["C-b", "d"]);
    tui.wait_gone("tui-pane-marker");
    tui.wait_for("held");
}

#[test]
fn TestTUIListSpawn_Attach_NamesSessionFromTaskProject() {
    let h = H::new();
    tui_start(&h);
    let other = h.add_project(&tui_yaml(&h, ""));
    let out = h.sakusen_in(
        &other,
        &["create", "--title", "elsewhere", "--workflow", "tmuxy", "x"],
    );
    if out.code != 0 {
        fatalf!(h, "create in other project: {}", out.stderr);
    }
    h.wait_status(1, "tmux");
    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    tui.wait_for("elsewhere");
    tui.keys(&["t"]);
    tui.wait_for("tui-pane-marker");
}

// Detach branch. The row shows nothing about detachment, so the effect is read
// from the task state.

#[test]
fn TestTUIListSpawn_DetachBranch_RoundTrip() {
    let h = H::new();
    no_merge_start(&h);
    let id = tui_completed(&h, "worked");
    let detached = |want: bool| h.task(id)["worktree_detached"].as_bool().unwrap_or(false) == want;
    let tui = h.tui();
    tui.wait_for("worked");

    tui.keys(&["A"]);
    h.consistently(NO_CHANGE, "A on an attached branch is a no-op", || {
        detached(false) && !tui.screen().contains("Error:")
    });

    tui.keys(&["D"]);
    h.eventually(TUI_WAIT, "branch detached", || detached(true));
    tui.wait_for("worked");

    tui.keys(&["D"]);
    h.consistently(NO_CHANGE, "D on a detached branch is a no-op", || {
        detached(true) && !tui.screen().contains("Error:")
    });

    tui.keys(&["A"]);
    h.eventually(TUI_WAIT, "branch reattached", || detached(false));
    tui.wait_for("worked");
}

#[test]
fn TestTUIListSpawn_DetachBranch_NeedsWorktree() {
    let h = H::new();
    no_merge_start(&h);
    h.must_sakusen(&[
        "create",
        "--title",
        "inplace",
        "--workflow",
        "simple",
        "--no-worktree",
        "x",
    ]);
    h.wait_status(1, "completed");
    let id = 1;
    let tui = h.tui();
    tui.wait_for("inplace");
    tui.keys(&["D"]);
    h.consistently(NO_CHANGE, "D without a worktree is a no-op", || {
        h.task(id)["worktree_detached"] != true && !tui.screen().contains("Error:")
    });
}

// New task and new linked task. The list cannot be open without a connection and a
// project, so those preconditions are not exercised.

#[test]
fn TestTUIListSpawn_NewTask_UsesFirstWorkflow() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.text("from the form");
    tui.wait_for("from the form");
    tui.keys(&["Enter"]);
    wait_for_task(&h, 1);
    if h.task(1)["workflow"] != "simple" {
        errorf!(h, "workflow: {}", h.task(1)["workflow"]);
    }
}

#[test]
fn TestTUIListSpawn_NewTask_UsesSavedDefaultWorkflow() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.keys(&["Tab", "Enter"]);
    tui.wait_for("╭─ workflow ");
    tui.keys(&["Down", "Down"]);
    tui.wait_for("❯ gated");
    tui.keys(&["Enter"]);
    tui.wait_for("workflow ▸ gated");
    tui.keys(&["BTab"]);
    tui.text("second workflow");
    tui.wait_for("second workflow");
    tui.keys(&["Enter"]);
    wait_for_task(&h, 1);
    let saved = h.task(1)["workflow"].as_str().unwrap_or("").to_string();
    if saved != "gated" {
        fatalf!(h, "seed used workflow {saved:?}");
    }
    tui.wait_gone("› new task");
    // The list footer returns once the launch animation ends.
    tui.wait_for("q quit");
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.text("uses the default");
    tui.wait_for("uses the default");
    tui.keys(&["Enter"]);
    wait_for_task(&h, 2);
    if h.task(2)["workflow"] != saved.as_str() {
        errorf!(h, "workflow: {}, want {saved}", h.task(2)["workflow"]);
    }
}

const PINNED_PROMPT: &str = "Create task from \"pinned\" (all fields pinned)?  y yes · n no · e edit";

#[test]
fn TestTUIListSpawn_NewTask_FullyPinnedConfirmsAndSkipsForm() {
    let h = H::new();
    h.write_config(&pinned_yaml(&h));
    h.start_daemon();
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["n"]);
    tui.wait_for(PINNED_PROMPT);
    tui.keys(&["y"]);
    wait_for_task(&h, 1);
    if h.task(1)["input"] != "pinned input" {
        errorf!(h, "input: {}", h.task(1)["input"]);
    }
    if tui.screen().contains("› new task") {
        errorf!(h, "form opened:\n{}", tui.screen().text());
    }
}

#[test]
fn TestTUIListSpawn_NewLinkedTask_FormNamesSelectedTask() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "picked");
    let tui = h.tui();
    tui.wait_for("picked");
    tui.keys(&["N"]);
    tui.wait_for(&format!("› new task › blocks #{id} picked"));
    tui.keys(&["Escape"]);
    tui.wait_gone("› new task");
}

#[test]
fn TestTUIListSpawn_NewLinkedTask_NoSelectionDoesNothing() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["N"]);
    stay_on_empty_list(&tui);
}

fn want_blocks_selected(h: &H, tui: &Tui<'_>, selected: i64, created: i64) {
    wait_for_task(h, created);
    let screen = tui.wait_until("creation settled", |s| {
        s.contains("Error:") || (s.contains("picked") && !s.contains("› new task"))
    });
    if screen.contains("cycle") {
        errorf!(h, "creation reported an error:\n{}", screen.text());
    }
    h.eventually(TUI_WAIT, "new task blocks the selected task", || {
        h.must_sakusen(&["depends-on", "list", &selected.to_string()])
            .split_whitespace()
            .any(|b| b == created.to_string())
    });
}

#[test]
fn TestTUIListSpawn_NewLinkedTask_NewTaskBlocksSelected() {
    let h = H::new();
    tui_start(&h);
    let selected = tui_pending(&h, "picked");
    let tui = h.tui();
    tui.wait_for("picked");
    tui.keys(&["N"]);
    tui.wait_for("› new task › blocks");
    tui.text("linked work");
    tui.wait_for("linked work");
    tui.keys(&["Enter"]);
    want_blocks_selected(&h, &tui, selected, selected + 1);
}

#[test]
fn TestTUIListSpawn_NewLinkedTask_FullyPinnedBlocksSelected() {
    let h = H::new();
    h.write_config(&pinned_yaml(&h));
    h.start_daemon();
    let selected = tui_pending(&h, "picked");
    let tui = h.tui();
    tui.wait_for("picked");
    tui.keys(&["N"]);
    tui.wait_for(PINNED_PROMPT);
    tui.keys(&["y"]);
    want_blocks_selected(&h, &tui, selected, selected + 1);
}

// Branch picker. `gg` and `G` movement is not asserted, as the entry's change makes
// both letters filter text. Only `TestTUIListSpawn_BranchPicker_GTypedIntoFilter`
// covers them.

/// The rows inside the popover box, and whether each has the cursor.
fn picker_rows(screen: &Screen) -> Vec<(String, bool)> {
    let lines = screen.lines();
    let start = lines
        .iter()
        .position(|l| l.contains("Select Branch"))
        .map_or(0, |i| i + 1);
    lines[start..]
        .iter()
        .take_while(|l| !l.contains("type to filter"))
        .filter_map(|l| {
            let (_, rest) = l.split_once('│')?;
            let (inside, _) = rest.rsplit_once('│')?;
            Some(inside.trim().to_string())
        })
        .filter(|l| !l.is_empty() && !l.contains("filter:"))
        .map(|l| (l.trim_start_matches('❯').trim().to_string(), l.starts_with('❯')))
        .collect()
}

fn wait_cursor(tui: &Tui<'_>, index: usize) -> Screen {
    tui.wait_until(&format!("picker cursor on row {index}"), |s| {
        picker_rows(s).get(index).is_some_and(|(_, on)| *on)
    })
}

// The current branch is not offered, so these are every row in the picker.
const BRANCHES: [&str; 7] = [
    "alpha-one",
    "alpha-two",
    "beta-one",
    "beta-two",
    "delta-one",
    "delta-two",
    "delta-three",
];

fn seed_branches(h: &H) {
    for branch in BRANCHES {
        h.must_git(&["branch", branch]);
    }
}

fn open_picker(tui: &Tui<'_>) {
    tui.keys(&["b"]);
    tui.wait_for(" Select Branch ");
    tui.wait_for("type to filter · enter select · esc cancel");
}

#[test]
fn TestTUIListSpawn_BranchPicker_FilterAndCancel() {
    let h = H::new();
    tui_start(&h);
    seed_branches(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    open_picker(&tui);
    tui.wait_for("delta-one");

    tui_type(&tui, "BTW");
    tui.wait_for(&format!("filter: BTW{BAR}"));
    let filtered = tui.wait_until("filter narrows to one row", |s| picker_rows(s).len() == 1);
    if !filtered.contains("beta-two") {
        errorf!(h, "in-order match:\n{}", filtered.text());
    }
    wait_cursor(&tui, 0);

    tui.keys(&["BSpace"]);
    tui.wait_for(&format!("filter: BT{BAR}"));
    tui_type(&tui, "zzz");
    tui.wait_for("no matching branches");
    tui.keys(&["Enter"]);
    tui.consistently("enter on an empty list stays", NO_CHANGE, |s| {
        s.contains("no matching branches")
    });

    tui.keys(&["Escape"]);
    tui.wait_gone(" Select Branch ");
    tui.wait_for("No tasks yet");
    if h.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(h, "cancelled picker created a task");
    }
}

#[test]
fn TestTUIListSpawn_BranchPicker_MovementKeys() {
    let h = H::new();
    tui_start(&h);
    seed_branches(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    open_picker(&tui);
    tui.wait_for("delta-one");
    wait_cursor(&tui, 0);

    for (forward, back) in [("Down", "Up"), ("C-j", "C-k"), ("C-n", "C-p")] {
        tui.keys(&[forward]);
        wait_cursor(&tui, 1);
        tui.keys(&[back]);
        wait_cursor(&tui, 0);
    }
    tui.keys(&["Up"]);
    tui.consistently("up clamps at the top", Duration::from_millis(300), |s| {
        picker_rows(s).first().is_some_and(|(_, on)| *on)
    });

    // Seven branches move three rows per half page.
    tui.keys(&["C-d"]);
    wait_cursor(&tui, 3);
    tui.keys(&["NPage"]);
    wait_cursor(&tui, 6);
    tui.keys(&["NPage"]);
    tui.consistently("page down clamps", Duration::from_millis(300), |s| {
        picker_rows(s).get(6).is_some_and(|(_, on)| *on)
    });
    tui.keys(&["C-u"]);
    wait_cursor(&tui, 3);
    tui.keys(&["PPage"]);
    wait_cursor(&tui, 0);
}

#[test]
fn TestTUIListSpawn_BranchPicker_VisibleRowsScroll() {
    let h = H::new();
    tui_start(&h);
    seed_branches(&h);
    let tui = h.tui_with(TuiOpts::default().size(80, 12));
    tui.wait_for("No tasks yet");
    open_picker(&tui);
    let first = tui.wait_until("rows drawn", |s| !picker_rows(s).is_empty());
    if picker_rows(&first).len() != 5 {
        errorf!(h, "visible rows:\n{}", first.text());
    }
    let top = picker_rows(&first)[0].0.clone();
    for _ in 0..6 {
        tui.keys(&["Down"]);
    }
    let scrolled = tui.wait_until("cursor at the last row", |s| {
        picker_rows(s).last().is_some_and(|(_, on)| *on) && !s.contains(&top)
    });
    if picker_rows(&scrolled).len() != 5 {
        errorf!(h, "visible rows:\n{}", scrolled.text());
    }
}

#[test]
fn TestTUIListSpawn_BranchPicker_EnterCreatesDirectTmuxTask() {
    let h = H::new();
    // A direct session needs a tmux-mode default agent.
    h.write_config(&tui_yaml(&h, "").replace("default_agent: stub", "default_agent: tm"));
    h.start_daemon();
    seed_branches(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    open_picker(&tui);
    tui_type(&tui, "betwo");
    tui.wait_until("filter narrows to one row", |s| picker_rows(s).len() == 1);
    tui.keys(&["Enter"]);
    tui.wait_gone(" Select Branch ");
    wait_for_task(&h, 1);
    h.wait_status(1, "tmux");
    if h.task(1)["branch"] != "beta-two" {
        errorf!(h, "branch: {}", h.task(1)["branch"]);
    }
    if h.task(1)["worktree"] != true {
        errorf!(h, "worktree: {}", h.task(1)["worktree"]);
    }
}

#[test]
fn TestTUIListSpawn_BranchPicker_CreateFailureReportsError() {
    let h = H::new();
    tui_start(&h);
    seed_branches(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    open_picker(&tui);
    tui_type(&tui, "betwo");
    tui.wait_until("filter narrows to one row", |s| picker_rows(s).len() == 1);
    lose_daemon(&h, &tui);
    tui.keys(&["Enter"]);
    tui.wait_for("failed to create branch task: ");
}

#[test]
fn TestTUIListSpawn_BranchPicker_NoBranchesReportsError() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["b"]);
    tui.wait_for("no local branches found");
}

#[test]
fn TestTUIListSpawn_BranchPicker_ListFailureReportsError() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    h.write_file(".git/HEAD", "not a ref\n");
    tui.keys(&["b"]);
    tui.wait_for("failed to list branches: ");
}

#[test]
fn TestTUIListSpawn_BranchPicker_GTypedIntoFilter() {
    let h = H::new();
    tui_start(&h);
    h.must_git(&["branch", "gamma-one"]);
    h.must_git(&["branch", "Gadget-two"]);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    open_picker(&tui);
    tui.wait_for("gamma-one");
    tui.keys(&["g"]);
    tui.wait_for(&format!("filter: g{BAR}"));
    tui.keys(&["G"]);
    tui.wait_for(&format!("filter: gG{BAR}"));
}

#[test]
fn TestTUIListSpawn_Search_InputEditing() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");

    type_input(&tui, "/", "al");
    tui.keys(&["BSpace"]);
    tui.wait_for(&format!("/a{BAR}"));
    tui.keys(&["BSpace"]);
    tui.wait_gone(&format!("/{BAR}"));
    tui.wait_for("n new task");

    type_input(&tui, "?", "one two");
    tui.keys(&["C-w"]);
    tui.wait_for(&format!("?one {BAR}"));
    tui.keys(&["C-w"]);
    tui.wait_gone(&format!("?{BAR}"));
    tui.wait_for("n new task");

    type_input(&tui, "/", "alpha");
    tui.keys(&["Escape"]);
    tui.wait_gone(&format!("/alpha{BAR}"));
    tui.wait_for("n new task");
}

#[test]
fn TestTUIListSpawn_Search_ForwardMovesAndWraps() {
    let h = H::new();
    let titles = three_tasks(&h);
    let tui = h.tui();
    let screen = tui.wait_for("alpha-three");
    let order = on_screen_order(&h, &screen, &titles);
    let alphas: Vec<&String> = order.iter().filter(|t| t.contains("alpha")).collect();

    submit_input(&tui, "/", "ALPHA");
    let screen = wait_selected(&tui, alphas[0]);
    for title in &alphas {
        if !is_highlighted(&screen, title) {
            errorf!(
                h,
                "{title} not highlighted: {:?}",
                styled_row(&screen, title)
            );
        }
    }
    if is_highlighted(&screen, "beta-two") {
        errorf!(
            h,
            "beta-two highlighted: {:?}",
            styled_row(&screen, "beta-two")
        );
    }

    tui.keys(&["n"]);
    wait_selected(&tui, alphas[1]);
    tui.keys(&["n"]);
    wait_selected(&tui, alphas[0]);
    tui.keys(&["N"]);
    wait_selected(&tui, alphas[1]);
    if tui.screen().contains("› new task") {
        errorf!(h, "n opened a form while matches exist");
    }
}

#[test]
fn TestTUIListSpawn_Search_BackwardJumpsToLastAndReverses() {
    let h = H::new();
    let titles = three_tasks(&h);
    let tui = h.tui();
    let screen = tui.wait_for("alpha-three");
    let order = on_screen_order(&h, &screen, &titles);
    let alphas: Vec<&String> = order.iter().filter(|t| t.contains("alpha")).collect();

    // Wraps from the top row to the last match unless the top row itself matches.
    wait_selected(&tui, &order[0]);
    submit_input(&tui, "?", "alpha");
    let expected = if order[0].contains("alpha") {
        alphas[0]
    } else {
        alphas[1]
    };
    wait_selected(&tui, expected);
    let next = if expected == alphas[0] {
        alphas[1]
    } else {
        alphas[0]
    };
    tui.keys(&["n"]);
    wait_selected(&tui, next);
    tui.keys(&["N"]);
    wait_selected(&tui, expected);
}

#[test]
fn TestTUIListSpawn_Search_NoMatchKeepsCursorAndCounterShows() {
    let h = H::new();
    let titles = three_tasks(&h);
    let tui = h.tui();
    let screen = tui.wait_for("alpha-three");
    let order = on_screen_order(&h, &screen, &titles);
    wait_selected(&tui, &order[0]);

    tui.keys(&["j"]);
    wait_selected(&tui, &order[1]);
    submit_input(&tui, "/", "zzz-nothing");
    tui.consistently("no match keeps the cursor", NO_CHANGE, |s| {
        is_selected(s, &order[1])
    });

    submit_input(&tui, "/", "alpha");
    tui.keys(&["/"]);
    tui.wait_for_re(&format!(r"/{BAR} \[\d+/2\]"));
    tui.keys(&["Enter"]);
    tui.consistently("empty query keeps matches", NO_CHANGE, |s| {
        order
            .iter()
            .filter(|t| t.contains("alpha"))
            .all(|t| is_highlighted(s, t))
    });
}

#[test]
fn TestTUIListSpawn_Search_MatchesInputWithoutTitle() {
    let h = H::new();
    tui_start(&h);
    h.must_sakusen(&[
        "create",
        "--workflow",
        "simple",
        "--not-before",
        "2099-01-01T00:00:00Z",
        "needle in the input",
    ]);
    h.wait_status(1, "pending");
    tui_pending(&h, "other-title");
    let tui = h.tui();
    tui.wait_for("needle in the input");
    submit_input(&tui, "/", "needle");
    wait_selected(&tui, "needle in the input");
}

#[test]
fn TestTUIListSpawn_Search_EscapeAndNohClearHighlights() {
    let h = H::new();
    let titles = three_tasks(&h);
    let tui = h.tui();
    let screen = tui.wait_for("alpha-three");
    let order = on_screen_order(&h, &screen, &titles);
    let alphas: Vec<&String> = order.iter().filter(|t| t.contains("alpha")).collect();

    submit_input(&tui, "/", "alpha");
    let cursor = alphas[0];
    let unselected = alphas[1];
    wait_selected(&tui, cursor);
    wait_row_highlight(&tui, unselected, true);

    // Cancelling input keeps highlights; clearing them happens on the list.
    type_input(&tui, "/", "beta");
    tui.keys(&["Escape"]);
    tui.wait_gone(&format!("/beta{BAR}"));
    wait_row_highlight(&tui, unselected, true);

    tui.keys(&["Escape"]);
    wait_row_highlight(&tui, unselected, false);
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.keys(&["Escape"]);
    tui.wait_gone("› new task");

    submit_input(&tui, "/", "alpha");
    wait_row_highlight(&tui, unselected, true);
    submit_input(&tui, ":", "noh");
    wait_row_highlight(&tui, unselected, false);
    tui.keys(&["N"]);
    tui.wait_for("› new task › blocks");
}

#[test]
fn TestTUIListSpawn_Search_OtherKeyEndsSearch() {
    let h = H::new();
    let titles = three_tasks(&h);
    let tui = h.tui();
    let screen = tui.wait_for("alpha-three");
    let order = on_screen_order(&h, &screen, &titles);
    let alphas: Vec<&String> = order.iter().filter(|t| t.contains("alpha")).collect();

    submit_input(&tui, "/", "alpha");
    wait_selected(&tui, alphas[0]);
    wait_row_highlight(&tui, alphas[1], true);
    tui.keys(&["j"]);
    wait_row_highlight(&tui, alphas[1], false);
    tui.wait_for("n new task");
    tui.keys(&["n"]);
    tui.wait_for("› new task");
}

#[test]
fn TestTUIListSpawn_Search_ActiveStateShownInFooter() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-three");

    submit_input(&tui, "/", "alpha");
    let screen = tui.wait_for("/alpha [1/2]");
    if !screen.contains("n next match") || screen.contains("n new task") {
        errorf!(h, "footer should show the search keys:\n{}", screen.text());
    }
    tui.keys(&["n"]);
    tui.wait_for("/alpha [2/2]");
    tui.keys(&["Escape"]);
    tui.wait_gone("/alpha [");
    tui.wait_for("n new task");
}

#[test]
fn TestTUIListSpawn_Search_EndsWhenARefreshRemovesEveryMatch() {
    let h = H::new();
    tui_start(&h);
    let one = tui_pending(&h, "alpha-one");
    let two = tui_pending(&h, "alpha-two");
    tui_pending(&h, "beta-three");
    let tui = h.tui();
    tui.wait_for("alpha-two");

    submit_input(&tui, "/", "alpha");
    tui.wait_for("/alpha [1/2]");
    for id in [one, two] {
        h.must_sakusen(&["edit", &id.to_string(), "--title", &format!("gamma-{id}")]);
    }
    tui.wait_gone("/alpha [");
    tui.wait_for("n new task");
    tui.keys(&["n"]);
    tui.wait_for("› new task");
}

#[test]
fn TestTUIListSpawn_Command_InputEditing() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");

    type_input(&tui, ":", "ab");
    tui.keys(&["BSpace"]);
    tui.wait_for(&format!(":a{BAR}"));
    tui.keys(&["BSpace"]);
    tui.wait_gone(&format!(":{BAR}"));
    tui.wait_for("n new task");

    type_input(&tui, ":", "one two");
    tui.keys(&["C-w"]);
    tui.wait_for(&format!(":one {BAR}"));
    tui.keys(&["C-w"]);
    tui.wait_gone(&format!(":{BAR}"));
    tui.wait_for("n new task");

    type_input(&tui, ":", "whatever");
    tui.keys(&["Escape"]);
    tui.wait_gone(&format!(":whatever{BAR}"));
    tui.wait_for("n new task");

    tui.keys(&[":"]);
    tui.wait_for(&format!(":{BAR}"));
    tui_type(&tui, "   ");
    tui.keys(&["Enter"]);
    tui.wait_for("n new task");
    tui.consistently("blank input does nothing", NO_CHANGE, |s| {
        !s.contains("Error:") && s.contains("alpha-one")
    });
}

#[test]
fn TestTUIListSpawn_Command_UnknownReportsError() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");
    submit_input(&tui, ":", "frobnicate");
    tui.wait_for("unknown command: frobnicate");
}

#[test]
fn TestTUIListSpawn_Command_LineNumberMovesCursor() {
    let h = H::new();
    let titles = three_tasks(&h);
    let tui = h.tui();
    let screen = tui.wait_for("alpha-three");
    let order = on_screen_order(&h, &screen, &titles);
    wait_selected(&tui, &order[0]);

    submit_input(&tui, ":", "2");
    wait_selected(&tui, &order[1]);
    submit_input(&tui, ":", "99");
    tui.consistently("past the end keeps the cursor", NO_CHANGE, |s| {
        is_selected(s, &order[1])
    });
    tui.keys(&["3"]);
    tui.consistently("number keys do not move the cursor", NO_CHANGE, |s| {
        is_selected(s, &order[1])
    });
    submit_input(&tui, ":", "3");
    wait_selected(&tui, &order[2]);
}

#[test]
fn TestTUIListSpawn_Command_TabCompletesRunTaskAndRunRoutine() {
    let h = H::new();
    let top = "routines:\n  - name: nightly-sweep\n    workflow: simple\n    every: 1h\n";
    tui_start_with(&h, top);
    let tui = h.tui();
    tui.wait_for("No tasks yet");

    type_input(&tui, ":", "RunTask");
    tui.keys(&["Tab"]);
    tui.wait_for(&format!(":RunTask {BAR}"));
    tui_type(&tui, "si");
    tui.keys(&["Tab"]);
    tui.wait_for(&format!(":RunTask simple{BAR}"));
    tui.keys(&["C-w"]);
    tui.wait_for(&format!(":RunTask {BAR}"));
    tui_type(&tui, "m");
    tui.keys(&["Tab"]);
    tui.wait_for(&format!(":RunTask merge-failing{BAR}"));
    tui.keys(&["Escape"]);
    tui.wait_gone(&format!(":RunTask merge-failing{BAR}"));

    type_input(&tui, ":", "RunRoutine");
    tui.keys(&["Tab"]);
    tui.wait_for(&format!(":RunRoutine {BAR}"));
    tui_type(&tui, "NIGHT");
    tui.keys(&["Tab"]);
    tui.wait_for(&format!(":RunRoutine nightly-sweep{BAR}"));
}

#[test]
fn TestTUIListSpawn_Command_TabCompletesHiddenAndLongestPrefix() {
    let h = H::new();
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: "{stub}"
workflows:
  - name: shown
    steps:
      - name: one
        prompt: "p"
  - name: deploy-prod
    hidden: true
    steps:
      - name: one
        prompt: "p"
  - name: deploy-preview
    hidden: true
    steps:
      - name: one
        prompt: "p"
"#
    ));
    h.start_daemon();
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    type_input(&tui, ":", "RunTask de");
    tui.keys(&["Tab"]);
    tui.wait_for(&format!(":RunTask deploy-pr{BAR}"));
}

#[test]
fn TestTUIListSpawn_Command_ActionVerbRuns() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "long job");
    let tui = h.tui();
    tui.wait_for("long job");
    submit_input(&tui, ":", &format!("stop {id}"));
    let screen = tui.wait_until("verb outcome", |s| {
        s.contains("unknown action") || h.task(id)["status"] != "running"
    });
    if screen.contains("unknown action") {
        errorf!(h, "action verb failed:\n{}", screen.text());
    }
    tui_release_hold(&h);
}

fn history_shows(tui: &Tui<'_>, sigil: &str, text: &str) {
    tui.wait_for(&format!("{sigil}{text}{BAR}"));
}

#[test]
fn TestTUIListSpawn_History_NavigatesAndRemembersDraft() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");

    submit_input(&tui, ":", "1");
    submit_input(&tui, ":", "2");
    type_input(&tui, ":", "draft");
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "2");
    tui.keys(&["C-p"]);
    history_shows(&tui, ":", "1");
    tui.keys(&["Up"]);
    tui.consistently("stops at the oldest", NO_CHANGE, |s| {
        s.contains(&format!(":1{BAR}"))
    });
    tui.keys(&["Down"]);
    history_shows(&tui, ":", "2");
    tui.keys(&["C-n"]);
    history_shows(&tui, ":", "draft");
}

#[test]
fn TestTUIListSpawn_History_DeduplicatesConsecutiveOnly() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");

    submit_input(&tui, ":", "1");
    submit_input(&tui, ":", "2");
    submit_input(&tui, ":", "2");
    submit_input(&tui, ":", "1");
    tui.keys(&[":"]);
    tui.wait_for(&format!(":{BAR}"));
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "1");
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "2");
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "1");
    tui.keys(&["Up"]);
    tui.consistently("three entries in all", NO_CHANGE, |s| {
        s.contains(&format!(":1{BAR}"))
    });
}

#[test]
fn TestTUIListSpawn_History_SeparateForSearchAndCommand() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");

    submit_input(&tui, ":", "2");
    submit_input(&tui, "/", "alpha");
    tui.keys(&["/"]);
    tui.wait_for(&format!("/{BAR}"));
    tui.keys(&["Up"]);
    history_shows(&tui, "/", "alpha");
    tui.keys(&["Up"]);
    tui.consistently("search history holds one entry", NO_CHANGE, |s| {
        s.contains(&format!("/alpha{BAR}"))
    });
    tui.keys(&["Escape"]);
    tui.wait_gone(&format!("/alpha{BAR}"));

    tui.keys(&[":"]);
    tui.wait_for(&format!(":{BAR}"));
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "2");
}

#[test]
fn TestTUIListSpawn_History_EscapeResetsNavigation() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");

    submit_input(&tui, ":", "1");
    submit_input(&tui, ":", "2");
    type_input(&tui, ":", "draft");
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "2");
    tui.keys(&["Escape"]);
    tui.wait_gone(&format!(":2{BAR}"));

    tui.keys(&[":"]);
    tui.wait_for(&format!(":{BAR}"));
    tui.keys(&["Down"]);
    tui.consistently("no draft to return to", NO_CHANGE, |s| {
        s.contains(&format!(":{BAR}"))
    });
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "2");
    tui.keys(&["Up"]);
    history_shows(&tui, ":", "1");
}

#[test]
fn TestTUIListSpawn_History_KeepsFiftyEntries() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");

    for n in 1..=51 {
        submit_input(&tui, ":", &n.to_string());
    }
    tui.keys(&[":"]);
    tui.wait_for(&format!(":{BAR}"));
    for n in (2..=51).rev() {
        tui.keys(&["Up"]);
        history_shows(&tui, ":", &n.to_string());
    }
    tui.keys(&["Up"]);
    tui.consistently("oldest kept entry is the second", NO_CHANGE, |s| {
        s.contains(&format!(":2{BAR}"))
    });
}

#[test]
fn TestTUIListSpawn_History_NotKeptAcrossSessions() {
    let h = H::new();
    three_tasks(&h);
    let tui = h.tui();
    tui.wait_for("alpha-one");
    submit_input(&tui, ":", "2");
    tui.keys(&["q"]);
    tui.wait_exited();

    let second = h.tui();
    second.wait_for("alpha-one");
    second.keys(&[":"]);
    second.wait_for(&format!(":{BAR}"));
    second.keys(&["Up"]);
    second.consistently("new session has no history", NO_CHANGE, |s| {
        s.contains(&format!(":{BAR}"))
    });
}
