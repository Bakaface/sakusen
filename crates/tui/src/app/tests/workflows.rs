use super::*;
use crate::config_watch::ConfigWatch;
use crate::workflow_edit;
use config::edit::{Plan, Target};
use domain::instance::Env;
use ratatui::style::Style;

/// A HOME and a project on disk, loaded the way the running TUI loads them.
pub(super) struct Files {
    pub(super) tmp: tempfile::TempDir,
    pub(super) watch: ConfigWatch,
}

impl Files {
    fn new(files: &[(&str, &str)]) -> Files {
        let tmp = tempfile::tempdir().unwrap();
        let env = Env::from_vars(Some(tmp.path().join("home").into_os_string()), None, tmp.path().to_path_buf());
        let watch = ConfigWatch::new(env, tmp.path().join("project"));
        let f = Files { tmp, watch };
        for (path, text) in files {
            f.write(path, text);
        }
        f
    }

    pub(super) fn write(&self, path: &str, text: &str) {
        let path = self.tmp.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub(super) fn reload(&mut self, a: &mut App) {
        self.watch.follow(a);
    }

    /// `W` on the list.
    fn press_w(&mut self, a: &mut App) {
        assert_eq!(keys(a, &["W"]), Effect::OpenWorkflows);
        self.watch.open_picker(a);
    }
}

pub(super) fn type_keys(a: &mut App, typed: &str) {
    for c in typed.chars() {
        a.handle_key(&c.to_string());
    }
}

/// The workflow screen open on `name` at `width`×`height`.
pub(super) fn open(files: &[(&str, &str)], name: &str, width: usize, height: usize) -> (App, Files) {
    let mut f = Files::new(files);
    let mut a = sized(app(vec![task(1, "w")]), width, height);
    f.press_w(&mut a);
    assert_eq!(a.config_error, None);
    pick(&mut a, name);
    (a, f)
}

pub(super) fn pick(a: &mut App, name: &str) {
    type_keys(a, name);
    a.handle_key("enter");
    assert!(matches!(a.screen, Screen::Workflow) && a.selector.is_none());
}

pub(super) fn screen(a: &mut App) -> String {
    text(&a.render())
}

/// The text left and right of the divider.
pub(super) fn panes(a: &mut App) -> (String, String) {
    let left = (a.width * 2 / 5).clamp(36, 60);
    let lines = a.render();
    let mut out = (String::new(), String::new());
    for l in &lines[1..lines.len() - 1] {
        let (mut col, mut l_text, mut r_text) = (0, String::new(), String::new());
        for c in l.spans.iter().flat_map(|s| s.content.chars()) {
            if col < left { l_text.push(c) } else if col > left { r_text.push(c) }
            col += chrome::char_width(c);
        }
        out.0 += &format!("{}\n", l_text.trim_end());
        out.1 += &format!("{}\n", r_text.trim());
    }
    out
}

/// The name on the selected graph row.
pub(super) fn selected(a: &mut App) -> String {
    let (graph, _) = panes(a);
    let rows: Vec<&str> = graph.lines().filter(|l| l.starts_with('▸')).collect();
    assert_eq!(rows.len(), 1, "one selected row: {graph}");
    rows[0].trim_start_matches(|c: char| " ▸│├└─┬┘╭╰▶○◆⑃⑂■↺┼".contains(c)).split("  ").next().unwrap_or_default().trim().to_owned()
}

pub(super) fn select(a: &mut App, name: &str) {
    keys(a, &["g", "g"]);
    for _ in 0..40 {
        if selected(a).starts_with(name) {
            return;
        }
        keys(a, &["j"]);
    }
    panic!("no node {name}");
}

/// The styles of the spans that together hold `needle`'s text.
fn has_style(a: &mut App, needle: &str, want: Style) -> bool {
    a.render().iter().flat_map(|l| &l.spans).any(|s| s.content.contains(needle) && s.style == want)
}

const EVERY: &str = r#"
description: Every kind of step.
on_complete: merge
summarizer_prompt: "Summarize {{task.title}}"
steps:
  - name: plan
    prompt: "Plan {{task.input}}"
    human: true
  - name: review
    agent: reviewer
    timeout: 1h
    parallel:
      require: any
      branches:
        - {name: lint, prompt: "Lint it"}
        - {name: security, prompt: "Secure it", agent: guard, timeout: 5m, summarization_strategy: none}
  - name: split
    prompt: items
  - name: port
    fanout: {from: split, workflow: child, merge: parent, input: "Port {{item.input}}"}
  - name: build
    fanout:
      workflow: child
      retries: 2
      nodes:
        - {name: late, input: "late {{task.id}}", needs: [early]}
        - {name: early, input: early input, workflow: other}
  - name: fix
    prompt: ""
    timeout: 45m
    summarization_prompt: "Sum it up"
    loop:
      goto: fix
      max_iterations: 3
      on_max_iterations: fail
      exit_condition: {step_output_contains: fix, marker: DONE}
"#;

pub(super) const SMALL: &str = "steps: [{name: only, prompt: only prompt}]\n";

const FILES: &[(&str, &str)] = &[
    (
        "project/.sakusen.yml",
        "default_agent: base\nagents:\n  base: {command: x}\n  reviewer: {command: x}\n  guard: {command: x}\nworkflows: [every, child, other]\n",
    ),
    ("project/.sakusen/workflows/every.yml", EVERY),
    ("project/.sakusen/workflows/child.yml", SMALL),
    ("project/.sakusen/workflows/other.yml", "on_complete: merge\nsteps: [{name: only, prompt: x}]\n"),
    ("project/.sakusen/workflows/secret.yml", "description: |\n  not listed\n  anywhere\nsteps: [{name: only, prompt: hush}]\n"),
];

const OVERLAY: &[(&str, &str)] = &[
    ("home/.sakusen.yml", "workflows: [flow, plain]\n"),
    (
        "home/.sakusen/workflows/flow.yml",
        "on_complete: merge\nsteps:\n  - {name: one, prompt: base one}\n  - {name: two, prompt: base two}\n",
    ),
    ("home/.sakusen/workflows/plain.yml", SMALL),
    ("home/.sakusen/prompts/rules.md", "Rule {{task.id}}\nSecond rule\n"),
    ("project/.sakusen.yml", "workflows: [flow, plain]\n"),
    (
        "project/.sakusen/workflows/flow.yml",
        "on_complete: none\noverlay:\n  patch:\n    two: {prompt_append: \"more {{prompt.rules}}\"}\n  insert:\n    - {after: two, step: {name: new, prompt: inserted text, human: true}}\n",
    ),
];

// --- opening ---

#[test]
fn w_needs_a_project_but_no_connection() {
    let mut a = base(true);
    assert_eq!(keys(&mut a, &["W"]), Effect::None);
    assert_eq!(a.status.as_ref().map(|s| (s.text.as_str(), s.error)), Some(("workflows need a project", false)));
    a.tick();
    a.tick();
    assert!(a.status.is_some());
    a.tick();
    assert!(a.status.is_none());

    let mut f = Files::new(FILES);
    let mut a = sized(app(vec![]), 120, 40);
    a.connected = false;
    f.press_w(&mut a);
    pick(&mut a, "every");
    let out = screen(&mut a);
    assert!(out.contains("Workflows › every") && out.lines().next().unwrap().ends_with(" project ✓ valid"), "{out}");
    f.write("project/.sakusen/workflows/every.yml", SMALL);
    f.reload(&mut a);
    assert!(screen(&mut a).contains("only prompt"), "files are followed without a connection");
}

#[test]
fn the_picker_lists_and_marks_hidden_workflows() {
    let mut f = Files::new(FILES);
    f.write("project/.sakusen/workflows/bare.yml", SMALL);
    let mut a = sized(app(vec![]), 120, 40);
    f.press_w(&mut a);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Workflows ") && out.contains("Every kind of step."), "{out}");
    assert!(out.contains("hidden · not listed anywhere"), "{out}");
    assert!(out.lines().any(|l| l.contains("bare") && l.contains("hidden") && !l.contains("hidden ·")), "{out}");
    assert!(has_style(&mut a, "secret", style::muted()) && !has_style(&mut a, "child", style::muted()));
    pick(&mut a, "secret");
    assert!(screen(&mut a).contains("hush"));
}

#[test]
fn the_built_in_workflow_stands_in_for_none() {
    let (mut a, _f) = open(&[("project/.sakusen.yml", "git: {base_branch: main}\n")], "default", 120, 30);
    let out = screen(&mut a);
    assert!(out.contains("built-in ✓ valid") && out.contains("from: built-in"), "{out}");
    assert!(out.contains("Implement the task described"), "{out}");
}

// --- moving ---

#[test]
fn selection_visits_every_node_and_stops_at_the_ends() {
    let order = ["plan", "review", "lint", "security", "split", "port", "build", "early", "late", "fix", "on_complete"];
    for (down, up) in [("j", "k"), ("down", "up")] {
        for height in [60, 9, 4] {
            let (mut a, _f) = open(FILES, "every", 120, height);
            for want in order {
                assert!(selected(&mut a).starts_with(want), "{want} at {height}: {}", screen(&mut a));
                keys(&mut a, &[down]);
            }
            assert!(selected(&mut a).starts_with("on_complete"));
            for want in order.iter().rev() {
                assert!(selected(&mut a).starts_with(want), "{want} at {height}");
                keys(&mut a, &[up]);
            }
            assert_eq!(selected(&mut a), "plan");
            keys(&mut a, &["G"]);
            assert!(selected(&mut a).starts_with("on_complete"));
            keys(&mut a, &["g", "g"]);
            assert_eq!(selected(&mut a), "plan");
        }
    }
}

#[test]
fn the_graph_drops_its_spacers_when_short() {
    for (height, spaced) in [(60, true), (9, false)] {
        let (mut a, _f) = open(FILES, "every", 120, height);
        let (graph, _) = panes(&mut a);
        assert_eq!(graph.lines().nth(1).unwrap().trim() == "│", spaced, "{height}: {graph}");
    }
}

#[test]
fn prompt_scroll_clamps_and_resets_on_selection() {
    let lines: String = (0..60).map(|i| format!("      line-{i}\n")).collect();
    let flow = format!("steps:\n  - name: a\n    prompt: |\n{lines}  - name: b\n    prompt: |\n{lines}");
    let (mut a, _f) = open(
        &[("project/.sakusen.yml", "workflows: [flow]\n"), ("project/.sakusen/workflows/flow.yml", &flow)],
        "flow",
        120,
        20,
    );
    assert!(screen(&mut a).contains("line-0"));
    keys(&mut a, &["ctrl+d"]);
    let out = screen(&mut a);
    assert!(!out.contains("line-0 ") && out.contains("line-9 "), "{out}");
    let (_, page) = panes(&mut a);
    let head = page.lines().next().unwrap();
    assert!(head.starts_with('a') && head.ends_with("from: project"), "the facts stay put: {page}");
    keys(&mut a, &["pgup"]);
    assert!(screen(&mut a).contains("line-0 "));
    for _ in 0..30 {
        keys(&mut a, &["pgdown"]);
        a.render();
    }
    assert!(screen(&mut a).contains("line-59"));
    keys(&mut a, &["ctrl+u"]);
    assert!(!screen(&mut a).contains("line-59"), "scrolling past the end is not remembered");
    keys(&mut a, &["j"]);
    let out = screen(&mut a);
    assert!(out.contains("line-0 ") && selected(&mut a) == "b", "{out}");
    keys(&mut a, &["ctrl+d", "j", "j"]);
    keys(&mut a, &["k"]);
    assert!(screen(&mut a).contains("line-0 "));
}

// --- the prompt pane ---

#[test]
fn each_node_shows_its_facts_and_text() {
    let (mut a, _f) = open(FILES, "every", 160, 50);
    let cases: &[(&str, &[&str])] = &[
        ("plan", &["from: project", "base · 30m (default) · summarize_chat (default) · human", "Plan {{task.input}}"]),
        ("review", &["require: any · isolation: shared (default)", "lint · reviewer", "security · guard"]),
        ("lint", &["reviewer · 1h · last_message", "from: project", "Lint it"]),
        ("security", &["guard · 5m · none", "Secure it"]),
        ("port", &["items from: split · workflow: child · merge: parent · require: all", "Port {{item.input}}"]),
        ("build", &["2 nodes · workflow: child · merge: base · require: all", "late · child · needs early", "early · other"]),
        ("early", &["workflow: other · retries: 2", "early input"]),
        ("late", &["workflow: child · needs: early · retries: 2", "late {{task.id}}"]),
        (
            "fix",
            &[
                "base · 45m · summarize_chat (default)",
                "loop to: fix · max_iterations: 3 · on_max_iterations: fail",
                "exit step_output_contains: fix",
                "exit marker: DONE",
                "(no prompt)",
                "summarization_prompt\nSum it up",
            ],
        ),
        ("on_complete", &["merge · set by the workflow", "summarizer_prompt · from: project", "Summarize {{task.title}}"]),
    ];
    for (name, wants) in cases {
        select(&mut a, name);
        let (_, page) = panes(&mut a);
        assert!(page.starts_with(name), "{page}");
        for want in *wants {
            assert!(page.contains(want), "{name}: no {want:?} in {page}");
        }
    }
    let (graph, _) = panes(&mut a);
    assert!(graph.contains("■  on_complete: merge"), "{graph}");
    assert!(graph.lines().any(|l| l.contains("plan") && l.ends_with("human")), "{graph}");
}

#[test]
fn defaults_show_on_the_on_complete_node() {
    let (mut a, _f) = open(FILES, "child", 120, 30);
    keys(&mut a, &["G"]);
    let (_, page) = panes(&mut a);
    assert!(page.contains("commit · config default") && page.contains("(no summarizer_prompt)"), "{page}");
}

#[test]
fn a_short_screen_keeps_a_row_of_the_prompt() {
    for height in 4..14 {
        let (mut a, _f) = open(FILES, "every", 100, height);
        select(&mut a, "fix");
        assert!(panes(&mut a).1.contains("(no prompt)"), "{height}: {}", screen(&mut a));
    }
}

#[test]
fn overlays_mark_their_changes_and_name_origins() {
    let (mut a, _f) = open(OVERLAY, "flow", 120, 30);
    assert!(screen(&mut a).lines().next().unwrap().ends_with("project overlay on global ✓ valid"));
    let (graph, _) = panes(&mut a);
    let row = |name: &str| graph.lines().find(|l| l.contains(name)).unwrap().to_owned();
    assert!(row("one").ends_with("one"), "{graph}");
    assert!(row("two").ends_with("~ project"), "{graph}");
    assert!(row("new").ends_with("+ project") && !row("new").contains("human"), "{graph}");
    assert!(row("on_complete: none").ends_with("~ project"), "{graph}");
    for (name, from) in [
        ("one", "from: global"),
        ("two", "from: global + project patch"),
        ("new", "from: project (inserted)"),
        ("on_complete", "from: project"),
    ] {
        select(&mut a, name);
        assert!(panes(&mut a).1.lines().next().unwrap().ends_with(from), "{name}: {}", panes(&mut a).1);
    }
    select(&mut a, "two");
    let (_, page) = panes(&mut a);
    assert!(page.contains("base two\n\nmore\n▾ {{prompt.rules}}\n│ Rule {{task.id}}\n│ Second rule"), "{page}");

    keys(&mut a, &["w"]);
    pick(&mut a, "plain");
    let out = screen(&mut a);
    assert!(out.lines().next().unwrap().ends_with(" global ✓ valid") && out.contains("from: global"), "{out}");
}

#[test]
fn on_complete_is_marked_only_when_the_project_changes_it() {
    let base = "on_complete: merge\nsummarizer_prompt: base sum\nsteps: [{name: one, prompt: x}]\n";
    for (keys_set, marked, from) in [("summarizer_prompt: own sum\n", true, "project"), ("", false, "global")] {
        let own = format!("{keys_set}overlay: {{patch: {{one: {{prompt: y}}}}}}\n");
        let files = [
            ("home/.sakusen.yml", "workflows: [flow]\n"),
            ("home/.sakusen/workflows/flow.yml", base),
            ("project/.sakusen.yml", "workflows: [flow]\n"),
            ("project/.sakusen/workflows/flow.yml", own.as_str()),
        ];
        let (mut a, _f) = open(&files, "flow", 120, 30);
        keys(&mut a, &["G"]);
        let (graph, page) = panes(&mut a);
        let row = graph.lines().find(|l| l.contains("on_complete: merge")).unwrap();
        assert_eq!(row.ends_with("~ project"), marked, "{graph}");
        assert!(page.lines().next().unwrap().ends_with("from: global"), "{page}");
        assert!(page.contains(&format!("summarizer_prompt · from: {from}")), "{page}");
    }
}

#[test]
fn a_loop_shows_every_exit_condition_and_its_default() {
    let flow = r#"
steps:
  - {name: plan, prompt: x}
  - {name: check, prompt: y, loop: {goto: plan, max_iterations: 2, exit_condition: {command: "grep x", stdin_from: plan, timeout: 9s}}}
  - {name: fix, prompt: z, loop: {goto: fix, max_iterations: 4, exit_condition: {step_output_empty: plan}}}
"#;
    let files = [("project/.sakusen.yml", "workflows: [flow]\n"), ("project/.sakusen/workflows/flow.yml", flow)];
    let (mut a, _f) = open(&files, "flow", 160, 40);
    for (name, wants) in [
        (
            "check",
            &[
                "loop to: plan · max_iterations: 2 · on_max_iterations: continue (default)",
                "exit command: grep x",
                "exit stdin_from: plan",
                "exit timeout: 9s",
            ][..],
        ),
        ("fix", &["exit step_output_empty: plan"][..]),
    ] {
        select(&mut a, name);
        let (_, page) = panes(&mut a);
        for want in wants {
            assert!(page.contains(want), "{name}: no {want:?} in {page}");
        }
    }
}

// --- includes ---

#[test]
fn fanout_inputs_show_includes_as_written() {
    let flow = "steps:\n  - {name: split, prompt: x}\n  - {name: port, fanout: {from: split, workflow: child, input: \"T {{prompt.a}}\"}}\n  - {name: build, fanout: {workflow: child, nodes: [{name: n, input: \"N {{prompt.a}}\"}]}}\n";
    let files = [
        ("project/.sakusen.yml", "workflows: [flow, child]\n"),
        ("project/.sakusen/prompts/a.md", "A body\n"),
        ("project/.sakusen/workflows/flow.yml", flow),
        ("project/.sakusen/workflows/child.yml", SMALL),
    ];
    let (mut a, _f) = open(&files, "flow", 120, 40);
    for (name, want) in [("port", "T {{prompt.a}}"), ("n", "N {{prompt.a}}")] {
        select(&mut a, name);
        let (_, page) = panes(&mut a);
        assert!(page.contains(want) && !page.contains('▾'), "{page}");
    }
}

const INCLUDES: &[(&str, &str)] = &[
    ("project/.sakusen.yml", "workflows: [flow]\n"),
    ("project/.sakusen/prompts/a.md", "A body {{task.input}}\n"),
    ("project/.sakusen/prompts/b.md", "B body\n"),
    (
        "project/.sakusen/workflows/flow.yml",
        "summarizer_prompt: \"{{prompt.b}}\"\nsteps:\n  - name: s\n    prompt: |\n      top {{task.id}}\n      before {{prompt.a}} after\n      {{prompt.a}}\n      {{prompt.b}}\n      {{prompt.a}}{{prompt.b}}\n\n      end\n    summarization_prompt: \"sum {{prompt.b}}\"\n",
    ),
];

#[test]
fn x_toggles_includes() {
    let (mut a, _f) = open(INCLUDES, "flow", 120, 60);
    let a_body = "▾ {{prompt.a}}\n│ A body {{task.input}}\n";
    let b_body = "▾ {{prompt.b}}\n│ B body\n";
    let (_, page) = panes(&mut a);
    let want = format!(
        "top {{{{task.id}}}}\nbefore\n{a_body}after\n{a_body}{b_body}{a_body}{b_body}\nend\n\nsummarization_prompt\nsum\n{b_body}"
    );
    assert!(page.contains(&want), "{page}\n--- want\n{want}");
    assert!(has_style(&mut a, "{{task.id}}", style::accent()));
    assert!(has_style(&mut a, "{{task.input}}", style::accent()), "inside a passage too");
    assert!(has_style(&mut a, "A body ", style::muted()));
    assert!(has_style(&mut a, "▾ {{prompt.a}}", style::subtle()));

    keys(&mut a, &["x"]);
    let (_, page) = panes(&mut a);
    let want = "top {{task.id}}\nbefore {{prompt.a}} after\n{{prompt.a}}\n{{prompt.b}}\n{{prompt.a}}{{prompt.b}}\n\nend\n\nsummarization_prompt\nsum {{prompt.b}}\n";
    assert!(page.contains(want), "{page}");
    assert!(!page.contains('▾') && has_style(&mut a, "{{task.id}}", style::accent()));

    keys(&mut a, &["G"]);
    assert!(panes(&mut a).1.contains("\n{{prompt.b}}\n"), "the toggle holds across nodes");
    keys(&mut a, &["x"]);
    assert!(panes(&mut a).1.contains("▾ {{prompt.b}}\n│ B body"));
}

#[test]
fn a_wrapped_placeholder_stays_highlighted() {
    let flow = "steps: [{name: s, prompt: \"{{steps.a-step-with-a-long-name.output}}\"}]\n";
    let files = [("project/.sakusen.yml", "workflows: [flow]\n"), ("project/.sakusen/workflows/flow.yml", flow)];
    let (mut a, _f) = open(&files, "flow", 24, 30);
    keys(&mut a, &["tab"]);
    let lines = a.render();
    let marked: String =
        lines.iter().flat_map(|l| &l.spans).filter(|s| s.style == style::accent()).map(|s| s.content.as_ref()).collect();
    assert!(marked.ends_with("{{steps.a-step-with-a-long-name.output}}"), "{marked}");
}

// --- layout ---

#[test]
fn one_pane_below_100_columns() {
    let (mut a, _f) = open(FILES, "every", 99, 40);
    let out = screen(&mut a);
    assert!(out.contains("▸ ") && !out.contains("Plan {{task.input}}"), "{out}");
    keys(&mut a, &["tab"]);
    let out = screen(&mut a);
    assert!(out.contains("Plan {{task.input}}") && !out.contains("security"), "{out}");
    keys(&mut a, &["j", "j"]);
    assert!(screen(&mut a).contains("Lint it"), "j still moves the selection");
    keys(&mut a, &["tab"]);
    assert!(screen(&mut a).contains("security"));

    a.width = 100;
    let both = screen(&mut a);
    assert!(both.contains("security") && both.contains("Lint it"), "{both}");
    keys(&mut a, &["tab"]);
    assert_eq!(screen(&mut a), both);
}

#[test]
fn every_line_is_exactly_the_screen_width() {
    let flow = r#"
description: "説明\tと🚀"
on_complete: none
summarizer_prompt: "要約\t🚀 {{prompt.wide}}"
steps:
  - name: "日本語のとても長いステップ名🚀⚠️-with-a-tail"
    prompt: "日本語のタイトル🚀とても長い\ttab\e[31mred ⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️ 👩‍💻👩‍💻 {{task.input}} {{prompt.wide}} 後"
  - name: "group\tg"
    parallel: {branches: [{name: "枝🚀", prompt: "x\r\ny"}, {name: "b\e[0m", prompt: y}]}
  - name: loop
    prompt: "x"
    loop: {goto: loop, max_iterations: 2, exit_condition: {command: "echo 日本語\n\tnext 🚀"}}
"#;
    let files = [
        ("project/.sakusen.yml", "workflows: [flow]\n"),
        ("project/.sakusen/workflows/flow.yml", flow),
        ("project/.sakusen/prompts/wide.md", "含む🚀\ttext\u{1b}[0m と {{task.input}} 長い長い長い長い長い長い長い長い長い\n"),
    ];
    let (mut a, _f) = open(&files, "flow", 120, 40);
    for (w, h) in [(160, 50), (120, 40), (100, 24), (99, 24), (80, 24), (40, 12), (20, 6), (7, 4), (3, 3), (1, 1)] {
        a = sized(a, w, h);
        // Every pane with includes both ways.
        for toggle in ["tab", "x", "tab", "x"] {
            keys(&mut a, &[toggle]);
            keys(&mut a, &["g", "g"]);
            for _ in 0..7 {
                let lines = a.render();
                assert!(lines.len() == h, "{w}x{h}: {} lines", lines.len());
                for l in &lines {
                    assert_eq!(l.width(), w, "{w}x{h}: {:?}", text(std::slice::from_ref(l)));
                    assert!(!text(std::slice::from_ref(l)).contains(char::is_control));
                }
                keys(&mut a, &["j"]);
            }
        }
    }
}

#[test]
fn help_lists_the_keys_and_closes_with_q() {
    let (mut a, _f) = open(FILES, "every", 120, 40);
    keys(&mut a, &["ctrl+h"]);
    let out = screen(&mut a);
    assert!(out.contains("Workflow Help") && out.contains("x includes expanded / as written"), "{out}");
    keys(&mut a, &["q"]);
    assert!(matches!(a.screen, Screen::Workflow) && !screen(&mut a).contains("Workflow Help"));
    assert_eq!(keys(&mut a, &["q"]), Effect::None);
    assert!(matches!(a.screen, Screen::List) && !a.quitting);
}

// --- switching and creating ---

#[test]
fn w_switches_workflow_and_cancel_keeps_it() {
    let (mut a, _f) = open(FILES, "every", 120, 40);
    select(&mut a, "lint");
    keys(&mut a, &["w"]);
    assert!(screen(&mut a).contains("❯ every"), "the cursor is on the shown workflow");
    keys(&mut a, &["esc"]);
    assert_eq!(selected(&mut a), "lint");
    keys(&mut a, &["w"]);
    pick(&mut a, "child");
    assert_eq!(selected(&mut a), "only");
    keys(&mut a, &["esc"]);
    assert!(matches!(a.screen, Screen::List));
}

#[test]
fn n_opens_the_composer_and_cancel_returns() {
    for name in ["every", "secret"] {
        let (mut a, _f) = open(FILES, name, 120, 40);
        keys(&mut a, &["j", "n"]);
        assert!(matches!(a.screen, Screen::Form), "{name}");
        assert_eq!(a.form.workflow(), name);
        keys(&mut a, &["esc"]);
        assert!(matches!(a.screen, Screen::Workflow), "{name}");
        assert!(selected(&mut a).starts_with(if name == "every" { "review" } else { "on_complete" }));

        keys(&mut a, &["n", "h", "i"]);
        assert!(matches!(keys(&mut a, &["enter"]), Effect::CreateTask { .. }));
        a.task_created(task(9, name));
        assert!(matches!(a.screen, Screen::List));
        a.sortie = None;
        keys(&mut a, &["n", "esc"]);
        assert!(matches!(a.screen, Screen::List), "a composer opened from the list cancels to it");
    }
}

#[test]
fn leaving_the_screen_forgets_it() {
    let (mut a, _f) = open(FILES, "every", 120, 40);
    keys(&mut a, &["esc", "n"]);
    assert!(matches!(a.screen, Screen::Form));
    keys(&mut a, &["esc"]);
    assert!(matches!(a.screen, Screen::List));
}

#[test]
fn n_needs_a_connection() {
    let (mut a, _f) = open(FILES, "every", 120, 40);
    a.connected = false;
    assert_eq!(keys(&mut a, &["n"]), Effect::None);
    assert!(matches!(a.screen, Screen::Workflow));
    assert_eq!(a.status.as_ref().map(|s| (s.text.as_str(), s.error)), Some(("not connected to daemon", true)));
}

#[test]
fn n_on_a_fully_pinned_workflow_asks() {
    let files = [
        ("project/.sakusen.yml", "workflows: [pinned]\n"),
        ("project/.sakusen/workflows/pinned.yml", "input: go\nworktree: false\nsteps: [{name: a, prompt: x}, {name: b, prompt: y}]\n"),
    ];
    let (mut a, _f) = open(&files, "pinned", 120, 30);
    keys(&mut a, &["n"]);
    let out = screen(&mut a);
    assert!(out.ends_with("Create task from \"pinned\" (all fields pinned)?  y yes · n no · e edit"), "{out}");
    keys(&mut a, &["j", "n"]);
    assert!(a.pinned_confirm.is_none() && matches!(a.screen, Screen::Workflow));
    assert_eq!(selected(&mut a), "a", "the prompt takes every key");

    keys(&mut a, &["n", "e"]);
    assert!(matches!(a.screen, Screen::Form) && a.form.workflow() == "pinned");
    keys(&mut a, &["esc"]);
    assert!(matches!(a.screen, Screen::Workflow));

    let Effect::CreateTask { req, blocks } = keys(&mut a, &["n", "y"]) else { panic!("y must create the task") };
    assert_eq!((req.workflow.as_str(), req.input.as_str(), blocks), ("pinned", "go", None));
    a.create_failed("no room".into());
    assert!(matches!(a.screen, Screen::Workflow) && screen(&mut a).ends_with("Error: no room"));
    a.task_created(task(9, "pinned"));
    assert!(matches!(a.screen, Screen::List) && a.workflow_view.is_none());
}

#[test]
fn a_reload_closes_a_pinned_prompt_it_invalidates() {
    let path = "project/.sakusen/workflows/pinned.yml";
    let pinned = "input: go\nworktree: false\nsteps: [{name: a, prompt: x}]\n";
    let files = [("project/.sakusen.yml", "git: {base_branch: main}\n"), (path, pinned), ("project/.sakusen/workflows/z.yml", SMALL)];
    let edits: [(Option<&str>, bool); 4] = [
        (Some("input: go\nworktree: false\nsteps: [{name: b, prompt: x}]\n"), true),
        (Some(SMALL), false),
        (Some("steps: [\n"), false),
        (None, false),
    ];
    for (edit, stays) in edits {
        let (mut a, mut f) = open(&files, "pinned", 120, 30);
        keys(&mut a, &["n"]);
        assert!(a.pinned_confirm.is_some());
        match edit {
            Some(text) => f.write(path, text),
            None => std::fs::remove_file(f.tmp.path().join(path)).unwrap(),
        }
        f.reload(&mut a);
        assert_eq!(a.pinned_confirm.is_some(), stays, "{edit:?}");
        assert_eq!(matches!(keys(&mut a, &["y"]), Effect::CreateTask { .. }), stays, "{edit:?}");
    }
}

// --- reloading ---

fn flow_file(steps: &str) -> String {
    format!("steps: [{steps}]\n")
}

#[test]
fn a_reload_keeps_the_selection_by_name() {
    let path = "project/.sakusen/workflows/flow.yml";
    let first = flow_file("{name: a, prompt: x}, {name: b, prompt: old text}, {name: c, prompt: z}");
    let (mut a, mut f) = open(&[("project/.sakusen.yml", "workflows: [flow]\n"), (path, &first)], "flow", 120, 30);
    select(&mut a, "b");
    f.write(path, &flow_file("{name: new, prompt: n}, {name: a, prompt: x}, {name: b, prompt: new text}, {name: c, prompt: z}"));
    f.reload(&mut a);
    assert_eq!(selected(&mut a), "b");
    assert!(screen(&mut a).contains("new text"));

    f.write(path, &flow_file("{name: new, prompt: n}, {name: a, prompt: x}, {name: c, prompt: z}"));
    f.reload(&mut a);
    assert_eq!(selected(&mut a), "c", "the nearest row takes over");
    keys(&mut a, &["k"]);
    assert_eq!(selected(&mut a), "a");
}

#[test]
fn a_reload_keeps_the_untouched_first_node() {
    let path = "project/.sakusen/workflows/flow.yml";
    let first = flow_file("{name: a, prompt: x}");
    let (mut a, mut f) = open(&[("project/.sakusen.yml", "workflows: [flow]\n"), (path, &first)], "flow", 120, 30);
    assert_eq!(selected(&mut a), "a");
    f.write(path, &flow_file("{name: new, prompt: n}, {name: a, prompt: x}"));
    f.reload(&mut a);
    assert_eq!(selected(&mut a), "a");
}

#[test]
fn a_reload_keeps_a_selected_child_by_name() {
    let path = "project/.sakusen/workflows/flow.yml";
    let head = "{name: other, parallel: {branches: [{name: v, prompt: other v}, {name: w, prompt: other w}]}}";
    let group = |children: &str| format!("{head}, {{name: group, parallel: {{branches: [{children}]}}}}");
    let (x, y) = ("{name: x, prompt: group x}", "{name: y, prompt: group y}");
    let first = flow_file(&group(&format!("{x}, {y}")));
    let (mut a, mut f) = open(&[("project/.sakusen.yml", "workflows: [flow]\n"), (path, &first)], "flow", 120, 40);
    keys(&mut a, &["G", "k", "k"]);
    assert!(panes(&mut a).1.contains("group x"));
    f.write(path, &flow_file(&format!("{{name: new, prompt: n}}, {}", group(&format!("{y}, {x}")))));
    f.reload(&mut a);
    assert_eq!(selected(&mut a), "x");
    assert!(panes(&mut a).1.contains("group x"), "{}", screen(&mut a));
}

#[test]
fn a_reload_updates_step_totals_and_leaves_the_composer() {
    let (mut a, mut f) = open(FILES, "child", 120, 40);
    assert_eq!(a.list.step_counts["child"], 1);
    a.form.default_workflow = "other".into();
    f.write("project/.sakusen/workflows/child.yml", &flow_file("{name: a, prompt: x}, {name: b, prompt: y}"));
    f.reload(&mut a);
    assert_eq!(a.list.step_counts["child"], 2);
    assert_eq!(a.form.default_workflow, "other");
}

#[test]
fn a_broken_configuration_shows_its_error_until_fixed() {
    let (mut a, mut f) = open(FILES, "every", 120, 40);
    select(&mut a, "lint");
    f.write("project/.sakusen/workflows/child.yml", "steps: [\n");
    f.reload(&mut a);
    let out = screen(&mut a);
    assert!(out.contains("✗ invalid") && out.contains("does not load") && out.contains("child.yml"), "{out}");
    assert!(!out.contains("Lint it") && !out.contains("n new task"), "{out}");
    assert!(a.render().iter().all(|l| l.width() == 120));
    keys(&mut a, &["n", "j", "G", "x", "tab"]);
    assert!(matches!(a.screen, Screen::Workflow));
    keys(&mut a, &["ctrl+h"]);
    assert!(screen(&mut a).contains("Workflow Help"));
    keys(&mut a, &["ctrl+h", "w"]);
    assert!(screen(&mut a).contains("╭─ Workflows "));
    keys(&mut a, &["esc"]);

    f.write("project/.sakusen/workflows/child.yml", SMALL);
    f.reload(&mut a);
    assert_eq!(selected(&mut a), "lint");
    assert!(screen(&mut a).contains("✓ valid"));

    f.write("project/.sakusen/workflows/child.yml", "steps: [\n");
    f.reload(&mut a);
    keys(&mut a, &["esc"]);
    assert!(matches!(a.screen, Screen::List));
    f.press_w(&mut a);
    pick(&mut a, "every");
    assert!(screen(&mut a).contains("does not load"), "the picker lists the last good workflows");
}

#[test]
fn a_removed_workflow_is_named_until_it_returns() {
    let (mut a, mut f) = open(FILES, "secret", 120, 40);
    let path = "project/.sakusen/workflows/secret.yml";
    f.write(path, &flow_file("{name: a, prompt: x}, {name: b, prompt: y}, {name: c, prompt: z}"));
    f.reload(&mut a);
    select(&mut a, "b");
    std::fs::remove_file(f.tmp.path().join("project/.sakusen/workflows/secret.yml")).unwrap();
    f.reload(&mut a);
    let out = screen(&mut a);
    assert!(out.contains("workflow \"secret\" no longer exists"), "{out}");
    assert!(!out.contains("E open YAML"), "nothing says where it was: {out}");
    keys(&mut a, &["n"]);
    assert!(matches!(a.screen, Screen::Workflow));
    f.write(path, &flow_file("{name: a, prompt: x}, {name: b, prompt: y}, {name: c, prompt: z}"));
    f.reload(&mut a);
    assert_eq!(selected(&mut a), "b");
    keys(&mut a, &["w"]);
    pick(&mut a, "child");
    assert_eq!(selected(&mut a), "only");
}

// --- editing ---

/// Performs what `effect` asks, up to the editor or the end.
pub(super) fn settle(a: &mut App, f: &mut Files, effect: Effect) -> Effect {
    let next = match effect {
        Effect::PlanEdit { workflow, target } => workflow_edit::plan(a, &f.watch, &workflow, &target),
        Effect::LocateYaml { workflow, target } => workflow_edit::locate(a, &workflow, &target),
        Effect::ReopenEdit => workflow_edit::reopen(a, &f.watch),
        Effect::UndoEdit => {
            workflow_edit::undo(a, &mut f.watch);
            Effect::None
        }
        Effect::Build(job) => workflow_edit::build(a, &mut f.watch, *job),
        done => return done,
    };
    settle(a, f, next)
}

pub(super) fn act(a: &mut App, f: &mut Files, pressed: &[&str]) -> Effect {
    let effect = keys(a, pressed);
    settle(a, f, effect)
}

/// Presses `pressed`, which must open the editor on `shown`, and types `text`.
#[track_caller]
fn edit(a: &mut App, f: &mut Files, pressed: &[&str], shown: &str, text: &str) {
    match act(a, f, pressed) {
        Effect::EditDraft { draft, text: before } => {
            assert_eq!(before, shown);
            workflow_edit::edited(a, &mut f.watch, draft, Ok(text.to_owned()));
        }
        other => panic!("no editor: {other:?}"),
    }
}

pub(super) fn status(a: &App) -> &str {
    a.status.as_ref().map_or("", |s| s.text.as_str())
}

impl Files {
    pub(super) fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.tmp.path().join(path)).unwrap()
    }

    /// The effect of opening `path`, at `line`.
    fn opens(&self, path: &str, line: Option<usize>) -> Effect {
        Effect::OpenFile { path: self.tmp.path().join(path), line }
    }
}

