use super::*;
use crate::app::visual::BulkAction;
use proto::wire::Request;
use ratatui::style::Style;

fn selected_ids(a: &App) -> Vec<i64> {
    a.list.visual_tasks().iter().map(|t| t.id).collect()
}

fn status(a: &App) -> Option<(&str, bool)> {
    a.status.as_ref().map(|s| (s.text.as_str(), s.error))
}

fn with_status(id: i64, status: &str) -> TaskInfo {
    TaskInfo { status: status.into(), ..task(id, "w") }
}

/// Five rows of one status group, so display order is ID descending.
fn five() -> App {
    app((1..=5).map(|i| task(i, "w")).collect())
}

/// A mix of statuses, every row selected; only 3 landed commits.
fn mixed() -> App {
    let mut a = app(vec![
        with_status(5, "pending"),
        with_status(4, "merge-failed"),
        TaskInfo { commits: vec!["abc".into()], ..with_status(3, "completed") },
        with_status(2, "failed"),
        with_status(1, "tmux"),
    ]);
    keys(&mut a, &["g", "g", "V", "G"]);
    a
}

#[test]
fn v_enters_and_leaves_visual_mode() {
    let mut a = five();
    assert!(footer(&mut a).contains("n new task"));
    keys(&mut a, &["V"]);
    assert!(footer(&mut a).starts_with("  -- VISUAL -- 1 selected  "), "{}", footer(&mut a));
    keys(&mut a, &["V"]);
    assert!(a.list.visual.is_none());
    assert!(footer(&mut a).contains("n new task"));
    keys(&mut a, &["V", "j", "esc"]);
    assert!(a.list.visual.is_none());
    assert!(footer(&mut a).contains("n new task"));
    assert_eq!(a.list.cursor, 1, "leaving keeps the cursor");

    let mut empty = app(vec![]);
    keys(&mut empty, &["V"]);
    assert!(empty.list.visual.is_none());
}

#[test]
fn v_clears_an_active_search() {
    let mut a = app(vec![titled(2, "alpha"), titled(1, "beta")]);
    keys(&mut a, &["/", "a", "l", "enter"]);
    assert!(a.list.has_active_search());
    keys(&mut a, &["V"]);
    assert!(!a.list.has_active_search());
    assert_eq!(selected_ids(&a), vec![2]);
}

#[test]
fn range_grows_and_shrinks_across_the_anchor() {
    let mut a = five();
    keys(&mut a, &["j", "j", "V"]);
    assert_eq!(selected_ids(&a), vec![3]);
    keys(&mut a, &["j", "j"]);
    assert_eq!(selected_ids(&a), vec![3, 2, 1]);
    assert!(footer(&mut a).contains("-- VISUAL -- 3 selected"));
    keys(&mut a, &["k", "k", "k", "k"]);
    assert_eq!(selected_ids(&a), vec![5, 4, 3], "crossing above the anchor");
    keys(&mut a, &["G"]);
    assert_eq!(selected_ids(&a), vec![3, 2, 1]);
    keys(&mut a, &["g", "g"]);
    assert_eq!(selected_ids(&a), vec![5, 4, 3]);
    keys(&mut a, &["ctrl+d"]);
    assert_eq!(selected_ids(&a), vec![3, 2, 1]);
    keys(&mut a, &["ctrl+u"]);
    assert_eq!(selected_ids(&a), vec![5, 4, 3]);
    keys(&mut a, &["pgdown"]);
    assert_eq!(selected_ids(&a), vec![3, 2, 1]);
    keys(&mut a, &["pgup"]);
    assert_eq!(selected_ids(&a), vec![5, 4, 3]);
    assert!(footer(&mut a).contains("-- VISUAL -- 3 selected"));
}

