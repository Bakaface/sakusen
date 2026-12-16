#![allow(non_snake_case)]
//! Screen layout snapshots, excluded from default runs. `--tui-layout` runs them.
use conformance::prelude::*;

mod tui_support;
use tui_support::*;

const SIZES: [(u32, u32); 2] = [(120, 40), (80, 24)];
const EMPTY: &str = "No tasks yet";
const TITLE: &str = "seeded";

/// Starts the TUI at each size, brings it to the screen with `open`, and
/// compares the result with the golden `name`.
fn snapshot(h: &H, name: &str, open: impl Fn(&Tui<'_>)) {
    for (width, height) in SIZES {
        let tui = h.tui_with(TuiOpts::default().size(width, height));
        open(&tui);
        tui.golden(name);
    }
}

fn seed_one(h: &H) {
    tui_start(h);
    tui_completed(h, TITLE);
}

#[test]
fn TestTUILayout_EmptyList() {
    let h = H::new();
    tui_start(&h);
    snapshot(&h, "empty-list", |tui| {
        tui.wait_for(EMPTY);
    });
}

/// Too narrow for the project name and the worker usage: the usage goes.
#[test]
fn TestTUILayout_NarrowHeader() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui_with(TuiOpts::default().size(26, 12));
    tui.wait_for(EMPTY);
    tui.golden("narrow-header");
}

#[test]
fn TestTUILayout_PopulatedList() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "pending task");
    tui_awaiting_approval(&h, "approval task");
    tui_completed(&h, "completed task");
    tui_failed(&h, "failed task");
    snapshot(&h, "populated-list", |tui| {
        tui.wait_for("pending task");
        tui.wait_for("failed task");
    });
}

#[test]
fn TestTUILayout_TaskInfo() {
    let h = H::new();
    seed_one(&h);
    snapshot(&h, "task-info", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["Enter"]);
        // The branch diagram arrives on a later tick.
        tui.wait_for("merged ✓");
    });
}

/// A modified tracked file, a new nested file and a line wider than 80 cells.
/// Ignoring the agent output log keeps it out of the untracked files.
const DIFF_SEED: &str = r#"printf '.sakusen-output.log\n' >> .gitignore
mkdir -p .github/workflows
printf 'name: ci\non: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n' > .github/workflows/ci.yml
printf 'short line\n%s\n' "$(printf 'wide%.0s' $(seq 1 30))" > wide.txt
"#;

#[test]
fn TestTUILayout_DiffView() {
    let h = H::new();
    tui_start(&h);
    tui_running_after(&h, TITLE, DIFF_SEED);
    snapshot(&h, "diff-view", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["Enter"]);
        tui.wait_for("Created:");
        tui.keys(&["g", "d"]);
        tui.wait_for("ci.yml");
        tui.wait_for("esc/q back");
    });
}

#[test]
fn TestTUILayout_Logs() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", "echo layout-log-line");
    tui_completed(&h, TITLE);
    snapshot(&h, "logs", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["l"]);
        tui.wait_for("=== Finalization completed ===");
    });
}

#[test]
fn TestTUILayout_NewTaskForm() {
    let h = H::new();
    tui_start(&h);
    snapshot(&h, "new-task-form", |tui| {
        tui.wait_for(EMPTY);
        tui.keys(&["n"]);
        tui.wait_for("› new task");
        tui.wait_for("Input for the agent...");
    });
}

#[test]
fn TestTUILayout_ComposerAdvanced() {
    let h = H::new();
    tui_start(&h);
    snapshot(&h, "composer-advanced", |tui| {
        tui.wait_for(EMPTY);
        tui.keys(&["n"]);
        tui.wait_for("› new task");
        tui.keys(&["M-a"]);
        tui.wait_for("── advanced");
    });
}

#[test]
fn TestTUILayout_ComposerPopover() {
    let h = H::new();
    tui_start(&h);
    snapshot(&h, "composer-popover", |tui| {
        tui.wait_for(EMPTY);
        tui.keys(&["n"]);
        tui.wait_for("› new task");
        tui.keys(&["Tab", "Enter"]);
        tui.wait_for("╭─ workflow ");
    });
}