pub(super) const OWN: &str = "project/.sakusen/workflows/flow.yml";
pub(super) const BASE_FLOW: &str = "home/.sakusen/workflows/flow.yml";

#[test]
fn e_edits_a_project_prompt_and_u_undoes_it() {
    let (mut a, mut f) = open(FILES, "every", 120, 40);
    a.project_path = f.tmp.path().join("project").display().to_string();
    keys(&mut a, &["u"]);
    assert_eq!(status(&a), "no edit to undo");
    edit(&mut a, &mut f, &["e"], "Plan {{task.input}}", "Think {{task.input}}\n");
    assert_eq!(status(&a), "saved prompt to .sakusen/workflows/every.yml (project) · u undo");
    assert!(panes(&mut a).1.contains("Think {{task.input}}"), "{}", screen(&mut a));
    assert_eq!(f.read("project/.sakusen/workflows/every.yml"), EVERY.replace("Plan {{", "Think {{"));

    edit(&mut a, &mut f, &["e"], "Think {{task.input}}", "Think {{task.input}}\n");
    assert_eq!(status(&a), "prompt unchanged");

    // The undo outlives the screen.
    keys(&mut a, &["esc"]);
    f.press_w(&mut a);
    pick(&mut a, "every");
    act(&mut a, &mut f, &["u"]);
    assert_eq!(status(&a), "undid the edit of .sakusen/workflows/every.yml");
    assert_eq!(f.read("project/.sakusen/workflows/every.yml"), EVERY);
    assert!(panes(&mut a).1.contains("Plan {{task.input}}"));
    act(&mut a, &mut f, &["u"]);
    assert_eq!(status(&a), "no edit to undo");
}

