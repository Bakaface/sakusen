use super::*;
use crate::anim::Anim;
use crate::form::Mode;
use ratatui::text::Line;

mod composer;
mod diff;
mod fold;
mod radar;
mod screens;
mod visual;

fn task(id: i64, workflow: &str) -> TaskInfo {
    TaskInfo {
        id,
        workflow: workflow.to_owned(),
        title: format!("t{id}"),
        status: "pending".into(),
        ..TaskInfo::default()
    }
}

fn app(tasks: Vec<TaskInfo>) -> App {
    let list = ListView::new(false, "p".into(), &config::DisplayOptions::default());
    let mut app = App::new(list, "/p".into());
    app.width = 120;
    app.height = 40;
    app.list.width = 120;
    app.list.height = 40;
    app.connected(tasks);
    app
}

/// 1 with running fanout child 2 and follow-up 3, which has follow-up 4.
fn family() -> App {
    let fan = TaskInfo {
        fanout_parent: Some(proto::task::FanoutParentInfo { task_id: 1, step: "s".into(), item: "i".into() }),
        status: "running".into(),
        ..task(2, "w")
    };
    let follow = |id, of| TaskInfo { follow_up_of: Some(of), ..task(id, "w") };
    app(vec![task(1, "w"), fan, follow(3, 1), follow(4, 3)])
}

fn keys(app: &mut App, keys: &[&str]) -> Effect {
    let mut last = Effect::None;
    for k in keys {
        last = app.handle_key(k);
    }
    last
}

