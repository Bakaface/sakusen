use super::*;

fn ids(l: &ListView) -> Vec<i64> {
    l.tasks.iter().map(|t| t.id).collect()
}

/// Root 1 with fanout 2 (follow-up 3 under it) and fanout 4, all done,
/// and a live root 5 with a running follow-up 6.
fn finished_family() -> Vec<TaskInfo> {
    vec![
        task(1, "completed"),
        child(2, "completed", Some(1), None),
        child(3, "failed", None, Some(2)),
        child(4, "merge-failed", Some(1), None),
        task(5, "pending"),
        child(6, "running", None, Some(5)),
    ]
}

#[test]
fn finished_subtrees_start_folded() {
    let l = view(finished_family());
    assert_eq!(ids(&l), vec![5, 6, 1]);

    let mut live = finished_family();
    live[2].status = "pending".into();
    assert_eq!(ids(&view(live)), vec![5, 6, 1, 2, 3, 4], "one live grandchild keeps it open");

    let review = vec![
        task(1, "awaiting-approval"),
        child(2, "completed", Some(1), None),
        child(3, "completed", Some(1), None),
    ];
    assert_eq!(ids(&view(review)), vec![1], "the parent's own status does not matter");

    let mut hidden = view(finished_family());
    hidden.show_finished = false;
    hidden.apply_filter();
    assert_eq!(ids(&hidden), vec![5, 6]);
}

#[test]
fn fold_choices_survive_refreshes() {
    let mut l = view(finished_family());
    l.set_cursor(2);
    l.toggle_fold();
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 4], "2's finished subtree stays folded by default");
    assert_eq!(l.selected().map(|t| t.id), Some(1));
    l.set_tasks(finished_family());
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 4]);
    let mut more = finished_family();
    more.push(task(7, "completed"));
    more.push(child(8, "completed", None, Some(7)));
    l.set_tasks(more);
    assert_eq!(ids(&l), vec![5, 6, 7, 1, 2, 4], "a new parent gets the default");
    l.update_task(child(4, "completed", Some(1), None));
    assert_eq!(ids(&l), vec![5, 6, 7, 1, 2, 4]);
    l.branch_view = true;
    l.apply_filter();
    assert_eq!(ids(&l), vec![7, 5, 6, 1, 2, 4], "a choice holds in the branch view");
    l.branch_view = false;
    l.show_finished = false;
    l.apply_filter();
    l.show_finished = true;
    l.apply_filter();
    assert_eq!(ids(&l), vec![5, 6, 7, 1, 2, 4]);
}

#[test]
fn space_folds_and_unfolds() {
    let mut l = view(finished_family());
    l.set_cursor(0);
    l.toggle_fold();
    assert_eq!(ids(&l), vec![5, 1]);
    assert_eq!(l.selected().map(|t| t.id), Some(5), "the parent stays selected");
    l.toggle_fold();
    assert_eq!(ids(&l), vec![5, 6, 1]);

    l.set_cursor(1);
    l.toggle_fold();
    assert_eq!(ids(&l), vec![5, 1], "a childless child folds its parent");
    assert_eq!(l.selected().map(|t| t.id), Some(5));

    let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
    flat.set_cursor(1);
    flat.toggle_fold();
    assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1), "a childless root changes nothing");
    view(vec![]).toggle_fold();
}

#[test]
fn fold_all_keeps_the_selection_or_its_root() {
    let mut live = finished_family();
    live[2].status = "pending".into();
    let mut l = view(live);
    l.set_cursor(4);
    assert_eq!(l.selected().map(|t| t.id), Some(3));
    l.fold_all(true);
    assert_eq!(ids(&l), vec![5, 1]);
    assert_eq!(l.selected().map(|t| t.id), Some(1));
    l.set_cursor(0);
    l.fold_all(false);
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 3, 4]);
    assert_eq!(l.selected().map(|t| t.id), Some(5));
    l.set_cursor(4);
    l.fold_all(false);
    assert_eq!(l.selected().map(|t| t.id), Some(3));

    let mut more = finished_family();
    more[2].status = "pending".into();
    more.push(task(7, "completed"));
    more.push(child(8, "completed", None, Some(7)));
    l.set_tasks(more);
    assert_eq!(ids(&l), vec![5, 6, 7, 1, 2, 3, 4], "a parent that appears later gets the default");

    let mut l = view(finished_family());
    l.show_finished = false;
    l.apply_filter();
    l.fold_all(false);
    l.show_finished = true;
    l.apply_filter();
    assert_eq!(ids(&l), vec![5, 6, 1], "a parent filtered out keeps the default");
}

