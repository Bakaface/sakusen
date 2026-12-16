use std::collections::BTreeSet;

use proto::task::{DiffFile, DiffLine, DiffState, FileStatus, Hunk, LineKind, TaskDiff};
use ratatui::text::Line;

use super::tree::glyph;
use super::*;
use crate::style;

fn file(path: &str, status: FileStatus) -> DiffFile {
    DiffFile { path: path.to_owned(), status, ..DiffFile::default() }
}

fn text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn none<T>() -> BTreeSet<T> {
    BTreeSet::new()
}

/// Each row as `depth`, label, and `/` for a folder.
fn shape(rows: &[TreeRow]) -> Vec<(usize, String)> {
    rows.iter()
        .map(|r| {
            let slash = if matches!(r.kind, TreeRowKind::Folder { .. }) { "/" } else { "" };
            (r.depth, format!("{}{slash}", r.label))
        })
        .collect()
}

fn owned(rows: &[(usize, &str)]) -> Vec<(usize, String)> {
    rows.iter().map(|(d, s)| (*d, (*s).to_owned())).collect()
}

fn sample_files() -> Vec<DiffFile> {
    [
        ("src/x/y/z.rs", FileStatus::Modified),
        (".github/workflows/ci.yml", FileStatus::Added),
        ("README.md", FileStatus::Modified),
        ("src/b/c/e.rs", FileStatus::Deleted),
        ("src/a.rs", FileStatus::Renamed),
        ("src/b/c/d.rs", FileStatus::Modified),
    ]
    .into_iter()
    .map(|(p, s)| file(p, s))
    .collect()
}

#[test]
fn tree_puts_folders_first_and_compresses_single_child_chains() {
    let rows = tree_rows(&sample_files(), "", &none());
    assert_eq!(
        shape(&rows),
        owned(&[
            (0, ".github/workflows/"),
            (1, "ci.yml"),
            (0, "src/"),
            (1, "b/c/"),
            (2, "d.rs"),
            (2, "e.rs"),
            (1, "x/y/"),
            (2, "z.rs"),
            (1, "a.rs"),
            (0, "README.md"),
        ])
    );
    assert_eq!(rows[3].kind, TreeRowKind::Folder { path: "src/b/c".into(), collapsed: false });
    assert_eq!(rows[4].kind, TreeRowKind::File { index: 5 });
}

#[test]
fn a_chain_stops_compressing_where_it_splits() {
    let files = [file("a/b/c/one.txt", FileStatus::Added), file("a/b/d/two.txt", FileStatus::Added)];
    let rows = tree_rows(&files, "", &none());
    assert_eq!(shape(&rows), owned(&[(0, "a/b/"), (1, "c/"), (2, "one.txt"), (1, "d/"), (2, "two.txt")]));
    assert_eq!(rows[1].kind, TreeRowKind::Folder { path: "a/b/c".into(), collapsed: false });
}

#[test]
fn filter_keeps_matches_and_their_folders() {
    let files = sample_files();
    let rows = tree_rows(&files, "WORK", &none());
    assert_eq!(shape(&rows), owned(&[(0, ".github/workflows/"), (1, "ci.yml")]));
    let rows = tree_rows(&files, "c/E", &none());
    assert_eq!(shape(&rows), owned(&[(0, "src/b/c/"), (1, "e.rs")]));
    let rows = tree_rows(&files, ".rs", &none());
    assert_eq!(rows.len(), 7);
    assert_eq!(tree_rows(&files, "", &none()).len(), 10);

    let rows = tree_rows(&files, "nothing", &none());
    assert!(rows.is_empty());
    let lines = render_tree(&rows, &files, &none(), None, None, 30);
    assert_eq!(lines.len(), 1);
    assert_eq!(text(&lines[0]).trim(), NO_MATCHES);
    assert_eq!(lines[0].width(), 30);
}

