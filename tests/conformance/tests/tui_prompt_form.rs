#![allow(non_snake_case)]
//! The composer: the New Task window with its prompt box, option chips and
//! their popover pickers, `/` command menu, advanced section, inline
//! validation, workflow preview, and its continue, blocking and routine modes.
use conformance::prelude::*;

mod tui_support;
use tui_support::*;

/// Long enough to catch a key that was wrongly acted on.
const SETTLE: Duration = Duration::from_millis(400);
/// The composer's header crumb; the list footer's `n new task` lacks the `›`.
const CRUMB: &str = "› new task";
/// The list footer, which the launch animation never shows.
const LIST_FOOTER: &str = "q quit";
const PLACEHOLDER: &str = "Input for the agent...";
const ADVANCED: &str = "── advanced";

const TWO: &str = "  - {name: first, description: the first flow, steps: [{name: a, prompt: \"A\"}]}\n  - {name: second, description: the second flow, steps: [{name: b, prompt: \"B\"}]}\n";
const ONE: &str = "  - {name: only, steps: [{name: a, prompt: \"A\"}]}\n";
const PINNED_OFF_FIRST: &str = "  - {name: pinned, input: \"pinned text\", worktree: false, steps: [{name: a, prompt: \"A\"}]}\n  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n";
const PINNED_DROPPED: &str = "  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n";
const PINNED_PROMPT: &str = "Create task from \"pinned\" (all fields pinned)?  y yes · n no · e edit";

/// Chip positions in the row while the worktree is on.
const WORKFLOW: usize = 0;
const WORKTREE: usize = 1;
const TARGET: usize = 2;
const PRIORITY: usize = 3;
const TRACK: usize = 4;
const SCHEDULE: usize = 5;
const ADVANCED_CHIP: usize = 6;

fn cm_yaml(h: &H, top: &str, workflows: &str) -> String {
    let stub = &h.stub_path;
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\n  tm: {{mode: tmux, command: \"{stub}\"}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\n{top}workflows:\n{workflows}"
    )
}

fn cm_start(h: &H, workflows: &str) {
    h.write_config(&cm_yaml(h, "", workflows));
    h.start_daemon();
}

/// Opens the composer from the list, once the launch animation of a
/// previous submit has ended.
fn cm_open(tui: &Tui<'_>) -> Screen {
    tui.wait_for(LIST_FOOTER);
    tui.keys(&["n"]);
    tui.wait_for(CRUMB)
}

fn cm_started<'a>(h: &'a H, workflows: &str) -> Tui<'a> {
    cm_start(h, workflows);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_open(&tui);
    tui
}

/// From the chip row, opens the chip `index` places from the first and
/// waits for its popover.
fn cm_open_chip(tui: &Tui<'_>, index: usize, title: &str) -> Screen {
    let mut keys = vec!["Left"; 7];
    keys.extend(std::iter::repeat_n("Right", index));
    keys.push("Enter");
    tui.keys(&keys);
    tui.wait_for(&format!("╭─ {title} "))
}

/// From the chip row, picks the row `filter` leaves first in chip `index`'s
/// popover, then waits for `shown`.
fn cm_pick(tui: &Tui<'_>, index: usize, title: &str, filter: &str, shown: &str) {
    cm_open_chip(tui, index, title);
    tui_type(tui, filter);
    tui.wait_for(&format!("filter: {filter}█"));
    tui.keys(&["Enter"]);
    tui.wait_gone(&format!("╭─ {title} "));
    tui.wait_for(shown);
}

fn cm_count(h: &H) -> usize {
    h.sakusen_json(&["tasks", "--json"]).as_array().map_or(0, Vec::len)
}

fn cm_wait_task(h: &H, id: i64) -> Value {
    h.eventually(TUI_WAIT, &format!("task {id} created"), || {
        h.sakusen(&["tasks", &id.to_string(), "--json"]).code == 0
    });
    h.task(id)
}

fn cm_expect_field(h: &H, task: &Value, field: &str, want: &Value) {
    if &task[field] != want {
        errorf!(h, "task {field}: got {}, want {want}", task[field]);
    }
}

/// Types `input`, submits from the prompt and returns the created task.
fn cm_submit(h: &H, tui: &Tui<'_>, input: &str, id: i64) -> Value {
    tui.text(input);
    tui.wait_for(input);
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    cm_wait_task(h, id)
}

/// Rows of the prompt box: lines whose first border is a side.
fn cm_box_rows(s: &Screen) -> usize {
    s.lines().iter().filter(|l| l.trim_start().starts_with('│')).count()
}

/// Whether the advanced section shows field `name`'s row.
fn cm_has_field(s: &Screen, name: &str) -> bool {
    s.lines().iter().any(|l| l.trim_start().starts_with(&format!("{name} ")))
}

/// Seconds since the epoch of an RFC3339 UTC time `YYYY-MM-DDTHH:MM:SSZ`.
fn cm_epoch(text: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| text.get(r).and_then(|s| s.parse::<i64>().ok());
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

fn cm_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

// --- opening ---

#[test]
fn TestTUIPromptForm_OpensWithFocusInPrompt() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    let s = tui.wait_for(PLACEHOLDER);
    for needle in [CRUMB, "❯ Input for the agent...", "workflow ▸ first", "enter create"] {
        tui_expect(&h, &s, needle);
    }
    tui.text("typed first");
    tui.wait_for("❯ typed first");
}

#[test]
fn TestTUIPromptForm_EveryChipShows() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    let s = tui.wait_for(PLACEHOLDER);
    for needle in [
        "workflow ▸ first",
        "worktree ▸ new branch",
        "target ▸ main",
        "priority ▸ —",
        "track ▸ —",
        "schedule ▸ now",
        "advanced …",
    ] {
        tui_expect(&h, &s, needle);
    }
    tui_expect_absent(&h, &s, ADVANCED);
}

#[test]
fn TestTUIPromptForm_ChipsWrapOnANarrowTerminal() {
    let h = H::new();
    cm_start(&h, TWO);
    let tui = h.tui_with(TuiOpts::default().size(80, 24));
    tui.wait_for("No tasks yet");
    let s = cm_open(&tui);
    let workflow = s.lines().iter().position(|l| l.contains("workflow ▸ first"));
    let schedule = s.lines().iter().position(|l| l.contains("schedule ▸ now"));
    match (workflow, schedule) {
        (Some(w), Some(s)) if s > w => {}
        _ => errorf!(h, "chips do not wrap to a second row at 80 columns:\n{}", s.text()),
    }
}

#[test]
fn TestTUIPromptForm_WorkflowChipShowsWithOneWorkflow() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.wait_for("workflow ▸ only");
}

#[test]
fn TestTUIPromptForm_ConfiguredTargetShows() {
    let h = H::new();
    h.write_config(&cm_yaml(&h, "", ONE).replace("base_branch: main", "base_branch: trunk"));
    h.start_daemon();
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_open(&tui);
    tui.wait_for("target ▸ trunk");
}

