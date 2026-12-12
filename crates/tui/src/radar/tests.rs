use super::*;

fn contact(id: i64, kind: Kind, step: &str, progress: &str, range: f64) -> Contact {
    Contact { id, kind, step: step.to_owned(), progress: progress.to_owned(), range, activity: None }
}

fn task(id: i64, status: &str, step_index: i64) -> TaskInfo {
    TaskInfo { id, status: status.into(), workflow: "w".into(), step_index, current_step: "impl".into(), ..TaskInfo::default() }
}

fn list(tasks: Vec<TaskInfo>) -> ListView {
    let mut l = ListView::new(false, "p".into(), &config::DisplayOptions::default());
    l.step_counts.insert("w".into(), 5);
    l.set_tasks(tasks);
    l
}

fn text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn all_text(lines: &[Line]) -> String {
    lines.iter().map(text).collect::<Vec<_>>().join("\n")
}

/// Every non-blank character drawn in `style`.
fn chars_in(lines: &[Line], style: Style) -> String {
    lines
        .iter()
        .flat_map(|l| &l.spans)
        .filter(|s| s.style == style)
        .flat_map(|s| s.content.chars())
        .filter(|c| *c != ' ')
        .collect()
}

fn is_braille(c: char) -> bool {
    ('\u{2801}'..='\u{28FF}').contains(&c)
}

fn has_braille(lines: &[Line]) -> bool {
    lines.iter().any(|l| text(l).chars().any(is_braille))
}

#[test]
fn bearing_is_deterministic_and_spread() {
    let all: Vec<f64> = (1..=20).map(bearing).collect();
    for (i, b) in all.iter().enumerate() {
        assert_eq!(*b, bearing(i as i64 + 1));
        assert!((0.0..1.0).contains(b), "{b}");
        for other in all.iter().skip(i + 1) {
            assert!((b - other).abs() > 1e-9);
        }
    }
}

#[test]
fn colliding_labels_are_nudged_clockwise() {
    let (cols, rows) = (45, 22);
    let base = |id| place(&[(id, 0.9)], cols, rows)[0];
    let (a, b) = (1..200)
        .flat_map(|a| (a + 1..200).map(move |b| (a, b)))
        .find(|&(a, b)| base(a).collides(&base(b)))
        .expect("a colliding pair");
    let placed = place(&[(a, 0.9), (b, 0.9)], cols, rows);
    assert_eq!(placed[0], base(a), "the earlier ID keeps its place");
    assert!(!placed[0].collides(&placed[1]));
    let turned = (placed[1].bearing - bearing(b)).rem_euclid(1.0);
    assert!(turned > 0.0 && turned < 1.0, "the later ID is nudged clockwise");
    assert_eq!(placed, place(&[(a, 0.9), (b, 0.9)], cols, rows));
}

#[test]
fn range_follows_step_progress() {
    assert!((range(Some((1, 5))) - 0.9).abs() < 1e-9);
    let mut last = range(Some((1, 5)));
    for k in 2..=5 {
        let r = range(Some((k, 5)));
        assert!(r < last, "step {k}");
        last = r;
    }
    assert!(range(Some((5, 5))) > 0.0);
    assert_eq!(range(Some((9, 5))), range(Some((5, 5))));
    assert_eq!(range(Some((0, 5))), range(Some((1, 5))));
    assert_eq!(range(None), 0.55);
    assert_eq!(range(Some((1, 0))), 0.55);
}

#[test]
fn contacts_take_running_and_waiting_tasks_with_progress() {
    let waiting = TaskInfo { step_human: true, ..task(4, "tmux", 0) };
    let l = list(vec![task(3, "running", 2), waiting, task(5, "pending", 0), task(6, "completed", 4)]);
    let c = contacts(&l);
    let got: Vec<(i64, Kind, &str)> = c.iter().map(|c| (c.id, c.kind, c.progress.as_str())).collect();
    assert_eq!(got, vec![(3, Kind::Running, "3/5"), (4, Kind::Waiting, "1/5")]);
    assert_eq!(c[0].range, range(Some((3, 5))));
    assert_eq!(Kind::Running.glyph(), "◆");
    assert_eq!(Kind::Waiting.glyph(), "◇");
}

