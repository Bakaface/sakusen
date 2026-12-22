//! Seeds a task in each state the TUI tests need, through the CLI and stub only.
#![allow(dead_code)]

use conformance::prelude::*;
use regex::Regex;

const HOLD_GATE: &str = "tui-release-hold";

/// A hold bounded so a forgotten gate cannot outlive the test.
const HOLD_HOOK: &str = r#"i=0
while [ ! -e "$HOME/tui-release-hold" ] && [ "$i" -lt 1200 ]; do
  sleep 0.05
  i=$((i+1))
done
"#;

/// The glyphs a running row's status cell can start with: the static dot,
/// or a braille spinner frame while animation is on.
pub const RUNNING_GLYPHS: [char; 9] = ['●', '⣾', '⣽', '⣻', '⢿', '⡿', '⣟', '⣯', '⣷'];

/// The first line of `screen` holding `needle`, or `""`.
pub fn row_line<'a>(screen: &'a Screen, needle: &str) -> &'a str {
    screen.lines().iter().find(|l| l.contains(needle)).map_or("", String::as_str)
}

/// The first braille spinner frame in `row`.
pub fn spinner_frame(row: &str) -> Option<char> {
    row.chars().find(|c| ('\u{2800}'..='\u{28FF}').contains(c))
}

/// Fails the test unless the screen shows `needle`.
pub fn tui_expect(h: &H, s: &Screen, needle: &str) {
    if !s.contains(needle) {
        errorf!(h, "screen lacks {needle:?}:\n{}", s.text());
    }
}

/// Fails the test if the screen shows `needle`.
pub fn tui_expect_absent(h: &H, s: &Screen, needle: &str) {
    if s.contains(needle) {
        errorf!(h, "screen shows {needle:?}:\n{}", s.text());
    }
}

/// Path of a marker file in the sandbox home.
pub fn tui_home_file(h: &H, name: &str) -> String {
    format!("{}/{name}", h.home)
}

/// A config with one workflow per recipe. `top` adds top-level keys.
pub fn tui_yaml(h: &H, top: &str) -> String {
    let stub = &h.stub_path;
    format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: "{stub}"
  tm:
    mode: tmux
    command: "{stub}"
poll_interval: 100ms
git:
  base_branch: main
  verify_command: "test ! -e tui-fail-merge"
on_complete: merge
{top}workflows:
  - name: simple
    steps:
      - name: implementing
        prompt: "Implement the task"
  - name: holding
    steps:
      - name: held
        prompt: "Hold"
  - name: gated
    steps:
      - name: approve
        human: true
        prompt: "Human review step"
  - name: failing
    retry: {{max_attempts: 0}}
    steps:
      - name: broken
        prompt: "Fail"
  - name: merge-failing
    steps:
      - name: unmergeable
        prompt: "Write a file that fails verification"
  - name: tmuxy
    steps:
      - name: pane
        agent: tm
        prompt: "Pane step"
"#
    )
}

/// Writes the recipe config and hooks, and starts the daemon.
pub fn tui_start(h: &H) {
    tui_start_with(h, "");
}

pub fn tui_start_with(h: &H, top: &str) {
    tui_start_config(h, &tui_yaml(h, top));
}

fn tui_start_config(h: &H, yaml: &str) {
    h.write_config(yaml);
    h.hook("held", HOLD_HOOK);
    h.hook("broken", "exit 1");
    h.hook("unmergeable", "touch tui-fail-merge");
    h.hook("pane", "echo tui-pane-marker; exec sleep 120");
    h.start_daemon();
}

pub fn tui_create(h: &H, title: &str, workflow: &str, extra: &[&str]) -> i64 {
    let mut args = vec!["create", "--title", title, "--workflow", workflow];
    args.extend_from_slice(extra);
    args.push("seeded input");
    tui_task_id(h, &h.must_sakusen(&args))
}

/// The task ID printed by `sakusen create`.
pub fn tui_task_id(h: &H, out: &str) -> i64 {
    let digits: String = out
        .split_once('#')
        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect())
        .unwrap_or_default();
    match digits.parse() {
        Ok(id) => id,
        Err(_) => fatalf!(h, "no task id in create output: {out:?}"),
    }
}

/// `n` pending rows titled `row-00`.., returned in list order, newest first.
pub fn tui_seed_rows(h: &H, n: usize) -> Vec<i64> {
    let mut ids: Vec<i64> = (0..n)
        .map(|i| tui_pending(h, &format!("row-{i:02}")))
        .collect();
    ids.reverse();
    ids
}

/// Sends `text` one key at a time.
pub fn tui_type(tui: &Tui<'_>, text: &str) {
    let keys: Vec<String> = text
        .chars()
        .map(|c| match c {
            ' ' => "Space".to_string(),
            c => c.to_string(),
        })
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    tui.keys(&keys);
}

/// Types a palette command and submits it.
pub fn tui_palette(tui: &Tui<'_>, command: &str) {
    tui.keys(&[":"]);
    tui.wait_for(":█");
    tui_type(tui, command);
    tui.wait_for(&format!(":{command}█"));
    tui.keys(&["Enter"]);
}

/// Held pending by a start time far in the future.
pub fn tui_pending(h: &H, title: &str) -> i64 {
    let id = tui_create(
        h,
        title,
        "simple",
        &["--not-before", "2099-01-01T00:00:00Z"],
    );
    h.wait_status(id, "pending");
    id
}

/// Running until `tui_release_hold`.
pub fn tui_running(h: &H, title: &str) -> i64 {
    let id = tui_create(h, title, "holding", &[]);
    h.wait_status(id, "running");
    id
}

