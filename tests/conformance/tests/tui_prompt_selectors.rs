#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::escape;

mod tui_support;
use tui_support::*;

const PLAIN_WORKFLOWS: &str = "  - {name: alpha, description: first flow, steps: [{name: one, prompt: p}]}\n  - {name: beta, steps: [{name: two, prompt: p}]}\n  - {name: gamma, steps: [{name: three, prompt: p}]}\n";
const PICKER_WORKFLOWS: &str = "  - {name: apple-job, description: shared-needle, steps: [{name: a, prompt: p}]}\n  - {name: banana-kilo, description: second flow, steps: [{name: b, prompt: p}]}\n  - {name: cherry-go, steps: [{name: c, prompt: p}]}\n  - {name: date-q7, steps: [{name: d, prompt: p}]}\n";
const STEP_WORKFLOWS: &str = "  - {name: pair, steps: [{name: first, prompt: p}, {name: second, prompt: p}]}\n  - {name: trio, steps: [{name: uno, prompt: p}, {name: dos, prompt: p}, {name: tres, prompt: p}]}\n";

const PRIORITY_HINT: &str = "j/k navigate · enter select · 1-4 quick select · esc cancel";
const STEP_HINT: &str = "j/k navigate · enter view · e edit · esc cancel";
const RETRY_HINT: &str = "j/k navigate · enter retry from step · esc cancel";
const FILTER_HINT: &str = "type to filter · ↑/↓ navigate · enter select · esc clear/cancel";
const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";
const QUIET: Duration = Duration::from_millis(500);
const REVERSE_DEP_WAIT: Duration = Duration::from_secs(10);
const SETTLE: Duration = Duration::from_secs(20);

/// Holds a step until `$HOME/sel-release` exists, bounded by the test timeout.
const SEL_HOLD: &str = r#"i=0
while [ ! -e "$HOME/sel-release" ] && [ "$i" -lt 1200 ]; do
  sleep 0.05
  i=$((i+1))
done
"#;

fn sel_yaml(h: &H, workflows: &str, routines: &str) -> String {
    let stub = &h.stub_path;
    let section = if routines.is_empty() {
        String::new()
    } else {
        format!("routines:\n{routines}")
    };
    format!(
        "default_agent: stub\nagents:\n  stub: {{mode: headless, command: \"{stub}\"}}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nworkflows:\n{workflows}{section}"
    )
}

fn sel_start(h: &H, workflows: &str) {
    h.write_config(&sel_yaml(h, workflows, ""));
    h.start_daemon();
}

fn sel_completed(h: &H, title: &str, workflow: &str) -> i64 {
    let id = tui_create(h, title, workflow, &[]);
    h.wait_status(id, "completed");
    id
}

fn sel_pending(h: &H, title: &str, workflow: &str) -> i64 {
    let id = tui_create(h, title, workflow, &["--not-before", FAR_FUTURE]);
    h.wait_status(id, "pending");
    id
}

/// Waits for the selector row `row` to carry the cursor.
fn sel_at(tui: &Tui<'_>, row: &str) -> Screen {
    tui.wait_for_re(&format!(r"(?m)^>\s+{}", escape(row)))
}

/// Waits for the workflow pane's cursor to be on `row`.
fn sel_pane_at(tui: &Tui<'_>, row: &str) -> Screen {
    tui.wait_for_re(&format!(r"> {}", escape(row)))
}

fn sel_open_form(tui: &Tui<'_>) {
    tui.keys(&["n"]);
    tui.wait_for("New Task");
    tui.wait_for("Input for the agent...");
}

/// Opens the form on a config with several workflows and focuses the pane.
fn sel_open_pane(tui: &Tui<'_>) {
    sel_open_form(tui);
    tui.keys(&["M-w"]);
    sel_pane_at(tui, "1. ");
}

fn sel_open_priority(tui: &Tui<'_>) -> Screen {
    tui.keys(&["p"]);
    tui.wait_for("Select Priority");
    sel_at(tui, "1. low")
}

fn sel_open_picker(tui: &Tui<'_>) -> Screen {
    tui_palette(tui, "RunTask");
    tui.wait_for("Run Task");
    tui.wait_for("filter: █");
    sel_at(tui, "apple-job")
}

/// Asserts the filter text shows and that exactly `rows` are listed.
fn sel_wait_rows(tui: &Tui<'_>, filter: &str, rows: &[&str]) -> Screen {
    let all = ["apple-job", "banana-kilo", "cherry-go", "date-q7"];
    let line = format!("filter: {filter}█");
    let list = rows.join(",");
    tui.wait_until(&format!("filter {filter:?} lists {list}"), |s| {
        s.contains(&line) && all.iter().all(|n| s.contains(n) == rows.contains(n))
    })
}

fn sel_open_steps(tui: &Tui<'_>, action: &str) -> Screen {
    tui.keys(&[if action == "edit" { "e" } else { "o" }, "a"]);
    tui.wait_for("Step Context")
}

fn sel_read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn sel_runs(h: &H, name: &str) -> usize {
    sel_read(&tui_home_file(h, name)).lines().count()
}