#[test]
fn the_default_follows_status_changes() {
    let mut live = finished_family();
    live[2].status = "pending".into();
    let mut l = view(live);
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 3, 4]);
    l.update_task(child(3, "completed", None, Some(2)));
    assert_eq!(ids(&l), vec![5, 6, 1]);
    l.update_task(child(3, "running", None, Some(2)));
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 3, 4]);
}

#[test]
fn folding_from_the_bottom_keeps_the_window_full() {
    let mut tasks = Vec::new();
    for root in 0..10 {
        let id = root * 10 + 1;
        tasks.push(task(id, "pending"));
        for c in 1..=4 {
            tasks.push(child(id + c, "running", Some(id), None));
        }
    }
    let mut l = view(tasks);
    l.height = 24;
    l.goto_bottom();
    render(&mut l);
    l.fold_all(true);
    assert_eq!(l.tasks.len(), 10);
    assert_eq!(body(&render(&mut l)).len(), 10, "every root row shows");
    assert_eq!(l.selected().map(|t| t.id), Some(1));
}

#[test]
fn folded_rows_keep_groups_and_mark_the_title() {
    let mut l = view(finished_family());
    let rows: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
    assert_eq!(rows.len(), 5, "{rows:?}");
    assert_eq!([rows[0].as_str(), rows[3].as_str()], ["  active", "  finished"]);
    assert!(rows[4].ends_with(" ▸3 t1"), "{rows:?}");
    let marker = render(&mut l)
        .iter()
        .flat_map(|line| line.spans.clone())
        .find(|s| s.content.starts_with('▸'))
        .map(|s| s.style);
    assert_eq!(marker, Some(style::subtle()));

    l.branch_view = true;
    l.show_branch = true;
    l.apply_filter();
    let rows: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
    let folded = rows.iter().find(|r| r.contains("t1")).unwrap();
    assert!(folded.contains("└─") && folded.ends_with(" ▸3 t1"), "{rows:?}");
    assert_eq!(folded.matches('▸').count(), 1, "no marker on the branch: {folded:?}");
}

#[test]
fn folded_wide_titles_keep_the_width() {
    let titles = ["日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます", "🚀 deploy 🚀 and some more words to make it long enough", "plain"];
    let mut tasks = vec![task(1, "pending")];
    for id in 2..=14 {
        let mut t = child(id, if id > 8 { "completed" } else { "pending" }, None, Some(id - 1));
        t.title = titles[usize::try_from(id).unwrap() % 3].into();
        tasks.push(t);
    }
    for branch_view in [false, true] {
        for width in [60, 80, 120] {
            let mut l = view(tasks.clone());
            l.width = width;
            l.branch_view = branch_view;
            l.show_branch = branch_view;
            l.apply_filter();
            assert_eq!(l.tasks.len(), 8, "8 hides 9..=14");
            for cursor in [0, 7] {
                l.set_cursor(cursor);
                let lines = render(&mut l);
                assert!(lines.iter().any(|line| text(line).contains("▸6 ")));
                for line in lines.iter().skip(4).take(8) {
                    let want = if line.style == style::selected() { width } else { lines[2].width() };
                    assert_eq!(line.width(), want, "{width}: {:?}", text(line));
                }
            }
        }
    }
}

#[test]
fn search_and_goto_see_visible_rows_only() {
    let mut l = view(finished_family());
    l.search_and_jump("t3", true);
    assert!(!l.has_active_search(), "a folded child is not matched");
    l.goto_index(2);
    assert_eq!(l.selected().map(|t| t.id), Some(1));
    l.goto_index(3);
    assert_eq!(l.selected().map(|t| t.id), Some(1), "past the visible rows");
}

