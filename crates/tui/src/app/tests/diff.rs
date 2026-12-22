use super::*;
use crate::diff::view::{Focus, HINTS};
use proto::task::{CommitEntry, DiffFile, DiffLine, DiffState, FileStatus, Hunk, LineKind, TaskCommits, TaskDiff};

fn line(kind: LineKind, n: u32, text: &str) -> DiffLine {
    let (old_no, new_no) = match kind {
        LineKind::Added => (None, Some(n)),
        LineKind::Removed => (Some(n), None),
        _ => (Some(n), Some(n)),
    };
    DiffLine { kind, old_no, new_no, text: text.to_owned() }
}

fn hunk(start: u32, n: u32) -> Hunk {
    let lines = (0..n)
        .map(|i| line(if i % 2 == 0 { LineKind::Added } else { LineKind::Context }, start + i, &format!("行 {i} 🙂 text")))
        .collect();
    Hunk { old_start: start, old_count: n, new_start: start, new_count: n, context: "fn main()".into(), lines }
}

fn file(path: &str, status: FileStatus, hunks: Vec<Hunk>) -> DiffFile {
    DiffFile { path: path.into(), status, added: 3, removed: 1, hunks, ..DiffFile::default() }
}

/// Files in diff order: `src/a.rs` (two hunks), `src/b.rs`, `docs/说明.md`.
fn sample() -> TaskDiff {
    TaskDiff {
        files: vec![
            file("src/a.rs", FileStatus::Modified, vec![hunk(1, 6), hunk(40, 6)]),
            file("src/b.rs", FileStatus::Added, vec![hunk(1, 4)]),
            file("docs/说明.md", FileStatus::Modified, vec![hunk(1, 30)]),
        ],
        ..TaskDiff::default()
    }
}

fn branch_task() -> TaskInfo {
    TaskInfo { branch: "task/1".into(), ..task(1, "w") }
}

/// Task info open on task 1.
fn info_app() -> App {
    let mut a = app(vec![branch_task()]);
    keys(&mut a, &["enter"]);
    assert!(matches!(a.screen, Screen::TaskInfo));
    a
}

/// The diff screen open on [`sample`] at `width`×`height`.
fn diff_app(width: usize, height: usize) -> App {
    let mut a = info_app();
    a.width = width;
    a.height = height;
    a.diff_loaded(1, None, Ok(sample()));
    assert!(matches!(a.screen, Screen::Diff));
    a
}

fn view(a: &App) -> &crate::diff::view::DiffView {
    a.diff.as_ref().unwrap()
}

/// The kind and file of the diff cursor's row.
fn at(a: &App) -> (crate::diff::RowKind, usize) {
    let v = view(a);
    let rows = v.rows(crate::diff::view::Layout::new(a.width, a.height).diff);
    (rows[v.cursor].kind, rows[v.cursor].file)
}

fn status(a: &App) -> Option<(String, bool)> {
    a.status.as_ref().map(|s| (s.text.clone(), s.error))
}

fn commits() -> TaskCommits {
    let c = |n: char, subject: &str| CommitEntry { sha: n.to_string().repeat(40), short: n.to_string().repeat(7), subject: subject.into() };
    TaskCommits { state: DiffState::Diff, commits: vec![c('b', "add two"), c('a', "add one")] }
}

// --- chords ---

#[test]
fn gd_and_gc_request_the_diff_and_the_commits() {
    let mut a = info_app();
    assert_eq!(keys(&mut a, &["g", "d"]), Effect::LoadDiff { task_id: 1, commit: None });
    assert_eq!(keys(&mut a, &["g", "c"]), Effect::LoadCommits(1));
    assert_eq!(keys(&mut a, &["g", "g"]), Effect::None);
    assert!(a.chord.is_none() && matches!(a.screen, Screen::TaskInfo));
}

