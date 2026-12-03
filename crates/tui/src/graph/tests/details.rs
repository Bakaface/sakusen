//! Tests for width tiers, styles, meta text and the less common row shapes.

use super::*;

#[test]
fn width_tiers() {
    let (w, s) = linear();
    for mode in [Mode::Full, Mode::Compact] {
        let lines = render(&w, Some(&s), 36, mode);
        assert!(text(&lines[0]).contains(" · "));
        assert!(lines.iter().all(|l| !text(l).contains(['│', '├'])));
    }

    let lines = render(&w, Some(&s), 50, Mode::Compact);
    assert_eq!(lines.len(), 5);
    let i = lines
        .iter()
        .position(|l| text(l).contains("implement"))
        .unwrap();
    let meta = lines[i + 1]
        .spans
        .iter()
        .find(|sp| sp.content.contains("running 4m"))
        .unwrap();
    assert_eq!(meta.style, style::subtle());
    assert!(!text(find(&lines, "plan")).contains("claude"));

    let at80 = text(find(&render(&w, Some(&s), 80, Mode::Full), "plan"));
    assert!(
        at80.contains("claude") && !at80.contains("claude:opus"),
        "{at80}"
    );
    assert!(text(find(&render(&w, Some(&s), 120, Mode::Full), "plan")).contains("claude:opus"));

    for width in [60, 80, 120] {
        let lines = render(&w, Some(&s), width, Mode::Full);
        for name in ["plan", "implement"] {
            assert_eq!(find(&lines, name).width(), width, "{name} at {width}");
        }
    }
}

#[test]
fn display_width_not_char_count() {
    let long = "a-very-long-step-name-that-goes-on-and-on-and-on-past-any-width";
    let w = wf(vec![
        step("実装フェーズの長いステップ名", "claude"),
        step(long, "claude"),
        group("並列", "", &[("ブランチの名前が長い", "")]),
    ]);
    for width in [36, 60] {
        for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
            assert_fits(&render(&w, None, width, mode), width);
        }
    }
    let lines = render(&w, None, 60, Mode::Full);
    let cjk = find(&lines, "実装");
    assert!(text(cjk).chars().count() < cjk.width());
}

#[test]
fn mini_pipeline() {
    let (w, s) = linear();
    let one = |width, st| {
        let lines = render(&w, st, width, Mode::Mini);
        assert_eq!(lines.len(), 1);
        text(&lines[0])
    };
    assert_eq!(one(120, Some(&s)), "✓─●─◆─○  1/4 implement");
    assert_eq!(one(20, Some(&s)), "✓●◆○  1/4 implement");
    assert_eq!(one(10, Some(&s)), "✓●◆○");
    let narrow = render(&w, Some(&s), 3, Mode::Mini);
    assert_fits(&narrow, 3);
    assert_eq!(text(&narrow[0]), "✓●…");
    assert_eq!(one(120, None), "○─○─◆─○  4 steps");
    let (p, ps) = parallel();
    assert!(text(&render(&p, Some(&ps), 120, Mode::Mini)[0]).starts_with("✓─⑃─○"));
}

#[test]
fn edges() {
    let empty = wf(Vec::new());
    let (w, s) = mixed();
    for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
        assert!(render(&empty, None, 80, mode).is_empty());
        assert!(render(&empty, Some(&s), 80, mode).is_empty());
        assert!(render(&w, Some(&s), 0, mode).is_empty());
        for width in [1, 5] {
            for st in [Some(&s), None] {
                assert_fits(&render(&w, st, width, mode), width);
            }
        }
    }
}

