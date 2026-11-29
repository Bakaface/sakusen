#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;

mod tui_support;
use tui_support::*;

/// Long enough to catch a key that was wrongly acted on.
const SETTLE: Duration = Duration::from_millis(400);

const TWO: &str = "  - {name: first, steps: [{name: a, prompt: \"A\"}]}\n  - {name: second, steps: [{name: b, prompt: \"B\"}]}\n";
const ONE: &str = "  - {name: only, steps: [{name: a, prompt: \"A\"}]}\n";

fn fm_yaml(h: &H, git: &str, workflows: &str) -> String {
    let stub = &h.stub_path;
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\n  tm: {{mode: tmux, command: \"{stub}\"}}\npoll_interval: 100ms\ngit:\n  base_branch: main\n{git}on_complete: none\noptions:\n  animation:\n    enabled: false\nworkflows:\n{workflows}"
    )
}

fn fm_start(h: &H, workflows: &str) {
    h.write_config(&fm_yaml(h, "", workflows));
    h.start_daemon();
}

fn fm_open(tui: &Tui<'_>) -> Screen {
    tui.keys(&["n"]);
    tui.wait_for("New Task")
}

fn fm_started<'a>(h: &'a H, workflows: &str) -> Tui<'a> {
    fm_start(h, workflows);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui
}

/// Where the form's focus is. The `▸` marker stays on the last task-pane field
/// while the workflow pane is active, so the pane's `>` cursor is read first.
fn fm_focus(s: &Screen) -> String {
    if s.lines().iter().any(|l| fm_workflow_cursor(l)) {
        return "Workflow".to_string();
    }
    for line in s.lines() {
        if let Some((_, rest)) = line.split_once("▸ ") {
            return rest.split(':').next().unwrap_or("").trim().to_string();
        }
    }
    "Input".to_string()
}

fn fm_workflow_cursor(line: &str) -> bool {
    line.split_once("> ").is_some_and(|(_, rest)| {
        rest.starts_with(|c: char| c.is_ascii_digit()) && rest.contains(". ")
    })
}

fn fm_wait_focus(tui: &Tui<'_>, field: &str) -> Screen {
    tui.wait_until(&format!("focus on {field}"), |s| fm_focus(s) == field)
}

/// Presses each key in turn, requiring focus to land on the paired field.
fn fm_walk(tui: &Tui<'_>, steps: &[(&str, &str)]) {
    for (key, field) in steps {
        tui.keys(&[key]);
        fm_wait_focus(tui, field);
    }
}

fn fm_stays(tui: &Tui<'_>, what: &str, field: &str) {
    tui.consistently(what, SETTLE, |s| fm_focus(s) == field);
}

fn fm_task_id(h: &H, title: &str) -> i64 {
    let listed = h.sakusen_json(&["tasks", "--json"]);
    let found = listed.as_array().and_then(|tasks| {
        tasks
            .iter()
            .find(|t| t["title"].as_str() == Some(title))
            .and_then(|t| t["id"].as_i64())
    });
    match found {
        Some(id) => id,
        None => fatalf!(h, "no task titled {title:?} in {listed}"),
    }
}

fn fm_count(h: &H) -> usize {
    h.sakusen_json(&["tasks", "--json"])
        .as_array()
        .map_or(0, Vec::len)
}

fn fm_expect_field(h: &H, task: &Value, field: &str, want: &Value) {
    if &task[field] != want {
        errorf!(h, "task {field}: got {}, want {want}", task[field]);
    }
}

/// Types a title, submits, and waits until the task is listed.
fn fm_submit_titled(tui: &Tui<'_>, title: &str) {
    tui.text("form input");
    tui.wait_for("form input");
    tui.keys(&["M-t"]);
    fm_wait_focus(tui, "Title");
    tui.text(title);
    tui.wait_for(title);
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for(title);
}

/// True when `letter` is drawn with the underline attribute.
fn fm_underlined(s: &Screen, letter: &str) -> bool {
    Regex::new(&format!(
        r"\x1b\[([0-9;]*;)?4(;[0-9;]*)?m(\x1b\[[0-9;]*m)*{letter}"
    ))
    .is_ok_and(|re| re.is_match(s.styled()))
}