#[test]
fn u_refuses_once_the_file_changed() {
    let (mut a, mut f) = open(FILES, "every", 120, 40);
    edit(&mut a, &mut f, &["e"], "Plan {{task.input}}", "mine");
    f.write("project/.sakusen/workflows/every.yml", SMALL);
    act(&mut a, &mut f, &["u"]);
    assert_eq!(status(&a), "cannot undo: the file changed on disk");
    assert_eq!(f.read("project/.sakusen/workflows/every.yml"), SMALL);
}

#[test]
fn e_edits_each_kind_of_node_or_says_there_is_no_prompt() {
    let (mut a, mut f) = open(FILES, "every", 120, 60);
    for (name, shown) in [
        ("lint", "Lint it"),
        ("port", "Port {{item.input}}"),
        ("early", "early input"),
        ("on_complete", "Summarize {{task.title}}"),
    ] {
        select(&mut a, name);
        edit(&mut a, &mut f, &["e"], shown, &format!("new {name}"));
        assert!(panes(&mut a).1.contains(&format!("new {name}")), "{name}: {}", screen(&mut a));
    }
    for (name, why) in [
        ("review", "a parallel group has no prompt; select a branch"),
        ("build", "this fanout has no input of its own; select a node"),
    ] {
        select(&mut a, name);
        assert_eq!(act(&mut a, &mut f, &["e"]), Effect::None);
        assert_eq!(status(&a), why);
    }

    let (mut a, mut f) = open(&[("project/.sakusen.yml", "git: {base_branch: main}\n")], "default", 120, 30);
    for key in ["e", "E"] {
        assert_eq!(act(&mut a, &mut f, &[key]), Effect::None);
        assert_eq!(status(&a), "the built-in workflow has no file to edit");
    }
}