#[test]
fn TestTUIPromptForm_HiddenWorkflowsNotListed() {
    let h = H::new();
    h.write_file(
        &format!("{}/.sakusen/workflows/secret.yml", h.project_dir),
        "steps:\n  - name: s\n    prompt: \"S\"\n",
    );
    let tui = cm_started(&h, TWO);
    tui.keys(&["Tab"]);
    let s = cm_open_chip(&tui, WORKFLOW, "workflow");
    tui_expect(&h, &s, "second");
    tui_expect_absent(&h, &s, "secret");
}

#[test]
fn TestTUIPromptForm_NoDaemonIgnoresNewTaskKey() {
    let h = H::new();
    h.write_config(&cm_yaml(&h, "", TWO));
    let tui = h.tui_with(TuiOpts::default().no_wait());
    tui.wait_until("first draw", |s| !s.text().trim().is_empty());
    tui.keys(&["n"]);
    tui.consistently("no composer opens", SETTLE, |s| !s.contains(CRUMB));
}

#[test]
fn TestTUIPromptForm_NoProjectIgnoresNewTaskKey() {
    let h = H::new();
    cm_start(&h, TWO);
    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    tui.wait_for("No tasks yet");
    tui.keys(&["n"]);
    tui.consistently("no composer opens", SETTLE, |s| !s.contains(CRUMB));
}

#[test]
fn TestTUIPromptForm_OpensClearedEachTime() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    tui.keys(&["Tab"]);
    cm_pick(&tui, PRIORITY, "priority", "high", "priority ▸ high");
    tui.keys(&["BTab", "M-a"]);
    tui.wait_for(ADVANCED);
    cm_submit(&h, &tui, "stale input", 1);
    tui.wait_for("stale input");
    let s = cm_open(&tui);
    tui_expect_absent(&h, &s, "❯ stale input");
    tui_expect_absent(&h, &s, ADVANCED);
    tui_expect(&h, &s, "priority ▸ —");
    tui_expect(&h, &s, PLACEHOLDER);
}

// --- pins ---

#[test]
fn TestTUIPromptForm_PinnedTargetIsALockedChip() {
    let h = H::new();
    cm_start(&h, "  - {name: pins, target: main, steps: [{name: a, prompt: \"A\"}]}\n");
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = cm_open(&tui);
    tui_expect(&h, &s, "target main · pinned");
    tui_expect_absent(&h, &s, "target ▸");
    tui.keys(&["Tab", "Left", "Left", "Right", "Right", "Enter"]);
    tui.consistently("a locked chip opens no popover", SETTLE, |s| !s.contains("╭─ target "));
}

#[test]
fn TestTUIPromptForm_PinnedInputShowsReadOnly() {
    let h = H::new();
    cm_start(&h, "  - {name: pins, input: \"pinned text\", steps: [{name: a, prompt: \"A\"}]}\n");
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = cm_open(&tui);
    tui_expect(&h, &s, "input · pinned by workflow");
    tui_expect(&h, &s, "❯ pinned text");
    tui.text("zz");
    tui.consistently("typing leaves a pinned input alone", SETTLE, |s| !s.contains("zz"));
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    cm_expect_field(&h, &cm_wait_task(&h, 1), "input", &json!("pinned text"));
}

#[test]
fn TestTUIPromptForm_PartialPinsOpenComposerWithLockedFields() {
    let h = H::new();
    cm_start(&h, "  - {name: partial, worktree: true, branch: feat/pin, workdir: sub, steps: [{name: a, prompt: \"A\"}]}\n");
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = cm_open(&tui);
    for needle in [ADVANCED, "branch    feat/pin · pinned", "workdir   sub · pinned", "worktree new branch · pinned"] {
        tui_expect(&h, &s, needle);
    }
}

#[test]
fn TestTUIPromptForm_WorkflowSwitchRestoresDisplacedValues() {
    let h = H::new();
    let tui = cm_started(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: pinned, input: PINNED VALUE, target: pin-target, steps: [{name: two, prompt: p}]}\n",
    );
    tui.text("typed by hand");
    tui.wait_for("❯ typed by hand");
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "pinned", "workflow ▸ pinned");
    let s = tui.wait_for("❯ PINNED VALUE");
    tui_expect(&h, &s, "target pin-target · pinned");
    tui_expect_absent(&h, &s, "typed by hand");
    cm_pick(&tui, WORKFLOW, "workflow", "free", "workflow ▸ free");
    let s = tui.wait_for("❯ typed by hand");
    tui_expect(&h, &s, "target ▸ main");
    tui_expect_absent(&h, &s, "PINNED VALUE");
}

/// `n` on a fully pinned default workflow: the prompt, and no composer.
fn cm_pinned_prompt(tui: &Tui<'_>) {
    tui.keys(&["n"]);
    tui.wait_for(PINNED_PROMPT);
    tui.consistently("no composer opens", SETTLE, |s| !s.contains(CRUMB));
}

fn cm_pinned_create(tui: &Tui<'_>) {
    cm_pinned_prompt(tui);
    tui.keys(&["y"]);
    tui.wait_gone(PINNED_PROMPT);
    tui.wait_for("pinned");
}

#[test]
fn TestTUIPromptForm_FullyPinnedConfirmsAndSkipsComposer() {
    let h = H::new();
    cm_start(&h, "  - {name: pinned, input: \"pinned text\", worktree: false, steps: [{name: a, prompt: \"A\"}]}\n");
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_pinned_prompt(&tui);
    if cm_count(&h) != 0 {
        errorf!(h, "the prompt must not create a task before y");
    }
    tui.keys(&["y"]);
    tui.wait_gone(PINNED_PROMPT);
    tui.consistently("no composer opens", SETTLE, |s| !s.contains(CRUMB));
    let task = cm_wait_task(&h, 1);
    cm_expect_field(&h, &task, "input", &json!("pinned text"));
    cm_expect_field(&h, &task, "worktree", &json!(false));
}

