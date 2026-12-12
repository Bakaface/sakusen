use super::*;

mod fold;

fn task(id: i64, status: &str) -> TaskInfo {
    TaskInfo { id, status: status.into(), title: format!("t{id}"), ..TaskInfo::default() }
}

fn view(tasks: Vec<TaskInfo>) -> ListView {
    let mut l = ListView::new(false, "p".into(), &config::DisplayOptions::default());
    l.width = 120;
    l.height = 40;
    l.set_tasks(tasks);
    l
}

fn render(l: &mut ListView) -> Vec<Line<'static>> {
    let header = chrome::header(&l.project_name, &[], Vec::new(), l.width);
    l.render(header, None)
}

fn text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

#[test]
fn sorts_tmux_first_and_finished_last() {
    let l = view(vec![task(1, "completed"), task(2, "pending"), task(3, "failed"), task(4, "tmux")]);
    let ids: Vec<i64> = l.tasks.iter().map(|t| t.id).collect();
    assert_eq!(ids, vec![4, 2, 3, 1]);
}

#[test]
fn hides_finished_and_clamps_cursor() {
    let mut l = view(vec![task(1, "completed"), task(2, "pending")]);
    l.set_cursor(1);
    l.show_finished = false;
    l.apply_filter();
    assert_eq!(l.tasks.len(), 1);
    assert_eq!(l.cursor, 0);
}

#[test]
fn status_labels() {
    let mut t = task(1, "running");
    t.current_step = "held".into();
    t.loop_iteration = 2;
    let l = view(vec![]);
    assert_eq!(l.status_text(&t), "● held [L2]");
    let mut tm = task(2, "tmux");
    tm.current_step = "pane".into();
    assert_eq!(l.status_text(&tm), "● pane [T]");
    let mut blocked = task(3, "pending");
    blocked.blocked_by = vec![9];
    assert_eq!(l.status_text(&blocked), "○ blocked");
}

#[test]
fn status_words() {
    let l = view(vec![]);
    let cell = |status: &str, step: &str| {
        let mut t = task(1, status);
        t.current_step = step.into();
        l.status_text(&t)
    };
    assert_eq!(cell("completed", "x"), "✓ done");
    assert_eq!(cell("failed", "broken"), "✗ failed · broken");
    assert_eq!(cell("failed", ""), "✗ failed");
    assert_eq!(cell("merge-failed", "x"), "✗ merge failed");
    assert_eq!(cell("running", ""), "● running");
    assert_eq!(cell("awaiting-approval", "approve"), "◆ review · approve");
    assert_eq!(cell("awaiting-approval", ""), "◆ review");
    assert_eq!(cell("awaiting-children", ""), "⑂ waiting");
    assert_eq!(cell("finalizing", ""), "◔ finalizing");
    assert_eq!(cell("summarizing", ""), "◔ summarizing");
    assert_eq!(cell("summarizing_step", "s"), "◔ summarizing s");
    assert_eq!(cell("summarizing_step", ""), "◔ summarizing step");
    assert_eq!(cell("merge-blocked", ""), "◆ merge blocked");
    assert_eq!(cell("resolving-conflicts", ""), "◆ resolving");
    assert_eq!(cell("init", ""), "◌ starting");
    assert_eq!(cell("pending", ""), "○ pending");
    assert_eq!(cell("weird", ""), "○ weird");
    let mut tmux = task(1, "tmux");
    tmux.effective_status = "tmux".into();
    tmux.current_step = "pane".into();
    assert_eq!(l.status_text(&tmux), "▣ pane · tmux [T]");
    let mut kids = task(1, "awaiting-children");
    kids.waits_on = vec![2];
    assert_eq!(l.status_text(&kids), "⑂ waiting · 1 child");
    kids.waits_on = vec![2, 3];
    assert_eq!(l.status_text(&kids), "⑂ waiting · 2 children");
    let mut busy = task(1, "pending");
    busy.workdir_held_by = 4;
    assert_eq!(l.status_text(&busy), "○ workdir busy #4");
    let mut later = task(1, "pending");
    later.not_before = Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(48));
    assert!(l.status_text(&later).starts_with("○ until "));
    let mut detached = task(1, "running");
    detached.current_step = "s".into();
    detached.worktree_detached = true;
    assert_eq!(l.status_text(&detached), "● s [detached]");
}

#[test]
fn running_rows_show_the_spinner_frame() {
    let mut l = view(vec![]);
    let mut t = task(1, "running");
    t.current_step = "held".into();
    let mut tm = task(2, "tmux");
    tm.current_step = "pane".into();
    for n in [0, 3, 7, 8, 13] {
        l.frame = Some(n);
        let frame = SPINNER.get(n % SPINNER.len()).copied().unwrap_or_default();
        assert_eq!(l.status_text(&t), format!("{frame}held"));
        assert_eq!(l.status_text(&tm), format!("{frame}pane [T]"));
    }
    l.frame = None;
    assert_eq!(l.status_text(&t), "● held");
}