const ADOPTED: &[(&str, &str)] = &[
    ("home/.sakusen.yml", "workflows: [flow]\n"),
    (BASE_FLOW, "steps:\n  - {name: one, prompt: base one}\n  - name: group\n    parallel: {branches: [{name: b, prompt: base b}]}\n"),
    ("project/.sakusen.yml", "workflows: [flow]\n"),
];

#[test]
fn an_inherited_prompt_asks_where_to_save() {
    let (mut a, mut f) = open(ADOPTED, "flow", 120, 30);
    assert_eq!(act(&mut a, &mut f, &["e"]), Effect::None);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Save To ") && out.contains("❯ 1. This project only"), "{out}");
    assert!(out.contains("2. Global, affects every project"), "{out}");
    keys(&mut a, &["esc"]);
    assert!(a.selector.is_none() && matches!(a.screen, Screen::Workflow));

    act(&mut a, &mut f, &["e"]);
    edit(&mut a, &mut f, &["enter"], "base one", "mine");
    assert!(f.read(OWN).starts_with("overlay:\n  patch:\n    one:\n      based_on: "), "{}", f.read(OWN));
    let (graph, page) = panes(&mut a);
    assert!(graph.lines().next().unwrap().ends_with("~ project") && page.contains("mine"), "{graph}\n{page}");
    act(&mut a, &mut f, &["u"]);
    assert!(!f.tmp.path().join(OWN).exists());

    act(&mut a, &mut f, &["e"]);
    edit(&mut a, &mut f, &["2"], "base one", "ours");
    assert_eq!(f.read(BASE_FLOW), ADOPTED[1].1.replace("base one", "ours"));
    assert!(status(&a).ends_with("flow.yml (global) · u undo"), "{}", status(&a));
}