#[test]
fn TestTUIPromptForm_FullyPinnedWithBranchAndTargetSkipsComposer() {
    let h = H::new();
    cm_start(
        &h,
        "  - {name: pinned, input: \"pinned text\", worktree: true, branch: feat/pin, target: main, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_pinned_create(&tui);
    tui.consistently("no composer opens", SETTLE, |s| !s.contains(CRUMB));
    if cm_count(&h) != 1 {
        errorf!(h, "want one task from the pinned workflow");
    }
}

#[test]
fn TestTUIPromptForm_FullyPinnedPromptCancels() {
    let h = H::new();
    cm_start(&h, "  - {name: pinned, input: \"pinned text\", worktree: false, steps: [{name: a, prompt: \"A\"}]}\n");
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    for cancel in ["n", "Escape"] {
        cm_pinned_prompt(&tui);
        tui.keys(&[cancel]);
        tui.wait_gone(PINNED_PROMPT);
        tui.consistently("nothing opens", SETTLE, |s| s.contains("No tasks yet") && !s.contains(CRUMB));
    }
    if cm_count(&h) != 0 {
        errorf!(h, "a cancelled prompt must not create a task");
    }
}

#[test]
fn TestTUIPromptForm_FullyPinnedPromptEditOpensComposerWithPinsLocked() {
    let h = H::new();
    cm_start(&h, PINNED_OFF_FIRST);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_pinned_prompt(&tui);
    tui.keys(&["e"]);
    let s = tui.wait_for(CRUMB);
    tui.wait_gone(PINNED_PROMPT);
    for needle in ["workflow ▸ pinned", "input · pinned by workflow", "❯ pinned text", "worktree off · pinned"] {
        tui_expect(&h, &s, needle);
    }
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "plain", "workflow ▸ plain");
    tui.wait_gone("pinned by workflow");
    tui.keys(&["BTab"]);
    let task = cm_submit(&h, &tui, "picked another", 1);
    cm_expect_field(&h, &task, "workflow", &json!("plain"));
    cm_expect_field(&h, &task, "input", &json!("picked another"));
}

// --- prompt editing ---

#[test]
fn TestTUIPromptForm_EnterCreatesTaskWithInput() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.text("  padded input  ");
    let task = cm_submit(&h, &tui, "", 1);
    cm_expect_field(&h, &task, "input", &json!("padded input"));
    cm_expect_field(&h, &task, "workflow", &json!("only"));
}

#[test]
fn TestTUIPromptForm_CtrlJInsertsNewlineAndKeepsEarlierLines() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.text("first line");
    tui.wait_for("❯ first line");
    for line in ["second line", "third line"] {
        tui.keys(&["C-j"]);
        tui.text(line);
        tui.wait_for(line);
    }
    let s = tui.screen();
    tui_expect(&h, &s, "first line");
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    cm_expect_field(&h, &cm_wait_task(&h, 1), "input", &json!("first line\nsecond line\nthird line"));
}

#[test]
fn TestTUIPromptForm_NewlineKeepsEarlierLinesOnSmallTerminal() {
    let h = H::new();
    cm_start(&h, ONE);
    let tui = h.tui_with(TuiOpts::default().size(80, 24));
    tui.wait_for("No tasks yet");
    cm_open(&tui);
    tui.text("first line");
    tui.wait_for("first line");
    tui.keys(&["C-j"]);
    tui.text("second line");
    let s = tui.wait_for("second line");
    tui_expect(&h, &s, "first line");
}

/// tmux sends `ESC CR` for alt+enter, which the composer takes as a newline.
#[test]
fn TestTUIPromptForm_AltEnterInsertsNewline() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.text("above");
    tui.wait_for("❯ above");
    tui.keys(&["M-Enter"]);
    tui.text("below");
    tui.wait_for("below");
    tui.consistently("alt+enter does not submit", SETTLE, |s| s.contains(CRUMB));
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    cm_expect_field(&h, &cm_wait_task(&h, 1), "input", &json!("above\nbelow"));
}

#[test]
fn TestTUIPromptForm_SoftWrapGrowsTheBox() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    let before = cm_box_rows(&tui.screen());
    tui.text(&"word ".repeat(60));
    tui.wait_until("the prompt box grows", |s| cm_box_rows(s) >= before + 2);
}

#[test]
fn TestTUIPromptForm_WordJumpKeys() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.text("alpha omega");
    tui.wait_for("alpha omega");
    let insert = |key: &str, mark: &str, want: &str| {
        tui.keys(&[key]);
        tui.text(mark);
        tui.wait_for(want);
    };
    insert("M-b", "1", "alpha 1omega");
    insert("C-Left", "2", "alpha 21omega");
    insert("M-Left", "3", "alpha 321omega");
    tui.keys(&["C-a"]);
    insert("M-f", "4", "alpha4 321omega");
    insert("C-Right", "5", "alpha4 321omega5");
    tui.keys(&["C-a"]);
    insert("M-Right", "6", "alpha46 321omega5");
    tui.keys(&["C-w"]);
    tui.wait_for("❯ 321omega5");
    tui.keys(&["C-e", "C-u"]);
    tui.wait_for(PLACEHOLDER);
}

#[test]
fn TestTUIPromptForm_AttachedImagesListed() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    let image = format!("{}/shot.png", h.home);
    h.write_file(&image, "png");
    tui.text(&image);
    tui.keys(&["C-j"]);
    let s = tui.wait_for("Attached images:");
    tui_expect(&h, &s, &format!("■ shot.png ({image})"));
    tui.keys(&["C-x"]);
    tui.wait_gone("Attached images:");
}

// --- submit errors ---

#[test]
fn TestTUIPromptForm_EmptyInputRequired() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["Enter"]);
    tui.wait_for("✗ input required");
    tui.consistently("composer stays", SETTLE, |s| s.contains(CRUMB));
    if cm_count(&h) != 0 {
        errorf!(h, "an empty composer created a task");
    }
    tui.text("x");
    tui.wait_gone("input required");
}

#[test]
fn TestTUIPromptForm_CheckoutAllowsEmptyInput() {
    let h = H::new();
    h.must_git(&["branch", "existing-work"]);
    let tui = cm_started(&h, ONE);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKTREE, "worktree", "exist", "worktree ▸ existing branch");
    tui.keys(&["M-a"]);
    tui.wait_for(ADVANCED);
    // Title, slug and workdir come before the checkout field.
    tui.keys(&["Tab", "Tab", "Tab", "Tab", "Enter"]);
    tui.wait_for("╭─ checkout ");
    tui.wait_for("existing-work");
    tui_type(&tui, "existing-w");
    tui.keys(&["Enter"]);
    tui.wait_gone("╭─ checkout ");
    tui.wait_for("checkout  existing-work");
    tui.keys(&["Tab", "Enter"]);
    tui.wait_gone(CRUMB);
    let task = cm_wait_task(&h, 1);
    cm_expect_field(&h, &task, "checkout_branch", &json!("existing-work"));
    cm_expect_field(&h, &task, "input", &json!(""));
}

#[test]
fn TestTUIPromptForm_ExistingBranchNeedsCheckout() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKTREE, "worktree", "exist", "worktree ▸ existing branch");
    tui.keys(&["BTab"]);
    tui.text("needs a branch");
    tui.wait_for("needs a branch");
    tui.keys(&["Enter"]);
    let s = tui.wait_for("✗ checkout branch required");
    tui_expect(&h, &s, ADVANCED);
    if cm_count(&h) != 0 {
        errorf!(h, "a missing checkout created a task");
    }
}

