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

/// The overlay's top body row and close line.
fn help_rows(a: &mut App) -> (String, String) {
    let lines = a.render();
    (text(&lines[2..3]), text(&lines[lines.len() - 1..]))
}

#[test]
fn help_search_scrolls_to_the_match() {
    let mut a = sized(base(false), 80, 24);
    let under = a.render();
    keys(&mut a, &["ctrl+h", "/", "u", "n", "f", "o", "l", "d", " ", "a", "l", "l"]);
    assert_eq!(help_rows(&mut a).1, "  /unfold all█");
    keys(&mut a, &["enter"]);
    assert_eq!(help_rows(&mut a), ("    zR unfold all".into(), "  /unfold all [1/1]  n next match · N prev match · esc clear".into()));
    keys(&mut a, &["j", "k"]);
    assert_eq!(help_rows(&mut a).1, "  /unfold all [1/1]  n next match · N prev match · esc clear", "scrolling keeps it");
    keys(&mut a, &["esc"]);
    assert!(a.list.show_help, "the first esc only clears the search");
    assert!(help_rows(&mut a).1.starts_with("  Press ctrl+h or esc to close"));
    keys(&mut a, &["esc"]);
    assert!(!a.list.show_help);
    assert_eq!(text(&a.render()), text(&under), "the list underneath is unchanged");
    keys(&mut a, &["ctrl+h"]);
    assert_eq!(help_rows(&mut a), ("  Navigation".into(), format!("  Press ctrl+h or esc to close · j/k scroll · 1-20/{}", help::body_len(help::LIST_GROUPS))));
}

#[test]
fn help_search_steps_and_wraps() {
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["ctrl+h", "?", "f", "o", "l", "d", "enter"]);
    assert_eq!(help_rows(&mut a).0, "    zx reset folds", "backward from the top wraps to the last match");
    assert!(help_rows(&mut a).1.starts_with("  ?fold [6/6]"));
    keys(&mut a, &["n"]);
    assert_eq!(help_rows(&mut a), ("    zR unfold all".into(), "  ?fold [5/6]  n next match · N prev match · esc clear".into()));
    keys(&mut a, &["N", "N"]);
    assert!(help_rows(&mut a).1.starts_with("  ?fold [1/6]"), "N wraps");
    assert_eq!(help_rows(&mut a).0, "    space fold/unfold");
    keys(&mut a, &["/", "f", "o", "l", "d", "enter"]);
    assert!(help_rows(&mut a).1.starts_with("  /fold [1/6]"), "a new search replaces it");
    keys(&mut a, &["N"]);
    assert!(help_rows(&mut a).1.starts_with("  /fold [6/6]"));
}

#[test]
fn help_search_prompt_keys() {
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["ctrl+h", "/", "f", "o", "l", "d", "enter", "/", "x", "esc"]);
    assert!(help_rows(&mut a).1.starts_with("  /fold [1/6]"), "esc in the prompt keeps the search");
    keys(&mut a, &["/", "x", "backspace"]);
    assert!(help_rows(&mut a).1.starts_with("  /fold [1/6]"), "backspace on the last character closes the prompt");
    keys(&mut a, &["/", "a", "b", " ", "c", "d", "ctrl+w", "ctrl+w"]);
    assert!(help_rows(&mut a).1.starts_with("  /fold [1/6]"), "an emptied prompt closes");
    keys(&mut a, &["/", "a", "b", "backspace"]);
    assert_eq!(help_rows(&mut a).1, "  /a█", "backspace deletes one character");
    keys(&mut a, &["esc", "/", "a", "b", " ", "c", "d", "ctrl+w"]);
    assert_eq!(help_rows(&mut a).1, "  /ab █", "ctrl+w deletes one word");
    keys(&mut a, &["esc"]);
    keys(&mut a, &["esc", "j", "j"]);
    let before = help_rows(&mut a).0;
    keys(&mut a, &["/", "z", "z", "z", "enter"]);
    assert_eq!(help_rows(&mut a).0, before, "no match leaves the view");
    assert!(help_rows(&mut a).1.starts_with("  Press ctrl+h"), "no search is active");
    keys(&mut a, &["/", "enter"]);
    assert_eq!(help_rows(&mut a).0, before, "an empty search leaves the view");
    assert!(help_rows(&mut a).1.starts_with("  Press ctrl+h"), "an empty search runs nothing");
    keys(&mut a, &["/", "f", "enter", "ctrl+h"]);
    assert!(!a.list.show_help, "ctrl+h closes with a search active");
    keys(&mut a, &["ctrl+h", "/", "x", "ctrl+h"]);
    assert!(!a.list.show_help, "ctrl+h closes with the prompt open");
    keys(&mut a, &["ctrl+h"]);
    assert!(help_rows(&mut a).1.starts_with("  Press ctrl+h"), "reopening starts without a search");
}