#[test]
fn an_unavailable_choice_shows_its_reason() {
    for (width, height) in [(200, 30), (120, 30), (60, 30)] {
        let (mut a, mut f) = open(ADOPTED, "flow", 120, 30);
        select(&mut a, "b");
        a = sized(a, width, height);
        act(&mut a, &mut f, &["e"]);
        let out = screen(&mut a);
        assert!(out.contains("❯ 2. Global, affects every project"), "{out}");
        let words: Vec<&str> = out.split(|c: char| c.is_whitespace() || "│─╭╮╰╯".contains(c)).filter(|w| !w.is_empty()).collect();
        let text = words.join(" ");
        assert!(text.contains("press E to edit the YAML"), "{out}");
        assert_eq!(act(&mut a, &mut f, &["1"]), Effect::None);
        edit(&mut a, &mut f, &["enter"], "base b", "ours");
        assert!(f.read(BASE_FLOW).contains("prompt: ours"));
    }
}

#[test]
fn a_patch_that_appends_is_edited_alone() {
    let (mut a, mut f) = open(OVERLAY, "flow", 120, 30);
    let note = "e edits only the appended prompt_append text";
    assert!(!screen(&mut a).contains(note));
    select(&mut a, "two");
    assert!(panes(&mut a).1.contains(note));
    edit(&mut a, &mut f, &["e"], "more {{prompt.rules}}", "less");
    assert!(status(&a).starts_with("saved prompt_append to "), "{}", status(&a));
    assert!(panes(&mut a).1.contains("base two\n\nless"), "{}", screen(&mut a));
}

