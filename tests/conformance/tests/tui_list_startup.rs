#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;

mod tui_support;
use tui_support::*;

const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";

const EXTRA_WORKFLOWS: &str = r#"workflows:
  - name: looping
    steps:
      - name: again
        prompt: "Loop"
        loop:
          goto: again
          max_iterations: 3
          exit_condition:
            command: "false"
  - name: fanning
    steps:
      - name: inventory
        prompt: "Inventory"
      - name: units
        fanout: {from: inventory, workflow: child}
  - name: child
    steps:
      - name: child-work
        prompt: "Child"
  - name: exclusive
    exclusive_workdir: true
    steps:
      - name: excl
        prompt: "Exclusive"
  - name: resumable
    steps:
      - name: rest
        agent: rtm
        human: true
        prompt: "Rest"
  - name: human-pane
    steps:
      - name: review
        agent: tm
        human: true
        prompt: "Human pane"
"#;

/// Reports a resumable session, then keeps the pane alive.
const SESSION_THEN_SLEEP: &str = r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '{"session_id":"sess-1"}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s).json"
exec sleep 120"#;

/// A hold bounded so a forgotten release cannot outlive the test.
fn hold(h: &H, step: &str, guard: &str) {
    h.hook(
        step,
        &format!(
            "{guard}n=0; while [ ! -f '{root}/release-{step}' ] && [ \"$n\" -lt 1200 ]; do sleep 0.05; n=$((n+1)); done",
            root = h.root
        ),
    );
}

fn start_extended(h: &H) {
    let stub = &h.stub_path;
    let yaml = tui_yaml(h, "")
        .replace("workflows:\n", EXTRA_WORKFLOWS)
        .replace(
            "agents:\n",
            &format!("agents:\n  rtm:\n    mode: tmux\n    command: \"{stub}\"\n    resume_command: \"{stub}\"\n"),
        );
    h.write_config(&yaml);
    h.hook("held", "sleep 60");
    h.hook("broken", "exit 1");
    h.hook("unmergeable", "touch tui-fail-merge");
    h.hook("pane", "echo tui-pane-marker; exec sleep 120");
    h.hook("review", "exec sleep 120");
    h.hook("rest", SESSION_THEN_SLEEP);
    hold(h, "excl", "");
    hold(h, "child-work", "");
    h.start_daemon();
}

fn seed_in(h: &H, dir: &str, title: &str, workflow: &str, extra: &[&str]) -> i64 {
    let mut args = vec!["create", "--title", title, "--workflow", workflow];
    args.extend_from_slice(extra);
    args.push("seeded input");
    let out = h.sakusen_in(dir, &args);
    if out.code != 0 {
        fatalf!(h, "create {title}: {}{}", out.stdout, out.stderr);
    }
    tui_task_id(h, &out.stdout)
}

fn seed(h: &H, title: &str, workflow: &str, extra: &[&str]) -> i64 {
    seed_in(h, &h.project_dir, title, workflow, extra)
}

fn branch_of(h: &H, id: i64) -> String {
    match h.task(id)["branch"].as_str() {
        Some(branch) if !branch.is_empty() => branch.to_string(),
        _ => fatalf!(h, "task {id} has no branch: {}", h.task(id)),
    }
}

fn row(screen: &Screen, needle: &str) -> Option<usize> {
    screen.lines().iter().position(|l| l.contains(needle))
}

fn must_row(h: &H, screen: &Screen, needle: &str) -> usize {
    match row(screen, needle) {
        Some(i) => i,
        None => fatalf!(h, "no row with {needle:?}:\n{}", screen.text()),
    }
}

fn row_text(h: &H, screen: &Screen, needle: &str) -> String {
    screen.lines()[must_row(h, screen, needle)].clone()
}

fn styled_row(h: &H, screen: &Screen, needle: &str) -> String {
    let i = must_row(h, screen, needle);
    screen
        .styled()
        .lines()
        .nth(i)
        .unwrap_or_default()
        .to_string()
}

fn header(h: &H, screen: &Screen) -> Vec<String> {
    let line = screen
        .lines()
        .iter()
        .find(|l| l.split_whitespace().next() == Some("ID") && l.contains("Title"));
    match line {
        Some(l) => l.split_whitespace().map(str::to_string).collect(),
        None => fatalf!(h, "no column header:\n{}", screen.text()),
    }
}

fn want_header(h: &H, screen: &Screen, want: &[&str]) {
    let got = header(h, screen);
    if got != want {
        errorf!(h, "header = {got:?}, want {want:?}\n{}", screen.text());
    }
}

fn want_order(h: &H, screen: &Screen, titles: &[&str]) {
    let rows: Vec<usize> = titles.iter().map(|t| must_row(h, screen, t)).collect();
    if !rows.windows(2).all(|w| w[0] < w[1]) {
        errorf!(h, "want top-to-bottom {titles:?}:\n{}", screen.text());
    }
}

fn set_option(tui: &Tui<'_>, option: &str) {
    tui.keys(&[":"]);
    tui.wait_for_re(r"(?m)^\s*:");
    let typed = format!("set {option}");
    tui_type(tui, &typed);
    tui.wait_for(&typed);
    tui.keys(&["Enter"]);
    tui.wait_gone(&typed);
}

/// Whether an xterm-256 SGR `kind` colour `index` occurs.
fn has_indexed(styled: &str, kind: u8, index: u8) -> bool {
    styled.contains(&format!("\x1b[{kind};5;{index}m"))
}

fn has_bold(styled: &str) -> bool {
    styled.contains("\u{1b}[1m")
}

fn is_selected(styled: &str) -> bool {
    has_colour(styled, 48, SELECT_BG)
}

/// The plain text of the highlighted task row, below the title bar.
fn selected_row(screen: &Screen) -> Option<String> {
    let index = screen
        .styled()
        .lines()
        .enumerate()
        .skip(1)
        .find(|(_, line)| is_selected(line))?
        .0;
    screen.lines().get(index).cloned()
}

fn truecolor() -> TuiOpts {
    TuiOpts::default().env("COLORTERM", "truecolor")
}

fn wait_selected(tui: &Tui<'_>, what: &str, title: &str) -> Screen {
    tui.wait_until(what, |s| selected_row(s).is_some_and(|r| r.contains(title)))
}

#[test]
fn TestTUIListStartup_ProjectScopeListsOnlyThatProject() {
    let h = H::new();
    tui_start(&h);
    let other = h.add_project(&tui_yaml(&h, ""));
    tui_pending(&h, "mine");
    let id = seed_in(
        &h,
        &other,
        "theirs",
        "simple",
        &["--not-before", FAR_FUTURE],
    );
    h.wait_status(id, "pending");

    let tui = h.tui();
    let screen = tui.wait_for("mine");
    tui.consistently(
        "other project stays hidden",
        Duration::from_millis(1500),
        |s| !s.contains("theirs"),
    );
    if screen.lines()[0].contains("作戦  Global") {
        errorf!(h, "project-scoped title says Global:\n{}", screen.text());
    }
    if header(&h, &screen).iter().any(|c| c == "Project") {
        errorf!(
            h,
            "project-scoped list has a Project column:\n{}",
            screen.text()
        );
    }
}