#[test]
fn collapsed_folders_hide_their_descendants() {
    let collapsed = BTreeSet::from(["src/b/c".to_owned()]);
    let rows = tree_rows(&sample_files(), "", &collapsed);
    assert_eq!(
        shape(&rows),
        owned(&[
            (0, ".github/workflows/"),
            (1, "ci.yml"),
            (0, "src/"),
            (1, "b/c/"),
            (1, "x/y/"),
            (2, "z.rs"),
            (1, "a.rs"),
            (0, "README.md"),
        ])
    );
    assert_eq!(rows[3].kind, TreeRowKind::Folder { path: "src/b/c".into(), collapsed: true });
    assert!(text(&render_tree(&rows, &sample_files(), &none(), None, None, 30)[3]).contains("▸ b/c/"));
    let collapsed = BTreeSet::from(["src".to_owned()]);
    assert_eq!(tree_rows(&sample_files(), "", &collapsed).len(), 4);
}

#[test]
fn files_show_a_status_glyph_and_viewed_mark() {
    assert_eq!(glyph(FileStatus::Added), ("+", style::success()));
    assert_eq!(glyph(FileStatus::Modified), ("~", style::accent()));
    assert_eq!(glyph(FileStatus::Deleted), ("-", style::danger()));
    assert_eq!(glyph(FileStatus::Renamed), ("→", style::accent()));
    let files = sample_files();
    let rows = tree_rows(&files, "", &none());
    let viewed = BTreeSet::from([1]);
    let lines = render_tree(&rows, &files, &viewed, None, None, 40);
    for (row, want, viewed_mark) in [(1, "+ ci.yml", true), (4, "~ d.rs", false), (5, "- e.rs", false), (8, "→ a.rs", false)] {
        let t = text(&lines[row]);
        assert!(t.contains(want), "{t:?}");
        assert_eq!(t.contains('✓'), viewed_mark, "{t:?}");
        let g = lines[row].spans.iter().find(|s| s.content.starts_with(want.split(' ').next().unwrap())).unwrap();
        let TreeRowKind::File { index } = rows[row].kind else { panic!("file row") };
        assert_eq!(g.style, glyph(files[index].status).1);
    }
    assert!(lines.iter().all(|l| l.width() == 40));
}

#[test]
fn the_current_file_follows_the_diff_cursor() {
    let files = sample_files();
    let rows = tree_rows(&files, "", &none());
    let marked = |current| {
        render_tree(&rows, &files, &none(), None, Some(current), 30)
            .iter()
            .enumerate()
            .filter(|(_, l)| text(l).starts_with('▌'))
            .map(|(i, l)| (i, l.spans.last().unwrap().style.bg))
            .collect::<Vec<_>>()
    };
    let bg = style::select().bg;
    assert_eq!(marked(5), [(4, bg)]);
    assert_eq!(marked(2), [(9, bg)]);
    let lines = render_tree(&rows, &files, &none(), Some(0), Some(2), 30);
    assert_eq!(lines[0].spans[0].style, style::selected());
}

#[test]
fn change_bar_follows_the_github_rule() {
    use Block::{Added as G, Neutral as N, Removed as R};
    for (added, removed, want) in [
        (0, 0, [N, N, N, N, N]),
        (1, 0, [G, N, N, N, N]),
        (2, 2, [G, G, R, R, N]),
        (10, 0, [G, G, G, G, G]),
        (0, 10, [R, R, R, R, R]),
        (7, 3, [G, G, G, R, R]),
        (1, 99, [G, R, R, R, R]),
        (99, 1, [G, G, G, G, R]),
        (3, 3, [G, G, R, R, R]),
    ] {
        assert_eq!(change_bar(added, removed), want, "({added},{removed})");
    }
}

fn diff_of(files: Vec<DiffFile>) -> TaskDiff {
    TaskDiff { state: DiffState::Diff, files, ..TaskDiff::default() }
}