#[test]
fn a_rejected_edit_can_be_reopened_or_discarded() {
    let (mut a, mut f) = open(FILES, "every", 120, 40);
    let path = "project/.sakusen/workflows/every.yml";
    let bad = "see {{prompt.nope}}";
    edit(&mut a, &mut f, &["e"], "Plan {{task.input}}", bad);
    assert_eq!(f.read(path), EVERY);
    let out = screen(&mut a);
    assert!(out.contains("Not saved: ") && out.contains("nope") && out.contains("e reopen · n discard"), "{out}");
    assert_eq!(keys(&mut a, &["j", "q", "w", "ctrl+h", "E", "u"]), Effect::None);
    a.tick();
    assert_eq!(screen(&mut a), out, "the error stays and other keys do nothing");
    // The editor may fail; the text is still there.
    let Effect::EditDraft { draft, text } = act(&mut a, &mut f, &["e"]) else { panic!("no editor") };
    assert_eq!(text, bad);
    workflow_edit::edited(&mut a, &mut f.watch, draft, Err("editor exited with error: exit status 1".into()));
    edit(&mut a, &mut f, &["e"], bad, "fixed");
    assert!(a.unsaved.is_none() && f.read(path).contains("prompt: \"fixed\""));

    for discard in ["n", "esc"] {
        edit(&mut a, &mut f, &["e"], "fixed", " ");
        assert!(screen(&mut a).contains("Not saved: the prompt is empty; to remove it, discard and press E to edit the YAML"));
        keys(&mut a, &[discard]);
        assert!(a.unsaved.is_none() && matches!(a.screen, Screen::Workflow), "{discard}");
    }
}