#[test]
fn TestTUIPromptForm_FieldsAndPlaceholders() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    let s = fm_wait_focus(&tui, "Input");
    for needle in [
        " New Task ",
        "Title: ",
        "Slug: ",
        "auto-generated if left blank",
        "Workdir: ",
        "checkout root if left blank",
        "✈ ",
        "Input for the agent...",
        "Git",
        "Worktree: on",
        "(alt+W)",
        "Mode: new branch",
        "(alt+M)",
        "Branch: ",
        "sakusen/{{task_id}}-{{task_slug}}",
        "Target: ",
        "main",
        "Workflow",
        "1. first",
        "2. second",
    ] {
        tui_expect(&h, &s, needle);
    }

    let text = s.text();
    let order = ["Title: ", "Slug: ", "Workdir: ", "✈ ", "Worktree: "];
    let positions: Vec<usize> = order.iter().filter_map(|n| text.find(n)).collect();
    if positions.len() != order.len() || positions.windows(2).any(|w| w[0] >= w[1]) {
        errorf!(h, "rows out of order:\n{text}");
    }

    tui.keys(&["M-M"]);
    let s = tui.wait_for("Mode: existing branch");
    tui_expect(&h, &s, "Checkout: ");
    tui_expect(&h, &s, "existing branch name");
    tui_expect_absent(&h, &s, "Branch: ");

    tui.keys(&["M-W"]);
    let s = tui.wait_for("Worktree: off (runs in current directory)");
    tui_expect_absent(&h, &s, "Mode: ");
    tui_expect_absent(&h, &s, "Target: ");
}

#[test]
fn TestTUIPromptForm_ConfiguredPlaceholders() {
    let h = H::new();
    h.write_config(
        &fm_yaml(&h, "  branch_template: \"feat/{{task_slug}}\"\n", ONE)
            .replace("base_branch: main", "base_branch: trunk"),
    );
    h.start_daemon();
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = fm_open(&tui);
    tui_expect(&h, &s, "feat/{{task_slug}}");
    tui_expect(&h, &s, "trunk");
}

#[test]
fn TestTUIPromptForm_WorkflowFrameOnlyWithSeveral() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    let s = fm_wait_focus(&tui, "Input");
    tui_expect(&h, &s, "Git");
    tui_expect_absent(&h, &s, "Workflow");
    tui_expect_absent(&h, &s, "1. only");
}

#[test]
fn TestTUIPromptForm_FramesSideBySideOrStacked() {
    let h = H::new();
    fm_start(&h, TWO);
    let wide = h.tui_with(TuiOpts::default().size(80, 30));
    wide.wait_for("No tasks yet");
    let s = fm_open(&wide);
    let shared = s
        .lines()
        .iter()
        .any(|l| l.contains("Git") && l.contains("Workflow"));
    if !shared {
        errorf!(h, "frames not side by side at width 80:\n{}", s.text());
    }

    let narrow = h.tui_with(TuiOpts::default().size(50, 40));
    narrow.wait_for("No tasks yet");
    let s = fm_open(&narrow);
    let git = s.lines().iter().position(|l| l.contains("Git"));
    let workflow = s.lines().iter().position(|l| l.contains("Workflow"));
    match (git, workflow) {
        (Some(g), Some(w)) if g < w => {}
        _ => errorf!(h, "frames not stacked at width 50:\n{}", s.text()),
    }
}

#[test]
fn TestTUIPromptForm_MnemonicsUnderlined() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    let s = fm_wait_focus(&tui, "Input");
    for letter in ["T", "S", "G", "W", "I"] {
        if !fm_underlined(&s, letter) {
            errorf!(h, "{letter} is not underlined:\n{}", s.styled());
        }
    }

    tui.text("x");
    let s = tui.wait_gone("Input for the agent...");
    if fm_underlined(&s, "I") {
        errorf!(h, "I stays underlined with text typed:\n{}", s.styled());
    }
}

#[test]
fn TestTUIPromptForm_InputGrowsWithSoftWrap() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.text(&"word ".repeat(60));
    tui.wait_until("wrapped input rows", |s| {
        s.lines().iter().filter(|l| l.contains("✈")).count() >= 3
    });
}

#[test]
fn TestTUIPromptForm_TitleCapsAt200AndValuesAreTrimmed() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.text("  padded input  ");
    tui.wait_for("padded input");
    tui.keys(&["M-t"]);
    fm_wait_focus(&tui, "Title");
    let long = "t".repeat(230);
    tui.text(&long);
    tui.wait_for("ttttt");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("ttttt");

    let listed = h.sakusen_json(&["tasks", "--json"]);
    let task = &listed[0];
    fm_expect_field(&h, task, "title", &json!("t".repeat(200)));
    fm_expect_field(&h, task, "input", &json!("padded input"));
}

#[test]
fn TestTUIPromptForm_AttachedImagesListed() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    let image = format!("{}/shot.png", h.home);
    h.write_file(&image, "png");
    tui.text(&image);
    tui.keys(&["C-j"]);
    let s = tui.wait_for("Attached images:");
    tui_expect(&h, &s, &format!("■ shot.png ({image})"));
}

#[test]
fn TestTUIPromptForm_OpensClearedWithFocusOnInput() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    fm_wait_focus(&tui, "Input");
    tui.text("stale input");
    tui.wait_for("stale input");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("stale input");
    let s = fm_open(&tui);
    tui_expect_absent(&h, &s, "stale input");
    tui_expect(&h, &s, "Input for the agent...");
    if fm_focus(&s) != "Input" {
        errorf!(h, "focus is not on Input:\n{}", s.text());
    }
}