/// Appends one line to `$HOME/<name>` each time the step runs.
fn sel_counting_hook(name: &str) -> String {
    format!("echo run >> \"$HOME/{name}\"\n")
}

fn sel_wait_runs(h: &H, name: &str, n: usize) {
    h.eventually(SETTLE, &format!("{name} ran {n} times"), || {
        sel_runs(h, name) >= n
    });
}

#[test]
fn TestTUIPromptSelectors_EditorReplacesInput() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    let seen = tui_home_file(&h, "ed-seen");
    let path = tui_home_file(&h, "ed-path");
    let editor = h.fake_editor(&format!(
        "cp \"$1\" \"{seen}\"\nprintf '%s' \"$1\" > \"{path}\"\nprintf '  from editor  \\n' > \"$1\"\n"
    ));

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("  draft text  ");
    tui.wait_for("✈ draft text");
    tui.keys(&["C-g"]);
    tui.wait_for("✈ from editor");

    if sel_read(&seen) != "draft text" {
        errorf!(
            h,
            "editor got {:?}, want the trimmed input",
            sel_read(&seen)
        );
    }
    let temp = sel_read(&path);
    if !temp.ends_with(".md") {
        errorf!(h, "editor file {temp:?} is not markdown");
    }
    h.eventually(SETTLE, "temporary file removed", || {
        !std::path::Path::new(&temp).exists()
    });

    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    let got = h.task(1)["input"].clone();
    if got != json!("from editor") {
        errorf!(h, "submitted input {got}, want the editor's trimmed text");
    }
}

#[test]
fn TestTUIPromptSelectors_EditorEmptyLeavesInput() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    let done = tui_home_file(&h, "ed-done");
    let editor = h.fake_editor(&format!(": > \"$1\"\ntouch \"{done}\"\n"));

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("keep this");
    tui.wait_for("✈ keep this");
    tui.keys(&["C-g"]);
    h.eventually(SETTLE, "editor ran", || {
        std::path::Path::new(&done).exists()
    });
    tui.wait_for("✈ keep this");

    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    let got = h.task(1)["input"].clone();
    if got != json!("keep this") {
        errorf!(h, "submitted input {got}, want the text kept");
    }
}

#[test]
fn TestTUIPromptSelectors_EditorFailureShown() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    let editor = h.fake_editor("exit 3\n");

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.keys(&["C-g"]);
    tui.wait_for("editor exited with error: exit status 3");
}

#[test]
fn TestTUIPromptSelectors_EditorDefaultsToVi() {
    let h = H::new();
    h.write_config(&sel_yaml(
        &h,
        "  - {name: alpha, steps: [{name: one, prompt: p}]}\n",
        "",
    ));
    // Only a step hook can make an executable under another name.
    h.hook(
        "one",
        r#"mkdir -p "$HOME/vibin"
printf '#!/bin/bash\nprintf "from vi" > "$1"\n' > "$HOME/vibin/vi"
chmod +x "$HOME/vibin/vi"
printf '%s' "$HOME/vibin:$PATH" > "$HOME/vipath"
"#,
    );
    h.start_daemon();
    sel_completed(&h, "seeded", "alpha");

    let path = sel_read(&tui_home_file(&h, "vipath"));
    let tui = h.tui_with(TuiOpts::default().env("PATH", path));
    tui.wait_for("seeded");
    sel_open_form(&tui);
    tui.keys(&["C-g"]);
    tui.wait_for("✈ from vi");
}

#[test]
fn TestTUIPromptSelectors_EditorOnlyFromInput() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    let done = tui_home_file(&h, "ed-done");
    let editor = h.fake_editor(&format!("touch \"{done}\"\n"));

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.keys(&["M-t"]);
    tui.wait_for("▸ Title");
    tui.keys(&["C-g"]);
    tui.consistently("form stays open", QUIET, |s| s.contains("▸ Title"));
    if std::path::Path::new(&done).exists() {
        errorf!(h, "ctrl+g in Title must not run the editor");
    }
}

#[test]
fn TestTUIPromptSelectors_EditorImagePathWaitsForKey() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    h.write_file("shot.png", "img");
    let editor = h.fake_editor("printf './shot.png\\n' > \"$1\"\n");

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.keys(&["C-g"]);
    tui.wait_for("✈ ./shot.png");
    tui.consistently("path stays in the text", QUIET, |s| {
        s.contains("✈ ./shot.png") && !s.contains("Attached images:")
    });

    tui.keys(&["Left"]);
    tui.wait_for("■ shot.png");
    tui.wait_gone("✈ ./shot.png");
}

#[test]
fn TestTUIPromptSelectors_ImageAttachedAndSubmitted() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    h.write_file("shot.png", "img");

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("keep me");
    tui.wait_for("✈ keep me");
    tui.keys(&["C-j"]);
    tui.text("./shot.png");
    tui.wait_for("Attached images:");
    let s = tui.wait_for("■ shot.png");
    if s.contains("✈ ./shot.png") {
        errorf!(h, "attached path must leave the text:\n{}", s.text());
    }
    tui.wait_for("✈ keep me");

    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    let task = h.task(1);
    if task["input"] != json!("keep me") {
        errorf!(h, "input {}, want the path line gone", task["input"]);
    }
    let image = task["images"][0].as_str().unwrap_or_default();
    if !image.ends_with("shot.png") {
        errorf!(h, "images: {}", task["images"]);
    }
}