#[test]
fn gd_while_disconnected_is_an_error() {
    let mut a = info_app();
    a.connected = false;
    assert_eq!(keys(&mut a, &["g", "d"]), Effect::None);
    assert_eq!(status(&a), Some(("not connected to daemon".into(), true)));
    assert_eq!(keys(&mut a, &["g", "c"]), Effect::None);
    assert_eq!(status(&a), Some(("not connected to daemon".into(), true)));
}

#[test]
fn an_open_picker_takes_keys_before_the_chords() {
    let mut a = info_app();
    a.commits_loaded(1, Ok(commits()));
    assert_eq!(keys(&mut a, &["g", "d"]), Effect::None);
    assert_eq!(a.selector.as_ref().map(|s| s.filter_text().to_owned()), Some("gd".into()));
}

// --- commit picker ---

#[test]
fn commit_picker_lists_newest_first_and_opens_the_full_sha() {
    let mut a = info_app();
    a.commits_loaded(1, Ok(commits()));
    let sel = a.selector.as_ref().unwrap();
    assert_eq!(sel.kind, Kind::Commit);
    assert_eq!(sel.current_label(), Some("bbbbbbb add two"));
    let shown = text(&a.render());
    assert!(shown.contains("Commits") && shown.contains("bbbbbbb add two") && shown.contains("aaaaaaa add one"), "{shown}");
    assert!(shown.find("add two") < shown.find("add one"));
    keys(&mut a, &["o", "n", "e"]);
    assert_eq!(a.selector.as_ref().unwrap().current_label(), Some("aaaaaaa add one"));
    assert_eq!(keys(&mut a, &["enter"]), Effect::LoadDiff { task_id: 1, commit: Some("a".repeat(40)) });
    a.diff_loaded(1, Some(&"a".repeat(40)), Ok(sample()));
    assert_eq!(view(&a).title(), "#1 commit aaaaaaa");
}

#[test]
fn commit_picker_esc_returns_to_task_info() {
    let mut a = info_app();
    a.commits_loaded(1, Ok(commits()));
    keys(&mut a, &["esc"]);
    assert!(a.selector.is_none() && matches!(a.screen, Screen::TaskInfo));
}

#[test]
fn empty_gone_or_failed_commit_lists_open_no_picker() {
    let mut a = info_app();
    a.commits_loaded(1, Ok(TaskCommits::default()));
    assert!(a.selector.is_none());
    assert_eq!(status(&a), Some(("no commits on this branch".into(), false)));
    a.commits_loaded(1, Ok(TaskCommits { state: DiffState::Gone, commits: Vec::new() }));
    assert!(a.selector.is_none());
    assert_eq!(status(&a), Some(("branch and commits are gone, nothing to diff".into(), false)));
    a.commits_loaded(1, Err("boom".into()));
    assert!(a.selector.is_none());
    assert_eq!(status(&a), Some(("boom".into(), true)));
    assert!(text(&a.render()).contains("Error: boom"));
}

// --- loading ---

#[test]
fn gone_or_failed_diff_stays_on_task_info() {
    let mut a = info_app();
    a.diff_loaded(1, None, Ok(TaskDiff { state: DiffState::Gone, ..TaskDiff::default() }));
    assert!(matches!(a.screen, Screen::TaskInfo) && a.diff.is_none());
    assert_eq!(status(&a), Some(("branch and commits are gone, nothing to diff".into(), false)));
    a.diff_loaded(1, None, Err("diff failed: x".into()));
    assert!(matches!(a.screen, Screen::TaskInfo));
    assert_eq!(status(&a), Some(("diff failed: x".into(), true)));
}