#[test]
fn TestTUIListStartup_GlobalFlagShowsEveryProject() {
    subtests(&["-g", "--global"], |flag| {
        let h = H::new();
        tui_start(&h);
        let other = h.add_project(&tui_yaml(&h, ""));
        tui_pending(&h, "mine");
        let id = seed_in(
            &h,
            &other,
            "theirs",
            "simple",
            &["--not-before", FAR_FUTURE],
        );
        h.wait_status(id, "pending");

        let tui = h.tui_with(TuiOpts::default().args(&[flag]));
        tui.wait_for("mine");
        let screen = tui.wait_for("theirs");
        if !screen.lines()[0].contains("作戦  Global") {
            errorf!(h, "title line: {:?}", screen.lines()[0]);
        }
        if !header(&h, &screen).iter().any(|c| c == "Project") {
            errorf!(h, "global list has no Project column:\n{}", screen.text());
        }
    });
}

#[test]
fn TestTUIListStartup_NoProjectRootFallsBackToGlobal() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "mine");

    let tui = h.tui_with(TuiOpts::default().cwd(&h.root));
    tui.wait_for("mine");
    let screen = tui.wait_for("作戦 Global");
    if !screen.lines()[0].contains("作戦  Global") {
        errorf!(h, "title line: {:?}", screen.lines()[0]);
    }
}

// The database-failure fallback at startup needs a broken database, which a
// black-box test cannot arrange.
#[test]
fn TestTUIListStartup_GlobalModeIgnoresProjectActions() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "mine");

    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    tui.wait_for("mine");
    for key in ["n", "N", "b", "P"] {
        tui.keys(&[key]);
        tui.consistently(
            &format!("{key} opens nothing"),
            Duration::from_millis(400),
            |s| !s.contains("› new task") && s.contains("mine") && s.contains("作戦 Global"),
        );
    }
}

#[test]
fn TestTUIListStartup_GitRepoWithoutConfigListsByRepoName() {
    let h = H::new();
    tui_start(&h);
    let repo = h.add_project(&tui_yaml(&h, ""));
    let id = seed_in(
        &h,
        &repo,
        "by-name",
        "simple",
        &["--not-before", FAR_FUTURE],
    );
    h.wait_status(id, "pending");
    tui_pending(&h, "elsewhere");
    h.must_git_in(&repo, &["rm", "-q", ".sakusen.yml"]);
    h.must_git_in(&repo, &["commit", "-q", "-m", "drop config"]);

    let tui = h.tui_with(TuiOpts::default().cwd(&repo));
    let screen = tui.wait_for("by-name");
    if screen.lines()[0].contains("作戦  Global") {
        errorf!(h, "repo without config reads as Global:\n{}", screen.text());
    }
    if !screen.lines()[0].contains("作戦  p1 ") {
        errorf!(h, "title line: {:?}", screen.lines()[0]);
    }
    tui.consistently("other project hidden", Duration::from_millis(1500), |s| {
        !s.contains("elsewhere")
    });
}

// `Loading tasks…` is shown only until the first listing returns, too briefly
// to observe without timing assumptions.
#[test]
fn TestTUIListStartup_ConnectsAndLoadsTasks() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "loaded");
    h.tui().wait_for("loaded");
}

#[test]
fn TestTUIListStartup_ConnectionFailureShowsErrorScreen() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let tui = h.tui_with(TuiOpts::default().no_wait());
    tui.wait_for("Error:");
    tui.wait_for("Press any key to continue.");
}

#[test]
fn TestTUIListStartup_FailedConnectionRetries() {
    let h = H::new();
    h.write_config(&tui_yaml(&h, ""));
    let tui = h.tui_with(TuiOpts::default().no_wait());
    tui.wait_for("Error:");
    tui.keys(&["x"]);
    tui.wait_gone("Error:");
    h.start_daemon();
    tui.wait_for("No tasks yet");
}

#[test]
fn TestTUIListStartup_DefaultColumns() {
    let h = H::new();
    tui_start(&h);
    let id = tui_completed(&h, "finished-shown");
    let screen = h.tui().wait_for("finished-shown");
    want_header(&h, &screen, &["ID", "P", "Status", "Step", "Age", "Title"]);
    let row = row_text(&h, &screen, "finished-shown");
    if row.split_whitespace().next() != Some(id.to_string().as_str()) {
        errorf!(h, "first cell should be the ID without line numbers: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_OptionsOverrideStartingColumns() {
    let h = H::new();
    tui_start_with(
        &h,
        "options:\n  number: true\n  branch: true\n  target: true\n",
    );
    let id = tui_pending(&h, "with-options");
    let screen = h.tui().wait_for("with-options");
    want_header(
        &h,
        &screen,
        &["ID", "P", "Status", "Step", "Age", "Branch", "Target", "Title"],
    );
    let cells: Vec<String> = row_text(&h, &screen, "with-options")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if cells.first().map(String::as_str) != Some("1") || cells.get(1) != Some(&id.to_string()) {
        errorf!(h, "want line number 1 then id {id} with numbers on: {cells:?}");
    }
}

#[test]
fn TestTUIListStartup_BranchviewOptionHasNoEffect() {
    let h = H::new();
    tui_start_with(&h, "options:\n  branchview: true\n");
    tui_pending(&h, "plain-list");
    let tui = h.tui();
    let screen = tui.wait_for("plain-list");
    want_header(&h, &screen, &["ID", "P", "Status", "Step", "Age", "Title"]);
    if screen.contains("└─") || screen.contains("├─") {
        errorf!(h, "tree view started on:\n{}", screen.text());
    }
}

#[test]
fn TestTUIListStartup_OptionsHideColumns() {
    let h = H::new();
    tui_start_with(
        &h,
        "options:\n  priority: false\n  project: false\n  status: false\n  step: false\n  age: false\n",
    );
    tui_pending(&h, "few-columns");
    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    let screen = tui.wait_for("few-columns");
    want_header(&h, &screen, &["ID", "Title"]);
}

#[test]
fn TestTUIListStartup_SetTogglesColumns() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "toggled");
    let tui = h.tui();
    tui.wait_for("toggled");
    set_option(&tui, "nostatus");
    let screen = tui.wait_for_re(r"(?m)^\s*ID\s+P\s+Step\s");
    want_header(&h, &screen, &["ID", "P", "Step", "Age", "Title"]);
    set_option(&tui, "invstatus");
    let screen = tui.wait_for_re(r"(?m)^\s*ID\s+P\s+Status\s");
    want_header(&h, &screen, &["ID", "P", "Status", "Step", "Age", "Title"]);
}

// The `⟳` refresh mark is only drawn while a poll is in flight, too briefly to
// observe without timing assumptions.
#[test]
fn TestTUIListStartup_ScreenLayout() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "laid-out");
    let tui = h.tui();
    let screen = tui.wait_for("laid-out");
    let lines = screen.lines();
    let project = format!("作戦  {} ", h.project_dir.rsplit('/').next().unwrap_or_default());
    if !lines[0].contains(&project) {
        errorf!(h, "title line {:?} does not name the project as {project:?}", lines[0]);
    }
    if !lines[1].is_empty() {
        errorf!(h, "line after title: {:?}", lines[1]);
    }
    if !lines[2].contains("Status") {
        errorf!(h, "column header not on the third line: {:?}", lines[2]);
    }
    let task = must_row(&h, &screen, "laid-out");
    if task <= 2 {
        errorf!(h, "task row above the header:\n{}", screen.text());
    }
    if !lines[task + 1].is_empty() {
        errorf!(h, "no blank line before help bar:\n{}", screen.text());
    }
    if !lines[task + 2].contains("quit") {
        errorf!(h, "no help bar after blank line:\n{}", screen.text());
    }
}