#[test]
fn TestTUIPromptSelectors_ImagePathForms() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    for name in [
        "a.jpg",
        "b.jpeg",
        "c.gif",
        "d.webp",
        "E.PNG",
        "notes.txt",
        "bare.png",
    ] {
        h.write_file(name, "img");
    }
    h.write_file(&tui_home_file(&h, "home.png"), "img");

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    for name in ["a.jpg", "b.jpeg", "c.gif", "d.webp", "E.PNG"] {
        tui.text(&format!("./{name}"));
        tui.wait_for(&format!("■ {name}"));
    }
    tui.text("~/home.png");
    tui.wait_for("■ home.png");

    for kept in ["./notes.txt", "./absent.png", "bare.png"] {
        tui.text(kept);
        let s = tui.wait_for(&format!("✈ {kept}"));
        if s.contains(&format!("■ {}", kept.trim_start_matches("./"))) {
            errorf!(h, "{kept} must not attach:\n{}", s.text());
        }
        tui.keys(&["C-u"]);
        tui.wait_gone(&format!("✈ {kept}"));
    }
}

#[test]
fn TestTUIPromptSelectors_ImageAlreadyAttachedStaysInText() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    h.write_file("shot.png", "img");

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("./shot.png");
    tui.wait_for("■ shot.png");
    tui.text("./shot.png");
    let s = tui.wait_for("✈ ./shot.png");
    if s.text().matches("■ shot.png").count() != 1 {
        errorf!(h, "want one attachment:\n{}", s.text());
    }
}

#[test]
fn TestTUIPromptSelectors_CtrlXRemovesLatestImage() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    h.write_file("first.png", "img");
    h.write_file("second.png", "img");

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("./first.png");
    tui.wait_for("■ first.png");
    tui.text("./second.png");
    tui.wait_for("■ second.png");

    tui.keys(&["M-t"]);
    tui.wait_for("▸ Title");
    tui.keys(&["C-x"]);
    tui.wait_gone("■ second.png");
    tui.wait_for("■ first.png");
    tui.keys(&["C-x"]);
    tui.wait_gone("Attached images:");
}

#[test]
fn TestTUIPromptSelectors_InputPinHidesAndRestores() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: pinned, input: PINNED VALUE, steps: [{name: two, prompt: p}]}\n",
    );

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("typed by hand");
    tui.wait_for("✈ typed by hand");

    tui.keys(&["M-w"]);
    sel_pane_at(&tui, "1. free");
    tui.keys(&["2"]);
    sel_pane_at(&tui, "2. pinned");
    tui.wait_gone("✈");
    tui.keys(&["k"]);
    sel_pane_at(&tui, "1. free");
    tui.wait_for("✈ typed by hand");

    tui.keys(&["j"]);
    sel_pane_at(&tui, "2. pinned");
    tui.wait_gone("✈");
    tui.keys(&["Enter"]);
    tui.wait_for("▸ Title");
    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    let task = h.task(1);
    if task["input"] != json!("PINNED VALUE") || task["workflow"] != json!("pinned") {
        errorf!(h, "want the pinned input on workflow pinned: {task}");
    }
}

#[test]
fn TestTUIPromptSelectors_FocusStaysOnVisibleField() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: pinned, input: PINNED, steps: [{name: two, prompt: p}]}\n",
    );

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.keys(&["M-s"]);
    tui.wait_for("▸ Slug");
    tui.keys(&["M-w"]);
    sel_pane_at(&tui, "1. free");
    tui.keys(&["2"]);
    sel_pane_at(&tui, "2. pinned");
    tui.keys(&["Enter"]);
    tui.wait_gone("> 2. pinned");
    tui.wait_for("▸ Slug");
}

#[test]
fn TestTUIPromptSelectors_GitPinsHideRows() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: nowt, worktree: false, steps: [{name: two, prompt: p}]}\n  - {name: br, branch: pin/branch, steps: [{name: three, prompt: p}]}\n  - {name: co, checkout: existing-b, steps: [{name: four, prompt: p}]}\n  - {name: tgt, target: pin-target, steps: [{name: six, prompt: p}]}\n  - {name: wd, workdir: sub, steps: [{name: seven, prompt: p}]}\n",
    );
    h.must_git(&["branch", "existing-b"]);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.wait_for("Mode: new branch");
    tui.keys(&["M-w"]);
    sel_pane_at(&tui, "1. free");

    tui.keys(&["2"]);
    sel_pane_at(&tui, "2. nowt");
    tui.wait_gone("Worktree:");
    let s = tui.wait_gone("╭─ Git");
    if s.contains("Branch:") || s.contains("Target:") || s.contains("Mode:") {
        errorf!(h, "worktree pin leaves git rows:\n{}", s.text());
    }

    tui.keys(&["3"]);
    sel_pane_at(&tui, "3. br");
    tui.wait_for("╭─ Git");
    tui.wait_gone("Mode:");
    let s = tui.wait_gone("Branch:");
    if !s.contains("Target:") {
        errorf!(h, "branch pin must keep Target:\n{}", s.text());
    }

    tui.keys(&["4"]);
    sel_pane_at(&tui, "4. co");
    tui.wait_gone("Mode:");
    let s = tui.wait_gone("Checkout:");
    if s.contains("Branch:") {
        errorf!(h, "checkout pin must hide Branch:\n{}", s.text());
    }

    tui.keys(&["5"]);
    sel_pane_at(&tui, "5. tgt");
    tui.wait_gone("Target:");
    tui.wait_for("Branch:");
    tui.wait_for("Mode: new branch");

    tui.keys(&["6"]);
    sel_pane_at(&tui, "6. wd");
    tui.wait_gone("Workdir:");
    tui.wait_for("Target:");

    tui.keys(&["1"]);
    sel_pane_at(&tui, "1. free");
    tui.wait_for("Workdir:");
    tui.wait_for("Worktree: on");
}