#[test]
fn only_running_rows_animate() {
    let mut l = view(vec![]);
    let mut human = task(1, "tmux");
    human.step_human = true;
    let mut rows: Vec<TaskInfo> =
        ["pending", "init", "awaiting-approval", "merge-blocked", "resolving-conflicts", "completed", "failed"]
            .into_iter()
            .map(|s| task(1, s))
            .collect();
    rows.push(human);
    for t in &rows {
        l.frame = None;
        let still = l.status_text(t);
        l.frame = Some(5);
        assert_eq!(l.status_text(t), still, "{}", t.status);
    }
}

#[test]
fn animation_keeps_the_layout() {
    let mut run = task(1, "running");
    run.current_step = "作業 🚀".into();
    let mut tm = task(2, "tmux");
    tm.current_step = "pane".into();
    let mut l = view(vec![run, tm, task(3, "pending"), task(4, "completed")]);
    l.frame = None;
    let still: Vec<String> = render(&mut l).iter().map(text).collect();
    for k in 0..SPINNER.len() {
        l.frame = Some(k);
        let moving: Vec<String> = render(&mut l).iter().map(text).collect();
        assert_eq!(moving.len(), still.len());
        for (m, s) in moving.iter().zip(&still) {
            assert_eq!(str_width(m), str_width(s));
            let unspun: String =
                m.chars().map(|c| if ('\u{2800}'..='\u{28FF}').contains(&c) { '●' } else { c }).collect();
            assert_eq!(&unspun, s);
        }
    }
}

#[test]
fn deadlocked_pending_reads_and_styles_as_failed() {
    let mut blocked = task(2, "pending");
    blocked.blocked_by = vec![1];
    let l = view(vec![task(1, "failed"), blocked.clone()]);
    assert_eq!(l.status_text(&blocked), "✗ deadlocked");
    let mut l = l;
    let failed = l.tasks.iter().position(|t| t.id == 1).unwrap();
    l.set_cursor(failed);
    let lines = render(&mut l);
    let row = lines.iter().find(|line| text(line).contains("✗ deadlocked")).unwrap();
    let cell = row.spans.iter().find(|s| s.content.contains("deadlocked")).unwrap();
    assert_eq!(cell.style, style::state("failed"));
}

#[test]
fn every_status_fits_the_width() {
    let statuses = [
        "pending", "init", "running", "awaiting-approval", "awaiting-children", "finalizing",
        "summarizing", "summarizing_step", "tmux", "merge-blocked", "resolving-conflicts",
        "completed", "failed", "merge-failed",
    ];
    let tasks: Vec<TaskInfo> = statuses
        .iter()
        .zip(1..)
        .map(|(s, id)| {
            let mut t = task(id, s);
            t.current_step = "a-rather-long-step-name".into();
            t.branch = "feature/some-branch".into();
            t.target_branch = "main".into();
            t.priority = ["low", "medium", "high", "urgent"][usize::try_from(id).unwrap() % 4].into();
            t.waits_on = vec![1, 2];
            t
        })
        .collect();
    for width in [60, 80, 120] {
        let mut l = view(tasks.clone());
        l.width = width;
        l.height = 40;
        let lines = render(&mut l);
        for line in &lines {
            assert!(line.width() <= width, "{width}: {:?}", text(line));
        }
        let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
        assert_eq!(selected.width(), width, "{:?}", text(selected));
    }
}

#[test]
fn layout_lines() {
    let mut l = view(vec![task(7, "pending")]);
    let lines = render(&mut l);
    assert!(text(&lines[0]).starts_with("  作戦  p ─"));
    assert_eq!(text(&lines[1]), "");
    assert!(text(&lines[2]).contains("ID  P  Status"));
    let row = text(&lines[4]);
    assert!(row.starts_with("  7      ○ pending"), "{row:?}");
    assert_eq!(text(&lines[5]), "");
    assert!(text(&lines[6]).contains("q quit"));
}

#[test]
fn scroll_indicator_when_rows_overflow() {
    let mut l = view((1..=12).map(|i| task(i, "pending")).collect());
    l.height = 15;
    let lines = render(&mut l);
    assert!(text(lines.last().unwrap()).ends_with(" · 1-8/12"));
    l.page_down();
    assert_eq!(l.cursor, 4);
}

#[test]
fn footer_keeps_whole_hints_at_80() {
    let mut l = view(vec![task(1, "pending")]);
    l.width = 80;
    let footer = text(render(&mut l).last().unwrap());
    assert!(footer.contains("q quit") && footer.ends_with("ctrl+h help"), "{footer}");
    let full = ["↑/k up", "↓/j down", "enter task info", "l logs", "n new task", "c continue", "s stop", "q quit", "ctrl+h help"];
    for part in footer.trim_start().split(" · ") {
        assert!(full.contains(&part), "{part:?} in {footer:?}");
    }
}

#[test]
fn empty_hints() {
    let mut l = view(vec![]);
    let hint = text(&render(&mut l)[2]);
    assert_eq!(hint, "  No tasks yet. Press n to create one, or :RunTask <workflow>.");
    let mut g = ListView::new(true, String::new(), &config::DisplayOptions::default());
    g.width = 120;
    g.set_tasks(vec![]);
    let hint = text(&render(&mut g)[2]);
    assert_eq!(hint, format!("  No tasks yet. Run {} tui inside a project to create one.", domain::instance::binary_name()));
}