#[test]
fn a_failed_editor_saves_nothing() {
    let (mut a, mut f) = open(FILES, "every", 120, 40);
    let Effect::EditDraft { draft, .. } = act(&mut a, &mut f, &["e"]) else { panic!("no editor") };
    workflow_edit::edited(&mut a, &mut f.watch, draft, Err("editor exited with error: exit status 1".into()));
    assert_eq!(status(&a), "editor exited with error: exit status 1");
    assert!(a.unsaved.is_none() && a.undo.is_none());
    assert_eq!(f.read("project/.sakusen/workflows/every.yml"), EVERY);
}

#[test]
fn e_says_why_a_prompt_cannot_be_edited() {
    let shared = "steps:\n  - {name: a, prompt: &p text}\n  - name: group\n    parallel: {branches: [{name: b, prompt: *p}]}\n";
    let why = "the prompt comes from a YAML alias or merge key; press E to edit the YAML";
    let own = [("project/.sakusen.yml", "workflows: [flow]\n"), (OWN, shared)];
    let inherited = [ADOPTED[0], (BASE_FLOW, shared), ADOPTED[2]];
    for files in [own.as_slice(), &inherited] {
        let (mut a, mut f) = open(files, "flow", 120, 30);
        select(&mut a, "b");
        assert_eq!(act(&mut a, &mut f, &["e"]), Effect::None);
        assert!(a.selector.is_none());
        assert_eq!(status(&a), why);
    }

    let (mut a, mut f) = open(FILES, "every", 120, 40);
    f.write("project/.sakusen/workflows/every.yml", "steps: [\n");
    assert_eq!(act(&mut a, &mut f, &["e"]), Effect::None);
    assert!(status(&a).contains("every.yml"), "{}", status(&a));
}

#[test]
fn a_file_changed_during_the_edit_is_not_overwritten() {
    let (mut a, mut f) = open(FILES, "child", 120, 40);
    let path = "project/.sakusen/workflows/child.yml";
    let Effect::EditDraft { draft, .. } = act(&mut a, &mut f, &["e"]) else { panic!("no editor") };
    let theirs = "# theirs\nsteps: [{name: only, prompt: theirs}]\n";
    f.write(path, theirs);
    workflow_edit::edited(&mut a, &mut f.watch, draft, Ok("mine".into()));
    assert_eq!(f.read(path), theirs);
    assert!(screen(&mut a).contains("Not saved: the file changed on disk"));

    // A plan that fails keeps the text too.
    f.write(path, "steps: [\n");
    assert_eq!(act(&mut a, &mut f, &["e"]), Effect::None);
    assert!(a.unsaved.as_ref().is_some_and(|u| u.text == "mine"));
    f.write(path, theirs);
    edit(&mut a, &mut f, &["e"], "mine", "mine");
    assert_eq!(f.read(path), theirs.replace("prompt: theirs", "prompt: mine"));
}

