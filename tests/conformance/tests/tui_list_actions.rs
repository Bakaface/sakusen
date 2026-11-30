#![allow(non_snake_case)]
//! Task action keys on the TUI list. Each sandbox is fresh, so the first task
//! created is task #1. The "not connected" clauses need a selected row without
//! a daemon, which cannot be reached: a TUI without a daemon has no rows. Step
//! load failures need a daemon fault while the list is healthy, so they are not
//! seeded either.

use conformance::prelude::*;

mod tui_support;
use tui_support::*;

const QUIET: Duration = Duration::from_millis(700);

type Seed = fn(&H, &str) -> i64;

/// The recipe config plus the multi-step workflows these tests need.
fn actions_start(h: &H) {
    let yaml = format!(
        r#"{}  - name: two
    retry: {{max_attempts: 0}}
    steps:
      - name: first
        prompt: "First"
      - name: second
        prompt: "Second"
  - name: fan
    steps:
      - name: first
        prompt: "First"
      - name: group
        parallel:
          isolation: worktree
          branches:
            - name: b-left
              prompt: "Left"
            - name: b-right
              prompt: "Right"
  - name: tmux-two
    steps:
      - name: pane
        agent: tm
        prompt: "Pane step"
      - name: last
        prompt: "Last"
"#,
        tui_yaml(h, "")
    );
    h.write_config(&yaml);
    h.hook("pane", "echo tui-pane-marker; exec sleep 120");
    h.start_daemon();
}

fn create(h: &H, title: &str, workflow: &str) {
    h.must_sakusen(&[
        "create",
        "--title",
        title,
        "--workflow",
        workflow,
        "seeded input",
    ]);
}

fn file_exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

fn status(h: &H, id: i64) -> String {
    h.task(id)["status"].as_str().unwrap_or("").to_string()
}

/// Presses `key` and requires the list to stay put with no dialog opening.
fn key_does_nothing(tui: &Tui, visible: &str, key: &str) {
    tui.wait_for(visible);
    tui.keys(&[key]);
    tui.consistently(&format!("{key} does nothing"), QUIET, |s| {
        s.contains(visible)
            && !s.contains("y yes · n no")
            && !s.contains("› new task")
            && !s.contains("continue #")
            && !s.contains("Retry From Step")
            && !s.contains("Step Context")
            && !s.contains("Select Priority")
    });
}

/// Waits for `prompt`, then checks `n` dismisses it and leaves the status alone.
fn prompt_then_decline(h: &H, tui: &Tui, id: i64, keys: &[&str], prompt: &str) {
    let before = status(h, id);
    tui.keys(keys);
    tui.wait_for(prompt);
    tui.keys(&["n"]);
    tui.wait_gone(prompt);
    let after = status(h, id);
    if after != before {
        errorf!(h, "status after declining: {after:?}, want {before:?}");
    }
}

#[test]
fn TestTUIListActions_DeleteConfirmsThenRemoves() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");

    prompt_then_decline(&h, &tui, id, &["d", "d"], "Delete #1 \"seeded\"? y yes · n no");
    if h.sakusen(&["tasks", "1", "--json"]).code != 0 {
        errorf!(h, "declined delete removed the task");
    }

    tui.keys(&["d", "d"]);
    tui.wait_for("Delete #1 \"seeded\"? y yes · n no");
    tui.keys(&["y"]);
    tui.wait_for("No tasks yet");
    h.eventually(TUI_WAIT, "task is deleted", || {
        h.sakusen(&["tasks", "1", "--json"]).code != 0
    });
}

#[test]
fn TestTUIListActions_DeleteFailureShowsError() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["d", "d"]);
    tui.wait_for("Delete #1 \"seeded\"? y yes · n no");
    h.must_sakusen(&["delete", "1", "-y"]);
    tui.keys(&["y"]);
    tui.wait_for_re("(?i)error|not found");
}

#[test]
fn TestTUIListActions_OpenStepContextSingleStep() {
    let h = H::new();
    h.respond("implementing", "tui-step-context-body");
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["o", "a"]);
    let screen = tui.wait_until("step opened", |s| {
        s.contains("tui-step-context-body") || s.contains("1-9 quick select")
    });
    if screen.contains("1-9 quick select")
        || screen.contains("j/k navigate")
        || !screen.contains("Step Context: implementing")
    {
        errorf!(
            h,
            "a single actionable step opened the selector:\n{}",
            screen.text()
        );
    }
}