#[test]
fn truncation() {
    assert_eq!(truncate_or_pad("abcdefgh", 6), "abc...");
    assert_eq!(truncate_or_pad("abcd", 3), "abc");
    assert_eq!(truncate_or_pad("ab", 4), "ab  ");
    assert_eq!(truncate_or_pad("日本語のタイトル", 8), "日本 ...");
    assert_eq!(truncate_or_pad("日本語", 6), "日本語");
    assert_eq!(truncate_or_pad("日本語", 5), "日...");
    for width in 0..12 {
        for s in ["日本語のタイトル", "🚀 deploy 🚀", "abc"] {
            assert_eq!(str_width(&truncate_or_pad(s, width)), width, "{s:?} at {width}");
        }
    }
}

fn at(secs: i64) -> TaskInfo {
    let now = jiff::Timestamp::from_second(1_000_000_000).unwrap();
    TaskInfo { created_at: now - jiff::SignedDuration::from_secs(secs), ..TaskInfo::default() }
}

#[test]
fn age_cells() {
    let now = jiff::Timestamp::from_second(1_000_000_000).unwrap();
    let cases = [(0, "0s"), (59, "59s"), (60, "1m"), (3599, "59m"), (3600, "1h"), (86_399, "23h"), (86_400, "1d"), (-30, "0s")];
    for (secs, want) in cases {
        assert_eq!(age_cell(&at(secs), now), want, "{secs}");
    }
}

#[test]
fn step_cells() {
    let mut l = view(vec![]);
    l.step_counts = BTreeMap::from([("three".to_owned(), 3), ("none".to_owned(), 0)]);
    let cell = |status: &str, workflow: &str, index: i64, started: bool| {
        let mut t = task(1, status);
        t.workflow = workflow.into();
        t.step_index = index;
        t.started_at = started.then(jiff::Timestamp::now);
        l.step_cell(&t)
    };
    assert_eq!(cell("running", "unknown", 0, true), "-");
    assert_eq!(cell("running", "dynamic:4", 0, true), "-");
    assert_eq!(cell("running", "none", 0, true), "-");
    assert_eq!(cell("completed", "three", 0, true), "3/3");
    assert_eq!(cell("pending", "three", 0, false), "0/3");
    assert_eq!(cell("init", "three", 0, false), "0/3");
    assert_eq!(cell("running", "three", 1, true), "2/3");
    assert_eq!(cell("failed", "three", 2, true), "3/3");
    assert_eq!(cell("running", "three", 9, true), "3/3");
    let mut t = task(1, "running");
    t.workflow = "three".into();
    t.started_at = Some(jiff::Timestamp::now());
    l.global = true;
    assert_eq!(l.step_cell(&t), "-", "another project may define it otherwise");
}

fn header_cells(lines: &[Line]) -> Vec<String> {
    text(&lines[2]).split_whitespace().map(str::to_owned).collect()
}

#[test]
fn step_and_age_columns_drop_age_first() {
    let mut t = task(1, "running");
    t.workflow = "w".into();
    t.current_step = "a-rather-long-step-name".into();
    t.created_at = jiff::Timestamp::now();
    let mut l = view(vec![t]);
    l.step_counts = BTreeMap::from([("w".to_owned(), 2)]);
    let at_width = |l: &mut ListView, width| {
        l.width = width;
        let lines = render(l);
        for line in &lines {
            assert!(line.width() <= width, "{width}: {:?}", text(line));
        }
        header_cells(&lines)
    };
    assert_eq!(at_width(&mut l, 120), ["ID", "P", "Status", "Step", "Age", "Activity", "Title"]);
    let row = text(&render(&mut l)[4]);
    assert!(row.contains(" 1/2 ") && row.contains(" 0s "), "{row:?}");
    // ID 3, P 2, Status 26, spacing 5: Step needs 6 more, Age 5 more, Activity 10 more.
    assert_eq!(at_width(&mut l, 36 + 6 + 5 + 10 + 15), ["ID", "P", "Status", "Step", "Age", "Activity", "Title"]);
    assert_eq!(at_width(&mut l, 36 + 6 + 5 + 10 + 14), ["ID", "P", "Status", "Step", "Age", "Title"]);
    assert_eq!(at_width(&mut l, 36 + 6 + 5 + 14), ["ID", "P", "Status", "Step", "Title"]);
    assert_eq!(at_width(&mut l, 36 + 6 + 14), ["ID", "P", "Status", "Title"]);
}

fn body(lines: &[Line]) -> Vec<String> {
    lines.iter().skip(4).take_while(|l| !text(l).is_empty()).map(text).collect()
}