#[test]
fn TestTUIPromptForm_PinnedInputAllowsEmptySubmit() {
    let h = H::new();
    cm_start(&h, "  - {name: pins, input: \"pinned text\", steps: [{name: a, prompt: \"A\"}]}\n");
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_open(&tui);
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    cm_expect_field(&h, &cm_wait_task(&h, 1), "input", &json!("pinned text"));
}

#[test]
fn TestTUIPromptForm_TmuxFirstStepAllowsEmptySubmit() {
    let h = H::new();
    cm_start(&h, "  - {name: paned, steps: [{name: a, agent: tm, prompt: \"A\"}]}\n");
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_open(&tui);
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    cm_wait_task(&h, 1);
}

#[test]
fn TestTUIPromptForm_CreateFailureShown() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui_type(&tui, "/workdir");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.text("../escape");
    tui.wait_for("../escape");
    tui.keys(&["Tab", "Tab"]);
    tui.text("will fail");
    tui.wait_for("❯ will fail");
    tui.keys(&["Enter"]);
    let s = tui.wait_for("✗ failed to create task:");
    tui_expect(&h, &s, CRUMB);
    tui_expect(&h, &s, "❯ will fail");
    tui.text("!");
    tui.wait_gone("✗ failed to create task:");
    if cm_count(&h) != 0 {
        errorf!(h, "a failed create left a task");
    }
}

#[test]
fn TestTUIPromptForm_CreatedTaskSelectedAtTop() {
    let h = H::new();
    cm_start(&h, ONE);
    h.must_sakusen(&["create", "--title", "older-one", "input"]);
    h.must_sakusen(&["create", "--title", "older-two", "input"]);
    let tui = h.tui();
    tui.wait_for("older-one");
    tui.wait_for("older-two");
    tui.keys(&["j"]);
    cm_open(&tui);
    tui_type(&tui, "/title");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.text("fresh-task");
    tui.wait_for("fresh-task");
    tui.keys(&["Enter"]);
    tui.wait_for("✗ input required");
    tui.keys(&["BTab", "BTab"]);
    cm_submit(&h, &tui, "fresh input", 3);
    tui.wait_for("fresh-task");
    // The delete prompt names the row under the cursor.
    tui.keys(&["d", "d"]);
    tui.wait_for("Delete #3 \"fresh-task\"?");
}

// --- chip row ---

#[test]
fn TestTUIPromptForm_ChipRowNavigation() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    tui.keys(&["Tab", "Enter"]);
    tui.wait_for("╭─ workflow ");
    tui.keys(&["Escape"]);
    tui.wait_gone("╭─ workflow ");
    tui.keys(&["l", "Space"]);
    tui.wait_for("╭─ worktree ");
    tui.keys(&["Escape"]);
    tui.wait_gone("╭─ worktree ");
    tui.keys(&["Right", "Right", "Enter"]);
    tui.wait_for("╭─ priority ");
    tui.keys(&["Escape"]);
    tui.wait_gone("╭─ priority ");
    tui.keys(&["h", "h", "Left", "Enter"]);
    tui.wait_for("╭─ workflow ");
    tui.keys(&["Escape"]);
    tui.wait_gone("╭─ workflow ");
    tui.keys(&["BTab"]);
    tui.text("back in prompt");
    tui.wait_for("❯ back in prompt");
}

#[test]
fn TestTUIPromptForm_EscLeavesChipsForThePrompt() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    tui.keys(&["Tab", "Escape"]);
    tui.consistently("esc from the chips keeps the composer", SETTLE, |s| s.contains(CRUMB));
    tui.keys(&["Escape"]);
    tui.wait_gone(CRUMB);
    tui.wait_for("No tasks yet");
}

#[test]
fn TestTUIPromptForm_EscLeavesAdvancedForThePrompt() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui_type(&tui, "/title");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.keys(&["Escape"]);
    tui.consistently("esc from advanced keeps the composer", SETTLE, |s| s.contains(CRUMB));
    tui.text("back home");
    let s = tui.wait_for("❯ back home");
    tui_expect_absent(&h, &s, "title     back home");
}

#[test]
fn TestTUIPromptForm_PopoverFilters() {
    let h = H::new();
    cm_start(&h, TWO);
    // Narrow, so no preview pane repeats the current workflow's description.
    let tui = h.tui_with(TuiOpts::default().size(80, 24));
    tui.wait_for("No tasks yet");
    cm_open(&tui);
    tui.keys(&["Tab"]);
    let s = cm_open_chip(&tui, WORKFLOW, "workflow");
    for needle in ["❯ first", "the first flow", "second"] {
        tui_expect(&h, &s, needle);
    }
    tui_type(&tui, "sec");
    let s = tui.wait_gone("the first flow");
    tui_expect(&h, &s, "❯ second");
    tui_type(&tui, "zz");
    tui.wait_for("(no matches)");
}

#[test]
fn TestTUIPromptForm_WorkflowChipSetsTheWorkflow() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "sec", "workflow ▸ second");
    tui.keys(&["BTab"]);
    cm_expect_field(&h, &cm_submit(&h, &tui, "on second", 1), "workflow", &json!("second"));
}

#[test]
fn TestTUIPromptForm_WorktreeChipModes() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKTREE, "worktree", "off", "worktree ▸ off");
    let s = tui.screen();
    tui_expect_absent(&h, &s, "target ▸");
    tui.keys(&["BTab"]);
    let task = cm_submit(&h, &tui, "no worktree", 1);
    cm_expect_field(&h, &task, "worktree", &json!(false));

    cm_open(&tui);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKTREE, "worktree", "new", "worktree ▸ new branch");
    tui.keys(&["M-a"]);
    tui.wait_for(ADVANCED);
    tui.keys(&["Tab", "Tab", "Tab", "Tab"]);
    tui.text("feat/named");
    tui.wait_for("feat/named");
    tui.keys(&["Tab"]);
    let task = cm_submit(&h, &tui, "new branch", 2);
    cm_expect_field(&h, &task, "worktree", &json!(true));
    cm_expect_field(&h, &task, "branch_name", &json!("feat/named"));
}

#[test]
fn TestTUIPromptForm_TargetChipFromListAndTyped() {
    let h = H::new();
    h.must_git(&["branch", "feature-target"]);
    let tui = cm_started(&h, ONE);
    tui.keys(&["Tab"]);
    let s = cm_open_chip(&tui, TARGET, "target");
    tui_expect(&h, &s, "feature-target");
    tui.keys(&["Escape"]);
    tui.wait_gone("╭─ target ");
    cm_pick(&tui, TARGET, "target", "feature-t", "target ▸ feature-target");
    tui.keys(&["BTab"]);
    cm_expect_field(&h, &cm_submit(&h, &tui, "listed target", 1), "target_branch", &json!("feature-target"));

    cm_open(&tui);
    tui.keys(&["Tab"]);
    cm_open_chip(&tui, TARGET, "target");
    tui_type(&tui, "brand-new");
    tui.wait_for("❯ use \"brand-new\"");
    tui.keys(&["Enter"]);
    tui.wait_for("target ▸ brand-new");
    tui.keys(&["BTab"]);
    cm_expect_field(&h, &cm_submit(&h, &tui, "typed target", 2), "target_branch", &json!("brand-new"));
}