fn text(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The style of the span holding exactly `content`.
fn style_of(lines: &[Line], content: &str) -> ratatui::style::Style {
    lines.iter().flat_map(|l| &l.spans).find(|s| s.content == content).expect("span").style
}

#[test]
fn ow_on_dynamic_task_requests_its_definition() {
    let mut a = app(vec![task(2, "dynamic:2"), task(1, "simple")]);
    let got = keys(&mut a, &["o", "w"]);
    assert_eq!(got, Effect::LoadWorkflow { task_id: 2, name: "dynamic:2".to_owned() });
    a.workflow_loaded("dynamic:2", Ok("steps: []\n".to_owned()));
    let Screen::Viewer(v) = &a.screen else { panic!("viewer not open") };
    assert_eq!((v.heading.as_str(), v.name.as_str(), v.editable), ("Workflow YAML", "dynamic:2", false));
    keys(&mut a, &["e"]);
    assert_eq!(a.status.as_ref().map(|s| s.text.as_str()), Some("step output not editable"));
    keys(&mut a, &["q"]);
    assert!(matches!(a.screen, Screen::List));
    assert!(!a.quitting);
}

#[test]
fn ow_on_named_task_shows_status() {
    let mut a = app(vec![task(1, "simple")]);
    assert_eq!(keys(&mut a, &["o", "w"]), Effect::None);
    assert_eq!(a.status.as_ref().map(|s| s.text.as_str()), Some("task has no dynamic workflow"));
    a.tick();
    a.tick();
    assert!(a.status.is_some());
    a.tick();
    assert!(a.status.is_none());
}

const DYNAMIC_YAML: &str = "steps:\n  - {name: a, prompt: go}\n  - {name: b, prompt: go}\n  - {name: c, prompt: go}\n";

/// Task info open on running dynamic task 2 at its second step.
fn dynamic_task_info() -> App {
    let mut t = task(2, "dynamic:2");
    t.status = "running".into();
    t.step_index = 1;
    let mut a = app(vec![t, task(1, "dynamic:1")]);
    assert_eq!(keys(&mut a, &["enter"]), Effect::LoadTaskWorkflow(2));
    assert!(matches!(a.screen, Screen::TaskInfo));
    a
}

#[test]
fn task_info_on_named_task_fetches_no_definition() {
    let mut a = app(vec![task(1, "simple")]);
    assert_eq!(keys(&mut a, &["enter"]), Effect::None);
    assert!(matches!(a.screen, Screen::TaskInfo));
}

#[test]
fn task_info_draws_a_loaded_dynamic_definition() {
    let mut a = dynamic_task_info();
    assert!(!text(&a.render()).contains("Workflow Progress"));
    assert_eq!(a.task_workflow_loaded(2, Ok(DYNAMIC_YAML.to_owned())), Effect::None);
    let s = text(&a.render());
    assert!(s.contains("Workflow Progress"), "{s}");
    assert!(s.contains("✓  a") && s.contains("●  b") && s.contains("○  c"), "{s}");
    assert!(a.status.is_none());
}

#[test]
fn task_info_ignores_a_stale_definition() {
    let mut a = dynamic_task_info();
    assert_eq!(keys(&mut a, &["esc", "j", "enter"]), Effect::LoadTaskWorkflow(1));
    assert_eq!(a.task_workflow_loaded(2, Ok(DYNAMIC_YAML.to_owned())), Effect::None);
    let s = text(&a.render());
    assert!(s.contains("#1") && !s.contains("Workflow Progress"), "{s}");
    assert!(a.status.is_none());

    assert_eq!(a.task_workflow_loaded(2, Err("boom".into())), Effect::None);
    assert!(a.status.is_none());

    keys(&mut a, &["esc"]);
    assert_eq!(a.task_workflow_loaded(1, Ok(DYNAMIC_YAML.to_owned())), Effect::None);
    assert_eq!(a.task_workflow_loaded(1, Err("boom".into())), Effect::None);
    assert!(matches!(a.screen, Screen::List));
    assert!(a.status.is_none());
}

#[test]
fn task_info_offline_fetches_no_definition() {
    let mut a = app(vec![task(2, "dynamic:2")]);
    a.connected = false;
    assert_eq!(keys(&mut a, &["enter"]), Effect::None);
    assert!(matches!(a.screen, Screen::TaskInfo));
}

#[test]
fn task_info_refetches_a_definition_its_task_outran() {
    let mut a = dynamic_task_info();
    assert_eq!(a.workflow_poll(), None);
    a.task_workflow_loaded(2, Ok(DYNAMIC_YAML.to_owned()));
    assert_eq!(a.workflow_poll(), None);
    let mut t = a.task_info.as_ref().map(|v| v.task.clone()).expect("task info");
    t.step_index = 3;
    a.task_updated(t.clone());
    assert_eq!(a.workflow_poll(), Some(Effect::LoadTaskWorkflow(2)));
    a.task_workflow_loaded(2, Ok(format!("{DYNAMIC_YAML}  - {{name: d, prompt: go}}\n")));
    assert_eq!(a.workflow_poll(), None);
    assert!(text(&a.render()).contains("●  d"));
    t.status = "completed".into();
    t.step_index = 9;
    a.task_updated(t);
    assert_eq!(a.workflow_poll(), None);
}

#[test]
fn task_info_without_graph_on_load_or_parse_error() {
    for result in [Err("boom".to_owned()), Ok("steps: [\n".to_owned())] {
        let mut a = dynamic_task_info();
        assert_eq!(a.task_workflow_loaded(2, result), Effect::None);
        assert!(matches!(a.screen, Screen::TaskInfo));
        assert_eq!(a.task_info.as_ref().map(|v| v.task.id), Some(2));
        assert!(!text(&a.render()).contains("Workflow Progress"));
        assert!(a.status.as_ref().is_some_and(|s| s.error && s.text.starts_with("cannot draw workflow graph")));
    }
}

#[test]
fn task_info_polls_fanout_of_a_loaded_definition() {
    let mut a = dynamic_task_info();
    let mut child = config::Workflow::builtin();
    child.name = "child".into();
    a.config = Some(config::Config { workflows: vec![child], ..config::Config::default() });
    let yaml = "steps:\n  - {name: discover, prompt: go}\n  - {name: f, fanout: {from: discover, workflow: child}}\n";
    assert_eq!(a.task_workflow_loaded(2, Ok(yaml.to_owned())), Effect::LoadFanout(2));
}

fn branched(id: i64, status: &str) -> TaskInfo {
    TaskInfo { branch: format!("task/{id}"), status: status.into(), ..task(id, "w") }
}

#[test]
fn task_info_polls_branch_graph_when_due() {
    let mut a = app(vec![branched(1, "running")]);
    assert_eq!(a.branch_poll(), None, "off task info");
    keys(&mut a, &["enter"]);
    assert_eq!(a.branch_poll(), Some(Effect::LoadBranchGraph(1)));
    assert_eq!(a.branch_poll(), None, "nothing changed");
    a.tasks_loaded(vec![TaskInfo { branch: "task/1-renamed".into(), ..branched(1, "running") }]);
    assert_eq!(a.branch_poll(), Some(Effect::LoadBranchGraph(1)), "branch changed");
    a.tasks_loaded(vec![branched(1, "completed")]);
    assert_eq!(a.branch_poll(), Some(Effect::LoadBranchGraph(1)), "status changed");
    for _ in 1..crate::task_info::GRAPH_REFRESH_TICKS {
        a.tasks_loaded(vec![branched(1, "completed")]);
        assert_eq!(a.branch_poll(), None);
    }
    a.tasks_loaded(vec![branched(1, "completed")]);
    assert_eq!(a.branch_poll(), Some(Effect::LoadBranchGraph(1)), "refresh interval");
    a.connected = false;
    a.tasks_loaded(vec![branched(1, "failed")]);
    assert_eq!(a.branch_poll(), None, "disconnected");
}

#[test]
fn task_info_skips_branch_graph_without_a_branch() {
    let mut a = app(vec![task(1, "w")]);
    keys(&mut a, &["enter"]);
    assert_eq!(a.branch_poll(), None);
    a.tasks_loaded(vec![branched(1, "running")]);
    assert_eq!(a.branch_poll(), Some(Effect::LoadBranchGraph(1)), "branch set");
}

#[test]
fn failed_branch_graph_fetch_keeps_the_counts() {
    let mut a = app(vec![branched(1, "running")]);
    keys(&mut a, &["enter"]);
    let graph = proto::task::BranchGraph {
        branch: "task/1".into(),
        target: "main".into(),
        ahead: Some(3),
        behind: Some(2),
        merged: false,
    };
    a.branch_graph_loaded(1, Ok(Some(graph)));
    assert!(text(&a.render()).contains("↑3 ↓2"));
    a.branch_graph_loaded(1, Err("boom".into()));
    assert!(text(&a.render()).contains("↑3 ↓2"));
    a.branch_graph_loaded(1, Ok(None));
    assert!(!text(&a.render()).contains("↑3 ↓2"));
}

#[test]
fn chords_and_confirm() {
    let mut a = app((1..=3).map(|i| task(i, "w")).collect());
    keys(&mut a, &["G"]);
    assert_eq!(a.list.cursor, 2);
    keys(&mut a, &["g", "x"]);
    assert_eq!(a.list.cursor, 2, "an unknown second key is swallowed");
    keys(&mut a, &["g", "g"]);
    assert_eq!(a.list.cursor, 0);
    keys(&mut a, &["d", "q"]);
    assert!(!a.quitting, "q after a chord start is swallowed");
    keys(&mut a, &["d", "d"]);
    assert!(text(&a.render()).contains("  Delete #3 \"t3\"?  y yes · n no"));
    assert_eq!(keys(&mut a, &["j"]), Effect::None);
    assert_eq!(keys(&mut a, &["y"]), Effect::Confirmed { action: "delete".into(), task_id: 3 });
    assert_eq!(keys(&mut a, &["q"]), Effect::Quit);
}

#[test]
fn command_and_search_replace_help_bar() {
    let mut a = app(vec![task(2, "w"), task(1, "w")]);
    keys(&mut a, &[":", "q"]);
    assert!(text(&a.render()).contains("  :q█"));
    keys(&mut a, &["esc", "/", "t", "1", "enter"]);
    assert_eq!(a.list.cursor, 1);
    keys(&mut a, &[":", "n", "o", "h", "enter"]);
    assert!(a.list.matched.is_empty());
    keys(&mut a, &[":", "b", "o", "g", "u", "s", "enter"]);
    let s = a.status.as_ref().map(|s| (s.text.as_str(), s.error));
    assert_eq!(s, Some(("unknown command: bogus", true)));
}

fn titled(id: i64, title: &str) -> TaskInfo {
    TaskInfo { title: title.into(), ..task(id, "w") }
}

fn footer(a: &mut App) -> String {
    let lines = a.render();
    lines.last().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).unwrap_or_default()
}