/// As `tui_running`, after `setup` has run in the task's worktree.
pub fn tui_running_after(h: &H, title: &str, setup: &str) -> i64 {
    h.hook("held", &format!("{setup}\n{HOLD_HOOK}"));
    tui_running(h, title)
}

pub fn tui_release_hold(h: &H) {
    h.write_file(&format!("{}/{HOLD_GATE}", h.home), "");
}

pub fn tui_awaiting_approval(h: &H, title: &str) -> i64 {
    let id = tui_create(h, title, "gated", &[]);
    h.wait_status(id, "awaiting-approval");
    id
}

pub fn tui_completed(h: &H, title: &str) -> i64 {
    let id = tui_create(h, title, "simple", &[]);
    h.wait_status(id, "completed");
    id
}

pub fn tui_failed(h: &H, title: &str) -> i64 {
    let id = tui_create(h, title, "failing", &[]);
    h.wait_status(id, "failed");
    id
}

pub fn tui_merge_failed(h: &H, title: &str) -> i64 {
    let id = tui_create(h, title, "merge-failing", &[]);
    h.wait_status(id, "merge-failed");
    id
}

/// Status `tmux` with a live session whose pane printed `tui-pane-marker`.
pub fn tui_tmux_held(h: &H, title: &str) -> i64 {
    let id = tui_create(h, title, "tmuxy", &[]);
    h.wait_status(id, "tmux");
    id
}

/// Whether an SGR sequence in `styled` carries attribute `n`.
pub fn sgr_has_attribute(styled: &str, n: u8) -> bool {
    let re = Regex::new(&format!(r"\x1b\[([0-9;]*;)?{n}(;[0-9;]*)?m")).expect("valid SGR regex");
    re.is_match(styled)
}

pub type Rgb = (i32, i32, i32);

// The truecolor dark theme.
pub const STRONG: Rgb = (242, 242, 242);
pub const MUTED: Rgb = (168, 168, 168);
pub const SUBTLE: Rgb = (122, 122, 122);
pub const SELECT_BG: Rgb = (38, 38, 38);
pub const ACCENT: Rgb = (230, 192, 110);
pub const ACTIVE: Rgb = (134, 207, 203);
pub const SUCCESS: Rgb = (168, 204, 140);
pub const DANGER: Rgb = (226, 109, 109);

/// Whether an SGR `kind` colour (38 foreground, 48 background) close to `rgb`
/// occurs. Colour conversion can land one step off a channel.
pub fn has_colour(styled: &str, kind: u8, rgb: Rgb) -> bool {
    let pattern = format!(r"\x1b\[{kind};2;(\d+);(\d+);(\d+)m");
    let re = Regex::new(&pattern).expect("valid SGR regex");
    let near = |m: &str, want: i32| m.parse::<i32>().is_ok_and(|v| (v - want).abs() <= 1);
    re.captures_iter(styled)
        .any(|c| near(&c[1], rgb.0) && near(&c[2], rgb.1) && near(&c[3], rgb.2))
}

/// Workflows for the task tree: `tree-parent` fans out to two leaves and
/// `tree-mid`, which fans out to one more leaf. Leaves stay running.
const TREE_WORKFLOWS: &str = r#"  - name: tree-parent
    steps:
      - name: spread
        fanout:
          merge: base
          nodes:
            - {name: fan-a, workflow: tree-leaf, input: "a"}
            - {name: fan-b, workflow: tree-leaf, input: "b"}
            - {name: fan-mid, workflow: tree-mid, input: "m"}
  - name: tree-mid
    steps:
      - name: deeper
        fanout:
          merge: base
          nodes:
            - {name: fan-deep, workflow: tree-leaf, input: "d"}
  - name: tree-leaf
    steps:
      - name: leaf-work
        prompt: "Leaf"
"#;

/// `tui_start` with the task tree workflows added.
pub fn tui_start_tree(h: &H) {
    h.hook("leaf-work", "sleep 110");
    tui_start_config(h, &(tui_yaml(h, "") + TREE_WORKFLOWS));
}

/// The ID of the listed task titled `title`.
pub fn tui_id_of(h: &H, title: &str) -> i64 {
    let tasks = h.sakusen_json(&["tasks"]);
    let id = tasks
        .as_array()
        .and_then(|a| a.iter().find(|t| t["title"] == title))
        .and_then(|t| t["id"].as_i64());
    match id {
        Some(id) => id,
        None => fatalf!(h, "no task titled {title:?}: {tasks}"),
    }
}

/// Starts `tree-parent` titled `title` and waits until its whole tree
/// (`fan-a`, `fan-b`, `fan-mid` and `fan-deep`) has settled. Returns the
/// parent's ID.
pub fn tui_fanout_tree(h: &H, title: &str) -> i64 {
    let parent = tui_create(h, title, "tree-parent", &[]);
    h.wait_status(parent, "awaiting-children");
    h.eventually(Duration::from_secs(30), "fan-deep created", || {
        h.sakusen_json(&["tasks"])
            .as_array()
            .is_some_and(|a| a.iter().any(|t| t["title"] == "fan-deep"))
    });
    for leaf in ["fan-a", "fan-b", "fan-deep"] {
        h.wait_status(tui_id_of(h, leaf), "running");
    }
    h.wait_status(tui_id_of(h, "fan-mid"), "awaiting-children");
    parent
}

/// A follow-up of `origin` running `workflow`.
pub fn tui_follow_up(h: &H, title: &str, workflow: &str, origin: i64) -> i64 {
    tui_create(h, title, workflow, &["--follow-up-of", &origin.to_string()])
}
