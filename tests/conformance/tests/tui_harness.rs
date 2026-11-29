#![allow(non_snake_case)]
use conformance::harness::{ASSERTION_MARKER, PANIC_MARKER, SETUP_MARKER};
use conformance::prelude::*;

mod tui_support;
use tui_support::*;

fn task_session(h: &H) -> String {
    let found = h.tmux_sessions().into_iter().find(|s| s != "tui-viewer");
    match found {
        Some(session) => session,
        None => fatalf!(h, "no task tmux session: {:?}", h.tmux_sessions()),
    }
}

#[test]
fn TestTUIHarness_StartKeysAndWait() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");

    let tui = h.tui();
    let first = tui.wait_for("seeded");
    if first.lines().len() != 40 {
        errorf!(h, "captured {} rows, want 40", first.lines().len());
    }
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.text("typed literally");
    tui.wait_for("typed literally");
    tui.keys(&["Escape"]);
    tui.wait_gone("› new task");
    tui.wait_for_re("seed.d");
    tui.consistently("list stays", Duration::from_millis(300), |s| {
        s.contains("seeded")
    });
}

#[test]
fn TestTUIHarness_EmptyListAtCustomSize() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui_with(TuiOpts::default().size(80, 24).cwd(&h.project_dir));
    let screen = tui.wait_for("No tasks yet");
    if screen.lines().len() != 24 {
        errorf!(h, "captured {} rows, want 24", screen.lines().len());
    }
}

#[test]
fn TestTUIHarness_StyledCaptureHasSequences() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let screen = h.tui().wait_for("seeded");
    if !screen.styled().contains('\u{1b}') {
        errorf!(
            h,
            "styled capture has no escape sequences:\n{:?}",
            screen.styled()
        );
    }
    if screen.text().contains('\u{1b}') {
        errorf!(h, "plain capture has escape sequences");
    }
}

#[test]
fn TestTUIHarness_ExitScreenAfterQuit() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["q"]);
    let screen = tui.wait_exited();
    if !screen.contains("Pane is dead (status 0)") {
        errorf!(h, "exit screen:\n{}", screen.text());
    }
}

#[test]
fn TestTUIHarness_NoDaemonIsObservableWithoutWaiting() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let tui = h.tui_with(TuiOpts::default().no_wait());
    tui.wait_until("something drawn", |s| !s.text().trim().is_empty());
}

#[test]
fn TestTUIHarness_FailedWaitIsAnAssertion() {
    let h = H::new();
    let (code, _, stderr) = h.crash_fixture("tui-wait-timeout").wait();
    if code == 0 {
        errorf!(h, "fixture exited 0");
    }
    if !stderr.contains(ASSERTION_MARKER) || !stderr.contains("last screen:") {
        errorf!(h, "missing assertion and last screen in stderr: {stderr}");
    }
    if stderr.contains(SETUP_MARKER) || stderr.contains(PANIC_MARKER) {
        errorf!(h, "wrong failure class in stderr: {stderr}");
    }
}

#[test]
fn TestTUIHarness_ClipboardShimCapturesYank() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["Enter"]);
    tui.wait_for("seeded input");
    tui.keys(&["y", "d"]);
    tui.wait_for("Copied input");
    h.eventually(TUI_WAIT, "clipboard receives the input", || {
        h.clipboard().contains("seeded input")
    });
}

#[test]
fn TestTUIHarness_FakeEditorFillsForm() {
    let h = H::new();
    tui_start(&h);
    let editor = h.fake_editor("echo from-fake-editor > \"$1\"");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.keys(&["C-g"]);
    tui.wait_for("from-fake-editor");
}

#[test]
fn TestTUIHarness_AttachWithoutTmux() {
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
fn TestTUIHarness_AttachNested() {
    let h = H::new();
    tui_start_with(&h, "tmux_nested_attach_behavior: nest\n");
    tui_tmux_held(&h, "held");
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    tui.wait_for("held");
    tui.keys(&["t"]);
    tui.wait_for("tui-pane-marker");
    tui.keys(&["C-b", "d"]);
    tui.wait_gone("tui-pane-marker");
    tui.wait_for("held");
}

#[test]
fn TestTUIHarness_AttachSwitchMovesClient() {
    let h = H::new();
    tui_start(&h);
    tui_tmux_held(&h, "held");
    let tui = h.tui_with(TuiOpts::default().inside_tmux());
    tui.wait_for("held");
    let session = task_session(&h);
    tui.keys(&["t"]);
    h.eventually(TUI_WAIT, "client switched to the task session", || {
        h.tmux(&["list-clients", "-F", "#{client_session}"])
            .stdout
            .contains(&session)
    });
    tui.wait_for("held");
    if tui.screen().contains("tui-pane-marker") {
        errorf!(h, "TUI pane shows the attached session");
    }
}

#[test]
fn TestTUIHarness_RecipesReachTheirStates() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "done");
    tui_failed(&h, "broken");
    tui_merge_failed(&h, "unmerged");
    tui_awaiting_approval(&h, "gated");
    tui_pending(&h, "later");
    tui_tmux_held(&h, "paned");
    tui_running(&h, "holding");
    let tui = h.tui();
    tui.wait_for("done");
    tui.wait_for("holding");
    tui_release_hold(&h);
}
