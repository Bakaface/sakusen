use super::*;

#[test]
fn fully_pinned_new_task_asks_first() {
    let mut a = pinned_app();
    assert_eq!(keys(&mut a, &["n"]), Effect::None);
    assert!(matches!(a.screen, Screen::List));
    assert_eq!(a.pinned_confirm.as_ref().map(|(w, _)| w.as_str()), Some("pinned"));
    a.width = 80;
    a.height = 24;
    let last = a.render().pop().map(|l| l.spans.iter().map(|s| s.content.to_string()).collect::<String>());
    assert_eq!(
        last.as_deref(),
        Some("  Create task from \"pinned\" (all fields pinned)?  y yes · n no · e edit")
    );

    let Effect::CreateTask { req, blocks } = keys(&mut a, &["y"]) else { panic!("y must create the task") };
    assert_eq!((req.workflow.as_str(), req.input.as_str(), blocks), ("pinned", "pinned text", None));
    assert!(a.pinned_confirm.is_none());

    for cancel in ["n", "esc"] {
        keys(&mut a, &["n"]);
        assert_eq!(keys(&mut a, &[cancel]), Effect::None);
        assert!(a.pinned_confirm.is_none() && matches!(a.screen, Screen::List), "{cancel}");
    }
}

#[test]
fn fully_pinned_prompt_edit_opens_the_form() {
    let mut a = pinned_app();
    let selected = a.list.selected().map(|t| t.id);
    assert_eq!(keys(&mut a, &["N", "e"]), Effect::None);
    assert!(a.pinned_confirm.is_none());
    assert!(matches!(a.screen, Screen::Form));
    assert_eq!(a.form.workflow(), "pinned");
    assert!(matches!(&a.form.mode, Mode::Blocking { id, .. } if Some(*id) == selected));
    assert_eq!(a.form.input.value(), "pinned text");
    let mut a = sized(a, 120, 40);
    let out = text(&a.render());
    assert!(out.contains("input · pinned by workflow") && out.contains("worktree off · pinned"), "{out}");
}

#[test]
fn composer_load_errors_show_in_the_popover() {
    let mut a = sized(base(false), 80, 24);
    composer(&mut a, &["n", "tab", "l", "l", "l", "l", "enter"]);
    a.tracks_loaded(Err("down".into()));
    let out = text(&a.render());
    assert!(out.contains("╭─ track ") && out.contains("failed to list tracks: down"), "{out}");

    keys(&mut a, &["esc", "esc", "esc"]);
    composer(&mut a, &["n", "tab", "l", "l", "enter"]);
    a.composer_branches_loaded(Err("git broke".into()));
    let out = text(&a.render());
    assert!(out.contains("╭─ target ") && out.contains("failed to list branches: git broke"), "{out}");
    keys(&mut a, &["d", "e", "v", "enter"]);
    let out = text(&a.render());
    assert!(out.contains("target ▸ dev"), "a typed target still works after a failed load: {out}");
}

#[test]
fn wide_single_line_value_fits_with_the_cursor_shown() {
    for (width, height) in [(80, 24), (120, 40)] {
        let mut a = sized(base(false), width, height);
        composer(&mut a, &["n", "alt+a", "tab", "tab"]);
        let typed: Vec<String> = "日本語のタイトル🚀とても長い名前です、まだ続きます日本語のタイトル🚀とても長い名前です、まだまだ".chars().map(String::from).collect();
        for (i, k) in typed.iter().enumerate() {
            keys(&mut a, &[k.as_str()]);
            if i % 7 == 0 {
                keys(&mut a, &["left", "right"]);
            }
            let lines = a.render();
            let row = lines.iter().find(|l| text(std::slice::from_ref(*l)).contains("title")).unwrap();
            assert!(row.width() <= width, "{width}: {:?}", text(std::slice::from_ref(row)));
            assert!(!text(std::slice::from_ref(row)).ends_with('…'), "the field fits without a cut");
            let cursor = row.spans.iter().any(|s| s.style.add_modifier.contains(ratatui::style::Modifier::REVERSED));
            assert!(cursor, "{width}: cursor hidden after {i} keys");
        }
        keys(&mut a, &["home"]);
        let lines = a.render();
        let row = lines.iter().find(|l| text(std::slice::from_ref(*l)).contains("title")).unwrap();
        let cell = row.spans.iter().find(|s| s.style.add_modifier.contains(ratatui::style::Modifier::REVERSED)).unwrap();
        assert_eq!(cell.content, "日");
    }
}