#[test]
fn TestTUIPromptForm_NoDaemonIgnoresNewTaskKey() {
    let h = H::new();
    h.write_config(&fm_yaml(&h, "", TWO));
    let tui = h.tui_with(TuiOpts::default().no_wait());
    tui.wait_until("first draw", |s| !s.text().trim().is_empty());
    tui.keys(&["n"]);
    tui.consistently("no form opens", SETTLE, |s| !s.contains("New Task"));
}

#[test]
fn TestTUIPromptForm_NoProjectIgnoresNewTaskKey() {
    let h = H::new();
    fm_start(&h, TWO);
    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    tui.wait_for("No tasks yet");
    tui.keys(&["n"]);
    tui.consistently("no form opens", SETTLE, |s| !s.contains("New Task"));
}

const PINNED_PROMPT: &str = "Create task from \"pinned\" (all fields pinned)?  y yes · n no · e edit";

/// `n` on a fully pinned default workflow: the prompt, and no form.
fn fm_pinned_prompt(tui: &Tui<'_>) {
    tui.keys(&["n"]);
    tui.wait_for(PINNED_PROMPT);
    tui.consistently("no form opens", SETTLE, |s| !s.contains("New Task"));
}

/// `n` then `y` on a fully pinned default workflow creates its task.
fn fm_pinned_create(tui: &Tui<'_>) {
    fm_pinned_prompt(tui);
    tui.keys(&["y"]);
    tui.wait_gone(PINNED_PROMPT);
    tui.wait_for("pinned");
}

#[test]
fn TestTUIPromptForm_FullyPinnedConfirmsAndSkipsForm() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pinned, input: \"pinned text\", worktree: false, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_pinned_prompt(&tui);
    if fm_count(&h) != 0 {
        errorf!(h, "the prompt must not create a task before y");
    }
    tui.keys(&["y"]);
    tui.wait_gone(PINNED_PROMPT);
    tui.consistently("no form opens", SETTLE, |s| !s.contains("New Task"));

    let listed = h.sakusen_json(&["tasks", "--json"]);
    let task = &listed[0];
    fm_expect_field(&h, task, "input", &json!("pinned text"));
    fm_expect_field(&h, task, "worktree", &json!(false));
}

#[test]
fn TestTUIPromptForm_FullyPinnedWithBranchAndTargetSkipsForm() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pinned, input: \"pinned text\", worktree: true, branch: feat/pin, target: main, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_pinned_create(&tui);
    tui.consistently("no form opens", SETTLE, |s| !s.contains("New Task"));
    if fm_count(&h) != 1 {
        errorf!(h, "want one task from the pinned workflow");
    }
}

#[test]
fn TestTUIPromptForm_FullyPinnedPromptCancels() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pinned, input: \"pinned text\", worktree: false, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    for cancel in ["n", "Escape"] {
        fm_pinned_prompt(&tui);
        tui.keys(&[cancel]);
        tui.wait_gone(PINNED_PROMPT);
        tui.consistently("nothing opens", SETTLE, |s| s.contains("No tasks yet") && !s.contains("New Task"));
    }
    if fm_count(&h) != 0 {
        errorf!(h, "a cancelled prompt must not create a task");
    }
}

#[test]
fn TestTUIPromptForm_FullyPinnedPromptEditOpensForm() {
    let h = H::new();
    fm_start(&h, PINNED_OFF_FIRST);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_pinned_prompt(&tui);
    tui.keys(&["e"]);
    tui.wait_for("New Task");
    tui.wait_gone(PINNED_PROMPT);
    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["2"]);
    tui.wait_for("> 2. plain");
    tui.keys(&["Enter"]);
    // The pinned input kept focus off Input, and focus stays on a visible field.
    fm_wait_focus(&tui, "Title");
    tui.keys(&["Tab", "Tab", "Tab"]);
    fm_wait_focus(&tui, "Input");
    tui.text("picked another");
    tui.wait_for("picked another");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("picked another");

    let listed = h.sakusen_json(&["tasks", "--json"]);
    fm_expect_field(&h, &listed[0], "workflow", &json!("plain"));
    fm_expect_field(&h, &listed[0], "input", &json!("picked another"));
}

#[test]
fn TestTUIPromptForm_PartialPinsOpenForm() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: partial, worktree: true, branch: feat/pin, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = fm_open(&tui);
    tui_expect_absent(&h, &s, "Branch: ");
    tui_expect_absent(&h, &s, "Worktree: ");
    tui_expect(&h, &s, "Target: ");
}

#[test]
fn TestTUIPromptForm_HiddenWorkflowsNotListed() {
    let h = H::new();
    h.write_file(
        &format!("{}/.sakusen/workflows/secret.yml", h.project_dir),
        "steps:\n  - name: s\n    prompt: \"S\"\n",
    );
    let tui = fm_started(&h, TWO);
    let s = tui.wait_for("2. second");
    tui_expect_absent(&h, &s, "secret");
}