#[test]
fn TestTUIListActions_EditStepContextSingleStep() {
    let h = H::new();
    h.respond("implementing", "tui-step-context-body");
    tui_start(&h);
    tui_completed(&h, "seeded");
    let editor = h.fake_editor("echo edited-step-context > \"$1\"");
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("seeded");
    tui.keys(&["e", "a"]);
    h.eventually(TUI_WAIT, "step context is edited", || {
        h.step_context(1, "implementing")
            .contains("edited-step-context")
    });
}

#[test]
fn TestTUIListActions_StepContextSelectorForSeveralSteps() {
    let h = H::new();
    h.respond("first", "tui-first-body");
    h.respond("second", "tui-second-body");
    actions_start(&h);
    create(&h, "seeded", "two");
    h.wait_status(1, "completed");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["o", "a"]);
    tui.wait_for("Step Context");
    tui.wait_for("j/k navigate · enter view · e edit · esc cancel");
    tui.wait_for("first");
    tui.wait_for("second");
    tui.keys(&["Enter"]);
    tui.wait_for("tui-first-body");
}

#[test]
fn TestTUIListActions_StepContextNoSelectionDoesNothing() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    for chord in ["o", "e"] {
        tui.keys(&[chord, "a"]);
        tui.consistently("no step context opens", QUIET, |s| {
            s.contains("No tasks yet") && !s.contains("Step Context")
        });
    }
}

#[test]
fn TestTUIListActions_EditFieldInEditor() {
    subtests(
        &[
            ("d", "input", "Input updated", "seeded input"),
            ("t", "title", "Title updated", "seeded"),
            ("c", "context", "Context updated", "seeded-context"),
        ],
        |&(key, field, message, prefill)| {
            let h = H::new();
            tui_start(&h);
            let id = tui_pending(&h, "seeded");
            h.must_sakusen(&["edit", "1", "--context", "seeded-context"]);
            let saw = tui_home_file(&h, "editor-saw");
            let path_note = tui_home_file(&h, "editor-path");
            let editor = h.fake_editor(&format!(
                "cp \"$1\" {saw:?}\necho \"$1\" > {path_note:?}\nprintf '  edited-value  \\n\\n' > \"$1\"\n"
            ));
            let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
            tui.wait_for("seeded");
            tui.keys(&["e", key]);
            tui.wait_for(message);
            let got = h.task(id)[field].as_str().unwrap_or("").to_string();
            if got != "edited-value" {
                errorf!(h, "{field} = {got:?}, want the trimmed editor result");
            }
            let prefilled = std::fs::read_to_string(&saw).unwrap_or_default();
            if prefilled.trim() != prefill {
                errorf!(h, "editor saw {prefilled:?}, want {prefill:?}");
            }
            let temp = std::fs::read_to_string(&path_note).unwrap_or_default();
            if file_exists(temp.trim()) {
                errorf!(h, "temporary file {temp:?} was not removed");
            }
        },
    );
}

#[test]
fn TestTUIListActions_EditFieldEmptyResultChangesNothing() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "seeded");
    let ran = tui_home_file(&h, "editor-ran");
    let editor = h.fake_editor(&format!("touch {ran:?}\nprintf '  \\n' > \"$1\"\n"));
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("seeded");
    tui.keys(&["e", "t"]);
    h.eventually(TUI_WAIT, "editor ran", || file_exists(&ran));
    tui.consistently("no update is reported", QUIET, |s| {
        !s.contains("Title updated")
    });
    if h.task(id)["title"] != "seeded" {
        errorf!(h, "title changed to {:?}", h.task(id)["title"]);
    }
}

#[test]
fn TestTUIListActions_EditFieldFailuresShowError() {
    subtests(
        &[
            ("exit 3\n", "editor exited with error:"),
            ("rm \"$1\"\n", "failed to read temp file:"),
            (
                "sakusen delete 1 -y\necho edited > \"$1\"\n",
                "failed to update title:",
            ),
        ],
        |&(body, message)| {
            let h = H::new();
            tui_start(&h);
            tui_pending(&h, "seeded");
            let editor = h.fake_editor(body);
            let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
            tui.wait_for("seeded");
            tui.keys(&["e", "t"]);
            tui.wait_for(message);
        },
    );
}

#[test]
fn TestTUIListActions_EditFieldNoSelectionDoesNothing() {
    let h = H::new();
    tui_start(&h);
    let ran = tui_home_file(&h, "editor-ran");
    let editor = h.fake_editor(&format!("touch {ran:?}\n"));
    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    for key in ["d", "t", "c"] {
        tui.keys(&["e", key]);
        tui.consistently("no editor opens", QUIET, |s| {
            s.contains("No tasks yet") && !file_exists(&ran)
        });
    }
}