#[test]
fn TestTUIPromptForm_PriorityChip() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    let mut id = 0;
    for (filter, want) in [("low", "low"), ("high", "high"), ("urgent", "urgent"), ("default", "medium")] {
        id += 1;
        if id > 1 {
            cm_open(&tui);
        }
        tui.keys(&["Tab"]);
        let shown = if filter == "default" { "priority ▸ —".to_owned() } else { format!("priority ▸ {filter}") };
        cm_pick(&tui, PRIORITY, "priority", filter, &shown);
        tui.keys(&["BTab"]);
        let task = cm_submit(&h, &tui, &format!("priority {filter}"), id);
        cm_expect_field(&h, &task, "priority", &json!(want));
    }
}

#[test]
fn TestTUIPromptForm_TrackChip() {
    let h = H::new();
    cm_start(&h, ONE);
    h.must_sakusen(&["tracks", "create", "Zoned"]);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_open(&tui);
    tui.keys(&["Tab"]);
    let s = cm_open_chip(&tui, TRACK, "track");
    tui_expect(&h, &s, "❯ none");
    tui_expect(&h, &s, "zoned");
    tui.keys(&["Escape"]);
    tui.wait_gone("╭─ track ");
    cm_pick(&tui, TRACK, "track", "zon", "track ▸ zoned");
    tui.keys(&["BTab"]);
    cm_expect_field(&h, &cm_submit(&h, &tui, "tracked", 1), "track", &json!("zoned"));
}

#[test]
fn TestTUIPromptForm_ScheduleChip() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["Tab"]);
    let s = cm_open_chip(&tui, SCHEDULE, "schedule");
    for needle in ["❯ now", "in 1 hour", "in 4 hours", "tomorrow 09:00"] {
        tui_expect(&h, &s, needle);
    }
    tui_type(&tui, "soon");
    tui.wait_for("✗ invalid time");
    tui.keys(&["Enter"]);
    tui.consistently("an invalid time cannot be chosen", SETTLE, |s| s.contains("╭─ schedule "));
    tui.keys(&["C-w"]);
    tui.wait_for("filter: █");
    tui_type(&tui, "+2h");
    tui.wait_for("❯ +2h");
    tui.keys(&["Enter"]);
    tui.wait_gone("╭─ schedule ");
    let s = tui.wait_gone("schedule ▸ now");
    if !s.contains("schedule ▸ ") {
        errorf!(h, "the chip lost its value:\n{}", s.text());
    }
    tui.keys(&["BTab"]);
    let task = cm_submit(&h, &tui, "later", 1);
    let at = task["not_before"].as_str().and_then(cm_epoch);
    match at {
        Some(at) if (at - (cm_now() + 7200)).abs() < 300 => {}
        _ => errorf!(h, "not_before {} is not about two hours from now", task["not_before"]),
    }
    h.wait_status(1, "pending");

    cm_open(&tui);
    let task = cm_submit(&h, &tui, "right away", 2);
    if !task["not_before"].is_null() {
        errorf!(h, "schedule now sent not_before {}", task["not_before"]);
    }
}

#[test]
fn TestTUIPromptForm_SchedulePresetAndPastTime() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["Tab"]);
    cm_pick(&tui, SCHEDULE, "schedule", "in 4", "schedule ▸ ");
    tui.wait_gone("schedule ▸ now");
    tui.keys(&["BTab"]);
    let task = cm_submit(&h, &tui, "preset", 1);
    match task["not_before"].as_str().and_then(cm_epoch) {
        Some(at) if (at - (cm_now() + 4 * 3600)).abs() < 300 => {}
        _ => errorf!(h, "not_before {} is not four hours from now", task["not_before"]),
    }

    cm_open(&tui);
    tui.keys(&["Tab"]);
    cm_open_chip(&tui, SCHEDULE, "schedule");
    tui_type(&tui, "2020-01-01T00:00:00Z");
    tui.wait_for("❯ 2020-01-01T00:00:00Z");
    tui.keys(&["Enter"]);
    tui.wait_gone("╭─ schedule ");
    tui.keys(&["BTab"]);
    tui.text("too late");
    tui.wait_for("too late");
    tui.keys(&["Enter"]);
    tui.wait_for("✗ schedule is in the past");
    if cm_count(&h) != 1 {
        errorf!(h, "a past schedule created a task");
    }
}

// --- `/` menu ---

#[test]
fn TestTUIPromptForm_SlashMenuOpensAChipPicker() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["/"]);
    let s = tui.wait_for("╭─ commands ");
    for needle in ["/workflow", "/priority", "/title", "/checkout"] {
        tui_expect(&h, &s, needle);
    }
    tui_type(&tui, "pri");
    tui.wait_gone("/workflow");
    tui.keys(&["Enter"]);
    tui.wait_for("╭─ priority ");
    tui_type(&tui, "low");
    tui.keys(&["Enter"]);
    let s = tui.wait_for("priority ▸ low");
    tui_expect_absent(&h, &s, "/pri");
    tui_expect(&h, &s, PLACEHOLDER);
}

#[test]
fn TestTUIPromptForm_SlashMenuFocusesAnAdvancedField() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui_type(&tui, "/title");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.text("via slash");
    let s = tui.wait_for("title     via slash");
    tui_expect(&h, &s, PLACEHOLDER);
}

#[test]
fn TestTUIPromptForm_SlashChipCommandsOpenTheirPicker() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    for (command, title) in [
        ("/workflow", "workflow"),
        ("/worktree", "worktree"),
        ("/target", "target"),
        ("/priority", "priority"),
        ("/track", "track"),
        ("/schedule", "schedule"),
    ] {
        tui_type(&tui, command);
        tui.keys(&["Enter"]);
        tui.wait_for(&format!("╭─ {title} "));
        tui.keys(&["Escape"]);
        tui.wait_gone(&format!("╭─ {title} "));
        tui.keys(&["Escape"]);
        tui.wait_for(PLACEHOLDER);
    }
    tui_type(&tui, "/slug");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.text("via-slash");
    tui.wait_for("slug      via-slash");
}

#[test]
fn TestTUIPromptForm_SlashTargetWithPinnedTargetOpensNothing() {
    let h = H::new();
    let tui = cm_started(&h, "  - {name: pins, target: main, steps: [{name: a, prompt: \"A\"}]}\n");
    tui.wait_for("target main · pinned");
    tui_type(&tui, "/target");
    tui.keys(&["Enter"]);
    tui.wait_gone("╭─ commands ");
    tui.consistently("a locked chip opens no popover", SETTLE, |s| !s.contains("╭─ target "));
}