#[test]
fn TestTUIListStartup_WorkerUsageFollowsTheDaemon() {
    let h = H::new();
    tui_start(&h);
    let tui = h.tui();
    tui.wait_for("0/3 workers");
    tui_running(&h, "busy");
    tui.wait_for("1/3 workers");
    tui_release_hold(&h);
    tui.wait_for("0/3 workers");
}

#[test]
fn TestTUIListStartup_ProjectIndicatorIsGreyWithNoBackground() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "laid-out");
    let screen = h.tui_with(truecolor()).wait_for("laid-out");
    let project = h.project_dir.rsplit('/').next().unwrap_or_default().to_string();
    let Some(title) = screen.styled().lines().next() else {
        fatalf!(h, "empty styled capture");
    };
    let crumb = title.split_once("作戦").map_or("", |(_, rest)| rest);
    let Some((before, _)) = crumb.split_once(&project) else {
        fatalf!(h, "no {project} on title line: {title:?}");
    };
    let sgr = before.rsplit('\u{1b}').next().unwrap_or_default();
    if sgr.contains("48;") {
        errorf!(h, "project indicator has a background: {sgr:?}");
    }
    if !sgr.contains("38;") {
        errorf!(h, "project indicator is not coloured: {sgr:?}");
    }
}

#[test]
fn TestTUIListStartup_ErrorsAndDestructiveVerbsUseDanger() {
    let h = H::new();
    tui_start(&h);
    tui_merge_failed(&h, "v-merge");
    let tui = h.tui_with(truecolor());
    tui.wait_for("v-merge");

    tui.keys(&["d", "d"]);
    let screen = tui.wait_for("y yes · n no");
    let delete = styled_row(&h, &screen, "y yes · n no");
    if !has_colour(&delete, 38, DANGER) {
        errorf!(h, "Delete is not in danger: {delete:?}");
    }
    tui.keys(&["n"]);
    tui.wait_gone("y yes · n no");

    tui.keys(&["M"]);
    let screen = tui.wait_for("y yes · n no");
    let retry = styled_row(&h, &screen, "y yes · n no");
    if !retry.contains("Retry merge") || has_colour(&retry, 38, DANGER) {
        errorf!(h, "Retry merge is not a plain confirm: {retry:?}");
    }
    tui.keys(&["n"]);
    tui.wait_gone("y yes · n no");

    tui.keys(&[":"]);
    tui_type(&tui, "bogus");
    tui.keys(&["Enter"]);
    let screen = tui.wait_for("Error: unknown command: bogus");
    let error = styled_row(&h, &screen, "Error: unknown command: bogus");
    if !has_colour(&error, 38, DANGER) {
        errorf!(h, "the inline error is not in danger: {error:?}");
    }
}

#[test]
fn TestTUIListStartup_EmptyListBody() {
    let h = H::new();
    tui_start(&h);
    h.tui().wait_for("No tasks yet.");
}

#[test]
fn TestTUIListStartup_EmptyHintNamesExistingCommand() {
    let h = H::new();
    tui_start(&h);
    let screen = h.tui().wait_for("No tasks yet");
    let hint = row_text(&h, &screen, "No tasks yet");
    for want in ["Press n to create one", ":RunTask"] {
        if !hint.contains(want) {
            errorf!(h, "project hint lacks {want:?}: {hint:?}");
        }
    }

    let global = h.tui_with(TuiOpts::default().args(&["-g"]));
    let screen = global.wait_for("No tasks yet");
    let hint = row_text(&h, &screen, "No tasks yet");
    let Some((_, after)) = hint.split_once("Run ") else {
        errorf!(h, "global hint names no command: {hint:?}");
        return;
    };
    let words: Vec<&str> = after.split_whitespace().take(2).collect();
    if words.get(1) != Some(&"tui") {
        errorf!(h, "global hint does not name the tui command: {hint:?}");
        return;
    }
    let bin = std::env::var("SAKUSEN_CONFORMANCE_BIN").unwrap_or_default();
    let bin = bin.rsplit('/').next().unwrap_or_default();
    if words.first() != Some(&bin) {
        errorf!(h, "global hint names {:?}, not the binary {bin:?}: {hint:?}", words.first());
    }
    let out = h.sakusen(&["tui", "--help"]);
    if out.code != 0 {
        errorf!(h, "hint names missing command `tui`: {}", out.stderr);
    }
}

#[test]
fn TestTUIListStartup_ConfirmPinnedToBottom() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "stoppable");
    let tui = h.tui();
    tui.wait_for("stoppable");
    tui.keys(&["s"]);
    let screen = tui.wait_for("y yes · n no");
    let rows = screen.lines();
    let prompt = rows.iter().rposition(|l| !l.trim().is_empty());
    let pinned = prompt.is_some_and(|i| rows[i].contains("y yes · n no") && i + 2 >= rows.len());
    if !pinned {
        errorf!(
            h,
            "confirmation is not pinned to the bottom:\n{}",
            screen.text()
        );
    }
    tui.keys(&["n"]);
    tui.wait_gone("y yes · n no");
    tui_release_hold(&h);
}

#[test]
fn TestTUIListStartup_OutputFitsShortTerminal() {
    let h = H::new();
    tui_start(&h);
    for i in 0..10 {
        tui_pending(&h, &format!("task-{i}"));
    }
    let tui = h.tui_with(TuiOpts::default().size(120, 8));
    let screen = tui.wait_for("task-9");
    if !screen.lines()[0].contains("作戦") {
        errorf!(h, "title pushed off a short terminal:\n{}", screen.text());
    }
    if screen.lines().len() != 8 {
        errorf!(h, "captured {} rows, want 8", screen.lines().len());
    }
}

#[test]
fn TestTUIListStartup_GlobalAndOptionalColumnOrder() {
    let h = H::new();
    tui_start_with(&h, "options:\n  branch: true\n  target: true\n");
    tui_pending(&h, "ordered");
    let tui = h.tui_with(TuiOpts::default().args(&["-g"]));
    let screen = tui.wait_for("ordered");
    want_header(
        &h,
        &screen,
        &["ID", "P", "Project", "Status", "Step", "Age", "Branch", "Target", "Title"],
    );
}

#[test]
fn TestTUIListStartup_LongCellsEndInEllipsis() {
    let h = H::new();
    tui_start_with(&h, "options:\n  branch: true\n");
    let long_title = "a-very-long-title-".repeat(12);
    let long_branch = "a-very-long-branch-name-that-overflows-its-column";
    tui_pending_with_branch(&h, &long_title, long_branch);
    let tui = h.tui();
    let screen = tui.wait_for("a-very-long-title-");
    let row = row_text(&h, &screen, "a-very-long-title-");
    if !row.trim_end().ends_with("...") {
        errorf!(h, "long title not cut with ...: {row:?}");
    }
    if row.contains(&long_title) || row.contains(long_branch) {
        errorf!(h, "long cell was not cut: {row:?}");
    }
    let cut_branch = row
        .split_whitespace()
        .find(|cell| cell.starts_with("a-very-long-branch"));
    if !cut_branch.is_some_and(|cell| cell.ends_with("...")) {
        errorf!(h, "long branch not cut with ...: {row:?}");
    }
}

fn tui_pending_with_branch(h: &H, title: &str, branch: &str) -> i64 {
    let id = seed(
        h,
        title,
        "simple",
        &["--not-before", FAR_FUTURE, "--branch", branch],
    );
    h.wait_status(id, "pending");
    id
}