#[test]
fn search_then_other_key_ends_it_and_n_opens_new_task() {
    let mut a = app(vec![titled(3, "alpha b"), titled(2, "x"), titled(1, "alpha a")]);
    keys(&mut a, &["/", "a", "l", "p", "h", "a", "enter"]);
    assert_eq!(a.list.matched.len(), 2);
    assert!(footer(&mut a).starts_with("  /alpha [1/2]  n next match · N prev match · esc clear"), "{}", footer(&mut a));
    keys(&mut a, &["j"]);
    assert!(a.list.matched.is_empty() && !a.list.has_active_search());
    assert_eq!(a.list.cursor, 1, "j still moved");
    assert!(footer(&mut a).contains("n new task"));
    keys(&mut a, &["n"]);
    assert!(matches!(a.screen, Screen::Form) && matches!(a.form.mode, Mode::New));
}

#[test]
fn search_n_and_shift_n_navigate_while_active() {
    let mut a = app(vec![titled(3, "alpha b"), titled(2, "x"), titled(1, "alpha a")]);
    keys(&mut a, &["/", "a", "l", "p", "h", "a", "enter"]);
    assert_eq!(a.list.cursor, 0);
    keys(&mut a, &["n"]);
    assert_eq!(a.list.cursor, 2);
    assert!(footer(&mut a).starts_with("  /alpha [2/2]"));
    keys(&mut a, &["N"]);
    assert_eq!(a.list.cursor, 0);
    keys(&mut a, &["/", "esc"]);
    assert!(a.list.has_active_search(), "esc in the prompt keeps the matches");
    keys(&mut a, &["/", "enter"]);
    assert!(a.list.has_active_search(), "an empty query keeps the matches");
    keys(&mut a, &["?", "a", "enter"]);
    assert!(footer(&mut a).starts_with("  ?a [1/2]"), "{}", footer(&mut a));
    keys(&mut a, &["esc"]);
    assert!(!a.list.has_active_search());
    assert!(matches!(a.screen, Screen::List), "esc only cleared");
    keys(&mut a, &["N"]);
    assert!(matches!(a.screen, Screen::Form) && matches!(a.form.mode, Mode::Blocking { .. }));
}