#[test]
fn TestTUIPromptSelectors_BranchPinAppliesAtSubmit() {
    let h = H::new();
    // The daemon rejects a workflow setting both branch and checkout, so that
    // pin precedence cannot be reached from the form.
    sel_start(
        &h,
        "  - {name: pinbr, branch: pin/branch, target: main, steps: [{name: one, prompt: p}]}\n  - {name: other, steps: [{name: two, prompt: p}]}\n",
    );

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("go");
    tui.wait_for("✈ go");
    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    let task = h.task(1);
    if task["branch"] != json!("pin/branch") {
        errorf!(h, "branch {}, want the branch pin", task["branch"]);
    }
}

#[test]
fn TestTUIPromptSelectors_PaneMovesAndStops() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_pane(&tui);
    sel_pane_at(&tui, "1. alpha");
    tui.keys(&["k"]);
    tui.consistently("stops at the top", QUIET, |s| s.contains("> 1. alpha"));
    tui.keys(&["j"]);
    sel_pane_at(&tui, "2. beta");
    tui.keys(&["Down"]);
    sel_pane_at(&tui, "3. gamma");
    tui.keys(&["j"]);
    tui.consistently("stops at the bottom", QUIET, |s| s.contains("> 3. gamma"));
    tui.keys(&["Up"]);
    sel_pane_at(&tui, "2. beta");
    tui.keys(&["k"]);
    sel_pane_at(&tui, "1. alpha");
    tui.keys(&["G"]);
    sel_pane_at(&tui, "3. gamma");
    tui.keys(&["1"]);
    sel_pane_at(&tui, "1. alpha");
    tui.keys(&["2"]);
    sel_pane_at(&tui, "2. beta");
    tui.keys(&["9"]);
    tui.consistently("absent number ignored", QUIET, |s| s.contains("> 2. beta"));
    tui.keys(&["g", "g"]);
    tui.consistently("no gg in the pane", QUIET, |s| s.contains("> 2. beta"));
}

#[test]
fn TestTUIPromptSelectors_PaneFullyPinnedNeverCreates() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: full, input: all set, worktree: false, steps: [{name: two, prompt: p}]}\n",
    );

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_pane(&tui);
    tui.keys(&["j"]);
    sel_pane_at(&tui, "2. full");
    tui.consistently("form stays open", QUIET, |s| s.contains("New Task"));
    if h.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(
            h,
            "selecting a fully pinned workflow must not create a task"
        );
    }
}

#[test]
fn TestTUIPromptSelectors_PaneIgnoresInputKeys() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    h.write_file("shot.png", "img");
    let done = tui_home_file(&h, "ed-done");
    let editor = h.fake_editor(&format!("touch \"{done}\"\n"));

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("line one");
    tui.wait_for("✈ line one");
    tui.keys(&["C-j"]);
    tui.text("./shot.png");
    tui.wait_for("■ shot.png");
    tui.keys(&["M-w"]);
    sel_pane_at(&tui, "1. alpha");

    tui.keys(&["C-g", "C-x", "C-j"]);
    tui.consistently("pane keys are inert", QUIET, |s| {
        s.contains("> 1. alpha") && s.contains("■ shot.png") && s.contains("✈ line one")
    });
    if std::path::Path::new(&done).exists() {
        errorf!(h, "ctrl+g in the workflow pane must not run the editor");
    }
    tui.keys(&["Enter"]);
    tui.wait_gone("> 1. alpha");
    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    if h.task(1)["input"] != json!("line one") {
        errorf!(h, "ctrl+j in the pane added text: {}", h.task(1)["input"]);
    }
}

#[test]
fn TestTUIPromptSelectors_ContinueFormClearedFirstWorkflow() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_completed(&h, "seeded", "beta");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["c"]);
    let s = tui.wait_for("New Task");
    if s.contains("blocks") {
        errorf!(h, "continue title must stay plain:\n{}", s.text());
    }
    tui.wait_for("Input for the agent...");
    tui.keys(&["M-w"]);
    sel_pane_at(&tui, "1. alpha");
}

