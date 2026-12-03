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