#[test]
fn brightness_peaks_with_activity_and_decays_with_age() {
    assert_eq!(peak(None), 2);
    assert_eq!(peak(Some(&[9, 9, 0, 0, 0, 0])), 1, "only the newest four count");
    assert_eq!(peak(Some(&[1, 2])), 2);
    assert_eq!(peak(Some(&[5, 5, 5])), 3);
    for p in 0..=3 {
        assert_eq!(level(p, 0), p);
        assert_eq!(level(p, TURN_FRAMES - 1), p.saturating_sub(3));
    }
    assert!(level(3, 10) < level(3, 0));
    let b = bearing(7);
    let pass = (b * TURN_FRAMES as f64).floor() as usize;
    assert_eq!(age(b, pass), 0);
    assert_eq!(age(b, pass + TURN_FRAMES), 0);
    let flat = blip_style(Kind::Running, Some(&[0, 0, 0, 0]), b, Some(pass));
    let busy = blip_style(Kind::Running, Some(&[20, 20, 20, 20]), b, Some(pass));
    assert_eq!(flat, style::muted());
    assert_eq!(busy, style::active().add_modifier(Modifier::BOLD));
    let late = blip_style(Kind::Running, Some(&[20, 20, 20, 20]), b, Some(pass + 30));
    assert_eq!(late, style::subtle());
}

#[test]
fn waiting_blips_blink_amber() {
    let amber = style::accent().add_modifier(Modifier::BOLD);
    let styles: Vec<Style> = (0..4).map(|i| blip_style(Kind::Waiting, None, 0.3, Some(i * BLINK_FRAMES))).collect();
    assert_eq!(styles, vec![amber, style::subtle(), amber, style::subtle()]);
    assert_eq!(blip_style(Kind::Waiting, None, 0.3, None), amber);
    assert_eq!(blip_style(Kind::Running, Some(&[0]), 0.3, None), style::active());
}

/// Renders `view` over `tasks`' contacts at 80×24.
fn draw(view: &RadarView, l: &ListView, frame: Option<usize>) -> Vec<Line<'static>> {
    view.render(&contacts(l), frame, 80, 24)
}

#[test]
fn completion_pings_once_then_expires() {
    let mut l = list(vec![task(42, "running", 1), task(7, "completed", 4)]);
    let mut v = RadarView::new(&contacts(&l));
    l.set_tasks(vec![task(42, "completed", 4), task(7, "completed", 4)]);
    v.sync(&l, Some(100));
    v.sync(&l, Some(101));
    let pinging = draw(&v, &l, Some(103));
    assert_eq!(chars_in(&pinging, style::success()).matches("42").count(), 1);
    assert!(chars_in(&pinging, style::success()).chars().any(is_braille), "the ping ring shows");
    assert!(!chars_in(&pinging, style::success()).contains('7'), "an already finished task never pings");
    let later = draw(&v, &l, Some(100 + PING_FRAMES));
    assert!(!chars_in(&later, style::success()).chars().any(is_braille));
    assert!(chars_in(&later, style::success()).contains("◆42"));
    for _ in 0..COMPLETED_TICKS {
        v.tick();
    }
    assert!(chars_in(&draw(&v, &l, Some(200)), style::success()).is_empty());
}

#[test]
fn failed_blips_show_then_expire() {
    for status in ["failed", "merge-failed"] {
        let mut l = list(vec![task(9, "running", 2)]);
        let mut v = RadarView::new(&contacts(&l));
        l.set_tasks(vec![task(9, status, 2)]);
        v.sync(&l, None);
        for _ in 0..FAILED_TICKS - 1 {
            v.tick();
            assert_eq!(chars_in(&draw(&v, &l, None), style::danger()), "✕9", "{status}");
        }
        v.tick();
        assert_eq!(chars_in(&draw(&v, &l, None), style::danger()), "", "{status}");
    }
}

#[test]
fn small_terminals_show_only_the_panel() {
    let c = vec![contact(3, Kind::Running, "plan", "1/5", 0.9)];
    let v = RadarView::new(&c);
    for (w, h) in [(59, 24), (80, 19)] {
        let lines = v.render(&c, Some(0), w, h);
        let t = all_text(&lines);
        assert!(t.contains("terminal too small for the radar (needs 60×20)"), "{w}x{h}");
        assert!(t.contains("CONTACTS") && t.contains("◆ 3  plan"), "{t}");
        assert!(!has_braille(&lines), "{w}x{h}");
    }
    let lines = v.render(&c, Some(0), 60, 20);
    assert!(!all_text(&lines).contains("too small"));
    assert!(has_braille(&lines));
}