#[test]
fn leaving_the_diff_keeps_task_info_as_it_was() {
    for back in ["q", "esc"] {
        let mut a = info_app();
        a.height = 12;
        let graph = proto::task::BranchGraph::default();
        a.branch_graph_loaded(1, Ok(Some(graph)));
        keys(&mut a, &["j", "j"]);
        let before = text(&a.render());
        assert_eq!(keys(&mut a, &["g", "d"]), Effect::LoadDiff { task_id: 1, commit: None });
        a.diff_loaded(1, None, Ok(sample()));
        assert!(matches!(a.screen, Screen::Diff));
        keys(&mut a, &["tab", "j", "j"]);
        keys(&mut a, &[back]);
        assert!(matches!(a.screen, Screen::TaskInfo));
        assert_eq!(text(&a.render()), before);
    }
}

#[test]
fn title_names_the_source() {
    let mut a = diff_app(120, 40);
    assert_eq!(view(&a).title(), "#1 branch diff");
    keys(&mut a, &["q"]);
    a.diff_loaded(1, None, Ok(TaskDiff { uncommitted: true, ..sample() }));
    assert_eq!(view(&a).title(), "#1 branch diff + uncommitted");
    assert!(text(&a.render()).lines().next().unwrap().contains("#1 branch diff + uncommitted"));
}

// --- layout ---

#[test]
fn every_line_fills_the_terminal_and_the_cursor_shows() {
    for (w, h) in [(80, 24), (120, 40), (50, 20)] {
        let mut a = diff_app(w, h);
        keys(&mut a, &["tab"]);
        for _ in 0..40 {
            keys(&mut a, &["j"]);
        }
        let lines = a.render();
        assert_eq!(lines.len(), h, "{w}x{h}");
        for l in &lines {
            assert_eq!(l.width(), w, "{w}x{h}: {:?}", text(std::slice::from_ref(l)));
        }
        let cursor = lines.iter().filter(|l| l.spans.iter().any(|s| s.style.bg.is_some() && s.style.bg == style::selected().bg)).count();
        assert!(cursor >= 1, "{w}x{h}: diff cursor not visible");
        assert!(text(&lines).lines().last().unwrap().contains("ctrl+h help"));
    }
}

#[test]
fn panes_split_and_narrow_terminals_hide_the_tree() {
    let mut a = diff_app(120, 40);
    let shown = text(&a.render());
    let row = shown.lines().nth(1).unwrap();
    assert!(row.starts_with(" / filter files"), "{row}");
    assert_eq!(style_of(&a.render(), " / filter files"), style::subtle());
    assert_eq!(row.chars().position(|c| c == '│'), Some(30));
    assert!(shown.contains("说明.md"));
    let mut a = diff_app(50, 20);
    assert!(!text(&a.render()).contains("/ filter files"));
    keys(&mut a, &["tab"]);
    assert_eq!(view(&a).focus, Focus::Diff, "tab does nothing without the tree");
    keys(&mut a, &["/", "x"]);
    assert_eq!((view(&a).focus, view(&a).filter.as_str()), (Focus::Diff, ""));
}

#[test]
fn tree_marks_the_file_under_the_diff_cursor() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["tab", "]", "f"]);
    let shown = text(&a.render());
    let marked: Vec<&str> = shown.lines().filter(|l| l.contains('▌')).collect();
    assert_eq!(marked.len(), 1);
    assert!(marked[0].contains("b.rs"), "{marked:?}");
}

// --- keys ---

#[test]
fn tab_switches_focus() {
    let mut a = diff_app(120, 40);
    assert_eq!(view(&a).focus, Focus::Tree);
    keys(&mut a, &["tab"]);
    assert_eq!(view(&a).focus, Focus::Diff);
    keys(&mut a, &["tab"]);
    assert_eq!(view(&a).focus, Focus::Tree);
}