#[test]
fn a_folded_parent_selects_its_hidden_subtree() {
    let mut a = family();
    keys(&mut a, &[" "]);
    assert_eq!(a.list.tasks.len(), 1);
    keys(&mut a, &["V"]);
    let mut ids = selected_ids(&a);
    assert_eq!(ids.first(), Some(&1), "the folded row comes first");
    assert_eq!(ids.len(), 4, "{ids:?}");
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids, vec![1, 2, 3, 4], "no duplicates");
    assert!(footer(&mut a).contains("-- VISUAL -- 4 selected"));

    let mut open = family();
    keys(&mut open, &["V", "j"]);
    assert_eq!(selected_ids(&open).len(), 2, "unfolded rows select themselves only");
}

/// A folded row in the middle of the range: its hidden subtree follows it,
/// before the next row.
#[test]
fn a_folded_row_mid_range_keeps_display_order() {
    let mut a = family();
    a.connected(vec![
        task(1, "w"),
        TaskInfo { follow_up_of: Some(1), ..task(3, "w") },
        TaskInfo { follow_up_of: Some(3), ..task(4, "w") },
        task(5, "w"),
        task(0, "w"),
    ]);
    let rows: Vec<i64> = a.list.tasks.iter().map(|t| t.id).collect();
    let parent = rows.iter().position(|&id| id == 1).expect("row 1");
    a.list.set_cursor(parent);
    keys(&mut a, &[" "]);
    let rows: Vec<i64> = a.list.tasks.iter().map(|t| t.id).collect();
    assert_eq!(rows, vec![5, 1, 0], "folded");
    keys(&mut a, &["g", "g", "V", "G"]);
    let ids = selected_ids(&a);
    assert_eq!(ids[..2], [5, 1], "{ids:?}");
    let mut hidden = ids[2..4].to_vec();
    hidden.sort_unstable();
    assert_eq!(hidden, [3, 4], "{ids:?}");
    assert_eq!(ids[4..], [0], "{ids:?}");
    assert!(footer(&mut a).contains("-- VISUAL -- 5 selected"));
}

#[test]
fn a_fold_never_selects_tasks_hidden_by_nofinished() {
    let mut a = family();
    let mut tasks: Vec<TaskInfo> = a.list.all_tasks.clone();
    for t in &mut tasks {
        if t.id == 3 {
            t.status = "completed".into();
        }
    }
    a.connected(tasks);
    assert!(a.set_option("nofinished"));
    let parent = a.list.tasks.iter().position(|t| t.id == 1).expect("row 1");
    a.list.set_cursor(parent);
    keys(&mut a, &[" ", "V"]);
    assert!(!a.list.tasks.iter().any(|t| t.id == 2), "row 1 is folded");
    assert!(selected_ids(&a).contains(&2), "the fold's hidden child is selected");
    let ids = selected_ids(&a);
    assert!(!ids.contains(&3), "{ids:?}");
    let Effect::Bulk { ids, .. } = keys(&mut a, &["d", "y"]) else { panic!("no batch") };
    assert!(!ids.contains(&3), "{ids:?}");
}

#[test]
fn other_keys_are_ignored() {
    let mut a = family();
    keys(&mut a, &["V", "j"]);
    let before = selected_ids(&a);
    for k in ["enter", "l", "n", "N", "c", "t", "b", "P", "D", "A", " ", ":", "/", "?", "q", "ctrl+c", "ctrl+h", "ctrl+r", "z"] {
        assert_eq!(a.handle_key(k), Effect::None, "{k}");
    }
    assert_eq!(keys(&mut a, &["e", "t"]), Effect::None);
    assert_eq!(keys(&mut a, &["o", "w"]), Effect::None);
    assert!(matches!(a.screen, Screen::List));
    assert!(!a.quitting && !a.list.show_help && a.command.is_none() && a.search.is_none());
    assert_eq!(a.list.tasks.len(), 4, "no fold change");
    assert_eq!(selected_ids(&a), before);
}