#[test]
fn group_headings() {
    let mut l = view(vec![task(1, "completed"), task(2, "pending"), task(3, "tmux")]);
    let rows = body(&render(&mut l));
    assert_eq!(rows.len(), 6, "{rows:?}");
    assert_eq!([&rows[0], &rows[2], &rows[4]], ["  tmux", "  active", "  finished"]);
    assert_eq!(l.selected().map(|t| t.id), Some(3), "the cursor sits on a row");
    let lines = render(&mut l);
    let heading = lines.iter().find(|line| text(line) == "  active").unwrap();
    assert_eq!(heading.style, style::subtle());

    let mut one = view(vec![task(1, "pending"), task(2, "pending")]);
    assert!(body(&render(&mut one)).iter().all(|r| r.contains("○ pending")));

    l.branch_view = true;
    l.apply_filter();
    assert!(!body(&render(&mut l)).iter().any(|r| r.trim() == "active"), "none in branch view");

    let mut hidden = view(vec![task(1, "completed"), task(2, "pending")]);
    hidden.show_finished = false;
    hidden.apply_filter();
    assert_eq!(body(&render(&mut hidden)).len(), 1);
}

#[test]
fn scrolling_with_headings_keeps_cursor_and_height() {
    let mut tasks: Vec<TaskInfo> = (1..=10).map(|i| task(i, "completed")).collect();
    tasks.extend((11..=20).map(|i| task(i, "pending")));
    let mut l = view(tasks);
    l.height = 15;
    let visible = l.visible_rows();
    for step in 0..25 {
        let lines = render(&mut l);
        assert!(lines.len() <= l.height, "{step}");
        let shown = body(&lines);
        assert!(shown.len() <= visible);
        assert!(shown.iter().any(|r| r.contains(&format!(" {} ", l.tasks[l.cursor].id))), "{step}: {shown:?}");
        let footer = text(lines.last().unwrap());
        let task_rows = shown.iter().filter(|r| r.contains('○') || r.contains('✓')).count();
        let range = footer.rsplit(" · ").next().unwrap().to_owned();
        let (a, rest) = range.split_once('-').unwrap();
        let (b, total) = rest.split_once('/').unwrap();
        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        assert_eq!(b + 1 - a, task_rows, "{range}");
        assert_eq!(total, "20");
        l.move_down();
    }
    assert_eq!(l.cursor, 19);
    l.goto_top();
    assert_eq!(text(&render(&mut l)[4]), "  active", "the first heading shows at the top");
    l.goto_index(10);
    assert_eq!(l.selected().map(|t| t.id), Some(10));
    let shown = body(&render(&mut l));
    let at = shown.iter().position(|r| r.contains(" 10 ")).unwrap();
    assert_eq!(shown.get(at - 1).map(String::as_str), Some("  finished"), "{shown:?}");

    l.goto_bottom();
    let lines = render(&mut l);
    assert!(lines.len() <= l.height);
    assert_eq!(l.selected().map(|t| t.id), Some(1));
    assert!(body(&lines).iter().any(|r| r.contains(" 1 ")), "G shows the last row");
    assert!(text(lines.last().unwrap()).ends_with("-20/20"), "{:?}", text(lines.last().unwrap()));
    let half = l.half_page();
    l.page_up();
    assert_eq!(l.cursor, 19 - half);
    let lines = render(&mut l);
    assert!(body(&lines).len() <= visible && lines.len() <= l.height);
    assert!(body(&lines).iter().any(|r| r.contains(&format!(" {} ", l.tasks[l.cursor].id))));
    l.page_down();
    assert_eq!(l.cursor, 19);
}

#[test]
fn search_state_recomputes_on_refresh() {
    let mut alpha = task(1, "pending");
    alpha.title = "alpha one".into();
    let mut beta = task(2, "pending");
    beta.title = "alpha two".into();
    let mut l = view(vec![alpha.clone(), beta.clone(), task(3, "pending")]);
    l.search_and_jump("ALPHA", true);
    assert!(l.has_active_search());
    assert_eq!(l.matched.len(), 2);
    l.next_match(false);
    let current = l.matched[l.current_match];
    assert_eq!(l.tasks[current].id, 1);
    let footer = text(render(&mut l).last().unwrap());
    assert!(footer.starts_with("  /ALPHA [2/2]  n next match"), "{footer}");
    l.set_tasks(vec![alpha.clone(), task(3, "pending")]);
    assert_eq!((l.matched.len(), l.current_match), (1, 0));
    assert_eq!(l.tasks[l.matched[0]].id, 1);
    alpha.title = "gone".into();
    l.set_tasks(vec![alpha, task(3, "pending")]);
    assert!(!l.has_active_search() && l.matched.is_empty());
    let footer = text(render(&mut l).last().unwrap());
    assert!(footer.contains("n new task"), "{footer}");
    l.search_and_jump("nothing", true);
    assert!(!l.has_active_search(), "a search without matches is not active");
}

#[test]
fn refresh_keeps_the_current_match_on_its_task() {
    let titled = |id: i64, title: &str| TaskInfo { title: title.into(), ..task(id, "pending") };
    let mut l = view(vec![titled(3, "alpha"), titled(2, "beta"), titled(1, "alpha")]);
    l.search_and_jump("alpha", true);
    assert_eq!(l.tasks[l.matched[l.current_match]].id, 3);
    l.set_tasks(vec![titled(4, "alpha"), titled(3, "alpha"), titled(2, "beta"), titled(1, "alpha")]);
    assert_eq!(l.tasks[l.matched[l.current_match]].id, 3, "a new row above does not move the match");
    let footer = text(render(&mut l).last().unwrap());
    assert!(footer.starts_with("  /alpha [2/3]"), "{footer}");
}