#[test]
fn TestTUIPromptForm_ToggleSurvivesAcrossFormsInSession() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    tui.keys(&["Escape"]);
    tui.wait_gone("New Task");
    let s = fm_open(&tui);
    tui_expect(&h, &s, "Worktree: off");
}

#[test]
fn TestTUIPromptForm_CtrlJInsertsNewlineAndKeepsEarlierLines() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.text("first line");
    tui.wait_for("first line");
    for line in ["second line", "third line", "fourth line"] {
        tui.keys(&["C-j"]);
        tui.wait_until("new input row", |s| {
            s.lines().iter().filter(|l| l.contains("✈")).count() >= 2
        });
        tui.text(line);
        tui.wait_for(line);
    }
    let s = tui.screen();
    tui_expect(&h, &s, "first line");
    tui_expect(&h, &s, "New Task");
}

#[test]
fn TestTUIPromptForm_NewlineKeepsEarlierLinesOnSmallTerminal() {
    let h = H::new();
    fm_start(&h, ONE);
    let tui = h.tui_with(TuiOpts::default().size(80, 24));
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui.text("first line");
    tui.wait_for("first line");
    tui.keys(&["C-j"]);
    tui.text("second line");
    let s = tui.wait_for("second line");
    tui_expect(&h, &s, "first line");
}

#[test]
fn TestTUIPromptForm_CtrlJIgnoredInSingleLineFieldAndWorkflowPane() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    tui.keys(&["M-t"]);
    fm_wait_focus(&tui, "Title");
    tui.text("ab");
    tui.wait_for("ab");
    tui.keys(&["C-j"]);
    tui.text("cd");
    tui.wait_for("abcd");
    tui.consistently("input stays one row", SETTLE, |s| {
        s.lines().iter().filter(|l| l.contains("✈")).count() == 1
    });

    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["C-j"]);
    tui.consistently("workflow pane keeps focus", SETTLE, |s| {
        fm_focus(s) == "Workflow" && s.contains("New Task")
    });
}

#[test]
fn TestTUIPromptForm_WordJumpKeys() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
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
}

#[test]
fn TestTUIPromptForm_TypingClearsValidationError() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["Enter"]);
    tui.wait_for("description required");
    tui.text("x");
    tui.wait_gone("description required");

    tui.keys(&["BSpace"]);
    tui.wait_for("Input for the agent...");
    tui.keys(&["Enter"]);
    tui.wait_for("description required");
    tui.keys(&["M-t"]);
    fm_wait_focus(&tui, "Title");
    tui.text("y");
    tui.wait_gone("description required");
}

#[test]
fn TestTUIPromptForm_TabCycleWithWorkflowPane() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    fm_wait_focus(&tui, "Input");
    fm_walk(
        &tui,
        &[
            ("Tab", "Branch"),
            ("Tab", "Target"),
            ("Tab", "Workflow"),
            ("Tab", "Title"),
            ("Tab", "Slug"),
            ("Tab", "Workdir"),
            ("Tab", "Input"),
            ("C-n", "Branch"),
            ("C-p", "Input"),
            ("BTab", "Workdir"),
            ("BTab", "Slug"),
            ("BTab", "Title"),
            ("BTab", "Workflow"),
            ("BTab", "Target"),
        ],
    );
}

#[test]
fn TestTUIPromptForm_TabCycleWrapsWithOneWorkflow() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    fm_wait_focus(&tui, "Input");
    fm_walk(
        &tui,
        &[
            ("Tab", "Branch"),
            ("Tab", "Target"),
            ("Tab", "Title"),
            ("BTab", "Target"),
        ],
    );
}

#[test]
fn TestTUIPromptForm_TabCycleFollowsModeAndWorktree() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-M"]);
    tui.wait_for("Mode: existing branch");
    fm_wait_focus(&tui, "Input");
    fm_walk(&tui, &[("Tab", "Checkout"), ("BTab", "Input")]);

    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    fm_walk(&tui, &[("Tab", "Title"), ("BTab", "Input")]);
}

#[test]
fn TestTUIPromptForm_TabCycleSkipsPinnedFields() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, worktree: true, branch: feat/pin, workdir: sub, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    fm_wait_focus(&tui, "Input");
    fm_walk(
        &tui,
        &[
            ("Tab", "Target"),
            ("Tab", "Title"),
            ("Tab", "Slug"),
            ("Tab", "Input"),
        ],
    );
}

#[test]
fn TestTUIPromptForm_DirectFocusKeys() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    fm_walk(
        &tui,
        &[
            ("M-t", "Title"),
            ("M-s", "Slug"),
            ("M-i", "Input"),
            ("M-g", "Branch"),
            ("M-w", "Workflow"),
            ("M-t", "Title"),
            ("M-w", "Workflow"),
            ("M-Enter", "Input"),
        ],
    );
}

#[test]
fn TestTUIPromptForm_GitFocusFollowsModeAndPins() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-M"]);
    tui.wait_for("Mode: existing branch");
    fm_walk(&tui, &[("M-g", "Checkout")]);
}