#[test]
fn TestTUILayout_ComposerContinue() {
    let h = H::new();
    seed_one(&h);
    snapshot(&h, "composer-continue", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["c"]);
        tui.wait_for("continue #");
        tui.wait_for("Input for the agent...");
    });
}

#[test]
fn TestTUILayout_PriorityPopover() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, TITLE);
    snapshot(&h, "priority-popover", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["p"]);
        tui.wait_for("╭─ Select Priority ");
    });
}

#[test]
fn TestTUILayout_ListHelp() {
    let h = H::new();
    seed_one(&h);
    snapshot(&h, "list-help", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["C-h"]);
        tui.wait_for("Press ctrl+h or esc to close");
    });
}

#[test]
fn TestTUILayout_ConfirmPrompt() {
    let h = H::new();
    seed_one(&h);
    snapshot(&h, "confirm-prompt", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["d", "d"]);
        tui.wait_for("y yes · n no");
    });
}

#[test]
fn TestTUILayout_PinnedConfirmPrompt() {
    let h = H::new();
    let pinned = "workflows:\n  - {name: pinned, input: \"pinned text\", worktree: false, steps: [{name: a, prompt: \"A\"}]}\n";
    h.write_config(&tui_yaml(&h, "").replacen("workflows:\n", pinned, 1));
    h.start_daemon();
    snapshot(&h, "pinned-confirm-prompt", |tui| {
        tui.wait_for(EMPTY);
        tui.keys(&["n"]);
        tui.wait_for("y yes · n no · e edit");
    });
}

#[test]
fn TestTUILayout_Selector() {
    let h = H::new();
    tui_start(&h);
    h.must_git(&["branch", "layout-branch"]);
    tui_pending(&h, TITLE);
    snapshot(&h, "selector", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&["b"]);
        tui.wait_for(" Select Branch ");
        tui.wait_for("layout-branch");
    });
}

#[test]
fn TestTUILayout_CommandLine() {
    let h = H::new();
    seed_one(&h);
    snapshot(&h, "command-line", |tui| {
        tui.wait_for(TITLE);
        tui.keys(&[":"]);
        tui.wait_for(":█");
    });
}

#[test]
fn TestTUILayout_Routines() {
    let h = H::new();
    tui_start_with(
        &h,
        "routines:\n  - {name: nightly, workflow: simple, cadence: \"0 3 1 1 *\"}\n  - {name: manual, workflow: simple, description: \"Run by hand\"}\n",
    );
    snapshot(&h, "routines", |tui| {
        tui.wait_for(EMPTY);
        tui.keys(&["P"]);
        tui.wait_for("nightly");
    });
}

/// A follow-up chain under a finished origin, then a fanout tree two levels
/// deep. The follow-ups come first: the running leaves hold the worker slots.
fn seed_task_tree(h: &H) {
    tui_start_tree(h);
    let origin = tui_completed(h, "follow-up origin");
    let one = tui_follow_up(h, "first follow-up", "gated", origin);
    h.wait_status(one, "awaiting-approval");
    let two = tui_follow_up(h, "second follow-up", "gated", one);
    h.wait_status(two, "pending");
    tui_fanout_tree(h, "fanout parent");
}

/// Normalization collapses the space runs on rows holding a masked age, so
/// this golden cannot tell the follow-up staircase's levels apart;
/// `tui_list_tree.rs` pins the nesting.
#[test]
fn TestTUILayout_TaskTreeList() {
    let h = H::new();
    seed_task_tree(&h);
    snapshot(&h, "task-tree-list", |tui| {
        tui.wait_for("fan-deep");
        tui.wait_for("second follow-up");
    });
}

#[test]
fn TestTUILayout_TaskTreeBranchView() {
    let h = H::new();
    seed_task_tree(&h);
    snapshot(&h, "task-tree-branch-view", |tui| {
        tui.wait_for("fan-deep");
        tui.keys(&["M-b"]);
        tui.wait_for("Branch");
    });
}