#[test]
fn create_failure_keeps_the_composer() {
    let mut a = sized(base(false), 80, 24);
    composer(&mut a, &["n"]);
    a.form.set_input("keep me");
    assert!(matches!(keys(&mut a, &["enter"]), Effect::CreateTask { .. }));
    assert!(matches!(a.screen, Screen::Form), "the composer stays until the create succeeds");
    a.create_failed("failed to create task: boom".into());
    let out = text(&a.render());
    assert!(matches!(a.screen, Screen::Form));
    assert!(out.contains("✗ failed to create task: boom") && out.contains("❯ keep me"), "{out}");
    a.task_created(long_task(9, "pending", "w"));
    assert!(matches!(a.screen, Screen::List));
}

#[test]
fn command_menu_offers_only_what_the_mode_shows() {
    let mut a = sized(base(false), 80, 24);
    configure(&mut a);
    a.open_composer(Mode::Continue { id: 3, title: "done".into() }, Some("w"));
    keys(&mut a, &["/"]);
    let out = text(&a.render());
    assert!(out.contains("/workflow") && !out.contains("/title") && !out.contains("/branch"), "{out}");
    keys(&mut a, &["b"]);
    let out = text(&a.render());
    assert!(!out.contains("╭─ commands ") && !out.contains("── advanced"), "{out}");
    assert!(out.contains("❯ /b"), "the typed text stays: {out}");
    let Effect::ContinueTask { prompt, .. } = keys(&mut a, &["enter"]) else { panic!("enter continues the task") };
    assert_eq!(prompt, "/b");

    a.open_composer(Mode::New, Some("free"));
    keys(&mut a, &["tab", "l", "enter", "o", "f", "f", "enter", "esc", "/"]);
    let out = text(&a.render());
    assert!(out.contains("/worktree") && !out.contains("/target"), "no target chip with worktree off: {out}");
}

#[test]
fn pinned_input_opens_no_editor() {
    let mut a = pinned_app();
    keys(&mut a, &["n", "e"]);
    assert_eq!(keys(&mut a, &["ctrl+g"]), Effect::None);
    a.open_composer(Mode::New, Some("free"));
    assert!(matches!(keys(&mut a, &["ctrl+g"]), Effect::EditPrompt(_)));
}

/// `base` at `width`×`height` with `anim`, the composer submitted on
/// workflow `w` and the create reply received.
fn submitted(anim: Anim, width: usize, height: usize) -> App {
    let mut a = sized(base(false), width, height);
    a.anim = anim;
    configure(&mut a);
    a.open_composer(Mode::New, Some("w"));
    a.form.set_input("fly");
    assert!(matches!(keys(&mut a, &["enter"]), Effect::CreateTask { .. }));
    assert!(matches!(a.screen, Screen::Form));
    a.task_created(long_task(9, "pending", "w"));
    a
}

fn planes(out: &str) -> usize {
    out.matches('✈').count()
}

#[test]
fn composer_create_launches_a_plane_per_step() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    assert!(matches!(a.screen, Screen::List));
    assert!(a.sortie.is_some() && a.animating());
    let out = text(&a.render());
    assert_eq!(planes(&out), 4, "{out}");
    assert!(!out.contains("long title"), "{out}");
}

#[test]
fn sortie_ends_after_its_frames() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    for _ in 0..crate::sortie::FRAMES {
        assert!(a.sortie.is_some());
        a.advance_frame();
    }
    assert!(a.sortie.is_none());
    let out = text(&a.render());
    assert!(out.contains("9-long title") && planes(&out) == 0, "{out}");
}

#[test]
fn any_key_only_skips_the_sortie() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    let top = a.list.selected().map(|t| t.id);
    assert_eq!(keys(&mut a, &["j"]), Effect::None);
    assert!(a.sortie.is_none());
    assert_eq!(a.list.selected().map(|t| t.id), top, "the skip key moved the cursor");

    let mut a = submitted(Anim::new(true, true), 80, 24);
    assert_eq!(keys(&mut a, &[":"]), Effect::None);
    assert!(a.sortie.is_none() && a.command.is_none(), "the skip key opened the command line");
}

#[test]
fn animation_off_shows_the_list_right_away() {
    for anim in [Anim::default(), Anim::new(false, true), Anim::new(true, false)] {
        let mut a = submitted(anim, 80, 24);
        assert!(a.sortie.is_none(), "{anim:?}");
        let mut b = sized(base(false), 80, 24);
        b.anim = anim;
        configure(&mut b);
        b.task_created(long_task(9, "pending", "w"));
        assert_eq!(text(&a.render()), text(&b.render()), "{anim:?}");
    }
}