#[test]
fn filter_box_takes_text_until_enter_or_esc() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["/"]);
    assert_eq!(view(&a).focus, Focus::Filter);
    keys(&mut a, &["q", "b", ".", "r", "backspace"]);
    assert_eq!(view(&a).filter, "qb.");
    assert!(matches!(a.screen, Screen::Diff), "q types into the filter");
    keys(&mut a, &["backspace", "backspace", "backspace", "b", "."]);
    assert!(text(&a.render()).contains(" /b.█"));
    keys(&mut a, &["enter"]);
    assert_eq!((view(&a).focus, view(&a).filter.as_str()), (Focus::Tree, "b."));
    let tree: String = text(&a.render()).lines().filter_map(|l| l.split('│').next()).collect();
    assert!(tree.contains("b.rs") && !tree.contains("a.rs"), "{tree}");
    keys(&mut a, &["/", "z", "z", "z"]);
    assert!(text(&a.render()).contains("no matching files"));
    keys(&mut a, &["esc"]);
    assert_eq!((view(&a).focus, view(&a).filter.as_str()), (Focus::Tree, ""));
    assert!(matches!(a.screen, Screen::Diff));
}

#[test]
fn tree_j_k_move_and_enter_on_a_file_shows_it() {
    let mut a = diff_app(120, 40);
    // Rows: docs/ 说明.md src/ a.rs b.rs
    keys(&mut a, &["j"]);
    assert_eq!(view(&a).tree_cursor, 1);
    keys(&mut a, &["k", "k"]);
    assert_eq!(view(&a).tree_cursor, 0);
    keys(&mut a, &["j", "enter"]);
    assert_eq!(at(&a), (crate::diff::RowKind::Header, 2));
    keys(&mut a, &["j", "j", "j", "enter"]);
    assert_eq!(at(&a), (crate::diff::RowKind::Header, 1));
    assert_eq!(view(&a).focus, Focus::Tree);
}

#[test]
fn tree_folders_fold_with_enter_l_h_and_za() {
    let mut a = diff_app(120, 40);
    let folded = |a: &App| view(a).folders.contains("docs");
    keys(&mut a, &["enter"]);
    assert!(folded(&a));
    keys(&mut a, &["enter"]);
    assert!(!folded(&a));
    keys(&mut a, &["h"]);
    assert!(folded(&a));
    let tree: String = text(&a.render()).lines().filter_map(|l| l.split('│').next()).collect();
    assert!(tree.contains("▸ docs/") && !tree.contains("说明.md"), "{tree}");
    keys(&mut a, &["h"]);
    assert!(folded(&a), "h keeps a folded folder folded");
    keys(&mut a, &["l"]);
    assert!(!folded(&a));
    keys(&mut a, &["z", "a"]);
    assert!(folded(&a));
    keys(&mut a, &["z", "a"]);
    assert!(!folded(&a));
}

#[test]
fn diff_j_k_and_half_pages_move_the_cursor() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["tab", "j", "j"]);
    assert_eq!(view(&a).cursor, 2);
    keys(&mut a, &["k"]);
    assert_eq!(view(&a).cursor, 1);
    keys(&mut a, &["ctrl+d"]);
    assert_eq!(view(&a).cursor, 1 + 19);
    keys(&mut a, &["ctrl+u"]);
    assert_eq!(view(&a).cursor, 1);
    keys(&mut a, &["k", "k"]);
    assert_eq!(view(&a).cursor, 0);
}

#[test]
fn gg_and_capital_g_go_to_the_ends() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["tab", "G"]);
    let last = view(&a).rows(crate::diff::view::Layout::new(120, 40).diff).len() - 1;
    assert_eq!(view(&a).cursor, last);
    keys(&mut a, &["g", "g"]);
    assert_eq!(view(&a).cursor, 0);
}