#[test]
fn TestTUIListActions_EnterOpensTaskInfo() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["Enter"]);
    tui.wait_for("seeded input");
}

#[test]
fn TestTUIListActions_LOpensLogsInFollowMode() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    let list = tui.screen();
    if list.text().to_lowercase().contains("follow") {
        errorf!(h, "list already mentions follow:\n{}", list.text());
    }
    tui.keys(&["l"]);
    tui.wait_for_re("(?i)follow");
}

#[test]
fn TestTUIListActions_OpenNoSelectionDoesNothing() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    for key in ["Enter", "l"] {
        key_does_nothing(&tui, "No tasks yet", key);
    }
}

#[test]
fn TestTUIListActions_RetrySingleStepIsImmediate() {
    subtests(
        &[
            ("failed", tui_failed as Seed, "broken", ""),
            ("merge-failed", tui_merge_failed, "unmergeable", ""),
            ("completed", tui_completed, "implementing", ""),
            ("tmux", tui_tmux_held, "pane", "exec sleep 120\n"),
        ],
        |&(_, seed, step, tail)| {
            let h = H::new();
            tui_start(&h);
            seed(&h, "seeded");
            let rerun = tui_home_file(&h, "rerun");
            h.hook(step, &format!("touch {rerun:?}\n{tail}"));
            let tui = h.tui();
            tui.wait_for("seeded");
            tui.keys(&["r"]);
            h.eventually(TUI_WAIT, "the step runs again", || file_exists(&rerun));
        },
    );
}

#[test]
fn TestTUIListActions_RetrySeveralStepsOpensSelector() {
    let h = H::new();
    let runs = tui_home_file(&h, "first-runs");
    h.hook("first", &format!("echo run >> {runs:?}\n"));
    h.hook("second", "exit 1\n");
    actions_start(&h);
    create(&h, "seeded", "two");
    h.wait_status(1, "failed");
    h.hook("second", "exit 0\n");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["r"]);
    tui.wait_for("Retry From Step");
    tui.wait_for("j/k navigate · enter retry from step · esc cancel");
    let screen = tui.wait_for("second");
    if !screen.contains("first") {
        errorf!(h, "selector omits a step:\n{}", screen.text());
    }
    if screen.contains("y yes · n no") {
        errorf!(h, "retry asked for confirmation:\n{}", screen.text());
    }
    // The cursor starts on the failed step, so the first step is one row up.
    tui.keys(&["k", "Enter"]);
    h.wait_status(1, "completed");
    let lines = std::fs::read_to_string(&runs).unwrap_or_default();
    if lines.lines().count() != 2 {
        errorf!(h, "first step ran {} times, want 2", lines.lines().count());
    }
}

#[test]
fn TestTUIListActions_RetrySelectorOmitsParallelBranches() {
    let h = H::new();
    actions_start(&h);
    create(&h, "seeded", "fan");
    h.wait_status(1, "completed");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["r"]);
    tui.wait_for("Retry From Step");
    let screen = tui.wait_for("group");
    if screen.contains("b-left") || screen.contains("b-right") {
        errorf!(h, "selector offers branch rows:\n{}", screen.text());
    }
}

#[test]
fn TestTUIListActions_RetryIgnoredForOtherStatuses() {
    subtests(
        &[
            ("pending", tui_pending as Seed),
            ("running", tui_running),
            ("awaiting-approval", tui_awaiting_approval),
        ],
        |&(want, seed)| {
            let h = H::new();
            tui_start(&h);
            let id = seed(&h, "seeded");
            let tui = h.tui();
            key_does_nothing(&tui, "seeded", "r");
            if status(&h, id) != want {
                errorf!(h, "status {:?}, want {want:?}", status(&h, id));
            }
            tui_release_hold(&h);
        },
    );
}

fn merge_failed_retryable(h: &H) -> String {
    let ok = format!("{}/verify-ok", h.root);
    let yaml = tui_yaml(h, "").replace("test ! -e tui-fail-merge", &format!("test -f '{ok}'"));
    h.write_config(&yaml);
    h.hook("unmergeable", "echo work > work.txt\n");
    h.start_daemon();
    ok
}