#[test]
fn TestTUIPromptForm_GitFocusNoOpWithoutGitFields() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    fm_wait_focus(&tui, "Input");
    tui.keys(&["M-g"]);
    fm_stays(&tui, "alt+g ignored with worktree off", "Input");
}

#[test]
fn TestTUIPromptForm_GitFocusNoOpWhenGitPinned() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, worktree: true, branch: feat/pin, target: main, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    fm_wait_focus(&tui, "Input");
    tui.keys(&["M-g"]);
    fm_stays(&tui, "alt+g ignored with git pinned", "Input");
}

#[test]
fn TestTUIPromptForm_WorkflowFocusNoOpWithOneWorkflow() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    fm_wait_focus(&tui, "Input");
    tui.keys(&["M-w"]);
    fm_stays(&tui, "alt+w ignored with one workflow", "Input");
}

/// A pinned input is supplied by the workflow, so alt+i must not let keys edit it.
#[test]
fn TestTUIPromptForm_PinnedInputNotEditableByFocusKey() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, input: \"pinned text\", steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    fm_wait_focus(&tui, "Title");
    tui.keys(&["M-i"]);
    tui.text("zz");
    tui.keys(&["M-t"]);
    tui.text("TitleSix");
    tui.wait_for("TitleSix");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("TitleSix");
    let id = fm_task_id(&h, "TitleSix");
    fm_expect_field(&h, &h.task(id), "input", &json!("pinned text"));
}

/// Pane cycling reaches the same hidden box as alt+i.
#[test]
fn TestTUIPromptForm_PinnedInputNotEditableByPaneCycle() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, input: \"pinned text\", steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui.keys(&["M-g"]);
    fm_wait_focus(&tui, "Branch");
    tui.keys(&["M-["]);
    tui.text("zz");
    tui.keys(&["M-t"]);
    tui.text("TitleSix");
    tui.wait_for("TitleSix");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("TitleSix");
    let id = fm_task_id(&h, "TitleSix");
    fm_expect_field(&h, &h.task(id), "input", &json!("pinned text"));
}

#[test]
fn TestTUIPromptForm_PaneCycleForward() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    fm_wait_focus(&tui, "Input");
    fm_walk(
        &tui,
        &[
            ("M-]", "Branch"),
            ("M-]", "Workflow"),
            ("M-]", "Input"),
            ("M-Tab", "Branch"),
        ],
    );
}

#[test]
fn TestTUIPromptForm_PaneCycleBackward() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    fm_wait_focus(&tui, "Input");
    fm_walk(
        &tui,
        &[("M-[", "Workflow"), ("M-[", "Branch"), ("M-[", "Input")],
    );
    // tmux drops the meta flag on M-BTab, so the sequence is sent as bytes.
    tui.text("\x1b\x1b[Z");
    fm_wait_focus(&tui, "Workflow");
}

#[test]
fn TestTUIPromptForm_PaneCycleWithoutWorkflowPane() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    fm_wait_focus(&tui, "Input");
    fm_walk(
        &tui,
        &[
            ("M-]", "Branch"),
            ("M-]", "Input"),
            ("M-[", "Branch"),
            ("M-[", "Input"),
        ],
    );
}

#[test]
fn TestTUIPromptForm_PaneCycleSkipsGitWhenWorktreeOff() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    fm_wait_focus(&tui, "Input");
    fm_walk(
        &tui,
        &[
            ("M-]", "Workflow"),
            ("M-]", "Input"),
            ("M-[", "Workflow"),
            ("M-[", "Input"),
        ],
    );
}

#[test]
fn TestTUIPromptForm_WorktreeToggleMovesFocusFromGit() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-g"]);
    fm_wait_focus(&tui, "Branch");
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    fm_wait_focus(&tui, "Input");

    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: on");
    tui.keys(&["M-t"]);
    fm_wait_focus(&tui, "Title");
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    fm_stays(&tui, "title keeps focus", "Title");
}

#[test]
fn TestTUIPromptForm_WorktreeOffWithPinnedInputFocusesFirstField() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, input: \"pinned text\", steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui.keys(&["M-g"]);
    fm_wait_focus(&tui, "Branch");
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    fm_wait_focus(&tui, "Title");
}

#[test]
fn TestTUIPromptForm_WorktreeToggleNoOpWhenPinned() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, worktree: true, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = fm_open(&tui);
    tui_expect_absent(&h, &s, "Worktree: ");
    tui.keys(&["M-W"]);
    tui.consistently("branch stays visible", SETTLE, |s| s.contains("Branch: "));
}

#[test]
fn TestTUIPromptForm_BranchModeMovesFocusToInput() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-g"]);
    fm_wait_focus(&tui, "Branch");
    tui.keys(&["M-M"]);
    tui.wait_for("Mode: existing branch");
    fm_wait_focus(&tui, "Input");
    tui.keys(&["M-M"]);
    tui.wait_for("Mode: new branch");
}