/// The display column where the title starts on a plain row.
fn title_column(line: &Line, title_start: &str) -> usize {
    let full = text(line);
    let byte = full.find(title_start).unwrap();
    str_width(full.get(..byte).unwrap_or_default())
}

#[test]
fn wide_titles_keep_columns_aligned() {
    let titles = ["日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます、終わりはまだ見えません", "🚀 deploy 🚀", "plain title"];
    let tasks: Vec<TaskInfo> = titles
        .iter()
        .zip(1..)
        .map(|(title, id)| TaskInfo { id, status: "pending".into(), title: (*title).into(), ..TaskInfo::default() })
        .collect();
    for width in [80, 120] {
        let mut l = view(tasks.clone());
        l.width = width;
        l.set_cursor(2);
        let lines = render(&mut l);
        for line in &lines {
            assert!(line.width() <= width, "{width}: {:?}", text(line));
        }
        let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
        assert_eq!(selected.width(), width);
        let cols: Vec<usize> = titles
            .iter()
            .map(|t| {
                let first: String = t.chars().take(2).collect();
                let line = lines.iter().find(|l| text(l).contains(&first)).unwrap();
                title_column(line, &first)
            })
            .collect();
        let header = title_column(&lines[2], "Title");
        assert!(cols.iter().all(|c| *c == header), "{width}: {cols:?} vs {header}");
        let long = lines.iter().find(|l| text(l).contains("日本")).unwrap();
        assert!(text(long).trim_end().ends_with("..."), "{:?}", text(long));
    }
}

fn child(id: i64, status: &str, fanout: Option<i64>, follow: Option<i64>) -> TaskInfo {
    TaskInfo {
        fanout_parent: fanout.map(|p| proto::task::FanoutParentInfo { task_id: p, step: "s".into(), item: format!("i{id}") }),
        follow_up_of: follow,
        ..task(id, status)
    }
}

#[test]
fn subtrees_stay_in_their_root_group() {
    let tasks = vec![
        task(1, "completed"),
        child(2, "running", Some(1), None),
        child(3, "pending", None, Some(1)),
        child(4, "pending", None, Some(3)),
        task(5, "pending"),
    ];
    let mut l = view(tasks);
    let rows = body(&render(&mut l));
    let shown: Vec<String> = rows.iter().map(|r| r.trim_end().to_owned()).collect();
    assert_eq!(shown[0], "  active");
    assert!(shown[1].ends_with(" t5"), "{shown:?}");
    assert_eq!(shown[2], "  finished");
    assert!(shown[3].ends_with(" t1"), "{shown:?}");
    assert!(shown[4].ends_with(" ├═t2"), "{shown:?}");
    assert!(shown[5].ends_with(" └┄t3"), "{shown:?}");
    assert!(shown[6].ends_with("   └┄t4"), "{shown:?}");
    assert_eq!(shown.len(), 7);
    assert_eq!(l.tasks.iter().map(|t| t.id).collect::<Vec<_>>(), vec![5, 1, 2, 3, 4]);
    l.set_cursor(1);
    l.move_down();
    assert_eq!(l.selected().map(|t| t.id), Some(2), "down from the parent selects its first child");
    let lines = render(&mut l);
    let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
    assert!(text(selected).trim_end().ends_with("├═t2"), "{:?}", text(selected));

    l.show_finished = false;
    l.apply_filter();
    let shown: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
    assert_eq!(shown.len(), 4, "one group, no headings: {shown:?}");
    assert!(shown.iter().any(|r| r.ends_with(" t2")), "a hidden parent leaves a root: {shown:?}");
    assert!(shown.iter().any(|r| r.ends_with(" t3")) && shown.iter().any(|r| r.ends_with(" └┄t4")), "{shown:?}");
}

#[test]
fn connectors_carry_their_edge_style() {
    let mut l = view(vec![task(1, "pending"), child(2, "pending", Some(1), None), child(3, "pending", None, Some(1))]);
    l.set_cursor(0);
    let lines = render(&mut l);
    let span = |glyph: &str| {
        lines.iter().flat_map(|l| l.spans.iter()).find(|s| s.content.contains(glyph)).map(|s| s.style).unwrap()
    };
    assert_eq!(span("├═"), style::accent());
    assert_eq!(span("└┄"), style::active());
}