#[test]
fn TestTUIListStartup_RowNumbersDifferFromIds() {
    let h = H::new();
    tui_start_with(&h, "options:\n  number: true\n");
    tui_pending(&h, "older");
    let newest = tui_pending(&h, "newer");
    let screen = h.tui().wait_for("older");
    let cells: Vec<String> = row_text(&h, &screen, "newer")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if cells.first().map(String::as_str) != Some("1") || cells.get(1) != Some(&newest.to_string()) {
        errorf!(h, "want number 1 then id {newest}: {cells:?}");
    }
}

#[test]
fn TestTUIListStartup_PriorityBadges() {
    let h = H::new();
    tui_start(&h);
    // Medium has no badge, so the status glyph comes next.
    let cases = [
        ("urgent", "‼"),
        ("high", "↑"),
        ("medium", "○"),
        ("low", "↓"),
    ];
    for (priority, _) in cases {
        let id = seed(
            &h,
            &format!("prio-{priority}"),
            "simple",
            &["--not-before", FAR_FUTURE, "--priority", priority],
        );
        h.wait_status(id, "pending");
    }
    let screen = h.tui().wait_for("prio-urgent");
    for (priority, badge) in cases {
        let row = row_text(&h, &screen, &format!("prio-{priority}"));
        if row.split_whitespace().nth(1) != Some(badge) {
            errorf!(h, "{priority}: want badge {badge} in {row:?}");
        }
    }
}