#[test]
fn TestTUIPromptForm_SlashWithoutAMatchIsText() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["/"]);
    tui.wait_for("╭─ commands ");
    tui_type(&tui, "zz");
    tui.wait_gone("╭─ commands ");
    tui.wait_for("❯ /zz");
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    cm_expect_field(&h, &cm_wait_task(&h, 1), "input", &json!("/zz"));
}

#[test]
fn TestTUIPromptForm_SlashElsewhereIsText() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.text("a/b");
    tui.wait_for("❯ a/b");
    tui.consistently("a slash mid-line opens no menu", SETTLE, |s| !s.contains("╭─ commands "));
    tui.keys(&["C-u", "/"]);
    tui.wait_for("╭─ commands ");
    tui.keys(&["Escape"]);
    tui.wait_gone("╭─ commands ");
    tui.wait_for("❯ /");
    tui_type(&tui, "tmp/x");
    tui.wait_for("❯ /tmp/x");
    tui.consistently("no menu reopens", SETTLE, |s| !s.contains("╭─ commands "));
}

// --- advanced ---

#[test]
fn TestTUIPromptForm_AdvancedToggles() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["M-a"]);
    let s = tui.wait_for(ADVANCED);
    for needle in ["title     auto", "slug      auto", "workdir   checkout root", "branch    sakusen/{{task_id}}-{{task_slug}}", "advanced ▾"] {
        tui_expect(&h, &s, needle);
    }
    tui.keys(&["M-a"]);
    tui.wait_gone(ADVANCED);
    tui.keys(&["Tab"]);
    cm_open_chip_toggle(&tui);
    tui.wait_for(ADVANCED);
}

/// Presses enter on the advanced chip.
fn cm_open_chip_toggle(tui: &Tui<'_>) {
    let mut keys = vec!["Left"; 7];
    keys.extend(std::iter::repeat_n("Right", ADVANCED_CHIP));
    keys.push("Enter");
    tui.keys(&keys);
}

#[test]
fn TestTUIPromptForm_AdvancedFieldsFollowTheWorktree() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["M-a"]);
    tui.wait_for("branch    sakusen/");
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKTREE, "worktree", "exist", "worktree ▸ existing branch");
    let s = tui.wait_until("the checkout field", |s| cm_has_field(s, "checkout"));
    if cm_has_field(&s, "branch") {
        errorf!(h, "an existing branch keeps the branch field:\n{}", s.text());
    }
    cm_pick(&tui, WORKTREE, "worktree", "off", "worktree ▸ off");
    let s = tui.wait_until("no branch fields", |s| !cm_has_field(s, "checkout"));
    if cm_has_field(&s, "branch") || !cm_has_field(&s, "workdir") {
        errorf!(h, "worktree off shows the wrong fields:\n{}", s.text());
    }
}

#[test]
fn TestTUIPromptForm_SubmitCarriesEveryField() {
    let h = H::new();
    h.must_git(&["branch", "feature-target"]);
    let tui = cm_started(&h, TWO);
    tui.text("the input");
    tui.wait_for("❯ the input");
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "sec", "workflow ▸ second");
    cm_pick(&tui, TARGET, "target", "feature-t", "target ▸ feature-target");
    tui.keys(&["M-a"]);
    tui.wait_for(ADVANCED);
    for (value, row) in [
        ("Full Title", "title     Full Title"),
        ("full-slug", "slug      full-slug"),
        ("subdir", "workdir   subdir"),
        ("feat/full", "branch    feat/full"),
    ] {
        tui.keys(&["Tab"]);
        tui.text(value);
        tui.wait_for(row);
    }
    tui.keys(&["Enter"]);
    tui.wait_gone(CRUMB);
    let task = cm_wait_task(&h, 1);
    cm_expect_field(&h, &task, "input", &json!("the input"));
    cm_expect_field(&h, &task, "title", &json!("Full Title"));
    cm_expect_field(&h, &task, "slug", &json!("full-slug"));
    cm_expect_field(&h, &task, "workflow", &json!("second"));
    cm_expect_field(&h, &task, "workdir", &json!("subdir"));
    cm_expect_field(&h, &task, "branch_name", &json!("feat/full"));
    cm_expect_field(&h, &task, "target_branch", &json!("feature-target"));
    cm_expect_field(&h, &task, "worktree", &json!(true));
}

#[test]
fn TestTUIPromptForm_TitleCapsAt200() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui_type(&tui, "/title");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.text(&"t".repeat(230));
    tui.wait_for("ttttt");
    tui.keys(&["BTab", "BTab"]);
    let task = cm_submit(&h, &tui, "capped", 1);
    cm_expect_field(&h, &task, "title", &json!("t".repeat(200)));
}

// --- validation ---

#[test]
fn TestTUIPromptForm_BranchEqualsTargetBlocksSubmit() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.text("conflicting");
    tui.wait_for("❯ conflicting");
    tui.keys(&["C-j"]);
    tui_type(&tui, "/branch");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.text("main");
    tui.wait_for("✗ branch equals target");
    tui.keys(&["Enter"]);
    tui.consistently("the conflict blocks submit", SETTLE, |s| s.contains(CRUMB));
    if cm_count(&h) != 0 {
        errorf!(h, "a conflicting branch created a task");
    }
    tui.keys(&["BSpace"]);
    tui.wait_gone("branch equals target");
    tui.text("n");
    tui.wait_for("✗ branch equals target");
    tui.keys(&["BTab", "BTab", "BTab", "BTab"]);
    cm_pick(&tui, TARGET, "target", "other", "target ▸ other");
    tui.wait_gone("branch equals target");
}

#[test]
fn TestTUIPromptForm_BranchEqualsTargetOpensAdvanced() {
    let h = H::new();
    h.must_git(&["branch", "feat/x"]);
    let tui = cm_started(&h, ONE);
    tui_type(&tui, "/branch");
    tui.keys(&["Enter"]);
    tui.wait_for(ADVANCED);
    tui.text("feat/x");
    tui.wait_for("branch    feat/x");
    tui.keys(&["BTab", "BTab", "BTab", "BTab"]);
    tui.keys(&["M-a"]);
    tui.wait_gone(ADVANCED);
    cm_pick(&tui, TARGET, "target", "feat/x", "target ▸ feat/x");
    let s = tui.wait_for("✗ branch equals target");
    tui_expect(&h, &s, ADVANCED);
}

// --- preview ---

const STEPS: &str = "  - {name: multi, description: plans then builds, target: main, steps: [{name: plan-step, prompt: \"A\"}, {name: build-step, prompt: \"B\"}]}\n  - {name: single, description: one shot, steps: [{name: solo-step, prompt: \"S\"}]}\n";

#[test]
fn TestTUIPromptForm_OneLinePreviewOnANarrowTerminal() {
    let h = H::new();
    cm_start(&h, STEPS);
    let tui = h.tui_with(TuiOpts::default().size(80, 24));
    tui.wait_for("No tasks yet");
    let s = cm_open(&tui);
    tui_expect(&h, &s, "2 steps");
    tui_expect_absent(&h, &s, "plans then builds");
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "single", "workflow ▸ single");
    tui.wait_for("1 steps");
}