#[test]
fn branch_view_merges_relation_edges() {
    let mut parent = task(1, "pending");
    parent.branch = "p".into();
    let mut owned = child(3, "pending", Some(1), None);
    owned.branch = "c".into();
    owned.target_branch = "q".into();
    let mut other = task(2, "pending");
    other.branch = "q".into();
    let mut l = view(vec![parent, other, owned, child(4, "pending", None, Some(1))]);
    l.branch_view = true;
    l.show_branch = true;
    l.apply_filter();
    let shown: Vec<String> = body(&render(&mut l)).iter().map(|r| r.trim_end().to_owned()).collect();
    assert_eq!(l.tasks.iter().map(|t| t.id).collect::<Vec<_>>(), vec![2, 3, 1, 4]);
    assert!(shown[1].contains("│ └─c "), "the branch edge wins: {shown:?}");
    assert!(shown[3].contains("  └┄ "), "{shown:?}");
    assert!(!shown.iter().any(|r| r.contains("t4") && r.contains("┄t4")), "no title connector: {shown:?}");
}

#[test]
fn deep_wide_titles_keep_the_width() {
    let titles = ["日本語のタイトルがとても長いですね、本当に長いタイトルですよ、まだまだ続きます", "🚀 deploy 🚀 and some more words to make it long enough", "plain"];
    let mut tasks = vec![task(1, "pending")];
    for id in 2..=14 {
        let mut t = child(id, "pending", None, Some(id - 1));
        t.title = titles[usize::try_from(id).unwrap() % 3].into();
        tasks.push(t);
    }
    for width in [60, 80, 120] {
        let mut l = view(tasks.clone());
        l.width = width;
        for cursor in [0, 6, 13] {
            l.set_cursor(cursor);
            let lines = render(&mut l);
            let header = title_column(&lines[2], "Title");
            for line in &lines {
                assert!(line.width() <= width, "{width}: {:?}", text(line));
            }
            for line in lines.iter().skip(4).take(14).filter(|l| l.style != style::selected()) {
                let full = text(line);
                assert_eq!(line.width(), lines[2].width(), "{width}: {full:?}");
                if let Some(at) = full.find(['└', '│']) {
                    assert!(str_width(full.get(..at).unwrap()) >= header, "{width}: {full:?}");
                }
            }
            let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
            assert_eq!(selected.width(), width);
        }
        // The indent takes no columns from the others.
        let flat: Vec<TaskInfo> = tasks.iter().cloned().map(|t| TaskInfo { follow_up_of: None, ..t }).collect();
        let mut f = view(flat);
        f.width = width;
        assert_eq!(text(&render(&mut f)[2]), text(&render(&mut l)[2]), "{width}");
        if width == 120 {
            continue;
        }
        let lines = render(&mut l);
        let cut = lines.iter().find(|l| text(l).contains("└┄日本")).unwrap();
        assert!(text(cut).trim_end().ends_with("..."), "{:?}", text(cut));
    }
}

#[test]
fn deep_branch_view_rows_fit_the_screen() {
    let mut tasks = Vec::new();
    for id in 1..=8 {
        let mut t = child(id, "pending", None, (id > 1).then(|| id - 1));
        t.branch = format!("sakusen/{id}-a-rather-long-branch-name");
        t.title = "日本語のタイトル 🚀 and more".into();
        tasks.push(t);
    }
    for width in [60, 80, 120] {
        let mut l = view(tasks.clone());
        l.width = width;
        l.branch_view = true;
        l.show_branch = true;
        l.apply_filter();
        for cursor in [0, 7] {
            l.set_cursor(cursor);
            let lines = render(&mut l);
            for line in &lines {
                assert!(line.width() <= width, "{width}: {:?}", text(line));
            }
            for line in lines.iter().skip(4).take(8) {
                assert_eq!(line.width(), width, "{width}: {:?}", text(line));
                if width < 120 {
                    assert!(text(line).trim_end().ends_with("..."), "{width}: {:?}", text(line));
                }
            }
        }
    }
}

#[test]
fn tree_rows_number_and_search_in_tree_order() {
    let tasks = vec![task(1, "pending"), child(2, "pending", Some(1), None), child(3, "pending", None, Some(1)), child(4, "pending", None, Some(3)), task(5, "pending")];
    let mut l = view(tasks);
    l.show_line_numbers = true;
    let rows = body(&render(&mut l));
    let leads: Vec<(String, String)> = rows
        .iter()
        .map(|r| {
            let mut words = r.split_whitespace();
            (words.next().unwrap_or("").to_owned(), r.trim_end().rsplit(' ').next().unwrap_or("").to_owned())
        })
        .collect();
    let want = [("1", "t5"), ("2", "t1"), ("3", "├═t2"), ("4", "└┄t3"), ("5", "└┄t4")];
    assert_eq!(leads, want.map(|(n, t)| (n.to_owned(), t.to_owned())), "{rows:?}");

    l.set_cursor(0);
    l.search_and_jump("t4", true);
    assert_eq!(l.selected().map(|t| t.id), Some(4));
    let lines = render(&mut l);
    let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
    assert_eq!(selected.width(), l.width);
    assert!(text(selected).trim_end().ends_with("  └┄t4"), "{:?}", text(selected));

    l.search_and_jump("t", true);
    let mut seen = Vec::new();
    for _ in 0..5 {
        seen.push(l.selected().map_or(0, |t| t.id));
        l.next_match(false);
    }
    assert_eq!(seen, vec![4, 5, 1, 2, 3], "matches follow the tree order from the cursor");
}