#[test]
fn TestTUIPromptForm_BranchModeNoOpWhenWorktreeOff() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    tui.keys(&["M-M"]);
    tui.keys(&["M-W"]);
    let s = tui.wait_for("Worktree: on");
    tui_expect(&h, &s, "Mode: new branch");
}

#[test]
fn TestTUIPromptForm_BranchModeNoOpWhenPinned() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, worktree: true, branch: feat/pin, steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui.keys(&["M-t"]);
    fm_wait_focus(&tui, "Title");
    tui.keys(&["M-M"]);
    fm_stays(&tui, "alt+M ignored with branch pinned", "Title");
    let s = tui.screen();
    tui_expect_absent(&h, &s, "Checkout: ");
}

#[test]
fn TestTUIPromptForm_TogglesWorkFromWorkflowPane() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["M-M"]);
    tui.wait_for("Mode: existing branch");
    fm_wait_focus(&tui, "Input");

    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
}

#[test]
fn TestTUIPromptForm_SubmitCarriesEveryField() {
    let h = H::new();
    h.must_git(&["branch", "feature-target"]);
    let tui = fm_started(&h, TWO);
    tui.text("the input");
    tui.wait_for("the input");
    tui.keys(&["M-t"]);
    fm_wait_focus(&tui, "Title");
    tui.text("Full Title");
    tui.keys(&["M-s"]);
    fm_wait_focus(&tui, "Slug");
    tui.text("full-slug");
    tui.keys(&["Tab"]);
    fm_wait_focus(&tui, "Workdir");
    tui.text("subdir");
    tui.keys(&["M-g"]);
    fm_wait_focus(&tui, "Branch");
    tui.text("feat/full");
    tui.keys(&["Tab"]);
    fm_wait_focus(&tui, "Target");
    tui.text("feature-target");
    tui.wait_for("feature-target");
    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["2"]);
    tui.wait_for("> 2. second");
    tui.keys(&["Enter"]);
    tui.wait_until("focus back on the task pane", |s| fm_focus(s) != "Workflow");
    tui.consistently("workflow confirm keeps the form", SETTLE, |s| {
        s.contains("New Task")
    });

    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("Full Title");
    let id = fm_task_id(&h, "Full Title");
    let task = h.task(id);
    fm_expect_field(&h, &task, "input", &json!("the input"));
    fm_expect_field(&h, &task, "slug", &json!("full-slug"));
    fm_expect_field(&h, &task, "workflow", &json!("second"));
    fm_expect_field(&h, &task, "workdir", &json!("subdir"));
    fm_expect_field(&h, &task, "branch_name", &json!("feat/full"));
    fm_expect_field(&h, &task, "target_branch", &json!("feature-target"));
    fm_expect_field(&h, &task, "worktree", &json!(true));
}

#[test]
fn TestTUIPromptForm_SubmitsFromAnyTaskField() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.text("input from elsewhere");
    tui.wait_for("input from elsewhere");
    tui.keys(&["M-g"]);
    fm_wait_focus(&tui, "Branch");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("input from elsewhere");
    if fm_count(&h) != 1 {
        errorf!(h, "want one task after submit from a git field");
    }
}

#[test]
fn TestTUIPromptForm_EmptyInputRequired() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["Enter"]);
    tui.wait_for("description required");
    tui.consistently("form stays", SETTLE, |s| s.contains("New Task"));
    if fm_count(&h) != 0 {
        errorf!(h, "an empty form created a task");
    }
}

#[test]
fn TestTUIPromptForm_CheckoutValueAllowsEmptyInput() {
    let h = H::new();
    h.must_git(&["branch", "existing-work"]);
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-M"]);
    tui.wait_for("Mode: existing branch");
    tui.keys(&["M-g"]);
    fm_wait_focus(&tui, "Checkout");
    tui.text("existing-work");
    tui.wait_for("existing-work");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("existing-work");
    let listed = h.sakusen_json(&["tasks", "--json"]);
    fm_expect_field(&h, &listed[0], "checkout_branch", &json!("existing-work"));
}

#[test]
fn TestTUIPromptForm_PinnedInputAllowsEmptySubmit() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pins, input: \"pinned text\", steps: [{name: a, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("pinned text");
    let listed = h.sakusen_json(&["tasks", "--json"]);
    fm_expect_field(&h, &listed[0], "input", &json!("pinned text"));
}

#[test]
fn TestTUIPromptForm_TmuxFirstStepAllowsEmptySubmit() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: paned, steps: [{name: a, agent: tm, prompt: \"A\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("paned");
    if fm_count(&h) != 1 {
        errorf!(h, "want one task from the tmux-first workflow");
    }
}

#[test]
fn TestTUIPromptForm_CreateFailureShown() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.text("will fail");
    tui.wait_for("will fail");
    tui.keys(&["Tab", "BTab", "BTab"]);
    fm_wait_focus(&tui, "Workdir");
    tui.text("../escape");
    tui.wait_for("../escape");
    tui.keys(&["Enter"]);
    tui.wait_for("failed to create task:");
    if fm_count(&h) != 0 {
        errorf!(h, "a failed create left a task");
    }
}