#[test]
fn TestTUIListStartup_BranchAndTargetCells() {
    let h = H::new();
    tui_start_with(&h, "options:\n  branch: true\n  target: true\n");
    let id = tui_awaiting_approval(&h, "cells");
    let branch = branch_of(&h, id);
    let tui = h.tui();
    let screen = tui.wait_for(&branch);
    let row = row_text(&h, &screen, "cells");
    if !row.contains(&branch) || !row.contains("main") {
        errorf!(h, "want branch {branch} and target main: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_GlobalProjectCellCutTo12Bytes() {
    let h = H::new();
    tui_start(&h);
    let source = h.add_project(&tui_yaml(&h, ""));
    let long = format!("{}/projects/a-very-long-project-name", h.root);
    h.must_git_in(&h.root, &["clone", "-q", &source, &long]);
    let id = seed_in(
        &h,
        &long,
        "long-project",
        "simple",
        &["--not-before", FAR_FUTURE],
    );
    h.wait_status(id, "pending");
    let screen = h
        .tui_with(TuiOpts::default().args(&["-g"]))
        .wait_for("long-project");
    let row = row_text(&h, &screen, "long-project");
    if !row.contains("a-very-long-") || row.contains("a-very-long-p") {
        errorf!(h, "project cell not cut to 12 bytes: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_SelectedAndMatchedRowStyles() {
    let h = H::new();
    tui_start_with(&h, "options:\n  branch: true\n  target: true\n");
    tui_awaiting_approval(&h, "other-row");
    tui_pending(&h, "needle-low");
    tui_pending(&h, "needle-high");
    tui_pending(&h, "top-row");
    let tui = h.tui_with(truecolor());
    let screen = wait_selected(&tui, "cursor on newest", "top-row");

    let selected = styled_row(&h, &screen, "top-row");
    if has_colour(&selected, 38, ACCENT) || has_colour(&selected, 38, MUTED) {
        errorf!(h, "selected row keeps a cell colour: {selected:?}");
    }
    let other = styled_row(&h, &screen, "other-row");
    if !has_colour(&other, 38, ACCENT) {
        errorf!(h, "unselected status cell is not coloured: {other:?}");
    }
    if !has_colour(&other, 38, MUTED) {
        errorf!(h, "branch and target cells are not muted: {other:?}");
    }

    tui.keys(&["/"]);
    tui.wait_for_re(r"(?m)^\s*/");
    tui_type(&tui, "needle");
    tui.wait_for("/needle");
    tui.keys(&["Enter"]);
    tui.wait_until("an underlined match", |s| {
        s.styled()
            .lines()
            .any(|l| l.contains("needle-") && sgr_has_attribute(l, 4) && !l.contains("48;"))
    });
}

#[test]
fn TestTUIListStartup_StatusLabelsAndIcons() {
    let h = H::new();
    start_extended(&h);
    tui_running(&h, "t-run");
    tui_awaiting_approval(&h, "t-appr");
    tui_completed(&h, "t-done");
    tui_failed(&h, "t-fail");
    tui_merge_failed(&h, "t-merge");
    tui_pending(&h, "t-pend");
    // A paused human step may report no current step, which reads as the status.
    let cases: [(&str, &[&str]); 5] = [
        ("t-appr", &["◆ review · approve", "◆ review"]),
        ("t-done", &["✓ done"]),
        ("t-fail", &["✗ failed · broken"]),
        ("t-merge", &["✗ merge failed"]),
        ("t-pend", &["○ until "]),
    ];
    let screen = h.tui().wait_for("t-pend");
    let run = row_text(&h, &screen, "t-run");
    if !RUNNING_GLYPHS.iter().any(|g| run.contains(&format!("{g} held"))) {
        errorf!(h, "t-run: want a running glyph before held in {run:?}");
    }
    for (title, labels) in cases {
        let row = row_text(&h, &screen, title);
        if !labels.iter().any(|label| row.contains(label)) {
            errorf!(h, "{title}: want one of {labels:?} in {row:?}");
        }
    }
    let row = row_text(&h, &screen, "t-pend");
    let until = Regex::new(r"until \d\d-\d\d \d\d:\d\d").expect("valid regex");
    if !until.is_match(&row) {
        errorf!(h, "pending label: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_PendingBlockedAndDeadlocked() {
    let h = H::new();
    start_extended(&h);
    let failed = tui_merge_failed(&h, "t-root-failed");
    let running = tui_running(&h, "t-root-running");
    let dead = tui_pending(&h, "t-dead");
    let blocked = tui_pending(&h, "t-blocked");
    h.must_sakusen(&["depends-on", "add", &dead.to_string(), &failed.to_string()]);
    h.must_sakusen(&[
        "depends-on",
        "add",
        &blocked.to_string(),
        &running.to_string(),
    ]);

    let tui = h.tui();
    let screen = tui.wait_for("✗ deadlocked");
    let row = row_text(&h, &screen, "t-dead");
    if !row.contains("✗ deadlocked") {
        errorf!(h, "want deadlocked: {row:?}");
    }
    let row = row_text(&h, &screen, "t-blocked");
    if !row.contains("○ blocked") {
        errorf!(h, "want blocked: {row:?}");
    }

    set_option(&tui, "nofinished");
    let screen = tui.wait_gone("t-root-failed");
    let row = row_text(&h, &screen, "t-dead");
    if !row.contains("○ blocked") {
        errorf!(h, "hidden failed blocker should read blocked: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_PendingWorkdirBusy() {
    let h = H::new();
    start_extended(&h);
    let holder = seed(&h, "t-holder", "exclusive", &["--no-worktree"]);
    h.wait_status(holder, "running");
    let waiter = seed(&h, "t-waiter", "exclusive", &["--no-worktree"]);
    h.eventually(Duration::from_secs(10), "waiter parked", || {
        h.task(waiter)["workdir_held_by"] == json!(holder)
    });
    let screen = h
        .tui()
        .wait_for(&format!("○ workdir busy #{holder}"));
    let row = row_text(&h, &screen, "t-waiter");
    if !row.contains("workdir busy") {
        errorf!(h, "busy label on the wrong row: {row:?}");
    }
    h.write_file(&format!("{}/release-excl", h.root), "");
}

#[test]
fn TestTUIListStartup_WaitingOnChildren() {
    subtests(
        &[(1usize, "waiting · 1 child"), (2, "waiting · 2 children")],
        |(count, label)| {
            let h = H::new();
            h.respond_default("done");
            hold(&h, "inventory", "");
            start_extended(&h);
            let parent = seed(&h, "t-parent", "fanning", &[]);
            h.eventually(Duration::from_secs(30), "inventory started", || {
                h.stub_calls("step").iter().any(|c| c.step == "inventory")
            });
            let mcp = h.mcp();
            let items: Vec<Value> = (0..*count)
                .map(|i| json!({"input": format!("item-{i}"), "slug": format!("item-{i}")}))
                .collect();
            mcp.must_call(
                "publish_items",
                json!({"task_id": parent, "step_name": "inventory", "items": items}),
            );
            h.write_file(&format!("{}/release-inventory", h.root), "");
            h.wait_status(parent, "awaiting-children");
            let screen = h.tui().wait_for(label);
            let row = row_text(&h, &screen, "t-parent");
            if !row.contains(&format!("⑂ {label}")) {
                errorf!(h, "want ⑂ {label}: {row:?}");
            }
            h.write_file(&format!("{}/release-child-work", h.root), "");
        },
    );
}

#[test]
fn TestTUIListStartup_LoopIterationSuffix() {
    let h = H::new();
    h.respond_default("done");
    start_extended(&h);
    hold(
        &h,
        "again",
        "[ -e \"$HOME/looped\" ] || { touch \"$HOME/looped\"; exit 0; }; ",
    );
    seed(&h, "t-loop", "looping", &[]);
    let screen = h.tui().wait_for("[L1]");
    let row = row_text(&h, &screen, "t-loop");
    if !row.contains("again [L1]") {
        errorf!(h, "want again [L1]: {row:?}");
    }
    h.write_file(&format!("{}/release-again", h.root), "");
}

#[test]
fn TestTUIListStartup_TmuxMarkers() {
    let h = H::new();
    start_extended(&h);
    tui_tmux_held(&h, "t-agent");
    let human = seed(&h, "t-human", "human-pane", &[]);
    h.wait_status(human, "tmux");
    let tui = h.tui();
    tui.wait_for("t-human");
    let screen = tui.wait_for("pane [wip]");
    // The monitor may already have reported activity for the human step.
    let row = row_text(&h, &screen, "t-human");
    if !row.contains("review [T]") && !row.contains("review [wip]") {
        errorf!(h, "human step has no tmux marker: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_DetachedReplacesTmuxMarker() {
    let h = H::new();
    tui_start(&h);
    let id = tui_awaiting_approval(&h, "t-detached");
    h.must_sakusen(&["detach", &id.to_string()]);
    let screen = h.tui().wait_for("[detached]");
    let row = row_text(&h, &screen, "t-detached");
    if row.contains("[T]") || row.contains("[wip]") {
        errorf!(h, "detached task carries a tmux marker: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_HibernatedMarker() {
    let h = H::new();
    h.write_global_config("tmux:\n  hibernate_after: 1s\n");
    h.respond_default("done");
    start_extended(&h);
    let id = seed(&h, "t-sleepy", "resumable", &[]);
    h.wait_status(id, "tmux");
    let screen = h.tui().wait_for("[zz]");
    let row = row_text(&h, &screen, "t-sleepy");
    if !row.contains("[zz]") {
        errorf!(h, "hibernation marker on the wrong row: {row:?}");
    }
}

fn want_fg(h: &H, screen: &Screen, title: &str, what: &str, rgb: Rgb) {
    let row = styled_row(h, screen, title);
    if !has_colour(&row, 38, rgb) {
        errorf!(h, "{what}: want colour {rgb:?} in {row:?}");
    }
}

fn want_bold(h: &H, screen: &Screen, title: &str, what: &str) {
    let row = styled_row(h, screen, title);
    if !has_bold(&row) {
        errorf!(h, "{what}: want bold in {row:?}");
    }
}

// Not asserted: `tmux` is never the effective status of a live task, `init`,
// `finalizing` and the summarizing states pass too quickly to observe, and
// `merge-blocked` and `resolving-conflicts` need a merge conflict to reach.
#[test]
fn TestTUIListStartup_StatusAndPriorityColours() {
    let h = H::new();
    start_extended(&h);
    let cases = [
        ("c-low", "low"),
        ("c-medium", "medium"),
        ("c-high", "high"),
        ("c-urgent", "urgent"),
    ];
    for (title, priority) in cases {
        let id = seed(
            &h,
            title,
            "simple",
            &["--not-before", FAR_FUTURE, "--priority", priority],
        );
        h.wait_status(id, "pending");
    }
    tui_completed(&h, "c-completed");
    tui_failed(&h, "c-failed");
    tui_merge_failed(&h, "c-merge-failed");
    tui_running(&h, "c-running");
    tui_awaiting_approval(&h, "c-awaiting");
    let dead = tui_pending(&h, "c-deadlocked");
    let failed = tui_merge_failed(&h, "c-blocker");
    h.must_sakusen(&["depends-on", "add", &dead.to_string(), &failed.to_string()]);
    tui_pending(&h, "c-cursor");

    let tui = h.tui_with(truecolor());
    tui.wait_for("✗ deadlocked");
    let screen = wait_selected(&tui, "cursor parked on the newest row", "c-cursor");

    // The pending status cell is SUBTLE too, so the badge glyph itself is checked.
    let low = styled_row(&h, &screen, "c-low");
    let badge = Regex::new(r"\x1b\[38;2;(\d+);(\d+);(\d+)m(\x1b\[[0-9;]*m)*↓").expect("valid SGR regex");
    let near = |m: &str, want: i32| m.parse::<i32>().is_ok_and(|v| (v - want).abs() <= 1);
    if !badge
        .captures(&low)
        .is_some_and(|c| near(&c[1], SUBTLE.0) && near(&c[2], SUBTLE.1) && near(&c[3], SUBTLE.2))
    {
        errorf!(h, "low priority badge is not SUBTLE: {low:?}");
    }
    want_fg(&h, &screen, "c-high", "high priority", STRONG);
    want_fg(&h, &screen, "c-urgent", "urgent priority", DANGER);
    let medium = row_text(&h, &screen, "c-medium");
    if medium.contains(['‼', '↑', '↓']) || medium.contains(" M ") {
        errorf!(h, "medium priority shows a badge: {medium:?}");
    }
    for (title, what, rgb) in [
        ("c-low", "pending", SUBTLE),
        ("c-completed", "completed", SUCCESS),
        ("c-failed", "failed", DANGER),
        ("c-merge-failed", "merge-failed", DANGER),
        ("c-awaiting", "awaiting-approval", ACCENT),
        ("c-deadlocked", "deadlocked", DANGER),
    ] {
        want_fg(&h, &screen, title, what, rgb);
    }
    let running = styled_row(&h, &screen, "c-running");
    if [ACCENT, DANGER, SUCCESS].iter().any(|&c| has_colour(&running, 38, c)) {
        errorf!(h, "running row carries a signal colour: {running:?}");
    }
    if !has_colour(&running, 38, ACTIVE) {
        errorf!(h, "running row lacks the active colour: {running:?}");
    }
    for (title, what) in [
        ("c-high", "high"),
        ("c-urgent", "urgent"),
        ("c-merge-failed", "merge-failed"),
        ("c-awaiting", "awaiting-approval"),
    ] {
        want_bold(&h, &screen, title, what);
    }

    let Some(bar) = screen.styled().lines().next() else {
        fatalf!(h, "empty styled capture");
    };
    if !has_colour(bar, 38, ACCENT) || !has_bold(bar) || bar.contains("48;") {
        errorf!(h, "title bar style: {bar:?}");
    }
    let selected = styled_row(&h, &screen, "c-cursor");
    if !has_colour(&selected, 38, STRONG) || !is_selected(&selected) {
        errorf!(h, "selected row style: {selected:?}");
    }
}

#[test]
fn TestTUIListStartup_SortsNewestFirstWithTmuxOnTop() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "s-oldest");
    tui_tmux_held(&h, "s-paned");
    tui_pending(&h, "s-middle");
    tui_pending(&h, "s-newest");
    let screen = h.tui().wait_for("s-oldest");
    want_order(
        &h,
        &screen,
        &["s-paned", "s-newest", "s-middle", "s-oldest"],
    );
}

#[test]
fn TestTUIListStartup_InFlightAboveFinalized() {
    let h = H::new();
    tui_start(&h);
    // Created in this order so IDs ascend down the list; then settled together.
    let seeds = [
        ("f-paned", "tmuxy", "tmux"),
        ("f-waiting", "simple", "pending"),
        ("f-gated", "gated", "awaiting-approval"),
        ("f-failed", "failing", "failed"),
        ("f-done", "simple", "completed"),
        ("f-unmerged", "merge-failing", "merge-failed"),
    ];
    let ids: Vec<i64> = seeds
        .iter()
        .map(|(title, workflow, _)| {
            let hold: &[&str] = if *title == "f-waiting" {
                &["--not-before", "2099-01-01T00:00:00Z"]
            } else {
                &[]
            };
            tui_create(&h, title, workflow, hold)
        })
        .collect();
    for (id, (_, _, status)) in ids.iter().zip(seeds) {
        h.wait_status(*id, status);
    }
    let screen = h.tui().wait_for("f-unmerged");
    want_order(
        &h,
        &screen,
        &[
            "f-paned",
            "f-gated",
            "f-waiting",
            "f-unmerged",
            "f-done",
            "f-failed",
        ],
    );
}

#[test]
fn TestTUIListStartup_CursorKeepsRowAcrossReload() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "r-bottom");
    tui_pending(&h, "r-middle");
    tui_pending(&h, "r-top");
    let tui = h.tui_with(truecolor());
    wait_selected(&tui, "cursor starts on top", "r-top");
    tui.keys(&["j"]);
    wait_selected(&tui, "cursor moved down", "r-middle");

    tui_pending(&h, "r-arrival");
    tui.wait_for("r-arrival");
    wait_selected(&tui, "same row now holds the previous top task", "r-top");
}

#[test]
fn TestTUIListStartup_CursorClampsWhenListShrinks() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "k-done");
    tui_pending(&h, "k-kept");
    let tui = h.tui_with(truecolor());
    tui.wait_for("k-done");
    tui.keys(&["j"]);
    wait_selected(&tui, "cursor on the finished row", "k-done");
    set_option(&tui, "nofinished");
    tui.wait_gone("k-done");
    wait_selected(&tui, "cursor clamped to the last row", "k-kept");
}

/// Longer than a one-second tick, so a static glyph is not a missed frame.
const SETTLE: Duration = Duration::from_millis(1200);

fn running_row(s: &Screen) -> &str {
    row_line(s, "spin-row")
}

#[test]
fn TestTUIListStartup_RunningSpinnerAnimates() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "spin-row");
    let tui = h.tui();
    tui.wait_until("the running row spins", |s| spinner_frame(running_row(s)).is_some());
    // Frames come every 80ms; on the one-second tick alone this window could
    // show at most two.
    let mut seen = Vec::new();
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_millis(900) && seen.len() < 3 {
        if let Some(f) = spinner_frame(running_row(&tui.screen()))
            && !seen.contains(&f)
        {
            seen.push(f);
        }
    }
    if seen.len() < 3 {
        errorf!(h, "want 3 spinner frames within 900ms, saw {seen:?}");
    }
    tui_release_hold(&h);
}

#[test]
fn TestTUIListStartup_AnimationOptionOffShowsStaticGlyph() {
    let h = H::new();
    tui_start_with(&h, "options:\n  animation: false\n");
    tui_running(&h, "spin-row");
    let tui = h.tui();
    tui.wait_until("static glyph", |s| running_row(s).contains("● held"));
    tui.consistently("no spinner frame", SETTLE, |s| {
        let r = running_row(s);
        r.contains("● held") && spinner_frame(r).is_none()
    });
    tui_release_hold(&h);
}

#[test]
fn TestTUIListStartup_ActivityOptionOffHidesColumn() {
    let h = H::new();
    tui_start_with(&h, "options:\n  activity: false\n");
    tui_running(&h, "spin-row");
    let screen = h.tui().wait_until("running row", |s| running_row(s).contains("held"));
    want_header(&h, &screen, &["ID", "P", "Status", "Step", "Age", "Title"]);
    tui_release_hold(&h);
}

/// Turning animation off keeps the Activity column, which defaults on.
#[test]
fn TestTUIListStartup_ActivityOptionIndependentOfAnimation() {
    let h = H::new();
    tui_start_with(&h, "options:\n  animation: false\n");
    tui_running(&h, "spin-row");
    let screen = h.tui().wait_until("running row", |s| running_row(s).contains("held"));
    want_header(
        &h,
        &screen,
        &["ID", "P", "Status", "Step", "Age", "Activity", "Title"],
    );
    tui_release_hold(&h);
}

/// The step header enters the live stream, so the first sample draws a glyph
/// on the running row, and only there.
#[test]
fn TestTUIListStartup_ActivityShowsRunningSparkline() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "done-row");
    tui_running(&h, "spin-row");
    let spark = |r: &str| r.chars().any(|c| ('\u{2581}'..='\u{2588}').contains(&c));
    let screen = h
        .tui()
        .wait_until("sparkline on the running row", |s| spark(running_row(s)));
    if spark(row_line(&screen, "done-row")) {
        errorf!(h, "finished row shows a sparkline:\n{}", screen.text());
    }
    tui_release_hold(&h);
}

#[test]
fn TestTUIListStartup_NoColorDisablesAnimation() {
    let h = H::new();
    tui_start(&h);
    tui_running(&h, "spin-row");
    let tui = h.tui_with(TuiOpts::default().env("NO_COLOR", "1"));
    tui.wait_until("static glyph", |s| running_row(s).contains("● held"));
    tui.consistently("no spinner frame", SETTLE, |s| {
        let r = running_row(s);
        r.contains("● held") && spinner_frame(r).is_none()
    });
    tui_release_hold(&h);
}

#[test]
fn TestTUIListStartup_NewTaskMovesCursorToTop() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "c-bottom");
    tui_pending(&h, "c-top");
    let tui = h.tui_with(truecolor());
    wait_selected(&tui, "cursor starts on top", "c-top");
    tui.keys(&["j"]);
    wait_selected(&tui, "cursor moved down", "c-bottom");
    tui.keys(&["n"]);
    tui.wait_for("› new task");
    tui.text("created from the form");
    tui.wait_for("created from the form");
    tui.keys(&["Enter"]);
    tui.wait_gone("› new task");
    tui.wait_until("three rows listed", |s| {
        s.lines()
            .iter()
            .filter(|l| l.contains(['○', '✓', '✗', '◆', '◌', '⑂', '◔', '▣']) || l.contains(RUNNING_GLYPHS))
            .count()
            == 3
    });
    // The first row holding a status glyph, past any group heading.
    tui.wait_until("cursor on the new top row", |s| {
        let top = s
            .lines()
            .iter()
            .position(|l| l.contains(['○', '✓', '✗', '◆', '◌', '⑂', '◔', '▣']) || l.contains(RUNNING_GLYPHS));
        top.and_then(|i| s.styled().lines().nth(i))
            .is_some_and(is_selected)
    });
}