#[test]
fn TestTUIPromptForm_TwoPanePreviewOnAWideTerminal() {
    let h = H::new();
    cm_start(&h, STEPS);
    let tui = h.tui_with(TuiOpts::default().size(120, 40));
    tui.wait_for("No tasks yet");
    let s = cm_open(&tui);
    for needle in ["plans then builds", "plan-step", "build-step"] {
        tui_expect(&h, &s, needle);
    }
    let lines = s.lines();
    let heading = lines.iter().position(|l| l.trim_end().ends_with(" pins"));
    let listed = heading.and_then(|i| lines.get(i + 1)).is_some_and(|l| l.contains("target   main") && !l.contains("· pinned"));
    if !listed {
        errorf!(h, "the preview pane does not list the target pin under its pins:\n{}", s.text());
    }
    let shared = s.lines().iter().any(|l| l.contains("❯ Input for the agent") && l.contains("plans then builds"));
    if !shared {
        errorf!(h, "the preview is not beside the composer:\n{}", s.text());
    }
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "single", "workflow ▸ single");
    let s = tui.wait_for("solo-step");
    tui_expect(&h, &s, "one shot");
    tui_expect_absent(&h, &s, "plan-step");
}

// --- continue ---

#[test]
fn TestTUIPromptForm_ContinueShowsPromptAndWorkflowOnly() {
    let h = H::new();
    cm_start(&h, TWO);
    let id = tui_create(&h, "seeded", "second", &[]);
    h.wait_status(id, "completed");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["c"]);
    let s = tui.wait_for(&format!("continue #{id} · seeded"));
    tui_expect(&h, &s, "workflow ▸ second");
    tui_expect(&h, &s, "enter continue");
    for absent in ["worktree ▸", "priority ▸", "advanced", CRUMB] {
        tui_expect_absent(&h, &s, absent);
    }
}

#[test]
fn TestTUIPromptForm_ContinueRunsPickedWorkflowAndPrompt() {
    let h = H::new();
    h.write_config(&cm_yaml(&h, "", TWO));
    h.hook("a", "echo run >> \"$HOME/runs\"\n");
    h.hook("b", "echo run >> \"$HOME/runs\"\n");
    h.start_daemon();
    let id = tui_create(&h, "seeded", "first", &[]);
    h.wait_status(id, "completed");
    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["c"]);
    tui.wait_for("workflow ▸ first");
    tui.text("more work");
    tui.wait_for("❯ more work");
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "sec", "workflow ▸ second");
    tui.keys(&["BTab", "Enter"]);
    tui.wait_gone("continue #");
    h.eventually(TUI_WAIT, "the task ran again", || {
        std::fs::read_to_string(tui_home_file(&h, "runs")).unwrap_or_default().lines().count() >= 2
    });
    h.wait_status(id, "completed");
    let task = h.task(id);
    cm_expect_field(&h, &task, "workflow", &json!("second"));
    cm_expect_field(&h, &task, "title", &json!("seeded"));
    if cm_count(&h) != 1 {
        errorf!(h, "continue created a new task");
    }
}

#[test]
fn TestTUIPromptForm_EscClearsContinueState() {
    let h = H::new();
    cm_start(&h, ONE);
    let id = tui_create(&h, "continued-one", "only", &[]);
    h.wait_status(id, "completed");
    let tui = h.tui();
    tui.wait_for("continued-one");
    tui.keys(&["c"]);
    tui.wait_for("continue #");
    tui.keys(&["Escape"]);
    tui.wait_gone("continue #");
    cm_open(&tui);
    cm_submit(&h, &tui, "new not continued", 2);
    if cm_count(&h) != 2 {
        errorf!(h, "submit after a cancelled continue did not create a new task");
    }
}

// --- blocking ---

#[test]
fn TestTUIPromptForm_BlockingCrumbAndEscClearsIt() {
    let h = H::new();
    cm_start(&h, ONE);
    h.must_sakusen(&["create", "--title", "blocked-one", "--not-before", "2099-01-01T00:00:00Z", "input"]);
    let tui = h.tui();
    tui.wait_for("blocked-one");
    tui.keys(&["N"]);
    tui.wait_for("› new task › blocks #1 blocked-one");
    tui.keys(&["Escape"]);
    tui.wait_gone(CRUMB);
    let s = cm_open(&tui);
    tui_expect_absent(&h, &s, "blocks");
    let task = cm_submit(&h, &tui, "unrelated", 2);
    if task["blocked_by"].as_array().is_some_and(|a| !a.is_empty()) {
        errorf!(h, "the cancelled blocking state reached the new task");
    }
    h.consistently(SETTLE, "task 1 stays unblocked", || h.task(1)["blocked_by"].is_null());
}

// --- saved defaults ---

#[test]
fn TestTUIPromptForm_SubmitSetsSessionDefaults() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "sec", "workflow ▸ second");
    cm_pick(&tui, WORKTREE, "worktree", "off", "worktree ▸ off");
    tui.keys(&["BTab"]);
    cm_submit(&h, &tui, "session defaults", 1);
    let s = cm_open(&tui);
    tui_expect(&h, &s, "workflow ▸ second");
    tui_expect(&h, &s, "worktree ▸ off");
}

#[test]
fn TestTUIPromptForm_SubmitSavesProjectDefaults() {
    let h = H::new();
    h.must_git(&["branch", "existing-work"]);
    let tui = cm_started(&h, TWO);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "sec", "workflow ▸ second");
    cm_pick(&tui, WORKTREE, "worktree", "exist", "worktree ▸ existing branch");
    tui.keys(&["BTab"]);
    tui_type(&tui, "/checkout");
    tui.keys(&["Enter"]);
    tui.wait_for("checkout  —");
    tui.keys(&["Enter"]);
    tui.wait_for("╭─ checkout ");
    tui_type(&tui, "existing-w");
    tui.keys(&["Enter"]);
    tui.wait_for("checkout  existing-work");
    tui.keys(&["Tab"]);
    cm_submit(&h, &tui, "project defaults", 1);
    tui.wait_for("project defaults");

    let next = h.tui();
    next.wait_for("project defaults");
    let s = cm_open(&next);
    tui_expect(&h, &s, "workflow ▸ second");
    tui_expect(&h, &s, "worktree ▸ existing branch");
}

#[test]
fn TestTUIPromptForm_BranchTaskDoesNotSaveDefaults() {
    let h = H::new();
    h.must_git(&["branch", "branch-for-task"]);
    let tui = cm_started(&h, ONE);
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKTREE, "worktree", "off", "worktree ▸ off");
    tui.keys(&["BTab"]);
    cm_submit(&h, &tui, "saved off", 1);
    tui.wait_for("saved off");

    tui.keys(&["b"]);
    tui.wait_for("branch-for-task");
    tui.text("branch-for-task");
    tui.keys(&["Enter"]);
    tui.wait_gone("Select Branch");
    tui.wait_for("branch-for-task");

    let next = h.tui();
    next.wait_for("saved off");
    let s = cm_open(&next);
    tui_expect(&h, &s, "worktree ▸ off");
}