#[test]
fn TestTUIPromptForm_CreatedTaskSelectedAtTop() {
    let h = H::new();
    fm_start(&h, ONE);
    h.must_sakusen(&["create", "--title", "older-one", "input"]);
    h.must_sakusen(&["create", "--title", "older-two", "input"]);
    let tui = h.tui();
    tui.wait_for("older-one");
    tui.wait_for("older-two");
    tui.keys(&["j"]);
    fm_open(&tui);
    fm_submit_titled(&tui, "fresh-task");
    // The delete prompt names the row under the cursor.
    tui.keys(&["d", "d"]);
    tui.wait_for("Delete #3 \"fresh-task\"?");
}

#[test]
fn TestTUIPromptForm_SubmitSetsSessionDefaults() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    tui.text("session defaults");
    tui.wait_for("session defaults");
    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["2"]);
    tui.wait_for("> 2. second");
    tui.keys(&["Enter"]);
    tui.wait_until("focus back on the task pane", |s| fm_focus(s) != "Workflow");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("session defaults");

    fm_open(&tui);
    tui.keys(&["M-w"]);
    let s = tui.wait_for("> 2. second");
    tui_expect(&h, &s, "Worktree: off");
}

#[test]
fn TestTUIPromptForm_SubmitSavesProjectDefaults() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: on");
    tui.keys(&["M-M"]);
    tui.wait_for("Mode: existing branch");
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    tui.text("project defaults");
    tui.wait_for("project defaults");
    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["2"]);
    tui.wait_for("> 2. second");
    tui.keys(&["Enter"]);
    tui.wait_until("focus back on the task pane", |s| fm_focus(s) != "Workflow");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("project defaults");

    let next = h.tui();
    next.wait_for("project defaults");
    fm_open(&next);
    next.keys(&["M-w"]);
    let s = next.wait_for("> 2. second");
    tui_expect(&h, &s, "Worktree: off");
    next.keys(&["M-W"]);
    let s = next.wait_for("Worktree: on");
    tui_expect(&h, &s, "Mode: existing branch");
}

#[test]
fn TestTUIPromptForm_BranchTaskDoesNotSaveDefaults() {
    let h = H::new();
    h.must_git(&["branch", "branch-for-task"]);
    let tui = fm_started(&h, ONE);
    tui.keys(&["M-W"]);
    tui.wait_for("Worktree: off");
    tui.text("saved off");
    tui.wait_for("saved off");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("saved off");

    tui.keys(&["b"]);
    tui.wait_for("branch-for-task");
    tui.text("branch-for-task");
    tui.keys(&["Enter"]);
    tui.wait_gone("Select");
    tui.wait_for("branch-for-task");

    let next = h.tui();
    next.wait_for("saved off");
    let s = fm_open(&next);
    tui_expect(&h, &s, "Worktree: off");
}

const PINNED_OFF_FIRST: &str = "  - {name: pinned, input: \"pinned text\", worktree: false, steps: [{name: a, prompt: \"A\"}]}\n  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n";
const PINNED_DROPPED: &str = "  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n";

#[test]
fn TestTUIPromptForm_SkippedFormSavesWorkflow() {
    let h = H::new();
    fm_start(&h, PINNED_OFF_FIRST);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_pinned_create(&tui);

    h.write_config(&fm_yaml(
        &h,
        "",
        "  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n  - {name: pinned, steps: [{name: a, prompt: \"A\"}]}\n",
    ));
    let next = h.tui();
    next.wait_for("pinned");
    fm_open(&next);
    next.keys(&["M-w"]);
    next.wait_for("> 2. pinned");
}

/// The pin belongs to the workflow, so it must not become the project default.
#[test]
fn TestTUIPromptForm_FullyPinnedDoesNotSaveWorktreePin() {
    let h = H::new();
    fm_start(&h, PINNED_OFF_FIRST);
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_pinned_create(&tui);

    h.write_config(&fm_yaml(&h, "", PINNED_DROPPED));
    let next = h.tui();
    next.wait_for("pinned");
    let s = fm_open(&next);
    next.wait_for_re("Worktree: (on|off)");
    tui_expect(&h, &s, "Worktree: on");
}

/// A partial pin reaches the same save path through the form.
#[test]
fn TestTUIPromptForm_FormDoesNotSaveWorktreePin() {
    let h = H::new();
    fm_start(
        &h,
        "  - {name: pinned, worktree: false, steps: [{name: a, prompt: \"A\"}]}\n  - {name: plain, steps: [{name: b, prompt: \"B\"}]}\n",
    );
    let tui = h.tui();
    tui.wait_for("No tasks yet");
    fm_open(&tui);
    tui.text("pin via form");
    tui.wait_for("pin via form");
    tui.keys(&["Enter"]);
    tui.wait_gone("New Task");
    tui.wait_for("pin via form");

    let next = h.tui();
    next.wait_for("pin via form");
    fm_open(&next);
    next.keys(&["M-w"]);
    fm_wait_focus(&next, "Workflow");
    next.keys(&["2"]);
    next.wait_for("> 2. plain");
    let s = next.wait_for_re("Worktree: (on|off)");
    tui_expect(&h, &s, "Worktree: on");
}