#[test]
fn sparkline_flat_spiky_and_empty() {
    assert_eq!(sparkline(&[0; 16]), "▁▁▁▁▁▁▁▁");
    assert_eq!(sparkline(&[]), "        ");
    assert_eq!(sparkline(&[5]), "       █");
    assert_eq!(sparkline(&[0, 0, 0]), "      ▁▁");
    // Pairs start from the newest sample, so the odd one out is the oldest.
    assert_eq!(sparkline(&[9, 1, 0]), "      █▂");
    // One busy pair among quiet ones: the spike tops out, a trickle still stands above flat.
    assert_eq!(sparkline(&[0, 0, 0, 1, 40, 30, 0, 0]), "    ▁▂█▁");
    // Only the newest 16 samples count.
    let mut long = vec![1000; 4];
    long.extend([1; 16]);
    assert_eq!(sparkline(&long), "████████");
    assert_eq!(sparkline(&[u32::MAX; 16]), "████████");
    for samples in [&[][..], &[3], &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]] {
        assert_eq!(str_width(&sparkline(samples)), 8);
    }
}

fn activity_cell(lines: &[Line], id: i64) -> String {
    let header = text(&lines[2]);
    let start = header.find("Activity").unwrap();
    let row = lines.iter().skip(4).map(text).find(|r| r.trim_start().starts_with(&format!("{id} "))).unwrap();
    // The cells before Activity are single-width here, so chars line up with columns.
    let col = header.get(..start).unwrap().chars().count();
    row.chars().skip(col).take(8).collect()
}

#[test]
fn activity_column_shows_running_rows_only() {
    let mut l = view(vec![task(1, "running"), task(2, "running"), task(3, "pending")]);
    l.activity = BTreeMap::from([(1, vec![0, 0, 4, 4]), (3, vec![9])]);
    let lines = render(&mut l);
    assert!(header_cells(&lines).contains(&"Activity".to_owned()));
    assert_eq!(activity_cell(&lines, 1), "      ▁█");
    assert_eq!(activity_cell(&lines, 2), "        ", "no data");
    assert_eq!(activity_cell(&lines, 3), "        ", "not running");
    let row = lines.iter().find(|line| text(line).contains("▁█")).unwrap();
    let cell = row.spans.iter().find(|s| s.content.contains('█')).unwrap();
    assert_eq!(cell.style, style::state("running"));
    // The plain path of a highlighted row draws the same cells.
    for cursor in 0..3 {
        l.set_cursor(cursor);
        let lines = render(&mut l);
        assert_eq!(activity_cell(&lines, 1), "      ▁█", "cursor {cursor}");
        assert_eq!(activity_cell(&lines, 2), "        ", "cursor {cursor}");
        assert_eq!(activity_cell(&lines, 3), "        ", "cursor {cursor}");
    }
}

#[test]
fn activity_column_needs_a_running_row() {
    let mut l = view(vec![task(1, "pending"), task(2, "completed")]);
    l.activity = BTreeMap::from([(1, vec![3])]);
    assert!(!header_cells(&render(&mut l)).contains(&"Activity".to_owned()));
}

#[test]
fn activity_off_renders_as_without_the_column() {
    let mut run = task(1, "running");
    run.current_step = "作業 🚀".into();
    let tasks = vec![run, task(2, "pending"), task(3, "completed")];
    let mut without = view(tasks.clone());
    without.show_activity = false;
    let want: Vec<String> = render(&mut without).iter().map(text).collect();
    let mut off = view(tasks);
    off.show_activity = false;
    off.activity = BTreeMap::from([(1, vec![1, 2, 3])]);
    let lines = render(&mut off);
    assert_eq!(lines.iter().map(text).collect::<Vec<_>>(), want);
    assert_eq!(header_cells(&lines), ["ID", "P", "Status", "Step", "Age", "Title"]);
    // The same widths as a list with nothing running, where the column never shows.
    let mut idle = view(vec![task(1, "pending"), task(2, "pending"), task(3, "completed")]);
    assert_eq!(str_width(&text(&lines[2])), str_width(&text(&render(&mut idle)[2])));
}

#[test]
fn activity_rows_fit_the_width() {
    let mut run = task(1, "running");
    run.title = "長いタイトル 🚀 with a fairly long tail of words".into();
    let mut other = task(2, "running");
    other.title = "plain".into();
    for width in [40, 60, 80, 120] {
        let mut l = view(vec![run.clone(), other.clone(), task(3, "pending")]);
        l.activity = BTreeMap::from([(1, vec![1, 9, 0, 3]), (2, vec![0])]);
        l.width = width;
        for cursor in [0, 1] {
            l.set_cursor(cursor);
            for line in &render(&mut l) {
                assert!(line.width() <= width, "{width}: {:?}", text(line));
            }
        }
    }
}

fn column_fixture(global: bool) -> ListView {
    column_fixture_with(global, &config::DisplayOptions::default())
}