#[test]
fn wide_titles_fit_the_full_screen() {
    let mut tasks = vec![
        titled(4, "日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます、終わりはまだ見えません"),
        titled(3, "🚀 deploy 🚀 the rocket 🚀"),
        titled(2, "plain"),
    ];
    tasks[2].status = "completed".into();
    for (width, height) in [(80, 24), (120, 40)] {
        let mut a = sized(app(tasks.clone()), width, height);
        for line in a.render() {
            assert!(line.width() <= width, "{width}: {:?}", line);
        }
        keys(&mut a, &["/", "r", "o", "c", "k", "e", "t", "enter"]);
        assert!(a.list.has_active_search());
        for line in a.render() {
            assert!(line.width() <= width, "{width}: {:?}", line);
        }
    }
}

#[test]
fn set_options() {
    let mut a = app(vec![]);
    assert!(a.set_option("nofinished"));
    assert!(!a.list.show_finished);
    assert!(a.set_option("finished!"));
    assert!(a.list.show_finished);
    assert!(!a.set_option("bogus"));
    assert!(!a.set_option("number=3"));
    assert!(a.set_option("number"));
    assert!(a.list.show_line_numbers);
}

#[test]
fn set_animation_sets_clears_and_toggles() {
    let mut a = app(vec![]);
    assert!(a.set_option("noanimation"));
    assert!(!a.anim.option);
    assert!(a.set_option("animation"));
    assert!(a.anim.option);
    assert!(a.set_option("animation!"));
    assert!(!a.anim.option);
    assert!(a.set_option("animation!"));
    assert!(a.anim.option);
    a.anim.supported = false;
    assert!(a.set_option("noanimation"));
    assert!(!a.anim.option);
}

#[test]
fn set_activity_sets_clears_and_toggles_independently_of_animation() {
    let mut a = app(vec![]);
    assert!(a.list.show_activity);
    assert!(a.set_option("noactivity"));
    assert!(!a.list.show_activity);
    assert!(a.set_option("activity"));
    assert!(a.list.show_activity);
    assert!(a.set_option("activity!"));
    assert!(!a.list.show_activity);
    assert!(a.set_option("activity!"));
    assert!(a.list.show_activity);
    let animation = a.anim.option;
    assert!(a.set_option("noactivity"));
    assert_eq!(a.anim.option, animation);
    assert!(a.set_option("noanimation"));
    assert!(!a.list.show_activity);
    assert!(a.set_option("activity"));
    assert!(!a.anim.option);
    assert!(a.set_option("animation"));
    assert!(a.list.show_activity);
}

#[test]
fn set_animation_from_the_command_line_shows_no_error() {
    let mut a = app(vec![]);
    a.anim.option = true;
    keys(&mut a, &[":", "s", "e", "t", " ", "n", "o", "a", "n", "i", "m", "a", "t", "i", "o", "n", "enter"]);
    assert!(!a.anim.option);
    assert!(!text(&a.render()).contains("unknown command"));
}

#[test]
fn animates_only_a_running_row_on_the_list_with_animation_on() {
    let running = TaskInfo { status: "running".into(), ..task(1, "w") };
    let mut a = app(vec![running.clone()]);
    a.anim = Anim::new(true, true);
    assert!(a.animating());

    a.anim.option = false;
    assert!(!a.animating());
    a.anim = Anim::new(true, false);
    assert!(!a.animating());

    a.anim = Anim::new(true, true);
    a.screen = Screen::Logs;
    assert!(!a.animating());
    a.screen = Screen::List;
    a.modal = Some("down".into());
    assert!(!a.animating());

    for status in ["pending", "awaiting-approval", "merge-blocked", "completed", "failed"] {
        let mut b = app(vec![TaskInfo { status: status.into(), ..task(1, "w") }]);
        b.anim = Anim::new(true, true);
        assert!(!b.animating(), "{status}");
    }
    let human = TaskInfo { status: "tmux".into(), step_human: true, ..task(1, "w") };
    let mut b = app(vec![human]);
    b.anim = Anim::new(true, true);
    assert!(!b.animating());
    let agent = TaskInfo { status: "tmux".into(), ..task(1, "w") };
    let mut b = app(vec![agent]);
    b.anim = Anim::new(true, true);
    assert!(b.animating());
}

#[test]
fn task_info_animates_a_running_task_with_animation_on() {
    let mut a = dynamic_task_info();
    assert_eq!(a.task_workflow_loaded(2, Ok(DYNAMIC_YAML.to_owned())), Effect::None);
    a.anim = Anim::new(true, true);
    a.render();
    assert!(a.animating());

    a.modal = Some("down".into());
    assert!(!a.animating());
    a.modal = None;
    a.anim.option = false;
    a.render();
    assert!(!a.animating());

    a.anim.option = true;
    a.render();
    let mut done = a.list.all_tasks.clone();
    if let Some(t) = done.iter_mut().find(|t| t.id == 2) {
        t.status = "completed".into();
    }
    a.tasks_loaded(done);
    a.anim.advance();
    a.render();
    assert!(a.animating(), "the finished steps flash");
    for _ in 0..crate::graph::FLASH_FRAMES {
        a.anim.advance();
    }
    a.render();
    assert!(!a.animating());
}

