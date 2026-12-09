use super::*;

fn shown(a: &App) -> Vec<i64> {
    a.list.tasks.iter().map(|t| t.id).collect()
}

#[test]
fn space_toggles_the_fold() {
    let mut a = family();
    assert_eq!(shown(&a), vec![1, 2, 3, 4]);
    keys(&mut a, &[" "]);
    assert_eq!(shown(&a), vec![1]);
    assert!(text(&a.render()).contains("▸3 t1"));
    keys(&mut a, &[" "]);
    assert_eq!(shown(&a), vec![1, 2, 3, 4]);
    keys(&mut a, &["G", " "]);
    assert_eq!(shown(&a), vec![1, 2, 3]);
    assert_eq!(a.list.selected().map(|t| t.id), Some(3), "a childless child folds its parent");
}

#[test]
fn space_ends_a_search_then_folds() {
    let mut a = family();
    keys(&mut a, &["/", "t", "1", "enter"]);
    assert!(a.list.has_active_search());
    keys(&mut a, &[" "]);
    assert!(!a.list.has_active_search());
    assert_eq!(shown(&a), vec![1]);
}

#[test]
fn z_chords_fold_and_unfold_every_parent() {
    let mut a = family();
    keys(&mut a, &["G", "z", "M"]);
    assert_eq!(shown(&a), vec![1]);
    assert_eq!(a.list.selected().map(|t| t.id), Some(1));
    keys(&mut a, &["z", "q"]);
    assert_eq!(shown(&a), vec![1], "an unknown second key is swallowed");
    assert!(a.chord.is_none() && !a.quitting);
    keys(&mut a, &["z", "R"]);
    assert_eq!(shown(&a), vec![1, 2, 3, 4]);
}

#[test]
fn vim_fold_chords_route_to_the_list() {
    let mut a = family();
    let sel = |a: &App| a.list.selected().map(|t| t.id);
    keys(&mut a, &["z", "a"]);
    assert_eq!(shown(&a), vec![1], "za toggles like space");
    keys(&mut a, &["z", "o"]);
    assert_eq!(shown(&a), vec![1, 2, 3, 4]);
    keys(&mut a, &["z", "c"]);
    assert_eq!(shown(&a), vec![1]);
    keys(&mut a, &["z", "O"]);
    assert_eq!(shown(&a), vec![1, 2, 3, 4]);
    keys(&mut a, &["z", "C"]);
    assert_eq!(shown(&a), vec![1]);
    keys(&mut a, &["z", "o"]);
    assert_eq!(shown(&a), vec![1, 2, 3], "zC closed the nested parent too");
    keys(&mut a, &["z", "A"]);
    assert_eq!(shown(&a), vec![1]);
    keys(&mut a, &["z", "A"]);
    assert_eq!(shown(&a), vec![1, 2, 3, 4]);
    keys(&mut a, &["z", "M", "z", "x"]);
    assert_eq!(shown(&a), vec![1, 2, 3, 4], "zx restores the default");
    keys(&mut a, &["z", "j"]);
    assert_eq!(sel(&a), Some(3));
    keys(&mut a, &["z", "k"]);
    assert_eq!(sel(&a), Some(1));
    keys(&mut a, &["]", "z"]);
    assert_eq!(sel(&a), Some(4));
    keys(&mut a, &["[", "z"]);
    assert_eq!(sel(&a), Some(3));
    for prefix in ["[", "]"] {
        keys(&mut a, &[prefix, "q"]);
        assert_eq!((shown(&a), sel(&a)), (vec![1, 2, 3, 4], Some(3)), "{prefix}: unknown key swallowed");
        assert!(a.chord.is_none() && !a.quitting);
    }
}
