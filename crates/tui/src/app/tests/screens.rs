use super::*;

#[test]
fn every_screen_fits_the_terminal() {
    for (width, height) in [(60, 20), (80, 24), (120, 40)] {
        for global in [false, true] {
            for (name, setup) in SCREENS {
                let mut a = sized(base(global), width, height);
                setup(&mut a);
                let lines = a.render();
                let what = format!("{name} at {width}x{height} global={global}");
                assert!(lines.len() <= height, "{what}: {} lines", lines.len());
                assert!(text(&lines[..1]).contains(style::APP_TITLE), "{what}: {:?}", text(&lines[..1]));
                for line in &lines {
                    assert!(line.width() <= width, "{what}: {:?}", text(std::slice::from_ref(line)));
                }
                chrome::assert_borders_align(&lines, &what);
            }
        }
    }
}

#[test]
fn help_fits_scrolls_and_resets() {
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["ctrl+h"]);
    let lines = a.render();
    assert!(text(&lines[..1]).contains("Help"));
    assert!(text(&lines).contains("Navigation"));
    assert!(!text(&lines).contains("ctrl+r refresh"));
    keys(&mut a, &["k"]);
    assert_eq!(text(&a.render()), text(&lines), "k at the top stays");
    for _ in 0..100 {
        keys(&mut a, &["j"]);
    }
    let end = a.render();
    assert!(text(&end).contains("ctrl+r refresh") && text(&end).contains("General"));
    assert!(text(&end[..1]).contains("Help"));
    keys(&mut a, &["j"]);
    assert_eq!(text(&a.render()), text(&end), "j past the end clamps");
    keys(&mut a, &["q"]);
    assert!(!a.quitting);
    keys(&mut a, &["esc", "ctrl+h"]);
    assert_eq!(text(&a.render()), text(&lines), "reopening starts at the top");
}

#[test]
fn inline_error_pins_to_the_last_row_and_expires() {
    let mut a = sized(base(false), 80, 24);
    a.fail("boom".into());
    let lines = a.render();
    assert_eq!(lines.len(), 24);
    assert_eq!(text(&lines[23..]), "  Error: boom");
    assert_eq!(lines[23].style, style::danger());
    assert!(text(&lines).contains("q quit"), "the list stays");
    for _ in 1..ERROR_TTL {
        a.tick();
    }
    assert_eq!(text(&a.render()[23..]), "  Error: boom", "shown until the TTL runs out");
    a.tick();
    assert!(!text(&a.render()).contains("Error:"));
    a.fail("boom".into());
    assert_eq!(keys(&mut a, &["j"]), Effect::None);
    assert_eq!(a.list.cursor, 1, "the clearing key still acts");
    assert!(!text(&a.render()).contains("Error:"));
    for opener in ["n", "p"] {
        let mut a = sized(base(false), 80, 24);
        keys(&mut a, &[opener]);
        a.fail("boom".into());
        assert_eq!(text(&a.render()[23..]), "  Error: boom", "{opener}");
    }
}

#[test]
fn modal_shows_alone() {
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["ctrl+h"]);
    a.refresh_failed("failed to connect to daemon: down".into());
    let out = text(&a.render());
    assert!(out.contains("Error: failed to connect to daemon: down"));
    assert!(out.contains("Press any key to continue."));
    assert!(!out.contains("Navigation") && !out.contains("q quit"));
}

#[test]
fn which_key_replaces_the_footer() {
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["d"]);
    let lines = a.render();
    assert_eq!(text(&lines[lines.len() - 1..]), "  d → d delete");
    keys(&mut a, &["z"]);
    assert!(text(&a.render()).contains("q quit"));
    keys(&mut a, &["enter", "y"]);
    let lines = a.render();
    assert_eq!(text(&lines[lines.len() - 1..]), "  y → d copy desc · c copy context");
}

#[test]
fn header_names_scope_and_screen() {
    let mut a = sized(base(false), 80, 24);
    assert!(text(&a.render()[..1]).starts_with("  作戦  a-project ─"));
    keys(&mut a, &["enter"]);
    assert!(text(&a.render()[..1]).starts_with("  作戦  a-project › Task Info ─"));
    let mut g = sized(base(true), 80, 24);
    assert!(text(&g.render()[..1]).starts_with("  作戦  Global ─"));
}