#[test]
fn the_list_draws_the_current_frame_only_with_animation_on() {
    let braille = |s: &str| s.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c));
    let running = TaskInfo { status: "running".into(), current_step: "held".into(), ..task(1, "w") };
    let mut a = app(vec![running]);
    a.anim = Anim::new(true, true);
    let first = text(&a.render());
    assert!(braille(&first) && !first.contains("● held"));
    a.anim.advance();
    assert_ne!(text(&a.render()), first);
    for anim in [Anim::new(false, true), Anim::new(true, false)] {
        a.anim = anim;
        let still = text(&a.render());
        assert!(still.contains("● held") && !braille(&still));
    }
}

#[test]
fn frames_draw_ages_at_the_last_tick() {
    let created = jiff::Timestamp::now() - jiff::SignedDuration::from_secs(40);
    let running = TaskInfo { status: "running".into(), created_at: created, ..task(1, "w") };
    let mut a = app(vec![running]);
    a.ticked_at = created + jiff::SignedDuration::from_secs(7);
    a.anim = Anim::new(true, true);
    assert!(text(&a.render()).contains(" 7s "));
    a.anim.advance();
    assert!(text(&a.render()).contains(" 7s "));
    a.anim.option = false;
    let wall = text(&a.render());
    assert!(wall.contains(" 40s ") || wall.contains(" 41s "), "{wall}");
    a.tick();
    a.anim.option = true;
    assert!(!text(&a.render()).contains(" 7s "));
}

#[test]
fn a_folded_away_running_row_does_not_animate() {
    let mut a = family();
    a.anim = Anim::new(true, true);
    assert!(a.animating());
    a.list.fold_all(true);
    assert!(!a.list.tasks.iter().any(|t| t.status == "running"));
    assert!(!a.animating());
}

#[test]
fn help_overlay_swallows_keys() {
    let mut a = app(vec![task(1, "w")]);
    keys(&mut a, &["ctrl+h", "q", "ctrl+c"]);
    assert!(!a.quitting);
    assert!(text(&a.render()).contains("Press ctrl+h or esc to close"));
    keys(&mut a, &["esc"]);
    assert!(!a.list.show_help);
}

#[test]
fn status_pins_to_bottom() {
    let mut a = app(vec![task(1, "w")]);
    a.field_updated("title");
    let lines = a.render();
    assert_eq!(lines.len(), 40);
    assert_eq!(text(&lines[39..]), "  Title updated");
}

#[test]
fn disconnected_quiet_retries() {
    let list = ListView::new(true, String::new(), &config::DisplayOptions::default());
    let mut a = App::new(list, String::new());
    a.connect_failed("failed to connect to daemon: x".to_owned());
    a.connect_failed("again".to_owned());
    assert_eq!(text(&a.render()[2..3]), "  Error: failed to connect to daemon: x");
    assert_eq!(keys(&mut a, &["o", "w"]), Effect::None);
    assert!(!text(&a.render()).contains("Error:"));
}

#[test]
fn branch_filter_takes_g() {
    let mut a = app(vec![]);
    a.branches_loaded(vec!["main".into(), "feature-g".into()]);
    keys(&mut a, &["g"]);
    assert!(text(&a.render()).contains("filter: g█"));
    assert_eq!(keys(&mut a, &["enter"]), Effect::CreateBranchTask("feature-g".into()));
}

fn long_task(id: i64, status: &str, workflow: &str) -> TaskInfo {
    TaskInfo { title: format!("{id}-{}", "long title ".repeat(20)), ..TaskInfo { status: status.into(), ..task(id, workflow) } }
}

fn sized(mut a: App, width: usize, height: usize) -> App {
    a.width = width;
    a.height = height;
    a.list.width = width;
    a.list.height = height;
    a
}

fn step(name: &str, status: &str, output: &str) -> StepInfo {
    StepInfo {
        name: name.into(),
        status: status.into(),
        parent: String::new(),
        agent: String::new(),
        output: output.into(),
        completed_at: None,
    }
}

fn routine(name: &str) -> proto::routine::RoutineInfo {
    proto::routine::RoutineInfo {
        name: name.into(),
        workflow: "w".into(),
        cadence: "@daily".into(),
        ..Default::default()
    }
}

type Setup = fn(&mut App);

