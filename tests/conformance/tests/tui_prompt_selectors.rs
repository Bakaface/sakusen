#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::escape;

mod tui_support;
use tui_support::*;

const PLAIN_WORKFLOWS: &str = "  - {name: alpha, description: first flow, steps: [{name: one, prompt: p}]}\n  - {name: beta, steps: [{name: two, prompt: p}]}\n  - {name: gamma, steps: [{name: three, prompt: p}]}\n";
const PICKER_WORKFLOWS: &str = "  - {name: apple-job, description: shared-needle, steps: [{name: a, prompt: p}]}\n  - {name: banana-kilo, description: second flow, steps: [{name: b, prompt: p}]}\n  - {name: cherry-go, steps: [{name: c, prompt: p}]}\n  - {name: date-q7, steps: [{name: d, prompt: p}]}\n";
const STEP_WORKFLOWS: &str = "  - {name: pair, retry: {max_attempts: 0}, steps: [{name: first, prompt: p}, {name: second, prompt: p}]}\n  - {name: trio, steps: [{name: uno, prompt: p}, {name: dos, prompt: p}, {name: tres, prompt: p}]}\n";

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

/// Waits for the popover row `row` to carry the `❯` cursor.
fn sel_at(tui: &Tui<'_>, row: &str) -> Screen {
    tui.wait_for_re(&format!(r"❯ {}", escape(row)))
}

/// Whether some line has the cursor on a row containing `row`.
fn sel_cursor_on(s: &Screen, row: &str) -> bool {
    s.lines().iter().any(|l| l.split_once("❯ ").is_some_and(|(_, rest)| rest.contains(row)))
}

fn sel_open_form(tui: &Tui<'_>) {
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.wait_for("Input for the agent...");
}

/// Opens the composer's workflow popover from the prompt.
fn sel_open_workflows(tui: &Tui<'_>) {
    sel_open_form(tui);
    tui.keys(&["Tab", "Enter"]);
    tui.wait_for("╭─ workflow ");
}

/// From the chip row, picks the workflow `name` in its popover.
fn sel_pick_workflow(tui: &Tui<'_>, name: &str) {
    tui.keys(&["Left", "Left", "Left", "Left", "Left", "Left", "Enter"]);
    tui.wait_for("╭─ workflow ");
    tui_type(tui, name);
    sel_at(tui, name);
    tui.keys(&["Enter"]);
    tui.wait_for(&format!("workflow ▸ {name}"));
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
    tui.wait_for("❯ draft text");
    tui.keys(&["C-g"]);
    tui.wait_for("❯ from editor");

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
    tui.wait_for("❯ keep this");
    tui.keys(&["C-g"]);
    h.eventually(SETTLE, "editor ran", || {
        std::path::Path::new(&done).exists()
    });
    tui.wait_for("❯ keep this");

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
    tui.wait_for("❯ from vi");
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
    tui_type(&tui, "/title");
    tui.keys(&["Enter"]);
    tui.wait_for("── advanced");
    tui.keys(&["C-g"]);
    tui.consistently("composer stays open", QUIET, |s| s.contains("› new task"));
    tui.keys(&["BTab", "C-g"]);
    tui.consistently("the chip row runs no editor", QUIET, |s| s.contains("› new task"));
    if std::path::Path::new(&done).exists() {
        errorf!(h, "ctrl+g outside the prompt must not run the editor");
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
    tui.wait_for("❯ ./shot.png");
    tui.consistently("path stays in the text", QUIET, |s| {
        s.contains("❯ ./shot.png") && !s.contains("Attached images:")
    });

    tui.keys(&["Left"]);
    tui.wait_for("■ shot.png");
    tui.wait_gone("❯ ./shot.png");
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
    tui.wait_for("❯ keep me");
    tui.keys(&["C-j"]);
    tui.text("./shot.png");
    tui.wait_for("Attached images:");
    let s = tui.wait_for("■ shot.png");
    if s.contains("❯ ./shot.png") {
        errorf!(h, "attached path must leave the text:\n{}", s.text());
    }
    tui.wait_for("❯ keep me");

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
        let s = tui.wait_for(&format!("❯ {kept}"));
        if s.contains(&format!("■ {}", kept.trim_start_matches("./"))) {
            errorf!(h, "{kept} must not attach:\n{}", s.text());
        }
        tui.keys(&["C-u"]);
        tui.wait_gone(&format!("❯ {kept}"));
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
    let s = tui.wait_for("❯ ./shot.png");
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

    tui.keys(&["C-x"]);
    tui.wait_gone("■ second.png");
    tui.wait_for("■ first.png");
    tui.keys(&["C-x"]);
    tui.wait_gone("Attached images:");
}

#[test]
fn TestTUIPromptSelectors_InputPinAppliesAtSubmit() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: pinned, input: PINNED VALUE, steps: [{name: two, prompt: p}]}\n",
    );

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("typed by hand");
    tui.wait_for("❯ typed by hand");
    tui.keys(&["Tab"]);
    sel_pick_workflow(&tui, "pinned");
    tui.wait_for("❯ PINNED VALUE");
    tui.keys(&["BTab", "Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    let task = h.task(1);
    if task["input"] != json!("PINNED VALUE") || task["workflow"] != json!("pinned") {
        errorf!(h, "want the pinned input on workflow pinned: {task}");
    }
}

#[test]
fn TestTUIPromptSelectors_GitPinsLockValues() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: nowt, worktree: false, steps: [{name: two, prompt: p}]}\n  - {name: br, branch: pin/branch, steps: [{name: three, prompt: p}]}\n  - {name: co, checkout: existing-b, steps: [{name: four, prompt: p}]}\n  - {name: tgt, target: pin-target, steps: [{name: six, prompt: p}]}\n  - {name: wd, workdir: sub, steps: [{name: seven, prompt: p}]}\n",
    );
    h.must_git(&["branch", "existing-b"]);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.wait_for("worktree ▸ new branch");
    tui.keys(&["Tab"]);
    for (name, shows) in [
        ("nowt", "worktree off · pinned"),
        ("br", "branch pin/branch · pinned"),
        ("co", "checkout existing-b · pinned"),
        ("tgt", "target pin-target · pinned"),
        ("wd", "workdir sub · pinned"),
    ] {
        sel_pick_workflow(&tui, name);
        tui.wait_for(shows);
    }
    sel_pick_workflow(&tui, "free");
    let s = tui.wait_gone("· pinned");
    for free in ["worktree ▸ new branch", "target ▸ main"] {
        if !s.contains(free) {
            errorf!(h, "a lifted pin leaves {free:?} locked:\n{}", s.text());
        }
    }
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
    tui.wait_for("❯ go");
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
fn TestTUIPromptSelectors_WorkflowPopoverMovesAndStops() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_workflows(&tui);
    sel_at(&tui, "alpha");
    tui.keys(&["Up"]);
    tui.consistently("stops at the top", QUIET, |s| sel_cursor_on(s, "alpha"));
    tui.keys(&["Down"]);
    sel_at(&tui, "beta");
    tui.keys(&["C-n"]);
    sel_at(&tui, "gamma");
    tui.keys(&["Down"]);
    tui.consistently("stops at the bottom", QUIET, |s| sel_cursor_on(s, "gamma"));
    tui.keys(&["C-p"]);
    sel_at(&tui, "beta");
    tui.keys(&["Enter"]);
    tui.wait_for("workflow ▸ beta");
}