#[test]
fn untolerated_failure_is_danger() {
    let (mut w, s) = parallel();
    if let Some(p) = w.steps.get_mut(1).and_then(|st| st.parallel.as_mut()) {
        p.require = String::new();
    }
    let mut failed = s;
    failed.nodes.insert(
        "docs".into(),
        NodeRun {
            status: Status::Failed,
            detail: "boom".into(),
        },
    );
    let lines = render(&w, Some(&failed), 80, Mode::Full);
    let docs = find(&lines, "docs");
    assert!(!text(docs).contains("tolerated"), "{:?}", text(docs));
    let glyph = docs.spans.iter().find(|sp| sp.content == "✗").unwrap();
    assert_eq!(glyph.style, style::danger());
    assert!(text(find(&lines, "review")).contains("require all"));
}

#[test]
fn group_header_style_and_preview_styles() {
    let (w, mut s) = parallel();
    let header = |s: &RunState| {
        let lines = render(&w, Some(s), 80, Mode::Full);
        let line = find(&lines, "review").clone();
        line.spans
            .iter()
            .find(|sp| sp.content == "⑃")
            .unwrap()
            .style
    };
    assert_eq!(header(&s), style::active());
    s.nodes.insert(
        "review".into(),
        NodeRun {
            status: Status::Done,
            detail: String::new(),
        },
    );
    assert_eq!(header(&s), style::success());

    let (w, _) = linear();
    let preview = render(&w, None, 80, Mode::Compact);
    assert_eq!(preview.len(), 4);
    for (line, name) in preview
        .iter()
        .zip(["plan", "implement", "approve", "finalize"])
    {
        let glyph = line.spans.get(1).unwrap();
        assert!(NODE_GLYPHS.contains(glyph.content.as_ref()));
        assert_eq!(glyph.style, style::subtle(), "{name}");
        let label = line.spans.iter().find(|sp| sp.content == name).unwrap();
        assert_eq!(label.style, style::fg(), "{name}");
    }
    assert_eq!(char_at(&preview[2], 2), Some('◆'));
}

#[test]
fn fanout_bar_and_counts() {
    let (w, mut s) = fanout(12);
    let header =
        |s: &RunState, width| text(find(&render(&w, Some(s), width, Mode::Full), "migrate"));
    assert!(
        header(&s, 120).contains("▰▰▰▰▱▱▱▱▱▱▱▱ 4/12 · all"),
        "{}",
        header(&s, 120)
    );
    assert!(
        header(&s, 80).contains("▰▰▱▱▱▱▱▱ 4/12 · all"),
        "{}",
        header(&s, 80)
    );
    assert!(header(&s, 80).contains("migrate → port-module"));

    s.children.clear();
    assert!(
        header(&s, 80).contains("▱▱▱▱▱▱▱▱ 0/0 · all"),
        "{}",
        header(&s, 80)
    );
    let lines = render(&w, Some(&s), 80, Mode::Full);
    assert!(!lines.iter().any(|l| text(l).contains(['┬', '┘'])));

    let preview = render(&w, None, 80, Mode::Full);
    assert!(text(find(&preview, "migrate")).contains("from discover · all"));
    assert!(!preview.iter().any(|l| text(l).contains(['┬', '┘'])));
}

#[test]
fn hidden_children_summary() {
    let (w, s) = fanout(25);
    let lines = render(&w, Some(&s), 80, Mode::Full);
    let summary = find(&lines, "more");
    assert!(
        text(summary).ends_with("+5 more · 5 ✓"),
        "{:?}",
        text(summary)
    );
    let label = summary
        .spans
        .iter()
        .find(|sp| sp.content.contains("more"))
        .unwrap();
    assert_eq!(label.style, style::muted());

    let mut statuses = vec![Status::Failed; 19];
    statuses.extend([Status::Running, Status::Pending, Status::Done, Status::Done]);
    let mut s = s;
    s.children.insert("migrate".into(), kids(&statuses));
    let lines = render(&w, Some(&s), 80, Mode::Full);
    let summary = find(&lines, "more");
    assert!(
        text(summary).ends_with("+3 more · 2 ✓ 1 ○"),
        "{:?}",
        text(summary)
    );
}