#[test]
fn every_help_overlay_scrolls_without_moving_the_screen_under_it() {
    let viewer = |a: &mut App| drop(a.steps_loaded(1, "view", Ok(vec![step("only", "completed", "ctx")])));
    let logs = |a: &mut App| {
        keys(a, &["l"]);
        a.logs_loaded(1, 0, (0..100).map(|i| format!("line {i}")).collect(), 100);
        keys(a, &["esc"]);
    };
    let screens: [(&str, Setup); 4] = [
        ("task info", |a| drop(keys(a, &["enter"]))),
        ("logs", logs),
        ("viewer", viewer),
        ("form", |a| drop(keys(a, &["n"]))),
    ];
    for (name, open) in screens {
        let mut a = sized(base(false), 80, 10);
        open(&mut a);
        let under = text(&a.render());
        keys(&mut a, &["ctrl+h"]);
        let first = text(&a.render());
        assert!(first.lines().last().is_some_and(|l| l.contains("j/k scroll · 1-")), "{name}: {first}");
        keys(&mut a, &["j"]);
        let scrolled = text(&a.render());
        assert!(scrolled.lines().last().is_some_and(|l| l.contains("j/k scroll · 2-")), "{name}: {scrolled}");
        keys(&mut a, &["k"]);
        assert_eq!(text(&a.render()), first, "{name}: k scrolls back");
        keys(&mut a, &["j", "esc"]);
        assert_eq!(text(&a.render()), under, "{name}: the screen under the overlay did not move");
    }
}

#[test]
fn confirm_title_falls_back_to_input_and_the_shown_task() {
    let untitled = TaskInfo { title: String::new(), input: "do the thing".into(), ..task(1, "w") };
    let bare = TaskInfo { title: String::new(), ..task(2, "w") };
    let mut a = app(vec![bare, untitled]);
    keys(&mut a, &["j", "d", "d"]);
    assert!(text(&a.render()).contains("  Delete #1 \"do the thing\"?  y yes · n no"));
    keys(&mut a, &["n", "k", "d", "d"]);
    assert!(text(&a.render()).contains("  Delete #2?  y yes · n no"));
    keys(&mut a, &["n", "enter"]);
    a.tasks_loaded(Vec::new());
    keys(&mut a, &["ctrl+c"]);
    let out = text(&a.render());
    assert!(out.contains("  Stop #2?  y yes · n no"), "{out}");
    let mut a = app(vec![task(5, "w")]);
    keys(&mut a, &["enter"]);
    a.tasks_loaded(Vec::new());
    keys(&mut a, &["ctrl+c"]);
    assert!(text(&a.render()).contains("  Stop #5 \"t5\"?  y yes · n no"), "the shown task's title");
}

#[test]
fn status_slot_last_writer_wins_and_help_hides_it() {
    let mut a = sized(base(false), 80, 24);
    a.fail("bad".into());
    a.set_status("fine", 2);
    assert_eq!(text(&a.render()[23..]), "  fine");
    a.fail("bad".into());
    assert_eq!(text(&a.render()[23..]), "  Error: bad");
    a.confirm = Some(("delete".into(), 1));
    let lines = a.render();
    assert!(text(&lines[22..23]).starts_with("  Delete #1 "), "{}", text(&lines[22..]));
    assert_eq!(text(&lines[23..]), "  Error: bad");
    keys(&mut a, &["n", "enter"]);
    a.confirm = Some(("stop".into(), 1));
    a.fail("bad".into());
    let lines = a.render();
    assert!(text(&lines[21..22]).contains("ctrl+h help"), "task info keeps its footer: {}", text(&lines[20..]));
    let mut a = sized(base(false), 80, 24);
    a.list.show_help = true;
    a.fail("hidden".into());
    assert!(!text(&a.render()).contains("hidden"));
}

#[test]
fn a_failing_log_poll_keeps_the_shown_message() {
    let mut a = sized(base(false), 80, 24);
    a.fail("stop task 1: down".into());
    a.log_poll_failed("logs: down".into());
    assert_eq!(text(&a.render()[23..]), "  Error: stop task 1: down");
    a.status = None;
    a.log_poll_failed("logs: down".into());
    assert_eq!(text(&a.render()[23..]), "  Error: logs: down");
}

#[test]
fn worker_usage_shows_on_the_list_header_only() {
    let mut a = app(vec![task(1, "simple")]);
    assert!(!text(&a.render()[..1]).contains("workers"));
    a.list.workers = Some(proto::wire::WorkerUsage { in_use: 2, max_workers: 3 });
    let header = a.render();
    assert!(text(&header[..1]).ends_with("─ 2/3 workers"), "{:?}", text(&header[..1]));
    assert_eq!(header[0].width(), 120);
    keys(&mut a, &["ctrl+h"]);
    assert!(!text(&a.render()[..1]).contains("workers"), "help overlay");
    keys(&mut a, &["esc", "enter"]);
    assert!(matches!(a.screen, Screen::TaskInfo));
    assert!(!text(&a.render()[..1]).contains("workers"), "task info");
}

#[test]
fn worker_usage_sits_right_of_the_refresh_mark() {
    let mut a = app(vec![task(1, "simple")]);
    a.list.workers = Some(proto::wire::WorkerUsage { in_use: 2, max_workers: 3 });
    a.list.refreshing = true;
    a.list.loading = false;
    let lines = a.render();
    assert!(text(&lines[..1]).ends_with("─ ⟳ 2/3 workers"), "{:?}", text(&lines[..1]));
    assert_eq!(lines[0].width(), 120);
}