#[test]
fn animation_off_draws_a_static_frame() {
    let c = vec![contact(3, Kind::Running, "plan", "1/5", 0.9), contact(5, Kind::Running, "x", "2/5", 0.7)];
    let mut v = RadarView::new(&c);
    v.key("j", &c);
    let a = v.render(&c, None, 100, 30);
    assert_eq!(a, v.render(&c, None, 100, 30));
    assert!(!chars_in(&a, style::strong()).chars().any(is_braille), "no sweep arm");
    assert!(chars_in(&a, style::active()).contains("◆3"));
    let moving = v.render(&c, Some(0), 100, 30);
    assert!(chars_in(&moving, style::strong()).chars().any(is_braille), "the arm sweeps");
}

#[test]
fn no_line_exceeds_the_width() {
    let c = vec![
        contact(7, Kind::Running, "実装レビュー🚀とテストの長いステップ名", "3/5", 0.9),
        contact(123, Kind::Waiting, "approval", "2/5", 0.6),
        contact(45_678, Kind::Running, "🚀🚀🚀", "-", 0.55),
        contact(9, Kind::Running, "plan", "1/5", 0.3),
    ];
    let v = RadarView::new(&c);
    for (w, h) in [(60, 20), (80, 24), (120, 40), (200, 50), (40, 10), (59, 30)] {
        for frame in [None, Some(0), Some(37)] {
            let lines = v.render(&c, frame, w, h);
            assert_eq!(lines.len(), h, "{w}x{h}");
            for l in &lines {
                assert!(l.width() <= w, "{w}x{h}: {:?}", text(l));
            }
        }
    }
}

#[test]
fn empty_radar_still_sweeps() {
    let v = RadarView::new(&[]);
    let lines = v.render(&[], Some(3), 80, 24);
    let t = all_text(&lines);
    assert!(t.contains("no contacts"));
    assert!(t.contains("0 running · 0 waiting"));
    assert!(chars_in(&lines, style::strong()).chars().any(is_braille));
}

#[test]
fn selection_moves_clamps_and_follows_reloads() {
    let mut l = list(vec![task(1, "running", 0), task(2, "running", 0), task(3, "running", 0)]);
    let c = contacts(&l);
    let mut v = RadarView::new(&c);
    assert_eq!(v.key("enter", &c), RadarAction::Open(1));
    for _ in 0..5 {
        v.key("j", &c);
    }
    assert_eq!(v.key("enter", &c), RadarAction::Open(3));
    v.key("k", &c);
    assert_eq!(v.key("enter", &c), RadarAction::Open(2));
    l.set_tasks(vec![task(1, "running", 0), task(3, "running", 0)]);
    v.sync(&l, None);
    assert_eq!(v.key("enter", &contacts(&l)), RadarAction::Open(3), "falls to the same row");
    assert_eq!(v.key("esc", &[]), RadarAction::Back);
    assert_eq!(v.key("q", &[]), RadarAction::Back);
    assert_eq!(v.key("enter", &[]), RadarAction::None);
}

#[test]
fn peak_thresholds_and_sweep_age() {
    assert_eq!(peak(Some(&[9])), 2);
    assert_eq!(peak(Some(&[10])), 3);
    assert_eq!(age(0.5, 25), 0);
    assert_eq!(age(0.5, 24), TURN_FRAMES - 1);
    assert_eq!(age(0.0, 0), 0);
}

#[test]
fn contacts_include_folded_children_and_fill_unknowns() {
    let parent = task(1, "running", 0);
    let child = TaskInfo {
        fanout_parent: Some(proto::task::FanoutParentInfo { task_id: 1, step: "s".into(), item: "i".into() }),
        current_step: String::new(),
        ..task(2, "running", 0)
    };
    let mut l = list(vec![parent, child]);
    l.fold_all(true);
    assert!(!l.tasks.iter().any(|t| t.id == 2), "the child is folded away");
    let c = contacts(&l);
    let child = c.iter().find(|c| c.id == 2).expect("folded child is a contact");
    assert_eq!(child.step, "-");

    let mut g = ListView::new(true, "p".into(), &config::DisplayOptions::default());
    g.step_counts.insert("w".into(), 5);
    g.set_tasks(vec![task(3, "running", 2)]);
    let c = contacts(&g);
    assert_eq!((c[0].progress.as_str(), c[0].range), ("-", UNKNOWN_RANGE));
}