#[test]
fn only_a_composer_create_launches_the_sortie() {
    let mut a = sized(base(false), 80, 24);
    a.anim = Anim::new(true, true);
    configure(&mut a);
    a.task_created(long_task(9, "pending", "w"));
    assert!(a.sortie.is_none(), "a create from the list launched the sortie");

    composer(&mut a, &["n"]);
    a.form.set_input("fail");
    keys(&mut a, &["enter"]);
    a.create_failed("failed to create task: boom".into());
    assert!(a.sortie.is_none() && matches!(a.screen, Screen::Form));
}

#[test]
fn no_sortie_without_room() {
    for (w, h) in [(8, 24), (80, 3), (80, 0)] {
        assert!(submitted(Anim::new(true, true), w, h).sortie.is_none(), "{w}x{h}");
    }
}

#[test]
fn the_sortie_alone_runs_frames() {
    let mut a = sized(base(false), 80, 24);
    a.anim = Anim::new(true, true);
    a.connected(vec![long_task(2, "completed", "w")]);
    configure(&mut a);
    a.open_composer(Mode::New, Some("w"));
    a.form.set_input("fly");
    keys(&mut a, &["enter"]);
    assert!(!a.animating());
    a.task_created(long_task(9, "pending", "w"));
    assert!(a.animating());
    let frame = a.anim.frame();
    a.advance_frame();
    assert_eq!(a.anim.frame(), frame.map(|f| f + 1), "advance_frame must step the spinner too");
}

#[test]
fn the_first_plane_leaves_from_the_input_glyph() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    let lines = a.render();
    assert_eq!(lines.len(), 24);
    let row: String = lines[3].spans.iter().map(|s| s.content.as_ref()).collect();
    let before = row.split('✈').next().filter(|_| row.contains('✈')).unwrap_or_else(|| panic!("{row:?}"));
    assert_eq!(crate::chrome::str_width(before), 3, "{row:?}");
}

#[test]
fn a_modal_takes_the_key_and_the_sortie_flies_on() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    a.modal = Some("boom".into());
    let out = text(&a.render());
    assert!(out.contains("Error: boom") && planes(&out) == 0, "{out}");
    assert!(a.animating());
    keys(&mut a, &["x"]);
    assert!(a.modal.is_none() && a.sortie.is_some() && a.animating());
}

#[test]
fn the_status_line_stays_pinned_through_the_sortie() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    a.set_status("hi", 5);
    let lines = a.render();
    assert_eq!(lines.len(), 24);
    assert!(text(&lines[23..]).contains("hi"));
    assert!(planes(&text(&lines)) > 0);
    keys(&mut a, &["j"]);
    assert!(a.sortie.is_none() && a.status.is_some(), "the skip key cleared the status");
}

#[test]
fn a_sortie_with_no_room_left_ends_and_shows_the_screen() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    a.height = 3;
    let out = text(&a.render());
    assert!(a.sortie.is_none() && out.contains("Title"), "{out}");

    let mut a = submitted(Anim::new(true, true), 80, 4);
    assert!(a.sortie.is_some());
    a.set_status("hi", 5);
    a.render();
    assert!(a.sortie.is_none(), "a status line left no row for a plane");
}

#[test]
fn turning_animation_off_ends_the_sortie() {
    let mut a = submitted(Anim::new(true, true), 80, 24);
    assert!(a.set_option("noanimation"));
    assert!(a.sortie.is_none());
    assert_eq!(keys(&mut a, &[":"]), Effect::None);
    assert!(a.command.is_some(), "a stale sortie swallowed the key");
}

#[test]
fn advanced_section_text_is_readable_and_its_rule_faint() {
    let mut a = sized(base(false), 80, 24);
    // `e`, `x`: the existing-branch worktree, whose checkout field has a picker.
    composer(&mut a, &["n", "tab", "l", "enter", "e", "x", "enter", "alt+a"]);
    let lines = a.render();
    let rule = lines.iter().find(|l| text(std::slice::from_ref(*l)).contains("── advanced ──")).unwrap();
    assert_eq!(rule.width(), 79);
    for span in &rule.spans {
        let want = if span.content == "advanced" { style::subtle() } else { style::faint() };
        assert_eq!(span.style, want, "{:?}", span.content);
    }
    assert_eq!(style_of(&lines, "advanced"), style::subtle());
    assert_eq!(style_of(&lines, "  enter to pick"), style::subtle());
}