#[test]
fn help_search_keys_stay_in_the_overlay() {
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["ctrl+h", "/", "t", "enter", "n", "N", "?", "1", "enter", "esc", "esc"]);
    assert!(matches!(a.screen, Screen::List), "n and N open no composer");
    assert!(!a.list.has_active_search(), "the list search never started");
    assert!(!text(&a.render()).contains("/t") && !text(&a.render()).contains("?1"));
}

#[test]
fn help_search_on_task_info_and_logs() {
    for (open, close) in [(&["enter"][..], "q"), (&["l"][..], "q"), (&["l"][..], "esc")] {
        let mut a = sized(base(false), 80, 16);
        keys(&mut a, open);
        keys(&mut a, &["ctrl+h"]);
        assert!(!text(&a.render()).contains("ctrl+c stop"), "{open:?}: the match starts off screen");
        keys(&mut a, &["/", "s", "t", "o", "p", "enter"]);
        let lines = a.render();
        let at = lines.iter().position(|l| text(std::slice::from_ref(l)) == "    ctrl+c stop");
        let selected = |i: usize| lines[i].spans.iter().all(|s| s.style == s.style.patch(style::selected()));
        assert!(at.is_some_and(selected), "{open:?}: the match is on screen and selected");
        let close_line = help_rows(&mut a).1;
        assert!(close_line.starts_with("  /stop [1/1]"), "{open:?}: {close_line}");
        keys(&mut a, &[close]);
        assert_eq!(a.help().is_some(), close == "esc", "{open:?} {close}");
    }
}

#[test]
fn help_search_prompt_takes_scroll_and_close_keys() {
    for open in [&[][..], &["l"][..]] {
        let mut a = sized(base(false), 80, 16);
        keys(&mut a, open);
        keys(&mut a, &["ctrl+h"]);
        let top = help_rows(&mut a).0;
        keys(&mut a, &["/", "j", "k", "q", "n"]);
        assert!(a.help().is_some(), "{open:?}: q does not close");
        assert_eq!(help_rows(&mut a), (top, "  /jkqn█".into()), "{open:?}: j and k do not scroll");
    }
}

#[test]
fn help_search_starts_from_the_scroll_position() {
    let first = help::matches(help::LIST_GROUPS, "fold")[0];
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["ctrl+h"]);
    for _ in 0..=first {
        keys(&mut a, &["j"]);
    }
    keys(&mut a, &["/", "f", "o", "l", "d", "enter"]);
    assert!(help_rows(&mut a).1.starts_with("  /fold [2/6]"), "forward skips the match above the top");
    keys(&mut a, &["esc", "k", "?", "f", "o", "l", "d", "enter"]);
    assert!(help_rows(&mut a).1.starts_with("  ?fold [1/6]"), "backward takes the last match at or before the top");
}

#[test]
fn help_n_without_a_search_is_swallowed() {
    let mut a = sized(base(false), 80, 24);
    keys(&mut a, &["ctrl+h"]);
    let shown = text(&a.render());
    keys(&mut a, &["n", "N"]);
    assert!(matches!(a.screen, Screen::List), "n opens no composer");
    assert!(a.list.show_help);
    assert_eq!(text(&a.render()), shown);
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
fn pending_chord_keeps_the_footer() {
    let mut a = sized(base(false), 80, 24);
    let list = text(&a.render());
    keys(&mut a, &["d"]);
    assert_eq!(text(&a.render()), list);
    keys(&mut a, &["esc", "enter"]);
    let info = text(&a.render());
    keys(&mut a, &["y"]);
    assert_eq!(text(&a.render()), info);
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