#[test]
fn TestTUIPromptSelectors_ContinueIgnoresTitleAllowsEmpty() {
    let h = H::new();
    h.write_config(&sel_yaml(&h, PLAIN_WORKFLOWS, ""));
    h.hook("one", &sel_counting_hook("runs-one"));
    h.start_daemon();
    let id = sel_completed(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["c"]);
    tui.wait_for("Input for the agent...");
    tui.keys(&["M-t"]);
    tui.wait_for("▸ Title");
    tui.text("ignored-title");
    tui.wait_for("ignored-title");
    tui.keys(&["Enter"]);

    sel_wait_runs(&h, "runs-one", 2);
    h.wait_status(id, "completed");
    let task = h.task(id);
    if task["title"] != json!("seeded") || task["workflow"] != json!("alpha") {
        errorf!(h, "continue must keep the title and use alpha: {task}");
    }
}

#[test]
fn TestTUIPromptSelectors_ContinueUsesPickedWorkflow() {
    let h = H::new();
    h.write_config(&sel_yaml(&h, PLAIN_WORKFLOWS, ""));
    h.hook("one", &sel_counting_hook("runs"));
    h.hook("two", &sel_counting_hook("runs"));
    h.start_daemon();
    let id = sel_completed(&h, "seeded", "alpha");
    sel_wait_runs(&h, "runs", 1);

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["c"]);
    tui.wait_for("Input for the agent...");
    tui.keys(&["M-w"]);
    sel_pane_at(&tui, "1. alpha");
    tui.keys(&["j"]);
    sel_pane_at(&tui, "2. beta");
    tui.keys(&["Enter"]);
    tui.wait_gone("> 2. beta");
    tui.keys(&["Enter"]);

    sel_wait_runs(&h, "runs", 2);
    h.wait_status(id, "completed");
    let got = h.task(id)["workflow"].clone();
    if got != json!("beta") {
        errorf!(h, "continue used workflow {got}, want the picked beta");
    }
}

#[test]
fn TestTUIPromptSelectors_BlockingFormTitle() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["N"]);
    // A title-less task cannot be seeded: the daemon always generates one.
    tui.wait_for(" New Task (blocks #1 seeded) ");
}

#[test]
fn TestTUIPromptSelectors_NewTaskBlocksSelected() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["N"]);
    tui.wait_for("blocks #1");
    tui.text("the blocker");
    tui.wait_for("✈ the blocker");
    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "2", "--json"]).code == 0
    });

    h.eventually(REVERSE_DEP_WAIT, "the new task blocks #1", || {
        h.task(1)["blocked_by"] == json!([2])
    });
    if !h.task(2)["blocked_by"].is_null() {
        errorf!(h, "new task must not wait on #1: {}", h.task(2));
    }
    tui.consistently("no cycle error", QUIET, |s| !s.contains("cycle"));
}

#[test]
fn TestTUIPromptSelectors_PinnedNewTaskBlocksSelected() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: full, input: all set, worktree: false, steps: [{name: one, prompt: p}]}\n  - {name: free, steps: [{name: two, prompt: p}]}\n",
    );
    sel_pending(&h, "seeded", "free");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["N"]);
    tui.wait_for("Create task from \"full\" (all fields pinned)?");
    tui.keys(&["y"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "2", "--json"]).code == 0
    });

    h.eventually(REVERSE_DEP_WAIT, "the new task blocks #1", || {
        h.task(1)["blocked_by"] == json!([2])
    });
    tui.consistently("no cycle error", QUIET, |s| !s.contains("cycle"));
}

#[test]
fn TestTUIPromptSelectors_NavigationStopsAtEnds() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    sel_open_priority(&tui);
    tui.keys(&["k"]);
    tui.consistently("no wrap at the top", QUIET, |s| {
        s.lines()
            .iter()
            .any(|l| l.starts_with('>') && l.contains("1. low"))
    });
    tui.keys(&["j"]);
    sel_at(&tui, "2. medium");
    tui.keys(&["Down"]);
    sel_at(&tui, "3. high");
    tui.keys(&["j"]);
    sel_at(&tui, "4. urgent");
    tui.keys(&["j"]);
    tui.consistently("no wrap at the bottom", QUIET, |s| {
        s.lines()
            .iter()
            .any(|l| l.starts_with('>') && l.contains("4. urgent"))
    });
    tui.keys(&["Up"]);
    sel_at(&tui, "3. high");
    tui.keys(&["k"]);
    sel_at(&tui, "2. medium");
}

#[test]
fn TestTUIPromptSelectors_JumpsAndPaging() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    sel_open_priority(&tui);
    tui.keys(&["G"]);
    sel_at(&tui, "4. urgent");
    tui.keys(&["g", "g"]);
    sel_at(&tui, "1. low");
    tui.keys(&["C-d"]);
    sel_at(&tui, "3. high");
    tui.keys(&["C-u"]);
    sel_at(&tui, "1. low");
    tui.keys(&["PageDown"]);
    sel_at(&tui, "3. high");
    tui.keys(&["PageUp"]);
    sel_at(&tui, "1. low");

    tui.keys(&["G"]);
    sel_at(&tui, "4. urgent");
    tui.keys(&["g", "k"]);
    sel_at(&tui, "3. high");
    tui.keys(&["g"]);
    tui.consistently("interrupted gg stays put", QUIET, |s| {
        s.lines()
            .iter()
            .any(|l| l.starts_with('>') && l.contains("3. high"))
    });
}