#[test]
fn TestTUIPromptForm_SkippedComposerSavesWorkflow() {
    let h = H::new();
    cm_start(&h, PINNED_OFF_FIRST);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_pinned_create(&tui);

    h.write_config(&cm_yaml(
        &h,
        "",
        "  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n  - {name: pinned, steps: [{name: a, prompt: \"A\"}]}\n",
    ));
    let next = h.tui();
    next.wait_for("pinned");
    cm_open(&next);
    next.wait_for("workflow ▸ pinned");
}

/// The pin belongs to the workflow, so it must not become the project default.
#[test]
fn TestTUIPromptForm_FullyPinnedDoesNotSaveWorktreePin() {
    let h = H::new();
    cm_start(&h, PINNED_OFF_FIRST);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    cm_pinned_create(&tui);

    h.write_config(&cm_yaml(&h, "", PINNED_DROPPED));
    let next = h.tui();
    next.wait_for("pinned");
    cm_open(&next);
    next.wait_for("worktree ▸ new branch");
}

/// A partial pin reaches the same save path through the composer.
#[test]
fn TestTUIPromptForm_ComposerDoesNotSaveWorktreePin() {
    let h = H::new();
    cm_start(
        &h,
        "  - {name: pinned, worktree: false, steps: [{name: a, prompt: \"A\"}]}\n  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = cm_open(&tui);
    tui_expect(&h, &s, "worktree off · pinned");
    cm_submit(&h, &tui, "pin via composer", 1);
    tui.wait_for("pin via composer");

    let next = h.tui();
    next.wait_for("pin via composer");
    cm_open(&next);
    next.keys(&["Tab"]);
    cm_pick(&next, WORKFLOW, "workflow", "plain", "workflow ▸ plain");
    next.wait_for("worktree ▸ new branch");
}

// --- cancel, help, hints ---

#[test]
fn TestTUIPromptForm_EscCancelsComposer() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    tui.text("abandoned");
    tui.wait_for("abandoned");
    tui.keys(&["Escape"]);
    tui.wait_gone(CRUMB);
    tui.wait_for("No tasks yet");
    if cm_count(&h) != 0 {
        errorf!(h, "cancel created a task");
    }
    let s = cm_open(&tui);
    tui_expect_absent(&h, &s, "abandoned");
}

#[test]
fn TestTUIPromptForm_HelpOverlayOpensAndClosesWithCtrlH() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["C-h"]);
    let s = tui.wait_for(" New Task Help ");
    for needle in ["Prompt", "Options", "alt+a", "Press ctrl+h or esc to close"] {
        tui_expect(&h, &s, needle);
    }
    tui.keys(&["C-h"]);
    tui.wait_gone("New Task Help");
    tui.wait_for(CRUMB);
}

#[test]
fn TestTUIPromptForm_HelpOverlayClosesWithEsc() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["C-h"]);
    tui.wait_for("New Task Help");
    tui.keys(&["Escape"]);
    tui.wait_gone("New Task Help");
    tui.wait_for(CRUMB);
}

#[test]
fn TestTUIPromptForm_HelpOverlayIgnoresOtherKeys() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    tui.keys(&["C-h"]);
    tui.wait_for("New Task Help");
    tui.text("typed");
    tui.keys(&["Enter", "M-a"]);
    tui.consistently("overlay stays open", SETTLE, |s| s.contains("New Task Help"));
    tui.keys(&["C-h"]);
    let s = tui.wait_gone("New Task Help");
    tui_expect_absent(&h, &s, "typed");
    tui_expect_absent(&h, &s, ADVANCED);
    tui_expect(&h, &s, PLACEHOLDER);
    if cm_count(&h) != 0 {
        errorf!(h, "a key under the help overlay created a task");
    }
}

#[test]
fn TestTUIPromptForm_FooterShowsTheEssentials() {
    let h = H::new();
    let tui = cm_started(&h, ONE);
    let s = tui.wait_for(PLACEHOLDER);
    let hint = s.lines().iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
    for needle in ["enter create", "ctrl+j newline", "tab options", "/ commands", "ctrl+g editor", "ctrl+h help"] {
        if !hint.contains(needle) {
            errorf!(h, "hint lacks {needle:?}: {hint}");
        }
    }
    for needle in ["alt+t", "alt+W", "alt+]"] {
        if hint.contains(needle) {
            errorf!(h, "hint shows {needle:?}: {hint}");
        }
    }
}

/// The removed focus chords no longer move focus or toggle anything.
#[test]
fn TestTUIPromptForm_OldChordsAreGone() {
    let h = H::new();
    let tui = cm_started(&h, TWO);
    tui.keys(&["M-W", "M-M", "M-w", "M-t", "M-g"]);
    tui.consistently("nothing changes", SETTLE, |s| {
        s.contains("worktree ▸ new branch") && !s.contains("╭─ workflow ") && !s.contains(ADVANCED)
    });
    tui.text("still in prompt");
    tui.wait_for("❯ still in prompt");
}

// --- routine input and RunTask ---

const ROUTINE_TOP: &str = "routines:\n  - {name: ask, workflow: plain}\n";

#[test]
fn TestTUIPromptForm_RoutineInputShowsOnlyThePrompt() {
    let h = H::new();
    h.write_config(&cm_yaml(&h, ROUTINE_TOP, "  - {name: plain, steps: [{name: a, prompt: \"Fill {{task.input}}\"}]}\n"));
    h.start_daemon();
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui_palette(&tui, "RunRoutine ask");
    let s = tui.wait_for("run routine · ask");
    tui_expect(&h, &s, PLACEHOLDER);
    for absent in ["workflow ▸", "priority ▸", "advanced"] {
        tui_expect_absent(&h, &s, absent);
    }
    tui.keys(&["Enter"]);
    tui.wait_for("✗ input required");
}

#[test]
fn TestTUIPromptForm_RunTaskOpensComposerOnTheWorkflow() {
    let h = H::new();
    let tui = {
        cm_start(&h, TWO);
        let tui = h.tui();
        tui.wait_for("No tasks yet");
        tui
    };
    tui_palette(&tui, "RunTask second");
    tui.wait_for(CRUMB);
    tui.wait_for("workflow ▸ second");
    tui.keys(&["Tab"]);
    cm_pick(&tui, WORKFLOW, "workflow", "first", "workflow ▸ first");
    tui.keys(&["BTab"]);
    cm_expect_field(&h, &cm_submit(&h, &tui, "changed it", 1), "workflow", &json!("first"));
}