/// Every screen the app can show without a loaded configuration.
const SCREENS: &[(&str, Setup)] = &[
    ("list", |_| {}),
    ("empty list", |a| a.tasks_loaded(Vec::new())),
    ("chord d", |a| drop(keys(a, &["d"]))),
    ("chord g", |a| drop(keys(a, &["g"]))),
    ("chord o", |a| drop(keys(a, &["o"]))),
    ("chord e", |a| drop(keys(a, &["e"]))),
    ("chord z", |a| drop(keys(a, &["z"]))),
    ("chord [", |a| drop(keys(a, &["["]))),
    ("chord ]", |a| drop(keys(a, &["]"]))),
    ("confirm delete", |a| drop(keys(a, &["d", "d"]))),
    ("confirm stop", |a| drop(keys(a, &["s"]))),
    ("confirm retry merge", |a| drop(keys(a, &["j", "M"]))),
    ("confirm revert", |a| drop(keys(a, &["j", "j", "R"]))),
    ("confirm continue", |a| drop(keys(a, &["j", "j", "j", "c"]))),
    ("confirm advance", |a| a.confirm = Some(("advance".into(), 4))),
    ("confirm finalize", |a| a.confirm = Some(("finalize".into(), 4))),
    ("confirm pinned", |a| a.pinned_confirm = Some(("w".repeat(200), None))),
    ("long error", |a| a.fail("e".repeat(300))),
    ("status", |a| a.set_status(&"s ".repeat(150), 2)),
    ("error and confirm", |a| {
        keys(a, &["d", "d"]);
        a.fail("bad".into());
    }),
    ("modal", |a| a.refresh_failed("failed to connect to daemon: down".into())),
    ("task info", |a| drop(keys(a, &["enter"]))),
    ("radar", |a| drop(keys(a, &[":", "r", "a", "d", "a", "r", "enter"]))),
    ("task info chord y", |a| drop(keys(a, &["enter", "y"]))),
    ("task info chord e", |a| drop(keys(a, &["enter", "e"]))),
    ("task info stop", |a| drop(keys(a, &["enter", "ctrl+c"]))),
    ("logs follow", |a| {
        keys(a, &["l"]);
        a.logs_loaded(1, 0, (0..100).map(|i| format!("line {i} {}", "x".repeat(i))).collect(), 100);
    }),
    ("logs normal", |a| {
        keys(a, &["l"]);
        a.logs_loaded(1, 0, (0..100).map(|i| format!("line {i}")).collect(), 100);
        keys(a, &["esc"]);
    }),
    ("logs wide wrapped search", |a| {
        keys(a, &["l"]);
        let lines = (0..60).map(|i| format!("[12:00:00] {i} 日本語のログ 🚀 {}", "幅広い文字 ".repeat(i % 20))).collect();
        a.logs_loaded(1, 0, lines, 60);
        keys(a, &["w", "/", "1", "enter"]);
    }),
    ("list search active", |a| {
        a.tasks_loaded(vec![
            TaskInfo { title: "日本語のタイトルがとても長いですね、本当に長いタイトルですよ".repeat(3), ..long_task(5, "running", "w") },
            TaskInfo { title: "🚀 deploy 🚀".into(), ..long_task(6, "completed", "w") },
            long_task(7, "pending", "w"),
        ]);
        keys(a, &["/", "d", "e", "p", "l", "o", "y", "enter"]);
    }),
    ("routines wide", |a| {
        keys(a, &["P"]);
        a.routines_loaded(vec![routine("日本語のルーチン名前です長い"), routine("🚀 deploy")]);
    }),
    ("viewer", |a| a.workflow_loaded("dynamic:1", Ok("steps:\n".repeat(80)))),
    ("viewer editable", |a| {
        let effect = a.steps_loaded(1, "view", Ok(vec![step("only", "completed", &"ctx ".repeat(300))]));
        assert_eq!(effect, Effect::None);
    }),
    ("step picker", |a| {
        a.steps_loaded(1, "view", Ok(vec![step("a", "completed", "x"), step("b", "running", "")]));
    }),
    ("retry picker", |a| {
        a.steps_loaded(1, "retry", Ok(vec![step("a", "completed", "x"), step("b", "failed", "")]));
    }),
    ("priority", |a| drop(keys(a, &["p"]))),
    ("branches", |a| a.branches_loaded((0..60).map(|i| format!("branch-{i}")).collect())),
    ("routines", |a| {
        keys(a, &["P"]);
        a.routines_loaded(vec![routine("nightly"), routine("weekly")]);
    }),
    ("empty routines", |a| {
        keys(a, &["P"]);
        a.routines_loaded(Vec::new());
    }),
    ("runs", |a| {
        keys(a, &["P"]);
        a.routines_loaded(vec![routine("nightly")]);
        keys(a, &["enter"]);
        a.routine_runs_loaded(vec![long_task(9, "completed", "w")]);
        a.set_status("ran", 2);
    }),
    ("form", |a| drop(keys(a, &["n"]))),
    ("blocking form", |a| drop(keys(a, &["N"]))),
    ("form error", |a| {
        keys(a, &["n"]);
        a.fail("no".into());
    }),
    ("list help", |a| drop(keys(a, &["ctrl+h"]))),
    ("list help end", |a| drop(keys(a, &["ctrl+h", "ctrl+d", "ctrl+d", "ctrl+d", "ctrl+d", "ctrl+d"]))),
    ("task info help", |a| drop(keys(a, &["enter", "ctrl+h", "ctrl+d", "ctrl+d"]))),
    ("logs help", |a| drop(keys(a, &["l", "ctrl+h", "j"]))),
    ("viewer help", |a| {
        a.steps_loaded(1, "view", Ok(vec![step("only", "completed", "ctx")]));
        keys(a, &["ctrl+h", "pgdown"]);
    }),
    ("form help", |a| drop(keys(a, &["n", "ctrl+h", "j", "j", "j"]))),
    ("list help search", |a| drop(keys(a, &["ctrl+h", "/", "f", "o", "l", "d", "enter", "n"]))),
    ("list help search prompt", |a| drop(keys(a, &["ctrl+h", "?", "u", "n"]))),
    ("run routine input", |a| {
        a.form.open(Mode::Routine("r".repeat(200)), Vec::new(), Vec::new(), None);
        a.screen = Screen::Form;
        a.form.set_input(&"long input ".repeat(100));
        a.fail("e".repeat(300));
    }),
    ("routine input error", |a| {
        a.form.open(Mode::Routine("nightly".into()), Vec::new(), Vec::new(), None);
        a.screen = Screen::Form;
        keys(a, &["enter"]);
    }),
    ("composer long input", |a| {
        composer(a, &["n"]);
        a.form.set_input(&"long wrapped input ".repeat(80));
    }),
    ("composer all chips set", |a| {
        composer(a, &["n", "tab", "l", "l", "l", "enter", "u", "r", "enter", "l", "enter"]);
        a.tracks_loaded(Ok(vec![track("release-train")]));
        keys(a, &["r", "e", "enter", "l", "enter", "+", "2", "h", "enter", "h", "h", "h", "enter"]);
        a.composer_branches_loaded(Ok(vec!["main".into()]));
        keys(a, &["r", "e", "l", "enter"]);
        if matches!(a.screen, Screen::Form) {
            let out = text(&a.render());
            assert!(out.contains("priority ▸ urgent") && out.contains("track ▸ release-train"), "{out}");
            assert!(out.contains("target ▸ rel") && !out.contains("schedule ▸ now"), "{out}");
        }
    }),
    ("composer pinned chips", |a| composer(a, &["n", "tab", "enter", "p", "i", "n", "s", "enter"])),
    ("composer advanced", |a| composer(a, &["n", "alt+a", "tab", "tab", "x"])),
    ("composer existing branch", |a| {
        composer(a, &["n", "tab", "l", "enter", "e", "x", "enter", "alt+a", "esc"]);
        a.form.set_input("needs a checkout");
        keys(a, &["enter"]);
    }),
    ("composer workflow popover", |a| composer(a, &["n", "tab", "enter"])),
    ("composer worktree popover", |a| composer(a, &["n", "tab", "l", "enter"])),
    ("composer target popover", |a| {
        composer(a, &["n", "tab", "l", "l", "enter"]);
        a.composer_branches_loaded(Ok((0..40).map(|i| format!("feature/branch-{i}")).collect()));
        keys(a, &["n", "e", "w"]);
    }),
    ("composer target load error", |a| {
        composer(a, &["n", "tab", "l", "l", "enter"]);
        a.composer_branches_loaded(Err("git: ".repeat(40)));
    }),
    ("composer priority popover", |a| composer(a, &["n", "tab", "l", "l", "l", "enter"])),
    ("composer track popover", |a| {
        composer(a, &["n", "tab", "l", "l", "l", "l", "enter"]);
        a.tracks_loaded(Ok(vec![track("t-one"), track("作戦作戦作戦作戦")]));
    }),
    ("composer track error", |a| {
        composer(a, &["n", "tab", "l", "l", "l", "l", "enter"]);
        a.tracks_loaded(Err("down".into()));
    }),
    ("composer schedule popover", |a| composer(a, &["n", "tab", "l", "l", "l", "l", "l", "enter", "z"])),
    ("composer checkout popover", |a| {
        composer(a, &["n", "tab", "l", "enter", "e", "x", "enter", "alt+a", "tab", "tab", "tab", "tab", "tab", "enter"]);
        a.composer_branches_loaded(Ok(vec!["main".into(), "existing".into()]));
    }),
    ("composer command menu", |a| composer(a, &["n", "/"])),
    ("composer command filtered", |a| composer(a, &["n", "/", "t"])),
    ("composer input required", |a| composer(a, &["n", "enter"])),
    ("composer branch equals target", |a| {
        composer(a, &["n", "alt+a", "tab", "tab", "tab", "tab", "tab", "m", "a", "i", "n"]);
    }),
    ("composer continue", |a| {
        configure(a);
        keys(a, &["j", "j", "c"]);
    }),
    ("composer blocking", |a| composer(a, &["N"])),
    ("composer images", |a| {
        composer(a, &["n"]);
        a.form.images = vec!["/tmp/作戦-shot.png".into(); 3];
    }),
];