#[test]
fn TestTUIListActions_RetryMergeConfirmsAndSkipsSteps() {
    let h = H::new();
    let ok = merge_failed_retryable(&h);
    let id = tui_merge_failed(&h, "seeded");
    let steps = h.stub_calls("step").len();
    let tui = h.tui();
    tui.wait_for("seeded");
    prompt_then_decline(&h, &tui, id, &["M"], "Retry merge #1 \"seeded\"? y yes · n no");

    h.write_file(&ok, "");
    tui.keys(&["M"]);
    tui.wait_for("Retry merge #1 \"seeded\"? y yes · n no");
    tui.keys(&["y"]);
    h.wait_status(id, "completed");
    let after = h.stub_calls("step").len();
    if after != steps {
        errorf!(h, "merge retry ran steps: {steps} before, {after} after");
    }
}

#[test]
fn TestTUIListActions_RetryMergeIgnoredForOtherStatuses() {
    subtests(
        &[
            ("completed", tui_completed as Seed),
            ("failed", tui_failed),
            ("pending", tui_pending),
        ],
        |&(_, seed)| {
            let h = H::new();
            tui_start(&h);
            seed(&h, "seeded");
            key_does_nothing(&h.tui(), "seeded", "M");
        },
    );
}

#[test]
fn TestTUIListActions_RevertAsksForCompletedAndFailed() {
    subtests(
        &[("completed", tui_completed as Seed), ("failed", tui_failed)],
        |&(_, seed)| {
            let h = H::new();
            tui_start(&h);
            let id = seed(&h, "seeded");
            let tui = h.tui();
            tui.wait_for("seeded");
            prompt_then_decline(&h, &tui, id, &["R"], "Revert #1 \"seeded\"? y yes · n no");
        },
    );
}

#[test]
fn TestTUIListActions_RevertIgnoredForOtherStatuses() {
    subtests(
        &[
            ("merge-failed", tui_merge_failed as Seed),
            ("pending", tui_pending),
            ("running", tui_running),
        ],
        |&(_, seed)| {
            let h = H::new();
            tui_start(&h);
            seed(&h, "seeded");
            key_does_nothing(&h.tui(), "seeded", "R");
            tui_release_hold(&h);
        },
    );
}