#[test]
fn each_action_confirms_once_for_its_eligible_tasks() {
    let cases: [(&str, &str, Vec<i64>); 5] = [
        ("s", "Stop 1 task?", vec![1]),
        ("r", "Retry 4 tasks?", vec![4, 3, 2, 1]),
        ("M", "Retry merge 1 task?", vec![4]),
        ("R", "Revert 1 task?", vec![3]),
        ("d", "Delete 5 tasks?", vec![5, 4, 3, 2, 1]),
    ];
    for (key, prompt, eligible) in cases {
        let mut a = mixed();
        let order = selected_ids(&a);
        keys(&mut a, &[key]);
        let lines = a.render();
        let shown = text(&lines);
        assert!(shown.contains(&format!("  {prompt}  y yes · n no")), "{key}: {shown}");
        assert_eq!(verb_style(&lines, prompt), verb_for(key), "{key}");
        let got = keys(&mut a, &["y"]);
        let Effect::Bulk { ids, skipped, .. } = got else { panic!("{key}: {got:?}") };
        let want: Vec<i64> = order.iter().copied().filter(|id| eligible.contains(id)).collect();
        assert_eq!(ids, want, "{key}");
        assert_eq!(skipped, 5 - eligible.len(), "{key}");
        assert!(a.list.visual.is_none(), "{key}: running the batch leaves visual mode");
        assert!(!text(&a.render()).contains("y yes"), "{key}");
    }
}

/// The style of the prompt's verb span, the one `prompt` starts with.
fn verb_style(lines: &[Line], prompt: &str) -> Style {
    lines
        .iter()
        .filter(|l| text(std::slice::from_ref(*l)).contains(prompt))
        .flat_map(|l| l.spans.iter())
        .find(|s| !s.content.trim().is_empty() && prompt.starts_with(s.content.as_ref()))
        .map(|s| s.style)
        .unwrap_or_default()
}

fn verb_for(key: &str) -> Style {
    if matches!(key, "d" | "s" | "R") { style::danger() } else { style::strong() }
}

#[test]
fn stop_and_revert_skip_tasks_the_daemon_would_refuse() {
    let mut a = app(vec![
        with_status(5, "running"),
        with_status(4, "pending"),
        with_status(3, "awaiting-approval"),
        TaskInfo { commits: vec!["abc".into()], ..with_status(2, "failed") },
        with_status(1, "completed"),
    ]);
    keys(&mut a, &["g", "g", "V", "G"]);
    assert_eq!(keys(&mut a, &["s", "y"]), Effect::Bulk { action: BulkAction::Stop, ids: vec![5, 3], skipped: 3 });
    keys(&mut a, &["g", "g", "V", "G"]);
    assert_eq!(keys(&mut a, &["R", "y"]), Effect::Bulk { action: BulkAction::Revert, ids: vec![2], skipped: 4 });
}

#[test]
fn bulk_effect_names_its_action() {
    let mut a = mixed();
    let got = keys(&mut a, &["d", "d", "y"]);
    assert!(matches!(got, Effect::Bulk { action: BulkAction::Delete, skipped: 0, .. }), "{got:?}");
    let mut a = mixed();
    let got = keys(&mut a, &["M", "y"]);
    assert_eq!(got, Effect::Bulk { action: BulkAction::RetryMerge, ids: vec![4], skipped: 4 });
}

#[test]
fn nothing_eligible_shows_a_status_and_stays_in_visual_mode() {
    let mut a = five();
    keys(&mut a, &["V", "j", "M"]);
    assert_eq!(status(&a), Some(("nothing to retry merge", false)));
    keys(&mut a, &["s"]);
    assert_eq!(status(&a), Some(("nothing to stop", false)));
    assert!(!text(&a.render()).contains("y yes"));
    assert_eq!(selected_ids(&a), vec![5, 4]);
    keys(&mut a, &["R"]);
    assert_eq!(status(&a), Some(("nothing to revert", false)));
    keys(&mut a, &["r"]);
    assert_eq!(status(&a), Some(("nothing to retry", false)));
}

#[test]
fn disconnected_asks_nothing() {
    let mut a = mixed();
    a.connected = false;
    assert_eq!(keys(&mut a, &["s", "y"]), Effect::None);
    assert!(a.list.visual.is_some());
}