fn dl(kind: LineKind, old_no: Option<u32>, new_no: Option<u32>, text: &str) -> DiffLine {
    DiffLine { kind, old_no, new_no, text: text.to_owned() }
}

fn hunk(lines: Vec<DiffLine>) -> Hunk {
    Hunk { old_start: 9, old_count: 2, new_start: 9, new_count: 2, context: "fn main()".into(), lines }
}

#[test]
fn header_shows_chevron_path_counts_and_bar() {
    let f = DiffFile {
        old_path: Some("old/name.rs".into()),
        added: 7,
        removed: 3,
        hunks: vec![hunk(vec![dl(LineKind::Context, Some(1), Some(1), "x")])],
        ..file("new/name.rs", FileStatus::Renamed)
    };
    let rows = diff_rows(&diff_of(vec![f]), 80, &none(), &none());
    assert_eq!(rows[0].kind, RowKind::Header);
    assert_eq!(text(&rows[0].line).trim_end(), "▾ old/name.rs → new/name.rs +7 -3 ■■■■■");
    let plus = rows[0].line.spans.iter().find(|s| s.content == "+7").unwrap();
    assert_eq!(plus.style, style::success());
    let minus = rows[0].line.spans.iter().find(|s| s.content == "-3").unwrap();
    assert_eq!(minus.style, style::danger());
    let blocks: Vec<_> = rows[0].line.spans.iter().filter(|s| s.content == "■").map(|s| s.style).collect();
    let (g, r) = (style::success(), style::danger());
    assert_eq!(blocks, [g, g, g, r, r]);

    let rows = diff_rows(&diff_of(vec![file("a.rs", FileStatus::Modified)]), 80, &BTreeSet::from([0]), &BTreeSet::from([0]));
    assert_eq!(rows.len(), 1, "a collapsed file shows only its header");
    assert!(text(&rows[0].line).starts_with("▸ a.rs"));
    assert!(text(&rows[0].line).contains("✓"));
}

#[test]
fn long_header_paths_are_cut_to_the_pane() {
    let long = format!("{}/日本語のファイル名🚀.rs", "deep/".repeat(20));
    let rows = diff_rows(&diff_of(vec![file(&long, FileStatus::Added)]), 40, &none(), &none());
    let t = text(&rows[0].line);
    assert_eq!(rows[0].line.width(), 40);
    assert!(t.starts_with("▾ deep/") && t.contains('…'), "{t:?}");
    assert!(t.trim_end().ends_with("+0 -0 ■■■■■"), "{t:?}");
}

#[test]
fn notes_stand_in_for_lines() {
    let files = vec![
        DiffFile { binary: true, ..file("img.png", FileStatus::Added) },
        DiffFile { too_large: true, added: 6000, removed: 12, ..file("big.txt", FileStatus::Modified) },
        file("run.sh", FileStatus::Modified),
        file("empty", FileStatus::Added),
        DiffFile { old_path: Some("a".into()), ..file("b", FileStatus::Renamed) },
    ];
    let rows = diff_rows(&diff_of(files), 60, &none(), &none());
    let notes: Vec<_> = rows.iter().filter(|r| r.kind == RowKind::Note).map(|r| (r.file, text(&r.line).trim().to_owned())).collect();
    assert_eq!(
        notes,
        [
            (0, "binary file".to_owned()),
            (1, "diff too large (+6000 -12)".to_owned()),
            (2, "file mode changed".to_owned()),
            (3, "empty file added".to_owned()),
            (4, "renamed without changes".to_owned()),
        ]
    );
    for r in rows.iter().filter(|r| r.kind == RowKind::Note) {
        assert_eq!(r.line.spans[0].style, style::muted());
    }
    assert_eq!(rows.len(), 10);
}