#[test]
fn TestTUIListActions_StopConfirmsAndStopsRunningTask() {
    let h = H::new();
    tui_start(&h);
    let id = tui_running(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    prompt_then_decline(&h, &tui, id, &["s"], "Stop #1 \"seeded\"? y yes · n no");
    if status(&h, id) != "running" {
        errorf!(h, "declined stop changed status to {:?}", status(&h, id));
    }

    tui.keys(&["s"]);
    tui.wait_for("Stop #1 \"seeded\"? y yes · n no");
    tui.keys(&["y"]);
    h.eventually(TUI_WAIT, "task leaves running", || {
        status(&h, id) != "running"
    });
    tui_release_hold(&h);
}

#[test]
fn TestTUIListActions_StopAsksWhateverTheStatus() {
    subtests(
        &[
            ("completed", tui_completed as Seed),
            ("failed", tui_failed),
            ("pending", tui_pending),
        ],
        |&(_, seed)| {
            let h = H::new();
            tui_start(&h);
            let id = seed(&h, "seeded");
            let tui = h.tui();
            tui.wait_for("seeded");
            prompt_then_decline(&h, &tui, id, &["s"], "Stop #1 \"seeded\"? y yes · n no");
        },
    );
}

#[test]
fn TestTUIListActions_ContinueAwaitingApprovalConfirms() {
    let h = H::new();
    tui_start(&h);
    let id = tui_awaiting_approval(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    prompt_then_decline(&h, &tui, id, &["c"], "Continue #1 \"seeded\"? y yes · n no");

    tui.keys(&["c"]);
    tui.wait_for("Continue #1 \"seeded\"? y yes · n no");
    tui.keys(&["y"]);
    h.wait_status(id, "completed");
}

#[test]
fn TestTUIListActions_ContinueFinishedOpensPrompt() {
    subtests(
        &[
            ("completed", tui_completed as Seed),
            ("failed", tui_failed),
            ("merge-failed", tui_merge_failed),
        ],
        |&(_, seed)| {
            let h = H::new();
            tui_start(&h);
            seed(&h, "seeded");
            let tui = h.tui();
            tui.wait_for("seeded");
            tui.keys(&["c"]);
            tui.wait_for("continue #");
            let screen = tui.wait_for("workflow ▸ ");
            if screen.contains("y yes · n no") {
                errorf!(h, "continue asked for confirmation:\n{}", screen.text());
            }
        },
    );
}

#[test]
fn TestTUIListActions_ContinueTmuxFinalizesLastStep() {
    let h = H::new();
    tui_start(&h);
    let id = tui_tmux_held(&h, "seeded");
    let tui = h.tui();
    tui.wait_for("seeded");
    prompt_then_decline(&h, &tui, id, &["c"], "Finalize #1 \"seeded\"? y yes · n no");

    tui.keys(&["c"]);
    tui.wait_for("Finalize #1 \"seeded\"? y yes · n no");
    tui.keys(&["y"]);
    h.wait_status(id, "completed");
}

#[test]
fn TestTUIListActions_ContinueTmuxAdvancesWhenMoreSteps() {
    let h = H::new();
    actions_start(&h);
    create(&h, "seeded", "tmux-two");
    h.wait_status(1, "tmux");
    let tui = h.tui();
    tui.wait_for("seeded");
    prompt_then_decline(&h, &tui, 1, &["c"], "Advance #1 \"seeded\"? y yes · n no");

    tui.keys(&["c"]);
    tui.wait_for("Advance #1 \"seeded\"? y yes · n no");
    tui.keys(&["y"]);
    h.wait_status(1, "completed");
}

#[test]
fn TestTUIListActions_ContinueIgnoredForOtherStatuses() {
    subtests(
        &[("pending", tui_pending as Seed), ("running", tui_running)],
        |&(_, seed)| {
            let h = H::new();
            tui_start(&h);
            seed(&h, "seeded");
            key_does_nothing(&h.tui(), "seeded", "c");
            tui_release_hold(&h);
        },
    );
}

#[test]
fn TestTUIListActions_PriorityOpensSelectorOnLow() {
    let h = H::new();
    tui_start(&h);
    let id = tui_pending(&h, "seeded");
    h.must_sakusen(&["edit", "1", "--priority", "urgent"]);
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["p"]);
    tui.wait_for("Select Priority");
    // The hint is drawn last, so this frame holds every row.
    let screen = tui.wait_for("j/k navigate · enter select · 1-4 quick select · esc cancel");

    let after_title: Vec<&String> = screen
        .lines()
        .iter()
        .skip_while(|line| !line.contains("Select Priority"))
        .collect();
    let row = |name: &str| after_title.iter().position(|line| line.contains(name));
    let rows = [row("low"), row("medium"), row("high"), row("urgent")];
    if rows.iter().any(Option::is_none) || !rows.is_sorted() {
        errorf!(h, "priority rows out of order:\n{}", screen.text());
    }

    tui.keys(&["Enter"]);
    tui.wait_gone("Select Priority");
    h.eventually(TUI_WAIT, "cursor started on low", || {
        h.task(id)["priority"] == "low"
    });
}

/// A pending task running a submitted definition, created through MCP.
fn create_dynamic(h: &H, title: &str, doc: &str) -> i64 {
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({
            "workflow_yaml": doc,
            "input": "seeded input",
            "title": title,
            "not_before": "2099-01-01T00:00:00Z",
        }),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    let task: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => fatalf!(h, "create_task: decode {e}: {text}"),
    };
    let Some(id) = task["id"].as_i64() else {
        fatalf!(h, "create_task: no id in {task}");
    };
    h.wait_status(id, "pending");
    id
}

#[test]
fn TestTUIListActions_OpenWorkflowShowsSubmittedDefinition() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "named-task");
    let id = create_dynamic(
        &h,
        "dynamic-task",
        "steps:\n  - name: tui-dyn-step\n    prompt: \"tui-dyn-prompt\"\n",
    );
    let tui = h.tui();
    tui.wait_for("named-task");
    // The newer task is on the first row, where the cursor starts.
    tui.wait_for("dynamic-task");
    tui.keys(&["o", "w"]);
    let screen = tui.wait_for(&format!("Workflow YAML: dynamic:{id}"));
    for want in ["name: tui-dyn-step", "tui-dyn-prompt"] {
        tui_expect(&h, &screen, want);
    }
    tui_expect_absent(&h, &screen, "Step Context");
}

#[test]
fn TestTUIListActions_OpenWorkflowNamedTaskShowsMessage() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "named-task");
    let tui = h.tui();
    tui.wait_for("named-task");
    tui.keys(&["o", "w"]);
    let screen = tui.wait_for("task has no dynamic workflow");
    tui_expect(&h, &screen, "named-task");
    tui_expect_absent(&h, &screen, "Workflow YAML");
}

#[test]
fn TestTUIListActions_OpenWorkflowNoSelectionDoesNothing() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui.keys(&["o", "w"]);
    tui.consistently("nothing opens", QUIET, |s| {
        s.contains("No tasks yet")
            && !s.contains("Workflow YAML")
            && !s.contains("task has no dynamic workflow")
    });
}