#[test]
fn simultaneous_completions_keep_whole_ids() {
    let mut l = list(vec![task(10, "running", 1), task(9, "running", 1)]);
    let mut v = RadarView::new(&contacts(&l));
    l.set_tasks(vec![task(10, "completed", 4), task(9, "completed", 4)]);
    v.sync(&l, None);
    let lines = draw(&v, &l, None);
    let got: Vec<String> = lines
        .iter()
        .flat_map(|l| &l.spans)
        .filter(|s| s.style == style::success())
        .map(|s| s.content.to_string())
        .collect();
    let all = got.concat();
    assert!(all.contains("◆9") || all.contains("9◆"), "{got:?}");
    assert!(all.contains("◆10") || all.contains("10◆"), "{got:?}");
    assert!(!all_text(&lines).contains("◆ 90"), "{}", all_text(&lines));
}

#[test]
fn contacts_seen_after_opening_echo_and_survive_phase_statuses() {
    let mut l = list(Vec::new());
    let mut v = RadarView::new(&contacts(&l));
    l.set_tasks(vec![task(8, "running", 1)]);
    v.sync(&l, None);
    l.set_tasks(vec![task(8, "finalizing", 4)]);
    v.sync(&l, None);
    assert!(!all_text(&draw(&v, &l, None)).contains('8'), "a finalizing task is not drawn");
    l.set_tasks(vec![task(8, "completed", 4)]);
    v.sync(&l, None);
    assert!(chars_in(&draw(&v, &l, None), style::success()).contains("◆8"));
}

#[test]
fn ping_waits_for_a_frame_at_completion() {
    let mut l = list(vec![task(42, "running", 1)]);
    let mut v = RadarView::new(&contacts(&l));
    l.set_tasks(vec![task(42, "completed", 4)]);
    v.sync(&l, None);
    let lines = draw(&v, &l, Some(3));
    assert!(!chars_in(&lines, style::success()).chars().any(is_braille), "no ring without a birth frame");
    assert!(chars_in(&lines, style::success()).contains("◆42"));
}

#[test]
fn panel_scrolls_to_the_selection() {
    let c: Vec<Contact> = (1..=30).map(|id| contact(id, Kind::Running, "s", "1/5", 0.9)).collect();
    let mut v = RadarView::new(&c);
    for _ in 0..25 {
        v.key("j", &c);
    }
    let lines = v.render(&c, None, 80, 20);
    assert!(text(&lines[1]).contains("CONTACTS"));
    let sel = chars_in(&lines, style::selected());
    assert!(sel.contains("◆26") && sel.contains("26s1/5"), "{sel}");
}

#[test]
fn labels_flip_left_at_the_right_edge() {
    let (cols, rows) = (25, 18);
    let id = (1..500).find(|&id| place(&[(id, 0.9)], cols, rows)[0].left).expect("an ID near the east rim");
    let p = place(&[(id, 0.9)], cols, rows)[0];
    assert!(p.end <= cols && p.start < p.col, "{p:?}");
    let c = vec![contact(id, Kind::Running, "s", "1/5", 0.9)];
    let lines = RadarView::new(&c).render(&c, None, 60, 20);
    assert!(lines.iter().any(|l| text(l).contains(&format!("{id} ◆"))), "{}", all_text(&lines));
}

#[test]
fn header_counts_both_kinds_and_drops_them_whole() {
    let c = vec![contact(4, Kind::Waiting, "approve", "1/5", 0.9)];
    let name = chrome::capitalize(domain::instance::INSTANCE);
    let full = text(&header(&c, 60));
    assert!(full.contains(&format!("{name} · radar")) && full.contains("0 running · 1 waiting"), "{full}");
    let narrow = text(&header(&c, 30));
    assert!(!narrow.contains("running") && !narrow.contains("waiting"), "{narrow}");
}