#[test]
fn TestTUIListStartup_FinishedFilterHidesAndRestores() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "f-completed");
    tui_failed(&h, "f-failed");
    tui_merge_failed(&h, "f-merge-failed");
    tui_pending(&h, "f-pending");
    tui_running(&h, "f-running");
    let tui = h.tui();
    tui.wait_for("f-completed");
    set_option(&tui, "nofinished");
    let screen = tui.wait_gone("f-completed");
    for hidden in ["f-failed", "f-merge-failed"] {
        if screen.contains(hidden) {
            errorf!(h, "{hidden} still listed:\n{}", screen.text());
        }
    }
    for kept in ["f-pending", "f-running"] {
        if !screen.contains(kept) {
            errorf!(h, "{kept} was hidden:\n{}", screen.text());
        }
    }
    set_option(&tui, "finished");
    tui.wait_for("f-completed");
    tui.wait_for("f-failed");
    tui.wait_for("f-merge-failed");
    tui_release_hold(&h);
}

fn gated(h: &H, title: &str, extra: &[&str]) -> i64 {
    let id = seed(h, title, "gated", extra);
    h.wait_status(id, "awaiting-approval");
    id
}

/// Nesting level read from the connector's offset into the Branch column.
fn tree_depth(h: &H, screen: &Screen, title: &str) -> usize {
    let column = screen
        .lines()
        .iter()
        .find_map(|l| l.find("Branch").map(|i| l[..i].chars().count()));
    let row = row_text(h, screen, title);
    let connector = row.chars().position(|c| c == '├' || c == '└');
    match (column, connector) {
        (Some(column), Some(connector)) if connector >= column => (connector - column) / 2,
        _ => fatalf!(h, "{title} has no connector:\n{}", screen.text()),
    }
}