#[test]
fn nodes_with_open_needs_are_pending() {
    let w = wf(vec![fanout_nodes(
        "build",
        &[
            ("schema", &[]),
            ("api", &["schema"]),
            ("ui", &["api"]),
            ("both", &["schema", "api"]),
        ],
    )]);
    let mut s = state(&[("build", Status::Running, "")], "build");
    let child = |slug: &str, status| Child {
        slug: slug.into(),
        task_id: 1,
        status,
        detail: String::new(),
    };
    s.children.insert(
        "build".into(),
        vec![child("schema", Status::Done), child("api", Status::Running)],
    );
    let lines = render(&w, Some(&s), 80, Mode::Full);
    for name in [" ui ", " both "] {
        let row = find(&lines, name);
        assert_eq!(char_at(row, 6), Some('○'), "{:?}", text(row));
        assert!(text(row).ends_with("needs api"), "{:?}", text(row));
    }
    assert!(text(&lines[0]).contains("1/4"));
}

#[test]
fn loop_gutter_stops_at_the_range() {
    let (w, s) = looped();
    for st in [Some(&s), None] {
        let lines = render(&w, st, 80, Mode::Full);
        let start = lines
            .iter()
            .position(|l| text(l).contains("implement"))
            .unwrap();
        let end = lines
            .iter()
            .position(|l| text(l).contains("review"))
            .unwrap();
        for l in lines.iter().take(start).chain(lines.iter().skip(end + 1)) {
            assert!(text(l).starts_with("  "), "{:?}", text(l));
        }
    }
}

#[test]
fn loop_badge_counts_only_inside_its_range() {
    let (w, mut s) = looped();
    let review = |s: &RunState| text(find(&render(&w, Some(s), 80, Mode::Full), "review"));
    s.current = Some("finalize".into());
    assert!(review(&s).contains("↺ ×5"), "{}", review(&s));
    s.current = Some("test".into());
    s.loop_iteration = 0;
    assert!(review(&s).contains("↺ ×5"), "{}", review(&s));
    s.current = Some("implement".into());
    s.loop_iteration = 3;
    assert!(review(&s).contains("↺ 3/5"), "{}", review(&s));
}

#[test]
fn self_loop() {
    let w = wf(vec![step("a", ""), looping("x", "x", 3), step("b", "")]);
    let lines = render(&w, None, 80, Mode::Full);
    let x = lines
        .iter()
        .position(|l| rest(l, 5).starts_with("x "))
        .unwrap();
    assert!(
        text(&lines[x]).starts_with("↺▶○  x ↺ ×3"),
        "{:?}",
        text(&lines[x])
    );
    for (i, l) in lines.iter().enumerate().filter(|(i, _)| *i != x) {
        assert!(text(l).starts_with("  "), "{i}: {:?}", text(l));
    }
}

#[test]
fn inline_form() {
    let (w, s) = linear();
    for st in [Some(&s), None] {
        let lines = render(&w, st, 36, Mode::Full);
        assert!(lines.len() > 1);
        for l in &lines {
            let t = text(l);
            assert!(
                !t.starts_with([' ', '·']) && !t.ends_with([' ', '·']),
                "{t:?}"
            );
            assert!(t.starts_with(|c| NODE_GLYPHS.contains(c)), "{t:?}");
        }
    }
    let (p, ps) = parallel();
    let with = render(&p, Some(&ps), 36, Mode::Compact);
    assert!(with.iter().any(|l| text(l).contains("⑃ review 1/3")));
    let preview = render(&p, None, 36, Mode::Compact);
    assert!(preview.iter().any(|l| text(l).contains("⑃ review")));
    assert!(!preview.iter().any(|l| text(l).contains("/3")));

    let long = wf(vec![step(&"x".repeat(50), "")]);
    let lines = render(&long, None, 36, Mode::Full);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].width(), 36);
    assert!(text(&lines[0]).ends_with('…'));
}