#[test]
fn TestTUIPromptSelectors_NumberChoosesAndCancels() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    sel_open_priority(&tui);
    tui.keys(&["9"]);
    tui.consistently("absent number ignored", QUIET, |s| {
        s.contains("Select Priority")
    });
    tui.keys(&["Escape"]);
    tui.wait_gone("Select Priority");
    sel_open_priority(&tui);
    tui.keys(&["q"]);
    tui.wait_gone("Select Priority");
    if h.task(1)["priority"] != json!("medium") {
        errorf!(h, "cancel changed the priority: {}", h.task(1));
    }

    sel_open_priority(&tui);
    tui.keys(&["3"]);
    tui.wait_gone("Select Priority");
    h.eventually(SETTLE, "priority high", || {
        h.task(1)["priority"] == json!("high")
    });
}

#[test]
fn TestTUIPromptSelectors_DisabledRowsSkipped() {
    let h = H::new();
    h.write_config(&sel_yaml(&h, STEP_WORKFLOWS, ""));
    h.hook("dos", SEL_HOLD);
    h.start_daemon();
    let id = tui_create(&h, "seeded", "trio", &[]);
    h.wait_status(id, "running");
    h.eventually(SETTLE, "uno finished", || {
        h.sakusen(&["step-context", &id.to_string(), "--step", "uno"])
            .stdout
            .contains("stub response")
    });

    let tui = h.tui();
    tui.wait_for("seeded");
    sel_open_steps(&tui, "view");
    tui.wait_for("· tres (pending)");
    sel_at(&tui, "1. ✓ uno");
    tui.keys(&["G"]);
    sel_at(&tui, "2. ⟳ dos (running)");
    tui.keys(&["j"]);
    tui.consistently("disabled row skipped", QUIET, |s| {
        s.lines()
            .iter()
            .any(|l| l.starts_with('>') && l.contains("dos"))
    });
    tui.keys(&["C-d"]);
    tui.consistently("paging lands on an actionable row", QUIET, |s| {
        s.lines()
            .iter()
            .any(|l| l.starts_with('>') && l.contains("dos"))
    });
    tui.keys(&["3"]);
    tui.consistently("disabled row cannot be chosen", QUIET, |s| {
        s.contains("Step Context")
    });
    h.write_file(&tui_home_file(&h, "sel-release"), "");
}

#[test]
fn TestTUIPromptSelectors_EnterOnDisabledRowIgnored() {
    let h = H::new();
    sel_start(&h, STEP_WORKFLOWS);
    sel_pending(&h, "seeded", "trio");

    let tui = h.tui();
    tui.wait_for("seeded");
    sel_open_steps(&tui, "view");
    tui.wait_for("· uno (pending)");
    tui.keys(&["Enter"]);
    tui.consistently("enter on a disabled row is ignored", QUIET, |s| {
        s.contains("Step Context")
    });
}

#[test]
fn TestTUIPromptSelectors_StepEKeyEdits() {
    let h = H::new();
    sel_start(&h, STEP_WORKFLOWS);
    let id = sel_completed(&h, "seeded", "pair");
    let editor = h.fake_editor("printf 'edited context' > \"$1\"\n");

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("seeded");
    sel_open_steps(&tui, "view");
    sel_at(&tui, "1. ✓ first");
    tui.keys(&["e"]);
    h.eventually(SETTLE, "context edited", || {
        h.step_context(id, "first").contains("edited context")
    });
}

#[test]
fn TestTUIPromptSelectors_StepVKeyViews() {
    let h = H::new();
    sel_start(&h, STEP_WORKFLOWS);
    sel_completed(&h, "seeded", "pair");

    let tui = h.tui();
    tui.wait_for("seeded");
    sel_open_steps(&tui, "edit");
    sel_at(&tui, "1. ✓ first");
    tui.keys(&["j"]);
    sel_at(&tui, "2. ✓ second");
    tui.keys(&["v"]);
    tui.wait_for("Step Context: second");
    tui.wait_for("stub response");
}

#[test]
fn TestTUIPromptSelectors_StepKeysSkipDisabledAndOthers() {
    let h = H::new();
    sel_start(&h, STEP_WORKFLOWS);
    sel_pending(&h, "seeded", "trio");
    let done = tui_home_file(&h, "ed-done");
    let editor = h.fake_editor(&format!("touch \"{done}\"\n"));

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("seeded");
    sel_open_steps(&tui, "view");
    tui.wait_for("· uno (pending)");
    tui.keys(&["e", "v"]);
    tui.consistently("disabled row refuses e and v", QUIET, |s| {
        s.contains("Step Context")
    });
    tui.keys(&["Escape"]);
    tui.wait_gone("Step Context");

    sel_open_priority(&tui);
    tui.keys(&["e", "v"]);
    tui.consistently("other selectors ignore e and v", QUIET, |s| {
        s.contains("Select Priority")
    });
    if std::path::Path::new(&done).exists() {
        errorf!(
            h,
            "e must not open the editor outside an actionable step row"
        );
    }
}