#[test]
fn esc_or_n_cancels_the_confirm_and_keeps_the_selection() {
    for cancel in ["esc", "n"] {
        let mut a = five();
        keys(&mut a, &["V", "j", "d"]);
        assert!(text(&a.render()).contains("Delete 2 tasks?"));
        for k in ["j", "G", "x", "V", "d"] {
            assert_eq!(a.handle_key(k), Effect::None, "{k} is swallowed");
        }
        assert_eq!(keys(&mut a, &[cancel]), Effect::None);
        assert!(!text(&a.render()).contains("y yes"), "{cancel}");
        assert_eq!(selected_ids(&a), vec![5, 4], "{cancel}");
        assert_eq!(keys(&mut a, &["y"]), Effect::None, "{cancel}: no batch left to run");
        assert!(a.list.visual.is_some());
    }
}

#[test]
fn priority_applies_to_every_selected_task() {
    let mut a = five();
    keys(&mut a, &["V", "j", "j", "p", "j", "j", "enter"]);
    let lines = a.render();
    assert!(text(&lines).contains("  Set priority high on 3 tasks?  y yes · n no"));
    assert_eq!(verb_style(&lines, "Set priority high on 3 tasks?"), style::strong());
    let got = keys(&mut a, &["y"]);
    assert_eq!(got, Effect::Bulk { action: BulkAction::Priority("high".into()), ids: vec![5, 4, 3], skipped: 0 });

    let mut quick = five();
    keys(&mut quick, &["V", "j", "p", "4"]);
    assert!(text(&quick.render()).contains("Set priority urgent on 2 tasks?"));

    let mut cancel = five();
    keys(&mut cancel, &["V", "j", "p", "esc"]);
    assert!(cancel.selector.is_none());
    assert_eq!(selected_ids(&cancel), vec![5, 4], "esc in the picker keeps visual mode");

    let mut single = five();
    let got = keys(&mut single, &["p", "j", "j", "enter"]);
    assert_eq!(got, Effect::SetPriority { task_id: 5, priority: "high".into() });
}

#[test]
fn a_refresh_without_the_anchor_ends_visual_mode() {
    let mut a = five();
    keys(&mut a, &["j", "V", "j"]);
    a.connected((1..=5).map(|i| task(i, "w")).collect());
    assert_eq!(selected_ids(&a), vec![4, 3], "a refresh keeping the anchor keeps the selection");
    a.connected(vec![task(5, "w"), task(3, "w")]);
    assert!(a.list.visual.is_none());
    assert!(footer(&mut a).contains("n new task"));
}

#[test]
fn summary_per_action() {
    let ok = |id: i64| (id, Ok(None));
    let cases = [
        (BulkAction::Stop, 0, "Stopped 3"),
        (BulkAction::Stop, 2, "Stopped 3, skipped 2"),
        (BulkAction::Retry, 0, "Retried 3"),
        (BulkAction::RetryMerge, 1, "Retried merge of 3, skipped 1"),
        (BulkAction::Revert, 0, "Reverted 3"),
        (BulkAction::Priority("urgent".into()), 0, "Set priority urgent on 3"),
        (BulkAction::Delete, 0, "Deleted 3"),
    ];
    for (action, skipped, want) in cases {
        let mut a = five();
        a.bulk_done(&action, skipped, vec![ok(5), ok(4), ok(3)]);
        assert_eq!(status(&a), Some((want, false)));
    }
}

#[test]
fn summary_lists_failures_as_an_error() {
    let mut a = five();
    let results = vec![(13, Ok(None)), (12, Err("boom".to_owned())), (11, Err("gone".to_owned()))];
    a.bulk_done(&BulkAction::Revert, 1, results);
    assert_eq!(status(&a), Some(("Reverted 1, skipped 1, 2 failed: #12: boom; #11: gone", true)));
    assert!(text(&a.render()).contains("Error: Reverted 1, skipped 1, 2 failed: #12: boom; #11: gone"));
}