fn want_depth(h: &H, screen: &Screen, title: &str, depth: usize) {
    let got = tree_depth(h, screen, title);
    if got != depth {
        errorf!(h, "{title}: depth {got}, want {depth}\n{}", screen.text());
    }
}

fn want_connector(h: &H, screen: &Screen, title: &str, connector: &str) {
    let row = row_text(h, screen, title);
    if !row.contains(connector) {
        errorf!(h, "{title}: want {connector:?} in {row:?}");
    }
}

#[test]
fn TestTUIListStartup_TreeViewOrderAndConnectors() {
    let h = H::new();
    tui_start(&h);
    tui_tmux_held(&h, "t-tail");
    let root = gated(&h, "t-root", &["--branch", "tree-root"]);
    let root_branch = branch_of(&h, root);
    let first = gated(
        &h,
        "t-first",
        &["--branch", "tree-first", "--target", &root_branch],
    );
    let first_branch = branch_of(&h, first);
    gated(
        &h,
        "t-second",
        &["--branch", "tree-second", "--target", &root_branch],
    );
    gated(
        &h,
        "t-grand",
        &["--branch", "tree-grand", "--target", &first_branch],
    );

    let tui = h.tui();
    let flat = tui.wait_for("t-grand");
    if header(&h, &flat).iter().any(|c| c == "Branch") {
        errorf!(h, "Branch column on before the toggle:\n{}", flat.text());
    }
    want_order(
        &h,
        &flat,
        &["t-tail", "t-grand", "t-second", "t-first", "t-root"],
    );

    tui.keys(&["M-b"]);
    let tree = tui.wait_for("└─");
    if !header(&h, &tree).iter().any(|c| c == "Branch") {
        errorf!(
            h,
            "toggle did not turn the Branch column on:\n{}",
            tree.text()
        );
    }
    want_order(
        &h,
        &tree,
        &["t-root", "t-first", "t-grand", "t-second", "t-tail"],
    );
    want_connector(&h, &tree, "t-root", "├─");
    want_connector(&h, &tree, "t-first", "│ ├─");
    want_connector(&h, &tree, "t-grand", "│ │ └─");
    want_connector(&h, &tree, "t-second", "│ └─");
    want_connector(&h, &tree, "t-tail", "└─");
    for (title, depth) in [
        ("t-root", 0),
        ("t-first", 1),
        ("t-grand", 2),
        ("t-second", 1),
        ("t-tail", 0),
    ] {
        want_depth(&h, &tree, title, depth);
    }

    tui.keys(&["M-b"]);
    let flat = tui.wait_gone("└─");
    if !header(&h, &flat).iter().any(|c| c == "Branch") {
        errorf!(
            h,
            "toggling off dropped the Branch column:\n{}",
            flat.text()
        );
    }
}

#[test]
fn TestTUIListStartup_TreeSharedBranchOwnedByLowestId() {
    let h = H::new();
    tui_start(&h);
    for title in ["t-owner", "t-sharer"] {
        let id = seed(
            &h,
            title,
            "simple",
            &["--not-before", FAR_FUTURE, "--branch", "shared"],
        );
        h.wait_status(id, "pending");
        if branch_of(&h, id) != "shared" {
            fatalf!(h, "{title} did not take the shared branch: {}", h.task(id));
        }
    }
    let child = seed(
        &h,
        "t-kid",
        "simple",
        &["--not-before", FAR_FUTURE, "--target", "shared"],
    );
    h.wait_status(child, "pending");

    let tui = h.tui();
    tui.wait_for("t-kid");
    tui.keys(&["M-b"]);
    let tree = tui.wait_for("└─");
    want_order(&h, &tree, &["t-sharer", "t-owner", "t-kid"]);
    want_depth(&h, &tree, "t-kid", 1);
}

#[test]
fn TestTUIListStartup_TreeCycleListedAsRoots() {
    let h = H::new();
    tui_start(&h);
    h.must_git(&["branch", "cycle-a", "main"]);
    h.must_git(&["branch", "cycle-b", "main"]);
    gated(&h, "t-a", &["--checkout", "cycle-a", "--target", "cycle-b"]);
    gated(&h, "t-b", &["--checkout", "cycle-b", "--target", "cycle-a"]);

    let tui = h.tui();
    tui.wait_for("t-a");
    tui.keys(&["M-b"]);
    let tree = tui.wait_for("└─");
    want_depth(&h, &tree, "t-a", 0);
    want_depth(&h, &tree, "t-b", 0);
}

#[test]
fn TestTUIListStartup_HiddenParentsLeaveChildrenAsRoots() {
    let h = H::new();
    tui_start(&h);
    let parent = tui_failed(&h, "t-parent");
    let branch = branch_of(&h, parent);
    gated(
        &h,
        "t-child",
        &["--branch", "tree-child", "--target", &branch],
    );

    let tui = h.tui();
    tui.wait_for("t-child");
    tui.keys(&["M-b"]);
    let nested = tui.wait_for("└─");
    want_depth(&h, &nested, "t-child", 1);

    set_option(&tui, "nofinished");
    let tree = tui.wait_gone("t-parent");
    want_depth(&h, &tree, "t-child", 0);
}

/// The styled line of the row holding `needle`, when it is on screen.
fn styled_row_of(screen: &Screen, needle: &str) -> Option<String> {
    let i = row(screen, needle)?;
    screen.styled().lines().nth(i).map(str::to_owned)
}