#[test]
fn gf_opens_an_included_file() {
    let (mut a, mut f) = open(INCLUDES, "flow", 120, 40);
    assert_eq!(act(&mut a, &mut f, &["g", "f"]), Effect::None);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Open Include ") && out.contains("❯ 1. {{prompt.a}}") && out.contains("2. {{prompt.b}}"), "{out}");
    assert!(!out.contains("3. "), "each include is listed once: {out}");
    assert_eq!(act(&mut a, &mut f, &["2"]), f.opens("project/.sakusen/prompts/b.md", None));
    keys(&mut a, &["G"]);
    assert_eq!(act(&mut a, &mut f, &["g", "f"]), f.opens("project/.sakusen/prompts/b.md", None));
    keys(&mut a, &["g", "g"]);
    assert_eq!(selected(&mut a), "s", "gg still goes to the top");

    let (mut a, mut f) = open(OVERLAY, "flow", 120, 30);
    act(&mut a, &mut f, &["g", "f"]);
    assert_eq!(status(&a), "no included prompt file here");
    select(&mut a, "two");
    let rules = f.opens("home/.sakusen/prompts/rules.md", None);
    assert_eq!(act(&mut a, &mut f, &["g", "f"]), Effect::None);
    assert!(screen(&mut a).contains("Edit \"rules.md\" (global, affects every project)?  y yes · n no"));
    assert_eq!(act(&mut a, &mut f, &["j", "n"]), Effect::None);
    assert_eq!(selected(&mut a), "two", "the prompt takes every key");
    assert_eq!(act(&mut a, &mut f, &["g", "f", "y"]), rules);
}

#[test]
fn a_global_include_chosen_from_the_dialog_asks_first() {
    let files = [
        ("project/.sakusen.yml", "workflows: [flow]\n"),
        ("project/.sakusen/prompts/a.md", "a\n"),
        ("home/.sakusen/prompts/b.md", "b\n"),
        (OWN, "steps: [{name: s, prompt: \"{{prompt.a}}\", summarization_prompt: \"{{prompt.b}}\"}]\n"),
    ];
    let (mut a, mut f) = open(&files, "flow", 120, 30);
    assert_eq!(act(&mut a, &mut f, &["g", "f", "2"]), Effect::None);
    assert!(screen(&mut a).contains("Edit \"b.md\" (global, affects every project)?"));
    assert_eq!(keys(&mut a, &["y"]), f.opens("home/.sakusen/prompts/b.md", None));
    assert_eq!(act(&mut a, &mut f, &["g", "f", "1"]), f.opens("project/.sakusen/prompts/a.md", None));
}

#[test]
fn capital_e_opens_the_owning_yaml_at_the_step() {
    let (mut a, mut f) = open(OVERLAY, "flow", 120, 30);
    select(&mut a, "two");
    assert_eq!(act(&mut a, &mut f, &["E"]), f.opens(OWN, Some(4)));
    select(&mut a, "new");
    assert_eq!(act(&mut a, &mut f, &["E"]), f.opens(OWN, Some(6)));
    select(&mut a, "one");
    assert_eq!(act(&mut a, &mut f, &["E"]), Effect::None);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Open File ") && out.contains("❯ 1. This project") && out.contains("2. Global"), "{out}");
    assert_eq!(act(&mut a, &mut f, &["enter"]), f.opens(OWN, Some(2)));
    act(&mut a, &mut f, &["E"]);
    assert_eq!(act(&mut a, &mut f, &["2"]), f.opens(BASE_FLOW, Some(3)));

    keys(&mut a, &["w"]);
    pick(&mut a, "plain");
    assert_eq!(act(&mut a, &mut f, &["E"]), Effect::None, "a global file asks first");
    assert_eq!(keys(&mut a, &["y"]), f.opens("home/.sakusen/workflows/plain.yml", Some(1)));
}

#[test]
fn capital_e_works_while_the_configuration_is_broken() {
    let (mut a, mut f) = open(FILES, "every", 120, 40);
    let path = "project/.sakusen/workflows/every.yml";
    select(&mut a, "split");
    f.write(path, "steps: [\n");
    f.reload(&mut a);
    assert!(screen(&mut a).contains("E open YAML"));
    assert_eq!(keys(&mut a, &["e", "g", "f", "u"]), Effect::None);
    assert_eq!(act(&mut a, &mut f, &["E"]), f.opens(path, None));
}

#[test]
fn leaving_the_screen_drops_its_dialogs() {
    let (mut a, mut f) = open(OVERLAY, "plain", 120, 30);
    let Plan::Choose { global, .. } =
        config::edit::plan(f.watch.env(), f.watch.root(), "plain", &Target::Step("only".into())).unwrap()
    else {
        panic!("no choice")
    };
    act(&mut a, &mut f, &["E"]);
    a.edit_failed(global.unwrap(), "text".into(), "why".into());
    a.pending = Some(crate::app::workflows::Pending::Include(Vec::new()));
    assert!(a.global_file.is_some());
    a.end_workflow_flow();
    assert!(a.pending.is_some() && a.global_file.is_some() && a.unsaved.is_some(), "still on the screen");
    a.screen = Screen::List;
    a.end_workflow_flow();
    assert!(a.pending.is_none() && a.global_file.is_none() && a.unsaved.is_none());
}

#[test]
fn help_lists_the_editing_keys() {
    let (mut a, _f) = open(FILES, "every", 120, 60);
    assert!(screen(&mut a).lines().last().unwrap().contains(" · e edit · "));
    keys(&mut a, &["ctrl+h"]);
    let out = screen(&mut a);
    for want in ["e edit prompt (asks where", "gf open an included prompt file", "E open the YAML file", "u undo the last edit"] {
        assert!(out.contains(want), "{want}: {out}");
    }
}

#[test]
fn dialogs_and_prompts_keep_every_line_at_the_screen_width() {
    let flow = "steps:\n  - {name: 日本語のステップ🚀, prompt: \"{{prompt.a}} 含む🚀\"}\n  - name: g\n    parallel: {branches: [{name: 枝, prompt: \"{{prompt.a}}{{prompt.b}}\"}]}\n";
    let files = [
        ("home/.sakusen.yml", "workflows: [flow]\n"),
        (BASE_FLOW, flow),
        ("home/.sakusen/prompts/a.md", "a\n"),
        ("home/.sakusen/prompts/b.md", "b\n"),
        ("project/.sakusen.yml", "workflows: [flow]\n"),
    ];
    let (mut a, mut f) = open(&files, "flow", 120, 40);
    let check = |a: &mut App, what: &str| {
        for (w, h) in [(160, 50), (100, 24), (80, 24), (40, 12), (24, 10)] {
            (a.width, a.height) = (w, h);
            let lines = a.render();
            assert!(lines.len() <= h, "{what} {w}x{h}: {} lines", lines.len());
            for l in &lines {
                assert_eq!(l.width(), w, "{what} {w}x{h}: {:?}", text(std::slice::from_ref(l)));
            }
        }
        (a.width, a.height) = (120, 40);
    };
    act(&mut a, &mut f, &["g", "f"]);
    check(&mut a, "confirm");
    act(&mut a, &mut f, &["n", "e"]);
    check(&mut a, "save to");
    edit(&mut a, &mut f, &["enter"], "{{prompt.a}} 含む🚀", "長い🚀 {{prompt.無い}}");
    check(&mut a, "unsaved");
    keys(&mut a, &["n"]);
    select(&mut a, "枝");
    act(&mut a, &mut f, &["e"]);
    check(&mut a, "disabled");
    act(&mut a, &mut f, &["esc", "g", "f"]);
    check(&mut a, "include");
}