#[test]
fn bulk_delete_drops_only_the_deleted_tasks() {
    let mut a = five();
    a.bulk_done(&BulkAction::Delete, 0, vec![(5, Ok(None)), (4, Err("busy".to_owned())), (3, Ok(None))]);
    let ids: Vec<i64> = a.list.tasks.iter().map(|t| t.id).collect();
    assert_eq!(ids, vec![4, 2, 1]);
    assert_eq!(status(&a), Some(("Deleted 2, 1 failed: #4: busy", true)));
}

#[test]
fn bulk_updates_apply_to_the_rows() {
    let mut a = five();
    let stopped = |id| with_status(id, "failed");
    a.bulk_done(&BulkAction::Stop, 0, vec![(5, Ok(Some(stopped(5)))), (4, Ok(Some(stopped(4))))]);
    let failed: Vec<i64> = a.list.all_tasks.iter().filter(|t| t.status == "failed").map(|t| t.id).collect();
    assert_eq!(failed, vec![5, 4]);
}

#[test]
fn requests_match_the_single_task_actions() {
    let cases = [
        (BulkAction::Delete, Request::DeleteTask { task_id: 7 }),
        (BulkAction::Stop, Request::StopTask { task_id: 7 }),
        (BulkAction::Retry, Request::RetryTask { task_id: 7, step_name: String::new(), resume: false }),
        (BulkAction::RetryMerge, Request::RetryMerge { task_id: 7 }),
        (BulkAction::Revert, Request::RevertTask { task_id: 7 }),
        (BulkAction::Priority("low".into()), Request::UpdatePriority { task_id: 7, priority: "low".into() }),
    ];
    for (action, want) in cases {
        assert_eq!(action.request(7), want, "{action:?}");
    }
}

#[test]
fn visual_rows_fit_every_width_and_carry_their_style() {
    let tasks = vec![
        titled(4, "日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます、終わりはまだ見えません"),
        titled(3, "🚀 deploy 🚀 the rocket 🚀 and some more words to make it long enough"),
        titled(2, "plain"),
        titled(1, "short"),
    ];
    // The list's rows have a minimum width; below it only the new footer
    // and prompt lines must fit.
    let mut narrow = sized(app(tasks.clone()), 26, 12);
    keys(&mut narrow, &["V", "j"]);
    assert!(narrow.render().last().is_some_and(|l| l.width() <= 26));
    assert!(footer(&mut narrow).starts_with("  -- VISUAL -- 2 selected"));
    keys(&mut narrow, &["d"]);
    let lines = narrow.render();
    let prompt = lines.iter().find(|l| l.spans.iter().any(|s| s.content.contains("Delete"))).expect("prompt");
    assert!(prompt.width() <= 26, "{prompt:?}");
    for (width, height) in [(80, 24), (120, 40)] {
        let mut a = sized(app(tasks.clone()), width, height);
        keys(&mut a, &["V", "j", "j"]);
        for line in a.render() {
            assert!(line.width() <= width, "{width}: {line:?}");
        }
        let lines = a.render();
        let row = |id: &str| {
            lines
                .iter()
                .find(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().starts_with(&format!("  {id} ")))
                .unwrap_or_else(|| panic!("{width}: no row {id}"))
                .clone()
        };
        for (id, st) in [("4", style::visual()), ("3", style::visual()), ("2", style::selected())] {
            let r = row(id);
            assert_eq!(r.style, st, "{width}: row {id}");
            assert_eq!(r.width(), width, "{width}: row {id} fills the width");
        }
        assert_ne!(row("1").style, style::visual(), "{width}: unselected row");
        assert_ne!(style::visual(), style::selected());
        keys(&mut a, &["d"]);
        let lines = a.render();
        assert!(text(&lines).contains("Delete 3 tasks?"), "{width}");
        for line in &lines {
            assert!(line.width() <= width, "{width}: {line:?}");
        }
    }
}

#[test]
fn help_lists_visual_mode() {
    let (_, keys) = help::LIST_GROUPS.iter().find(|(name, _)| *name == "Visual mode").expect("Visual mode group");
    assert!(keys.contains(&("V", "visual mode")));
}