#[test]
fn omitted_files_are_said_after_the_last_file() {
    let diff = TaskDiff { files_omitted: 2, untracked_omitted: 7, ..diff_of(vec![file("a", FileStatus::Added)]) };
    let rows = diff_rows(&diff, 60, &none(), &none());
    let tail: Vec<_> = rows.iter().rev().take(2).rev().map(|r| (r.file, text(&r.line).trim().to_owned())).collect();
    assert_eq!(tail, [(0, "… and 2 more files".to_owned()), (0, "… and 7 more untracked files".to_owned())]);
    assert!(rows.iter().all(|r| r.line.width() == 60));
    assert!(diff_rows(&diff_of(vec![file("a", FileStatus::Added)]), 60, &none(), &none()).iter().all(|r| !text(&r.line).contains("more")));
}

#[test]
fn line_rows_have_gutters_markers_and_backgrounds() {
    let f = DiffFile {
        hunks: vec![hunk(vec![
            dl(LineKind::Context, Some(9), Some(9), "ctx"),
            dl(LineKind::Removed, Some(10), None, "old"),
            dl(LineKind::Added, None, Some(10), "new"),
            dl(LineKind::NoNewline, None, None, ""),
        ])],
        ..file("f.rs", FileStatus::Modified)
    };
    let rows = diff_rows(&diff_of(vec![f]), 40, &none(), &none());
    let kinds: Vec<_> = rows.iter().map(|r| r.kind).collect();
    assert_eq!(kinds, [RowKind::Header, RowKind::Hunk, RowKind::Line, RowKind::Line, RowKind::Line, RowKind::Line]);
    let hunk_row = &rows[1].line;
    assert_eq!(text(hunk_row).trim_end(), "@@ -9,2 +9,2 @@ fn main()");
    assert!(hunk_row.spans.iter().all(|s| s.style.bg == style::diff_hunk().bg && s.style.bg.is_some()));
    let t: Vec<_> = rows[2..].iter().map(|r| text(&r.line).trim_end().to_owned()).collect();
    assert_eq!(t, [" 9  9   ctx", "10    - old", "   10 + new", "        \\ No newline at end of file"]);

    let bgs = |r: &Row| r.line.spans.iter().map(|s| s.style.bg).collect::<Vec<_>>();
    assert!(bgs(&rows[2]).iter().all(Option::is_none), "context rows keep the default background");
    let (add, add_g) = (style::diff_add().bg, style::diff_add_gutter().bg);
    let (rem, rem_g) = (style::diff_remove().bg, style::diff_remove_gutter().bg);
    assert_ne!(add, add_g);
    assert_eq!(bgs(&rows[3]), [rem_g, rem_g, rem, rem, rem]);
    assert_eq!(bgs(&rows[4]), [add_g, add_g, add, add, add]);
    assert!(bgs(&rows[5]).iter().all(Option::is_none));
    assert_eq!(rows[5].line.spans[1].style, style::muted());
    assert!(rows.iter().all(|r| r.line.width() == 40 && r.file == 0));
}

#[test]
fn gutters_take_the_width_of_the_largest_number() {
    let f = DiffFile {
        hunks: vec![
            hunk(vec![dl(LineKind::Added, None, Some(7), "a")]),
            hunk(vec![dl(LineKind::Removed, Some(1234), None, "b")]),
        ],
        ..file("f", FileStatus::Modified)
    };
    let rows = diff_rows(&diff_of(vec![f]), 30, &none(), &none());
    assert_eq!(text(&rows[2].line).trim_end(), "        7 + a");
    assert_eq!(text(&rows[4].line).trim_end(), "1234      - b");
}

#[test]
fn sanitize_expands_tabs_and_shows_control_characters() {
    assert_eq!(sanitize("a\tb", 0, true), "a       b");
    assert_eq!(sanitize("\tx", 3, true), "     x");
    assert_eq!(sanitize("日\tx", 0, true), "日      x");
    assert_eq!(sanitize("\x1b[31mred\r", 0, true), "^[[31mred^M");
    assert_eq!(sanitize("\x7f\u{9b}\u{7}", 0, true), "^?\u{FFFD}^G");
    assert_eq!(clean_path("a\tb\x1b"), "a^Ib^[");
}