fn column_fixture_with(global: bool, options: &config::DisplayOptions) -> ListView {
    let mut run = TaskInfo { title: "alpha".into(), ..task(1, "running") };
    run.workflow = "w".into();
    run.current_step = "a-step".into();
    run.created_at = jiff::Timestamp::now();
    let idle = TaskInfo { title: "beta".into(), created_at: jiff::Timestamp::now(), ..task(2, "pending") };
    let mut l = ListView::new(global, "p".into(), options);
    l.width = 120;
    l.height = 40;
    l.step_counts = BTreeMap::from([("w".to_owned(), 2)]);
    l.set_tasks(vec![run, idle]);
    l
}

type Hide = fn(&mut ListView);

const HIDES: [(&str, Hide); 5] = [
    ("P", |l| l.show_priority = false),
    ("Project", |l| l.show_project = false),
    ("Status", |l| l.show_status = false),
    ("Step", |l| l.show_step = false),
    ("Age", |l| l.show_age = false),
];

/// The header's Title start, after checking every row's title starts there
/// and no line overflows.
fn aligned_title_start(l: &mut ListView) -> usize {
    let lines = render(l);
    for line in &lines {
        assert!(line.width() <= l.width, "{:?}", text(line));
    }
    let selected = lines.iter().find(|line| line.style == style::selected()).unwrap();
    assert_eq!(selected.width(), l.width);
    assert_eq!(lines[2].width(), l.width, "header fills the width: {:?}", text(&lines[2]));
    let header = title_column(&lines[2], "Title");
    for title in ["alpha", "beta"] {
        let row = lines.iter().find(|line| text(line).contains(title)).unwrap();
        assert_eq!(title_column(row, title), header, "{title}: {:?} vs {:?}", text(row), text(&lines[2]));
    }
    header
}

#[test]
fn each_column_option_hides_its_column_and_widens_title() {
    let all = ["ID", "P", "Project", "Status", "Step", "Age", "Activity", "Title"];
    let mut on = column_fixture(true);
    assert_eq!(header_cells(&render(&mut on)), all);
    let start = aligned_title_start(&mut on);
    for (name, hide) in HIDES {
        let mut l = column_fixture(true);
        hide(&mut l);
        let want: Vec<&str> = all.iter().copied().filter(|c| *c != name).collect();
        assert_eq!(header_cells(&render(&mut l)), want, "{name}");
        let hidden_start = aligned_title_start(&mut l);
        assert!(hidden_start < start, "{name}: {hidden_start} vs {start}");
        // The header's cells are left-aligned, so a cell's width is the gap
        // to the next cell's start; hiding it moves Title left by that gap.
        let cells = header_cells(&render(&mut on));
        let at = cells.iter().position(|c| c == name).unwrap();
        let header = render(&mut on).remove(2);
        let gap = title_column(&header, &format!(" {}", cells[at + 1])) - title_column(&header, &format!(" {name}"));
        assert_eq!(start - hidden_start, gap, "{name}");
    }
    let mut none = column_fixture(true);
    for (_, hide) in HIDES {
        hide(&mut none);
    }
    assert_eq!(header_cells(&render(&mut none)), ["ID", "Activity", "Title"]);
    aligned_title_start(&mut none);
    none.show_activity = false;
    assert_eq!(header_cells(&render(&mut none)), ["ID", "Title"]);
    aligned_title_start(&mut none);
}

#[test]
fn hidden_columns_keep_alignment_with_line_numbers_on() {
    for (name, hide) in HIDES {
        let mut l = column_fixture(true);
        l.show_line_numbers = true;
        hide(&mut l);
        assert!(!header_cells(&render(&mut l)).contains(&name.to_owned()));
        aligned_title_start(&mut l);
    }
}

#[test]
fn project_shows_only_in_the_global_view() {
    let mut local = column_fixture(false);
    assert!(local.show_project);
    assert!(!header_cells(&render(&mut local)).contains(&"Project".to_owned()));
    let mut global = column_fixture(true);
    global.show_project = false;
    assert!(!header_cells(&render(&mut global)).contains(&"Project".to_owned()));
}

#[test]
fn hidden_step_leaves_room_for_age_and_activity() {
    let mut l = column_fixture(false);
    l.show_step = false;
    assert_eq!(header_cells(&render(&mut l)), ["ID", "P", "Status", "Age", "Activity", "Title"]);
    l.show_age = false;
    assert_eq!(header_cells(&render(&mut l)), ["ID", "P", "Status", "Activity", "Title"]);
}

type TurnOff = fn(&mut config::DisplayOptions);

#[test]
fn each_display_option_seeds_its_own_column() {
    let all = ["ID", "P", "Project", "Status", "Step", "Age", "Activity", "Title"];
    let off: [(&str, TurnOff); 5] = [
        ("P", |o| o.priority = false),
        ("Project", |o| o.project = false),
        ("Status", |o| o.status = false),
        ("Step", |o| o.step = false),
        ("Age", |o| o.age = false),
    ];
    for (name, turn_off) in off {
        let mut options = config::DisplayOptions::default();
        turn_off(&mut options);
        let mut l = column_fixture_with(true, &options);
        let want: Vec<&str> = all.iter().copied().filter(|c| *c != name).collect();
        assert_eq!(header_cells(&render(&mut l)), want, "{name}");
    }
}