#[test]
fn TestTUIPromptForm_EscCancelsForm() {
    let h = H::new();
    let tui = fm_started(&h, TWO);
    tui.text("abandoned");
    tui.wait_for("abandoned");
    tui.keys(&["Escape"]);
    tui.wait_gone("New Task");
    tui.wait_for("No tasks yet");
    if fm_count(&h) != 0 {
        errorf!(h, "cancel created a task");
    }

    let s = fm_open(&tui);
    tui_expect_absent(&h, &s, "abandoned");
    tui.keys(&["M-w"]);
    fm_wait_focus(&tui, "Workflow");
    tui.keys(&["Escape"]);
    tui.wait_gone("New Task");
    tui.wait_for("No tasks yet");
}

#[test]
fn TestTUIPromptForm_EscClearsBlockingState() {
    let h = H::new();
    fm_start(&h, ONE);
    h.must_sakusen(&["create", "--title", "blocked-one", "input"]);
    let tui = h.tui();
    tui.wait_for("blocked-one");
    tui.keys(&["N"]);
    tui.wait_for("New Task (blocks #1");
    tui.keys(&["Escape"]);
    tui.wait_gone("New Task");
    let s = fm_open(&tui);
    tui_expect_absent(&h, &s, "blocks");
    fm_submit_titled(&tui, "unrelated");
    let id = fm_task_id(&h, "unrelated");
    if h.task(id)["blocked_by"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
    {
        errorf!(h, "the cancelled blocking state reached the new task");
    }
}

#[test]
fn TestTUIPromptForm_EscClearsContinueState() {
    let h = H::new();
    fm_start(&h, ONE);
    h.must_sakusen(&["create", "--title", "continued-one", "input"]);
    h.wait_status(1, "completed");
    let tui = h.tui();
    tui.wait_for("continued-one");
    tui.keys(&["c"]);
    tui.wait_for("New Task");
    tui.keys(&["Escape"]);
    tui.wait_gone("New Task");
    fm_open(&tui);
    fm_submit_titled(&tui, "new-not-continued");
    if fm_count(&h) != 2 {
        errorf!(
            h,
            "submit after a cancelled continue did not create a new task"
        );
    }
}

#[test]
fn TestTUIPromptForm_HelpOverlayOpensAndClosesWithCtrlH() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["C-h"]);
    let s = tui.wait_for(" New Task Help ");
    for needle in ["Input", "Focus", "Toggles", "Press ctrl+h or esc to close"] {
        tui_expect(&h, &s, needle);
    }
    tui.keys(&["C-h"]);
    tui.wait_gone("New Task Help");
    tui.wait_for(" New Task ");
}

#[test]
fn TestTUIPromptForm_HelpOverlayClosesWithEsc() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["C-h"]);
    tui.wait_for("New Task Help");
    tui.keys(&["Escape"]);
    tui.wait_gone("New Task Help");
    tui.wait_for(" New Task ");
}

#[test]
fn TestTUIPromptForm_HelpOverlayIgnoresOtherKeys() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    tui.keys(&["C-h"]);
    tui.wait_for("New Task Help");
    tui.text("typed");
    tui.keys(&["Enter", "M-W"]);
    tui.consistently("overlay stays open", SETTLE, |s| {
        s.contains("New Task Help")
    });
    tui.keys(&["C-h"]);
    let s = tui.wait_gone("New Task Help");
    tui_expect_absent(&h, &s, "typed");
    tui_expect(&h, &s, "Input for the agent...");
    tui_expect(&h, &s, "Worktree: on");
    if fm_count(&h) != 0 {
        errorf!(h, "a key under the help overlay created a task");
    }
}

#[test]
fn TestTUIPromptForm_ShortHintShowsEssentialsOnly() {
    let h = H::new();
    let tui = fm_started(&h, ONE);
    let s = fm_wait_focus(&tui, "Input");
    let hint = s
        .lines()
        .iter()
        .rev()
        .find(|l| !l.trim().is_empty())
        .cloned()
        .unwrap_or_default();
    for needle in ["enter", "esc", "tab", "alt+]", "ctrl+j", "ctrl+h"] {
        if !hint.contains(needle) {
            errorf!(h, "hint lacks {needle:?}: {hint}");
        }
    }
    for needle in ["alt+t", "alt+s", "alt+W", "ctrl+g", "ctrl+x"] {
        if hint.contains(needle) {
            errorf!(h, "hint shows {needle:?}: {hint}");
        }
    }
}