/// `finished_family` with 3 live: every parent open.
fn live_family() -> Vec<TaskInfo> {
    let mut live = finished_family();
    live[2].status = "pending".into();
    live
}

fn sel(l: &ListView) -> Option<i64> {
    l.selected().map(|t| t.id)
}

fn select_id(l: &mut ListView, id: i64) {
    let row = l.row_of(id).unwrap();
    l.set_cursor(row);
}

#[test]
fn zo_opens_one_level() {
    let mut l = view(finished_family());
    select_id(&mut l, 1);
    l.set_fold(false);
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 4], "2 stays folded");
    assert_eq!(sel(&l), Some(1));

    let mut l = view(live_family());
    select_id(&mut l, 1);
    l.set_fold(false);
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 3, 4], "already open");
    l.update_task(child(3, "completed", None, Some(2)));
    assert_eq!(ids(&l), vec![5, 6, 1], "no override was written");

    let mut l = view(live_family());
    for id in [6, 3] {
        select_id(&mut l, id);
        l.set_fold(false);
        assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 2, 3, 4], Some(id)), "childless {id}");
    }
    let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
    flat.set_cursor(1);
    flat.set_fold(false);
    assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1));
}

#[test]
fn zc_closes_the_row_or_its_parent() {
    let mut l = view(live_family());
    select_id(&mut l, 2);
    l.set_fold(true);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 2, 4], Some(2)));
    select_id(&mut l, 6);
    l.set_fold(true);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 1, 2, 4], Some(5)), "a childless child closes its parent");

    let mut l = view(finished_family());
    select_id(&mut l, 1);
    l.set_fold(true);
    assert_eq!(ids(&l), vec![5, 6, 1], "already folded");
    l.update_task(child(3, "pending", None, Some(2)));
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 3, 4], "no override was written");

    let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
    flat.set_cursor(1);
    flat.set_fold(true);
    assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1), "a childless root changes nothing");
    view(vec![]).set_fold(true);
}

#[test]
fn subtree_folds_reach_hidden_descendants() {
    let mut l = view(finished_family());
    select_id(&mut l, 1);
    l.set_subtree_fold(false);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 2, 3, 4], Some(1)), "hidden 2 opened too");
    l.set_tasks(finished_family());
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 3, 4], "the choices survive a refresh");

    let mut l = view(live_family());
    select_id(&mut l, 1);
    l.set_subtree_fold(true);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)));
    l.set_fold(false);
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 4], "2 was closed too");
    l.set_tasks(live_family());
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 4]);

    let mut l = view(live_family());
    select_id(&mut l, 2);
    l.set_fold(true);
    select_id(&mut l, 4);
    l.set_subtree_fold(false);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 2, 4], Some(4)), "zO on a childless row");

    let mut l = view(live_family());
    select_id(&mut l, 6);
    l.set_subtree_fold(true);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 1, 2, 3, 4], Some(5)), "zC from the parent");

    let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
    flat.set_cursor(1);
    flat.set_subtree_fold(true);
    flat.set_subtree_fold(false);
    assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1));
}

#[test]
fn subtree_close_selects_the_nearest_visible_ancestor() {
    let mut l = view(live_family());
    select_id(&mut l, 3);
    l.set_subtree_fold(true);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 2, 4], Some(2)));
    select_id(&mut l, 4);
    l.goto_parent();
    assert_eq!(sel(&l), Some(1));
    l.set_subtree_fold(true);
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)));
}

#[test]
fn subtree_toggle_opens_or_closes() {
    let mut l = view(live_family());
    select_id(&mut l, 1);
    l.toggle_subtree_fold();
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)), "open: like zC");
    l.set_fold(false);
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 4], "2 was closed too");
    l.set_fold(true);
    l.toggle_subtree_fold();
    assert_eq!(ids(&l), vec![5, 6, 1, 2, 3, 4], "folded: like zO");
    select_id(&mut l, 3);
    l.toggle_subtree_fold();
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1, 2, 4], Some(2)), "childless child: zC from the parent");

    let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
    flat.set_cursor(1);
    flat.toggle_subtree_fold();
    assert_eq!((ids(&flat), flat.cursor), (vec![2, 1], 1));
}