#[test]
fn TestTUIListStartup_NoColorUsesModifiersOnly() {
    let h = H::new();
    tui_start(&h);
    tui_failed(&h, "m-failed");
    tui_pending(&h, "m-top");
    let tui = h.tui_with(truecolor().env("NO_COLOR", "1"));
    let screen = tui.wait_until("cursor on the reversed top row", |s| {
        styled_row_of(s, "m-top").is_some_and(|r| sgr_has_attribute(&r, 7))
    });
    let styled = screen.styled();
    for sgr in ["38;2;", "38;5;", "48;2;", "48;5;"] {
        if styled.contains(sgr) {
            errorf!(h, "NO_COLOR frame carries colour {sgr:?}:\n{styled}");
        }
    }
    let row = row_text(&h, &screen, "m-failed");
    if !row.contains("✗ failed") {
        errorf!(h, "failed row does not say failed: {row:?}");
    }
}

#[test]
fn TestTUIListStartup_IndexedColoursWithoutTruecolor() {
    let h = H::new();
    tui_start(&h);
    tui_awaiting_approval(&h, "i-awaiting");
    tui_pending(&h, "i-top");
    // tmux sets COLORTERM=truecolor in its panes, so clear it.
    let tui = h.tui_with(TuiOpts::default().env("COLORTERM", ""));
    let screen = tui.wait_until("cursor on the top row", |s| {
        styled_row_of(s, "i-top").is_some_and(|r| has_indexed(&r, 48, 235))
    });
    let awaiting = styled_row(&h, &screen, "i-awaiting");
    if !has_indexed(&awaiting, 38, 179) {
        errorf!(h, "awaiting row lacks the xterm-256 accent: {awaiting:?}");
    }
}

#[test]
fn TestTUIListStartup_LightBackgroundFromColorfgbg() {
    let h = H::new();
    tui_start(&h);
    tui_awaiting_approval(&h, "l-awaiting");
    tui_pending(&h, "l-top");
    let tui = h.tui_with(truecolor().env("COLORFGBG", "0;15"));
    let screen = tui.wait_until("cursor on the top row", |s| {
        styled_row_of(s, "l-top").is_some_and(|r| has_colour(&r, 48, (238, 238, 238)))
    });
    let awaiting = styled_row(&h, &screen, "l-awaiting");
    if !has_colour(&awaiting, 38, (138, 100, 0)) {
        errorf!(h, "awaiting row lacks the light accent: {awaiting:?}");
    }
}

#[test]
fn TestTUIListStartup_ThemeOptionForcesTheLightPalette() {
    let h = H::new();
    tui_start_with(&h, "options:\n  theme: light\n");
    tui_awaiting_approval(&h, "t-awaiting");
    tui_pending(&h, "t-top");
    let tui = h.tui_with(truecolor().env("COLORFGBG", "15;0"));
    let screen = tui.wait_until("cursor on the top row", |s| {
        styled_row_of(s, "t-top").is_some_and(|r| has_colour(&r, 48, (238, 238, 238)))
    });
    let awaiting = styled_row(&h, &screen, "t-awaiting");
    if !has_colour(&awaiting, 38, (138, 100, 0)) {
        errorf!(h, "awaiting row lacks the light accent: {awaiting:?}");
    }
}

#[test]
fn TestTUIListStartup_StepAndAgeColumns() {
    let h = H::new();
    tui_start(&h);
    tui_completed(&h, "steps-done");
    tui_pending(&h, "steps-waiting");
    let screen = h.tui().wait_for("steps-waiting");
    want_header(&h, &screen, &["ID", "P", "Status", "Step", "Age", "Title"]);
    let age = Regex::new(r"\s\d+[smhd]\s").expect("valid age regex");
    for (title, step) in [("steps-done", "1/1"), ("steps-waiting", "0/1")] {
        let row = row_text(&h, &screen, title);
        if !row.split_whitespace().any(|cell| cell == step) {
            errorf!(h, "{title}: want step {step} in {row:?}");
        }
        if !age.is_match(&row) {
            errorf!(h, "{title}: no age cell in {row:?}");
        }
    }
}

#[test]
fn TestTUIListStartup_GroupHeadings() {
    let h = H::new();
    tui_start(&h);
    tui_pending(&h, "g-open");
    let tui = h.tui();
    tui.wait_for("g-open");
    let heading = |s: &Screen, label: &str| s.lines().iter().position(|l| l.trim() == label);
    tui.consistently("one group has no heading", Duration::from_millis(1500), |s| {
        heading(s, "active").is_none() && heading(s, "finished").is_none()
    });

    tui_completed(&h, "g-done");
    let screen = tui.wait_until("headings for two groups", |s| {
        heading(s, "active").is_some() && heading(s, "finished").is_some()
    });
    let rows = [
        heading(&screen, "active"),
        row(&screen, "g-open"),
        heading(&screen, "finished"),
        row(&screen, "g-done"),
    ];
    if !rows.windows(2).all(|w| w[0] < w[1]) {
        errorf!(h, "want each heading above its group's rows:\n{}", screen.text());
    }
}

#[test]
fn TestTUIListStartup_WideTitleKeepsColumns() {
    for (width, height) in [(80, 24), (120, 40)] {
        let h = H::new();
        tui_start(&h);
        let title = format!("日本語のタイトル🚀{}", "とても長い名前です🚀".repeat(12));
        tui_pending(&h, &title);
        tui_pending(&h, "🚀 rocket-row");
        tui_completed(&h, "narrow-row");
        let tui = h.tui_with(TuiOpts::default().size(width, height));
        let screen = tui.wait_for("narrow-row");
        let row = row_text(&h, &screen, "日本語のタイトル");
        // Cut by display width, the `...` lands inside the terminal.
        if !row.trim_end().ends_with("...") {
            errorf!(h, "{width}: wide title not cut with ... on screen: {row:?}");
        }
        // Everything before a title is one column per char, so the char
        // offset is the display column.
        let column = |line: &str, start: &str| line.find(start).map(|b| line[..b].chars().count());
        let head = screen.lines().iter().find_map(|l| l.contains("Status").then(|| column(l, "Title"))).flatten();
        for start in ["日本語のタイトル", "🚀 rocket-row", "narrow-row"] {
            let at = column(&row_text(&h, &screen, start), start);
            if at.is_none() || at != head {
                errorf!(h, "{width}: {start:?} title at column {at:?}, header Title at {head:?}:\n{}", screen.text());
            }
        }
    }
}

#[test]
fn TestTUIListStartup_NarrowWidthDropsAgeThenStep() {
    let h = H::new();
    tui_start(&h);
    tui_failed(&h, "narrow-failed");
    for (width, want) in [
        (120, &["ID", "P", "Status", "Step", "Age", "Title"][..]),
        (53, &["ID", "P", "Status", "Step", "Title"][..]),
        (48, &["ID", "P", "Status", "Title"][..]),
    ] {
        let screen = h.tui_with(TuiOpts::default().size(width, 24)).wait_for("narrow-f");
        want_header(&h, &screen, want);
        let row = row_text(&h, &screen, "narrow-f");
        if want.contains(&"Step") != row.split_whitespace().any(|c| c == "1/1") {
            errorf!(h, "{width}: failed row step cell wrong: {row:?}");
        }
        if let Some(line) = screen.lines().iter().find(|l| l.chars().count() > width as usize) {
            errorf!(h, "{width}: line wider than the terminal: {line:?}");
        }
    }
}