#[test]
fn meta_fills_the_width_on_every_row_kind() {
    let (p, ps) = parallel();
    let (f, fs) = fanout(12);
    for width in [60, 80, 120] {
        let lines = render(&p, Some(&ps), width, Mode::Full);
        for name in ["review", "lint", "security", "docs"] {
            assert_eq!(find(&lines, name).width(), width, "{name} at {width}");
        }
        let lines = render(&f, Some(&fs), width, Mode::Full);
        let kids: Vec<&Line> = lines.iter().filter(|l| text(l).contains('#')).collect();
        assert_eq!(kids.len(), 12);
        for l in kids {
            assert_eq!(l.width(), width, "{:?}", text(l));
        }
    }
}

#[test]
fn meta_is_truncated_then_dropped() {
    let w = wf(vec![
        step("plan", "claude"),
        step(&"n".repeat(52), "claude"),
    ]);
    let mut s = state(&[("plan", Status::Running, &"d".repeat(100))], "plan");
    let lines = render(&w, Some(&s), 60, Mode::Compact);
    assert_eq!(lines[0].width(), 60);
    assert!(text(&lines[0]).ends_with('…'));
    assert!(text(&lines[0]).contains("claude  ddd"));
    assert!(!text(&lines[1]).contains("claude"), "{:?}", text(&lines[1]));
    s.current = None;
    assert_fits(&render(&w, Some(&s), 60, Mode::Full), 60);
}

#[test]
fn narrow_tier_truncates_names_and_keeps_spacers() {
    let w = wf(vec![step("plan", ""), step(&"n".repeat(60), "")]);
    let lines = render(&w, None, 50, Mode::Full);
    assert_eq!(lines.len(), 3);
    assert_eq!(rest(&lines[1], 2), "│");
    assert_eq!(lines[2].width(), 50);
    assert!(text(&lines[2]).ends_with('…'));

    for (name, w, s) in shapes() {
        let full = render(&w, Some(&s), 50, Mode::Full);
        let spacers = full
            .iter()
            .filter(|l| char_at(l, 2) == Some('│') && rest(l, 3).is_empty())
            .count();
        assert_eq!(spacers, w.steps.len() - 1, "{name}");
    }
}

#[test]
fn invalid_workflows_still_fit() {
    let missing = wf(vec![step("a", ""), looping("b", "nowhere", 2)]);
    let forward = wf(vec![looping("a", "b", 2), step("b", "")]);
    let mut branch_loop = group("g", "", &[("x", ""), ("y", "")]);
    if let Some(p) = branch_loop.parallel.as_mut() {
        p.branches = vec![looping("x", "x", 2), step("y", "")];
    }
    let group_loop = Step {
        loop_spec: looping("g", "g", 2).loop_spec,
        ..group("g", "any", &[("x", ""), ("y", "")])
    };
    let hollow = Step {
        kind: StepKind::Parallel,
        ..Step::pseudo("hollow")
    };
    let cycle = fanout_nodes("c", &[("p", &["q"]), ("q", &["p"]), ("r", &["ghost"])]);
    let cases = [
        missing.clone(),
        forward.clone(),
        wf(vec![step("a", ""), branch_loop]),
        wf(vec![step("a", ""), group_loop]),
        wf(vec![hollow]),
        wf(vec![cycle]),
    ];
    let s = state(&[("c", Status::Running, "")], "c");
    for w in &cases {
        for width in [1, 5, 36, 50, 60, 80, 120] {
            for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
                for st in [Some(&s), None] {
                    assert_fits(&render(w, st, width, mode), width);
                }
            }
        }
    }
    for w in [&missing, &forward] {
        let lines = render(w, None, 80, Mode::Full);
        assert!(!lines.iter().any(|l| text(l).contains('↺')));
        assert!(lines.iter().all(|l| text(l).starts_with("  ")));
    }
    let lines = render(&cases[5], Some(&s), 80, Mode::Full);
    for node in [" p ", " q ", " r "] {
        find(&lines, node);
    }
}