#[test]
fn zx_restores_the_defaults() {
    let mut l = view(finished_family());
    l.fold_all(false);
    select_id(&mut l, 3);
    l.reset_folds();
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(1)), "3 hidden: its nearest visible ancestor");

    select_id(&mut l, 5);
    l.toggle_fold();
    assert_eq!(ids(&l), vec![5, 1]);
    l.reset_folds();
    assert_eq!((ids(&l), sel(&l)), (vec![5, 6, 1], Some(5)));
}

#[test]
fn zj_zk_visit_parents_only() {
    let mut l = view(live_family());
    select_id(&mut l, 5);
    let mut seen = vec![];
    for _ in 0..4 {
        l.next_parent(true);
        seen.push(sel(&l));
    }
    assert_eq!(seen, [Some(1), Some(2), Some(2), Some(2)], "skips 6 and 4, stops at the end");
    select_id(&mut l, 2);
    l.set_fold(true);
    select_id(&mut l, 5);
    l.next_parent(true);
    l.next_parent(true);
    assert_eq!(sel(&l), Some(2), "a folded parent counts");
    let mut seen = vec![];
    for _ in 0..3 {
        l.next_parent(false);
        seen.push(sel(&l));
    }
    assert_eq!(seen, [Some(1), Some(5), Some(5)]);

    let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
    flat.next_parent(true);
    assert_eq!(flat.cursor, 0);
    flat.set_cursor(1);
    flat.next_parent(false);
    assert_eq!(flat.cursor, 1);
}

#[test]
fn bracket_z_moves_to_the_parent_and_subtree_end() {
    let mut l = view(live_family());
    select_id(&mut l, 3);
    l.goto_parent();
    assert_eq!(sel(&l), Some(2), "a grandchild goes to its direct parent");
    l.goto_parent();
    assert_eq!(sel(&l), Some(1));
    l.goto_parent();
    assert_eq!(sel(&l), Some(1), "a root stays");

    l.goto_subtree_end();
    assert_eq!(sel(&l), Some(4), "an open parent: its last visible row");
    let mut siblings = view(vec![task(1, "pending"), child(2, "pending", Some(1), None), child(3, "pending", Some(1), None)]);
    select_id(&mut siblings, 2);
    siblings.goto_subtree_end();
    assert_eq!(sel(&siblings), Some(3), "a childless child: its parent's subtree end");
    select_id(&mut l, 2);
    l.set_fold(true);
    l.goto_subtree_end();
    assert_eq!(sel(&l), Some(2), "a folded parent stays");
    select_id(&mut l, 6);
    l.goto_subtree_end();
    assert_eq!(sel(&l), Some(6));

    let mut flat = view(vec![task(1, "pending"), task(2, "pending")]);
    flat.goto_subtree_end();
    assert_eq!(flat.cursor, 0, "a childless root stays");
    view(vec![]).goto_subtree_end();
}

#[test]
fn recursive_folds_use_the_branch_view_tree() {
    let on_branch =
        |id, branch: &str, target: &str| TaskInfo { branch: branch.into(), target_branch: target.into(), ..task(id, "pending") };
    let mut l = view(vec![on_branch(1, "r", ""), on_branch(7, "x", "r"), child(8, "pending", Some(7), None)]);
    assert_eq!(ids(&l)[0..2], [7, 8], "7 is a root outside the branch view");
    l.branch_view = true;
    l.apply_filter();
    assert_eq!(ids(&l), vec![1, 7, 8]);
    select_id(&mut l, 1);
    l.set_subtree_fold(true);
    assert_eq!(ids(&l), vec![1]);
    l.set_fold(false);
    assert_eq!(ids(&l), vec![1, 7], "the branch child was closed too");
}