#[test]
fn TestTUIPromptSelectors_FilterTakesLettersAndDigits() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_picker(&tui);
    tui.keys(&["j"]);
    sel_wait_rows(&tui, "j", &["apple-job"]);
    tui.keys(&["k"]);
    sel_wait_rows(&tui, "jk", &[]);
    tui.keys(&["C-w"]);
    sel_wait_rows(
        &tui,
        "",
        &["apple-job", "banana-kilo", "cherry-go", "date-q7"],
    );
    for (key, filter, rows) in [
        ("k", "k", vec!["banana-kilo"]),
        (
            "BSpace",
            "",
            vec!["apple-job", "banana-kilo", "cherry-go", "date-q7"],
        ),
        ("g", "g", vec!["cherry-go"]),
        (
            "BSpace",
            "",
            vec!["apple-job", "banana-kilo", "cherry-go", "date-q7"],
        ),
        ("q", "q", vec!["date-q7"]),
        ("7", "q7", vec!["date-q7"]),
    ] {
        tui.keys(&[key]);
        sel_wait_rows(&tui, filter, &rows);
    }
}

#[test]
fn TestTUIPromptSelectors_FilterMatchesNameOnlyAnyCase() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_picker(&tui);
    tui_type(&tui, "BANANA");
    sel_wait_rows(&tui, "BANANA", &["banana-kilo"]);
    tui.keys(&["C-w"]);
    sel_wait_rows(
        &tui,
        "",
        &["apple-job", "banana-kilo", "cherry-go", "date-q7"],
    );
    tui_type(&tui, "shared-needle");
    tui.wait_for("(no matches)");
}

#[test]
fn TestTUIPromptSelectors_FilterableNavigation() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_picker(&tui);
    tui.keys(&["Down"]);
    sel_at(&tui, "banana-kilo");
    tui.keys(&["C-n"]);
    sel_at(&tui, "cherry-go");
    tui.keys(&["C-j"]);
    sel_at(&tui, "date-q7");
    tui.keys(&["Up"]);
    sel_at(&tui, "cherry-go");
    tui.keys(&["C-p"]);
    sel_at(&tui, "banana-kilo");
    tui.keys(&["C-k"]);
    sel_at(&tui, "apple-job");
    tui.keys(&["C-d"]);
    sel_at(&tui, "cherry-go");
    tui.keys(&["C-u"]);
    sel_at(&tui, "apple-job");
    tui.keys(&["PageDown"]);
    sel_at(&tui, "cherry-go");
    tui.keys(&["PageUp"]);
    sel_at(&tui, "apple-job");
}

#[test]
fn TestTUIPromptSelectors_FilterCursorKeepsPosition() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_picker(&tui);
    tui.keys(&["Down", "Down"]);
    sel_at(&tui, "cherry-go");
    // Every name contains `a` or `e`, so `e` keeps three rows and row 3 in range.
    tui.keys(&["e"]);
    sel_wait_rows(&tui, "e", &["apple-job", "cherry-go", "date-q7"]);
    sel_at(&tui, "date-q7");
    tui.keys(&["-"]);
    sel_wait_rows(&tui, "e-", &["apple-job", "date-q7"]);
    sel_at(&tui, "apple-job");
}

#[test]
fn TestTUIPromptSelectors_FilterEscClearsThenCancels() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_picker(&tui);
    tui.keys(&["a"]);
    tui.wait_for("filter: a█");
    tui.keys(&["Escape"]);
    tui.wait_for("filter: █");
    tui.keys(&["Escape"]);
    tui.wait_gone("Run Task");
    tui.wait_for("No tasks yet");
}

#[test]
fn TestTUIPromptSelectors_FilterEnterWithNoMatchStays() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_picker(&tui);
    tui.keys(&["z", "z"]);
    tui.wait_for("(no matches)");
    tui.keys(&["Enter"]);
    tui.consistently("enter ignored with no match", QUIET, |s| {
        s.contains("Run Task") && s.contains("(no matches)")
    });
}

#[test]
fn TestTUIPromptSelectors_NumberedRowsAndOverrideHint() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded-row", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded-row");
    let s = sel_open_priority(&tui);
    if s.contains("seeded-row") {
        errorf!(h, "selector must take over the screen:\n{}", s.text());
    }
    for row in ["1. low", "2. medium", "3. high", "4. urgent", PRIORITY_HINT] {
        if !s.contains(row) {
            errorf!(h, "missing {row:?}:\n{}", s.text());
        }
    }
    // Every non-filterable dialog overrides the default numbered hint.
    if s.contains("1-9 quick select") {
        errorf!(h, "override hint must replace the default:\n{}", s.text());
    }
}

#[test]
fn TestTUIPromptSelectors_FilterableRendering() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = sel_open_picker(&tui);
    for want in ["filter: █", FILTER_HINT, "shared-needle"] {
        if !s.contains(want) {
            errorf!(h, "missing {want:?}:\n{}", s.text());
        }
    }
    if s.contains("1. apple-job") || s.contains("second flow") {
        errorf!(
            h,
            "want no numbers and only the current description:\n{}",
            s.text()
        );
    }
    tui.keys(&["Down"]);
    sel_at(&tui, "banana-kilo");
    tui.wait_for("second flow");
    let s = tui.wait_gone("shared-needle");
    if !s.contains("second flow") {
        errorf!(h, "description must follow the cursor:\n{}", s.text());
    }
    tui_type(&tui, "zz");
    tui.wait_for("(no matches)");
}