/// A configuration with a free, a multi-step and a partly pinned
/// workflow.
fn configure(a: &mut App) {
    let base = config::Workflow::builtin().steps.remove(0);
    let step = |name: &str| config::Step { name: name.into(), ..base.clone() };
    let long = config::Workflow {
        name: "w".into(),
        description: "plan, implement and review ".repeat(6),
        steps: vec![step("plan"), step("implement"), step("review"), step("merge-prep")],
        ..config::Workflow::builtin()
    };
    let pins = config::Workflow {
        name: "pins".into(),
        pins: config::Pins {
            target: "release/very-long-target-branch-name".into(),
            workdir: "sub/dir".into(),
            branch: "pin/branch".into(),
            ..Default::default()
        },
        ..config::Workflow::builtin()
    };
    let free = config::Workflow { name: "free".into(), ..config::Workflow::builtin() };
    let c = config::Config { workflows: vec![long, pins, free], ..config::Config::default() };
    a.configure(Some(c), &FormDefaults::default());
}

fn composer(a: &mut App, k: &[&str]) {
    configure(a);
    keys(a, k);
}

fn track(slug: &str) -> proto::track::TrackInfo {
    proto::track::TrackInfo {
        id: 1,
        project_id: None,
        global: false,
        parent_id: None,
        parent_slug: String::new(),
        name: slug.into(),
        slug: slug.into(),
        description: "a track description ".repeat(5),
        workflow: String::new(),
        context: String::new(),
        context_preview: String::new(),
        context_len: 0,
        created_at: jiff::Timestamp::UNIX_EPOCH,
        updated_at: jiff::Timestamp::UNIX_EPOCH,
    }
}