#[test]
fn TestTUIPromptSelectors_FullyPinnedWorkflowPickNeverCreates() {
    let h = H::new();
    sel_start(
        &h,
        "  - {name: free, steps: [{name: one, prompt: p}]}\n  - {name: full, input: all set, worktree: false, steps: [{name: two, prompt: p}]}\n",
    );

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.keys(&["Tab"]);
    sel_pick_workflow(&tui, "full");
    tui.consistently("composer stays open", QUIET, |s| s.contains("› new task"));
    if h.sakusen(&["tasks", "1", "--json"]).code == 0 {
        errorf!(h, "selecting a fully pinned workflow must not create a task");
    }
}

#[test]
fn TestTUIPromptSelectors_PopoverIgnoresInputKeys() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    h.write_file("shot.png", "img");
    let done = tui_home_file(&h, "ed-done");
    let editor = h.fake_editor(&format!("touch \"{done}\"\n"));

    let tui = h.tui_with(TuiOpts::default().env("EDITOR", editor));
    tui.wait_for("No tasks yet");
    sel_open_form(&tui);
    tui.text("line one");
    tui.wait_for("❯ line one");
    tui.keys(&["C-j"]);
    tui.text("./shot.png");
    tui.wait_for("■ shot.png");
    tui.keys(&["Tab", "Enter"]);
    sel_at(&tui, "alpha");

    tui.keys(&["C-g", "C-x"]);
    tui.consistently("popover keys are inert", QUIET, |s| {
        sel_cursor_on(s, "alpha") && s.contains("■ shot.png") && s.contains("❯ line one")
    });
    if std::path::Path::new(&done).exists() {
        errorf!(h, "ctrl+g in a popover must not run the editor");
    }
    tui.keys(&["Enter"]);
    tui.wait_gone("╭─ workflow ");
    tui.keys(&["BTab", "Enter"]);
    h.eventually(SETTLE, "task created", || {
        h.sakusen(&["tasks", "1", "--json"]).code == 0
    });
    if h.task(1)["input"] != json!("line one") {
        errorf!(h, "keys in the popover changed the input: {}", h.task(1)["input"]);
    }
}

#[test]
fn TestTUIPromptSelectors_ContinuePreselectsTheTaskWorkflow() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    let id = sel_completed(&h, "seeded", "beta");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["c"]);
    let s = tui.wait_for(&format!("continue #{id} · seeded"));
    if s.contains("blocks") || s.contains("› new task") {
        errorf!(h, "continue has its own title:\n{}", s.text());
    }
    tui.wait_for("Input for the agent...");
    tui.wait_for("workflow ▸ beta");
}