#[test]
fn TestTUIPromptSelectors_PriorityChosen() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    sel_open_priority(&tui);
    tui.keys(&["j", "j", "j"]);
    sel_at(&tui, "4. urgent");
    tui.keys(&["Enter"]);
    tui.wait_gone("Select Priority");
    h.eventually(SETTLE, "priority urgent", || {
        h.task(1)["priority"] == json!("urgent")
    });
}

#[test]
fn TestTUIPromptSelectors_StepContextOutcomes() {
    let h = H::new();
    sel_start(&h, STEP_WORKFLOWS);
    let id = sel_completed(&h, "seeded", "pair");
    let editor = h.fake_editor("printf 'via enter' > \"$1\"\n");

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("seeded");

    let s = sel_open_steps(&tui, "view");
    for want in ["first", "second", STEP_HINT] {
        if !s.contains(want) {
            errorf!(h, "Step Context missing {want:?}:\n{}", s.text());
        }
    }
    tui.keys(&["Escape"]);
    tui.wait_gone("Step Context");
    tui.wait_for("seeded");

    sel_open_steps(&tui, "view");
    sel_at(&tui, "1. ✓ first");
    tui.keys(&["Enter"]);
    tui.wait_for("Step Context: first");
    tui.wait_for("stub response");
    tui.keys(&["Escape"]);
    tui.wait_for("seeded");

    sel_open_steps(&tui, "edit");
    sel_at(&tui, "1. ✓ first");
    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "context edited", || {
        h.step_context(id, "first").contains("via enter")
    });
}

#[test]
fn TestTUIPromptSelectors_RetryFromChosenStep() {
    let h = H::new();
    h.write_config(&sel_yaml(&h, STEP_WORKFLOWS, ""));
    h.hook("first", &sel_counting_hook("runs-first"));
    h.hook(
        "second",
        "echo run >> \"$HOME/runs-second\"\n[ -e \"$HOME/sel-release\" ] || exit 1\n",
    );
    h.start_daemon();
    let id = tui_create(&h, "seeded", "pair", &[]);
    h.wait_status(id, "failed");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["r"]);
    let s = tui.wait_for("Retry From Step");
    tui.wait_for(RETRY_HINT);
    if !s.contains("first") || !s.contains("second") {
        errorf!(h, "steps not listed:\n{}", s.text());
    }
    tui.keys(&["Escape"]);
    tui.wait_gone("Retry From Step");
    tui.consistently("cancel keeps the task failed", QUIET, |s| {
        s.contains("seeded")
    });
    if sel_runs(&h, "runs-second") != 1 {
        errorf!(h, "cancel must not retry");
    }

    h.write_file(&tui_home_file(&h, "sel-release"), "");
    tui.keys(&["r"]);
    tui.wait_for("Retry From Step");
    tui.keys(&["2"]);
    tui.wait_gone("Retry From Step");
    sel_wait_runs(&h, "runs-second", 2);
    h.wait_status(id, "completed");
    if sel_runs(&h, "runs-first") != 1 {
        errorf!(h, "retry from second must not rerun first");
    }
}

#[test]
fn TestTUIPromptSelectors_RunTaskOutcome() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_picker(&tui);
    tui.keys(&["Down"]);
    sel_at(&tui, "banana-kilo");
    tui.keys(&["Enter"]);
    tui.wait_for("Input for the agent...");
    tui.text("picked it");
    tui.wait_for("✈ picked it");
    tui.keys(&["Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    if h.task(1)["workflow"] != json!("banana-kilo") {
        errorf!(h, "chosen workflow not used: {}", h.task(1));
    }
}

#[test]
fn TestTUIPromptSelectors_RunRoutineOutcome() {
    let h = H::new();
    h.write_config(&sel_yaml(
        &h,
        PLAIN_WORKFLOWS,
        "  - {name: nightly, workflow: alpha}\n  - {name: other, workflow: beta}\n",
    ));
    h.start_daemon();

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    tui_palette(&tui, "RunRoutine");
    tui.wait_for("Run Routine");
    sel_at(&tui, "nightly");
    tui.keys(&["Enter"]);
    tui.wait_gone("Run Routine");
    h.eventually(SETTLE, "routine ran", || {
        h.must_sakusen(&["routines", "runs", "nightly"])
            .contains('#')
    });
}

#[test]
fn TestTUIPromptSelectors_SelectorKeysOnTaskInfo() {
    let h = H::new();
    sel_start(&h, STEP_WORKFLOWS);
    sel_completed(&h, "seeded", "pair");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["Enter"]);
    tui.wait_for("Workflow Progress");
    sel_open_steps(&tui, "view");
    tui.wait_for(STEP_HINT);
    tui.keys(&["j"]);
    sel_at(&tui, "2. ✓ second");
    tui.keys(&["Escape"]);
    tui.wait_gone("Step Context");
    tui.wait_for("Workflow Progress");
}