fn base(global: bool) -> App {
    let tasks = vec![
        long_task(1, "running", "dynamic:1"),
        long_task(2, "merge-failed", "w"),
        long_task(3, "completed", "w"),
        long_task(4, "awaiting-approval", "w"),
    ];
    let name = if global { String::new() } else { "a-project".into() };
    let list = ListView::new(global, name, &config::DisplayOptions::default());
    let mut a = App::new(list, if global { String::new() } else { "/p".into() });
    a.connected(tasks);
    a
}

/// `base` configured with a fully pinned workflow `pinned` and a free one.
fn pinned_app() -> App {
    let mut a = base(false);
    let pinned = config::Workflow {
        name: "pinned".into(),
        pins: config::Pins { input: "pinned text".into(), worktree: Some(false), ..Default::default() },
        ..config::Workflow::builtin()
    };
    let free = config::Workflow { name: "free".into(), ..config::Workflow::builtin() };
    let defaults = FormDefaults { workflow: "pinned".into(), ..Default::default() };
    a.configure(Some(config::Config { workflows: vec![pinned, free], ..config::Config::default() }), &defaults);
    a
}

type Shown = fn(&App) -> bool;

#[test]
fn set_column_options_turn_on_off_and_toggle() {
    let mut a = app(vec![]);
    let slots: [(&str, Shown); 5] = [
        ("priority", |a| a.list.show_priority),
        ("project", |a| a.list.show_project),
        ("status", |a| a.list.show_status),
        ("step", |a| a.list.show_step),
        ("age", |a| a.list.show_age),
    ];
    for (name, get) in slots {
        assert!(get(&a), "{name} defaults on");
        assert!(a.set_option(&format!("no{name}")));
        assert!(!get(&a), "{name}");
        assert!(a.set_option(name));
        assert!(get(&a), "{name}");
        assert!(a.set_option(&format!("{name}!")));
        assert!(!get(&a), "{name}");
        assert!(a.set_option(&format!("inv{name}")));
        assert!(get(&a), "{name}");
        assert!(a.set_option(&format!("inv{name}")));
        assert!(!get(&a), "{name}");
    }
}

#[test]
fn set_inv_toggles_existing_options() {
    let mut a = app(vec![]);
    assert!(!a.list.show_line_numbers);
    assert!(a.set_option("invnumber"));
    assert!(a.list.show_line_numbers);
    assert!(a.set_option("invnumber"));
    assert!(!a.list.show_line_numbers);
    assert!(!a.set_option("invbogus"));
    assert!(!a.set_option("invstatus!"));
}

fn command(a: &mut App, line: &str) -> Option<(String, bool)> {
    let mut ks = vec![":".to_owned()];
    ks.extend(line.chars().map(|c| c.to_string()));
    ks.push("enter".to_owned());
    let refs: Vec<&str> = ks.iter().map(String::as_str).collect();
    keys(a, &refs);
    a.status.as_ref().map(|s| (s.text.clone(), s.error))
}

#[test]
fn unknown_set_option_names_the_option() {
    let mut a = app(vec![]);
    assert_eq!(command(&mut a, "set bogus"), Some(("unknown option: bogus".to_owned(), true)));
    assert_eq!(command(&mut a, "set nobogus"), Some(("unknown option: nobogus".to_owned(), true)));
    assert_eq!(command(&mut a, "set number=3"), Some(("unknown option: number=3".to_owned(), true)));
    assert_eq!(command(&mut a, "set bogus!"), Some(("unknown option: bogus!".to_owned(), true)));
    assert_eq!(command(&mut a, "set invbogus"), Some(("unknown option: invbogus".to_owned(), true)));
    let mut a = app(vec![]);
    assert!(a.list.show_status);
    assert_eq!(command(&mut a, "set invstatus"), None);
    assert!(!a.list.show_status);
}