#[test]
fn file_and_hunk_jumps_stop_at_the_ends() {
    use crate::diff::RowKind::{Header, Hunk};
    let mut a = diff_app(120, 40);
    assert_eq!(view(&a).focus, Focus::Tree);
    keys(&mut a, &["]", "f"]);
    assert_eq!(view(&a).focus, Focus::Diff, "a jump from the tree moves focus to the diff");
    assert_eq!(at(&a), (Header, 1));
    keys(&mut a, &["]", "f", "]", "f"]);
    assert_eq!(at(&a), (Header, 2), "the last file stays put");
    keys(&mut a, &["[", "f", "[", "f", "[", "f"]);
    assert_eq!(at(&a), (Header, 0));
    keys(&mut a, &["]", "c"]);
    assert_eq!(at(&a), (Hunk, 0));
    keys(&mut a, &["]", "c"]);
    assert_eq!(at(&a), (Hunk, 0));
    assert!(view(&a).cursor > 7);
    keys(&mut a, &["]", "c", "]", "c", "]", "c"]);
    assert_eq!(at(&a), (Hunk, 2));
    let end = view(&a).cursor;
    keys(&mut a, &["]", "c"]);
    assert_eq!(view(&a).cursor, end);
    keys(&mut a, &["[", "c"]);
    assert_eq!(at(&a), (Hunk, 1));
}

#[test]
fn za_collapses_the_file_under_the_cursor() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["tab", "j", "j", "z", "a"]);
    assert!(view(&a).collapsed.contains(&0));
    assert_eq!(view(&a).cursor, 0);
    assert!(text(&a.render()).contains("▸ src/a.rs"));
    keys(&mut a, &["z", "a"]);
    assert!(view(&a).collapsed.is_empty());
}

#[test]
fn v_marks_viewed_and_collapses_then_undoes_both() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["tab", "]", "f", "j", "v"]);
    assert!(view(&a).viewed.contains(&1) && view(&a).collapsed.contains(&1));
    let shown = text(&a.render());
    assert!(shown.contains("✓ viewed") && shown.contains("b.rs ✓"), "{shown}");
    keys(&mut a, &["v"]);
    assert!(view(&a).viewed.is_empty() && view(&a).collapsed.is_empty());
}

#[test]
fn unknown_second_key_cancels_the_chord() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["tab", "j", "]", "x"]);
    assert_eq!(view(&a).cursor, 1);
    keys(&mut a, &["j"]);
    assert_eq!(view(&a).cursor, 2, "the chord is gone");
    keys(&mut a, &["z", "q"]);
    assert!(matches!(a.screen, Screen::Diff));
}

#[test]
fn ctrl_h_toggles_the_diff_help() {
    let mut a = diff_app(120, 40);
    keys(&mut a, &["ctrl+h"]);
    let shown = text(&a.render());
    assert!(shown.contains("Diff Help") && shown.contains("mark viewed"), "{shown}");
    keys(&mut a, &["ctrl+h"]);
    assert!(!text(&a.render()).contains("Diff Help"));
    assert!(matches!(a.screen, Screen::Diff));
}

// --- key tables ---

#[test]
fn key_tables_list_the_new_keys() {
    let task_help: Vec<&str> = crate::task_info::HELP_GROUPS.iter().flat_map(|g| g.1.iter().map(|k| k.0)).collect();
    assert!(task_help.contains(&"gd") && task_help.contains(&"gc"));
    let mut a = info_app();
    let wide = chrome::footer(crate::task_info::HINTS, 400);
    let wide = text(std::slice::from_ref(&wide));
    assert!(wide.contains("gd/gc diff"), "{wide}");
    assert!(a.render().last().unwrap().width() <= 120);

    let diff_help: Vec<&str> = crate::diff::view::HELP_GROUPS.iter().flat_map(|g| g.1.iter().map(|k| k.0)).collect();
    for k in ["tab", "/", "j", "k", "ctrl+d", "ctrl+u", "gg", "G", "]f", "[f", "]c", "[c", "za", "v", "enter", "h", "l", "esc/q", "ctrl+h"] {
        assert!(diff_help.contains(&k), "{k} missing from diff help");
    }
    let hints: Vec<&str> = HINTS.iter().map(|h| h.key).collect();
    for k in ["tab", "v", "esc/q", "ctrl+h"] {
        assert!(hints.contains(&k), "{k} missing from diff hints");
    }
}