#[test]
fn TestTUIPromptSelectors_ContinueAllowsEmptyInput() {
    let h = H::new();
    h.write_config(&sel_yaml(&h, PLAIN_WORKFLOWS, ""));
    h.hook("one", &sel_counting_hook("runs-one"));
    h.start_daemon();
    let id = sel_completed(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["c"]);
    tui.wait_for("Input for the agent...");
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
    tui.wait_for("workflow ▸ alpha");
    tui.keys(&["Tab"]);
    sel_pick_workflow(&tui, "beta");
    tui.keys(&["BTab", "Enter"]);

    sel_wait_runs(&h, "runs", 2);
    h.wait_status(id, "completed");
    let got = h.task(id)["workflow"].clone();
    if got != json!("beta") {
        errorf!(h, "continue used workflow {got}, want the picked beta");
    }
}

#[test]
fn TestTUIPromptSelectors_BlockingCrumb() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    tui.keys(&["N"]);
    // A title-less task cannot be seeded: the daemon always generates one.
    tui.wait_for(" new task › blocks #1 seeded ");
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
    tui.wait_for("❯ the blocker");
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
        sel_cursor_on(s, "1. low")
    });
    tui.keys(&["j"]);
    sel_at(&tui, "2. medium");
    tui.keys(&["Down"]);
    sel_at(&tui, "3. high");
    tui.keys(&["j"]);
    sel_at(&tui, "4. urgent");
    tui.keys(&["j"]);
    tui.consistently("no wrap at the bottom", QUIET, |s| {
        sel_cursor_on(s, "4. urgent")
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
        sel_cursor_on(s, "3. high")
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
        sel_cursor_on(s, "dos")
    });
    tui.keys(&["C-d"]);
    tui.consistently("paging lands on an actionable row", QUIET, |s| {
        sel_cursor_on(s, "dos")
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
    if !s.contains("seeded-row") {
        errorf!(h, "the popover must leave the list row visible:\n{}", s.text());
    }
    for row in ["╭─ Select Priority ", "1. low", "2. medium", "3. high", "4. urgent", PRIORITY_HINT] {
        if !s.contains(row) {
            errorf!(h, "missing {row:?}:\n{}", s.text());
        }
    }
    // Every non-filterable dialog overrides the default numbered hint.
    if s.contains("1-9 quick select") {
        errorf!(h, "override hint must replace the default:\n{}", s.text());
    }
}

/// An SGR sequence setting a background (or reverse video, in mono) right
/// before the cursor glyph.
fn sel_cursor_has_select_bg(styled: &str) -> bool {
    regex::Regex::new(r"\x1b\[([0-9;]*;)?(4[0-7]|48;[25];[0-9;]+|10[0-7]|7)(;[0-9;]*)?m(\x1b\[[0-9;]*m)*❯")
        .is_ok_and(|re| re.is_match(styled))
}

#[test]
fn TestTUIPromptSelectors_CursorRowCarriesTheSelectBackground() {
    let h = H::new();
    sel_start(&h, PLAIN_WORKFLOWS);
    sel_pending(&h, "seeded", "alpha");

    let tui = h.tui();
    tui.wait_for("seeded");
    let s = sel_open_priority(&tui);
    if !sel_cursor_has_select_bg(s.styled()) {
        errorf!(h, "the cursor row has no select background:\n{}", s.styled());
    }
}

#[test]
fn TestTUIPromptSelectors_FilterableRendering() {
    let h = H::new();
    sel_start(&h, PICKER_WORKFLOWS);

    let tui = h.tui();
    tui.wait_for("No tasks yet");
    let s = sel_open_picker(&tui);
    for want in ["╭─ Run Task ", "filter: █", FILTER_HINT] {
        if !s.contains(want) {
            errorf!(h, "missing {want:?}:\n{}", s.text());
        }
    }
    if s.contains("1. apple-job") {
        errorf!(h, "want no numbers:\n{}", s.text());
    }
    // Short descriptions sit beside their labels.
    for (row, description) in [("apple-job", "shared-needle"), ("banana-kilo", "second flow")] {
        if !s.lines().iter().any(|l| l.contains(row) && l.contains(description)) {
            errorf!(h, "{description:?} is not beside {row:?}:\n{}", s.text());
        }
    }
    tui.keys(&["Down"]);
    sel_at(&tui, "banana-kilo");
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
    tui.wait_for("workflow ▸ banana-kilo");
    tui.text("picked it");
    tui.wait_for("❯ picked it");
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
    let s = tui.wait_for(STEP_HINT);
    if !s.contains("Workflow Progress") {
        errorf!(h, "the popover must leave task info visible:\n{}", s.text());
    }
    tui.keys(&["j"]);
    sel_at(&tui, "2. ✓ second");
    tui.keys(&["Escape"]);
    tui.wait_gone("Step Context");
    tui.wait_for("Workflow Progress");
}