/// A file whose lines wrap: CJK, emoji, a tab and an escape sequence.
fn wide_file() -> DiffFile {
    let lines = vec![
        dl(LineKind::Added, None, Some(1), &"日".repeat(70)),
        dl(LineKind::Removed, Some(1), None, &"🚀".repeat(70)),
        dl(LineKind::Context, Some(2), Some(2), &format!("\t{}", "x".repeat(120))),
        dl(LineKind::Added, None, Some(3), &format!("\x1b[31m{}", "y".repeat(200))),
    ];
    DiffFile {
        hunks: vec![Hunk { context: "\x1b]0;title\x07".into(), ..hunk(lines) }],
        ..file("ünï/\x1b[2Jpath.rs", FileStatus::Modified)
    }
}

#[test]
fn every_row_fills_the_pane_exactly() {
    for width in [80, 120] {
        let rows = diff_rows(&diff_of(vec![wide_file()]), width, &none(), &none());
        for r in &rows {
            assert_eq!(r.line.width(), width, "{width}: {:?}", text(&r.line));
            assert!(!text(&r.line).contains('\x1b'), "{width}: {:?}", text(&r.line));
            assert!(!text(&r.line).chars().any(char::is_control));
        }
        let tree = render_tree(&tree_rows(&[wide_file()], "", &none()), &[wide_file()], &none(), Some(0), Some(0), width);
        assert!(tree.iter().all(|l| l.width() == width && !text(l).contains('\x1b')));
    }
}

/// The text column of each row of the line at `index` in the first hunk.
fn wrapped(width: usize, index: usize) -> Vec<String> {
    let rows = diff_rows(&diff_of(vec![wide_file()]), width, &none(), &none());
    let mut seen = 0;
    let mut out = Vec::new();
    let mut started = false;
    for r in rows.iter().filter(|r| r.kind == RowKind::Line) {
        let t = text(&r.line);
        // Gutters are 2 cells each and the marker column 2: text starts at 6.
        let first = !t.get(..4).unwrap_or_default().trim().is_empty();
        if first {
            if started {
                seen += 1;
            }
            started = true;
        }
        if seen == index {
            out.push(r.line.spans[3].content.to_string());
        }
    }
    out
}

#[test]
fn long_lines_wrap_under_the_text_column() {
    // 80 cells leave a 74-cell text column; 120 leave 114.
    assert_eq!(wrapped(80, 0), ["日".repeat(37), "日".repeat(33)]);
    assert_eq!(wrapped(120, 0), ["日".repeat(57), "日".repeat(13)]);
    assert_eq!(wrapped(80, 1), ["🚀".repeat(37), "🚀".repeat(33)]);
    assert_eq!(wrapped(81, 0), ["日".repeat(37), "日".repeat(33)], "a wide glyph that does not fit moves down");
    let tab = wrapped(80, 2);
    assert_eq!(tab[0], format!("{}{}", " ".repeat(8), "x".repeat(66)));
    assert_eq!(tab[1], "x".repeat(54));
    assert_eq!(wrapped(80, 3), [format!("^[[31m{}", "y".repeat(68)), "y".repeat(74), "y".repeat(58)]);
    assert_eq!(wrapped(120, 3), [format!("^[[31m{}", "y".repeat(108)), "y".repeat(92)]);

    let rows = diff_rows(&diff_of(vec![wide_file()]), 80, &none(), &none());
    let cont = rows.iter().filter(|r| r.kind == RowKind::Line).nth(1).unwrap();
    assert!(text(&cont.line).starts_with("      日"), "continuations start under the text column");
    let bgs: Vec<_> = cont.line.spans.iter().map(|s| s.style.bg).collect();
    let (add, add_g) = (style::diff_add().bg, style::diff_add_gutter().bg);
    assert_eq!(bgs, [add_g, add_g, add, add, add], "continuations keep the row background");
}
