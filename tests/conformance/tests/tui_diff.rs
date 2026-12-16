#![allow(non_snake_case)]
//! The diff screen opened from task info with `gd` and `gc`.
mod tui_support;

use conformance::prelude::*;
use tui_support::*;

const TITLE: &str = "diffed";

/// Opens task info for the only task and presses `g` then `key`.
fn open_diff(tui: &Tui<'_>, key: &str) {
    tui.wait_for(TITLE);
    tui.keys(&["Enter"]);
    tui.wait_for("Created:");
    tui.keys(&["g", key]);
}

#[test]
fn TestTUIDiff_BranchDiffShowsUncommittedWork() {
    let h = H::new();
    tui_start(&h);
    tui_running_after(&h, TITLE, "mkdir -p notes\nprintf 'diff-added-marker\\n' > notes/added.txt");
    let tui = h.tui();
    open_diff(&tui, "d");
    let s = tui.wait_for("diff-added-marker");
    tui_expect(&h, &s, "notes/added.txt");
    tui_expect(&h, &s, "branch diff + uncommitted");
}

#[test]
fn TestTUIDiff_CommitPickerShowsOneCommit() {
    let h = H::new();
    tui_start(&h);
    tui_running_after(
        &h,
        TITLE,
        "printf 'committed\\n' > committed.txt\ngit add committed.txt\ngit commit -q -m 'add committed file'",
    );
    let tui = h.tui();
    open_diff(&tui, "c");
    tui.wait_for(" Commits ");
    tui.wait_for("add committed file");
    tui.keys(&["Enter"]);
    let s = tui.wait_for("committed.txt");
    tui_expect(&h, &s, "commit ");
}

/// The merge fast-forwards `main` to the task's commits, so once the branch
/// is gone they are still reachable and the diff comes from them.
#[test]
fn TestTUIDiff_DeletedBranchDiffsRecordedCommits() {
    let h = H::new();
    tui_start(&h);
    h.hook("implementing", "printf 'merged\\n' > merged-file.txt");
    let id = tui_completed(&h, TITLE);
    let branch = h.task(id)["branch"].as_str().unwrap_or_default().to_owned();
    if branch.is_empty() {
        fatalf!(&h, "task #{id} has no branch");
    }
    // The merge's cleanup normally deletes the branch already.
    h.git(&["branch", "-D", &branch]);
    let tui = h.tui();
    open_diff(&tui, "d");
    let s = tui.wait_for("merged-file.txt");
    tui_expect(&h, &s, "branch diff");
    tui_expect_absent(&h, &s, "nothing to diff");
}
