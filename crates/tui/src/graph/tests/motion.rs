use super::*;

fn with_frame(mut s: RunState, f: usize) -> RunState {
    s.motion.frame = Some(f);
    s
}

fn widths(lines: &[Line]) -> Vec<usize> {
    lines.iter().map(Line::width).collect()
}

/// The line after the first one containing `needle`.
fn below<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Line<'static> {
    let i = lines
        .iter()
        .position(|l| text(l).contains(needle))
        .unwrap_or_else(|| panic!("no line with {needle:?}"));
    lines.get(i + 1).expect("a line below")
}

fn is_flow(c: Option<char>) -> bool {
    matches!(c, Some('┆' | '•'))
}

#[test]
fn animation_off_draws_todays_output() {
    for (name, w, s) in shapes() {
        let mut off = s.clone();
        off.motion.flashing = w.steps.iter().map(|st| st.name.clone()).collect();
        off.motion.back_edge = Some(0);
        for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
            for width in [30, 50, 80, 120] {
                assert_eq!(
                    render(&w, Some(&s), width, mode),
                    render(&w, Some(&off), width, mode),
                    "{name} {mode:?} {width}"
                );
            }
        }
    }
}

#[test]
fn running_linear_step_flows_down_its_spacer() {
    let (w, s) = linear();
    let a = render(&w, Some(&with_frame(s.clone(), 4)), 80, Mode::Full);
    let b = render(&w, Some(&with_frame(s.clone(), 5)), 80, Mode::Full);
    let rail = col_of(find(&a, "plan"), '✓').unwrap();
    let cells = [
        char_at(below(&a, "implement"), rail),
        char_at(below(&b, "implement"), rail),
    ];
    assert!(cells.contains(&Some('┆')) && cells.contains(&Some('•')), "{cells:?}");
    assert_eq!(char_at(below(&a, "plan"), rail), Some('│'));
    assert_eq!(char_at(below(&a, "approve"), rail), Some('│'));
    assert_ne!(a, b);
    assert_eq!(widths(&a), widths(&b));

    let a = render(&w, Some(&with_frame(s.clone(), 4)), 50, Mode::Compact);
    let b = render(&w, Some(&with_frame(s, 5)), 50, Mode::Compact);
    let meta = |l: &[Line<'static>]| char_at(below(l, "implement"), rail);
    assert!(is_flow(meta(&a)) && is_flow(meta(&b)) && meta(&a) != meta(&b));
    assert_eq!(widths(&a), widths(&b));
}

#[test]
fn running_parallel_group_flows_down_its_running_branches() {
    let (w, s) = parallel();
    let a = render(&w, Some(&with_frame(s.clone(), 0)), 80, Mode::Full);
    let b = render(&w, Some(&with_frame(s.clone(), 1)), 80, Mode::Full);
    let still = render(&w, Some(&s), 80, Mode::Full);
    let trunk = col_of(find(&a, "plan"), '✓').unwrap();
    let sec = |l: &[Line<'static>]| char_at(find(l, "security"), trunk);
    assert!(is_flow(sec(&a)) && is_flow(sec(&b)) && sec(&a) != sec(&b));
    for l in [&a, &b] {
        assert_eq!(char_at(find(l, "docs"), trunk), Some('│'));
        assert_eq!(text(find(l, "lint")), text(find(&still, "lint")));
        assert_eq!(text(find(l, "├─┘")), text(find(&still, "├─┘")));
        assert_eq!(char_at(below(l, "├─┘"), trunk), Some('│'));
    }
    assert_eq!(widths(&a), widths(&b));

    let mut joined = s;
    joined.nodes.insert(
        "docs".into(),
        NodeRun {
            status: Status::Done,
            detail: String::new(),
        },
    );
    let spacer = |f| {
        let l = render(&w, Some(&with_frame(joined.clone(), f)), 80, Mode::Full);
        char_at(below(&l, "├─┘"), trunk)
    };
    assert!((0..3).all(|f| is_flow(spacer(f))));
    assert!((0..3).any(|f| spacer(f) == Some('•')));
}

#[test]
fn new_loop_pass_runs_a_dot_up_the_back_edge() {
    let (w, s) = looped();
    let at = |k| {
        let mut st = with_frame(s.clone(), 0);
        st.motion.back_edge = Some(k);
        render(&w, Some(&st), 80, Mode::Full)
    };
    let gutter = |lines: &[Line<'static>]| -> Vec<Option<char>> {
        let top = lines.iter().position(|l| text(l).contains("implement")).unwrap();
        let bottom = lines.iter().position(|l| text(l).contains("review")).unwrap();
        lines[top + 1..bottom].iter().map(|l| char_at(l, 0)).collect()
    };
    let first = at(0);
    let cells = gutter(&first);
    assert_eq!(cells.last(), Some(&Some('•')), "{cells:?}");
    assert_eq!(cells.iter().filter(|c| **c == Some('•')).count(), 1);
    let last = at(BACK_EDGE_FRAMES - 1);
    let cells = gutter(&last);
    assert_eq!(cells.first(), Some(&Some('•')), "{cells:?}");
    for l in [&first, &last] {
        assert!(text(find(l, "implement")).starts_with("╭▶"));
        assert!(text(find(l, "review")).starts_with("╰─"));
    }
    let done = at(BACK_EDGE_FRAMES);
    assert!(!gutter(&done).contains(&Some('•')));
    let still = render(&w, Some(&s), 80, Mode::Full);
    assert_eq!(widths(&first), widths(&still));
    assert_eq!(widths(&last), widths(&still));
}

#[test]
fn finished_step_flashes_gold_on_the_rail_only() {
    let (w, s) = linear();
    let mut flash = with_frame(s.clone(), 0);
    flash.motion.flashing.insert("plan".into());
    let glyph = |l: &Line<'static>| l.spans.iter().find(|sp| sp.content == "✓").map(|sp| sp.style);

    let lines = render(&w, Some(&flash), 80, Mode::Full);
    assert_eq!(glyph(find(&lines, "plan")), Some(style::logo()));
    let lines = render(&w, Some(&with_frame(s, 0)), 80, Mode::Full);
    assert_eq!(glyph(find(&lines, "plan")), Some(Status::Done.style()));

    let mini = render(&w, Some(&flash), 80, Mode::Mini);
    let inline = render(&w, Some(&flash), 30, Mode::Full);
    for l in [&mini[0], &inline[0]] {
        assert_eq!(glyph(l), Some(Status::Done.style()), "{:?}", text(l));
    }
}

#[test]
fn running_glyph_pulses_by_style_in_mini_form() {
    let (w, s) = linear();
    let a = render(&w, Some(&with_frame(s.clone(), 0)), 80, Mode::Mini);
    let b = render(&w, Some(&with_frame(s, PULSE_FRAMES)), 80, Mode::Mini);
    assert_eq!(text(&a[0]), text(&b[0]));
    let running = |l: &Line<'static>| {
        l.spans
            .iter()
            .find(|sp| sp.content == "●")
            .map(|sp| sp.style)
    };
    assert_ne!(running(&a[0]), running(&b[0]));
}

#[test]
fn frames_never_change_widths_or_line_count() {
    let mut all = shapes();
    let (mut w, mut s) = linear();
    if let Some(st) = w.steps.get_mut(1) {
        st.name = "作戦-🚀".into();
    }
    let run = s.nodes.remove("implement").unwrap();
    s.nodes.insert("作戦-🚀".into(), run);
    s.current = Some("作戦-🚀".into());
    all.push(("cjk", w, s));
    for (name, w, s) in all {
        for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
            for width in [30, 40, 59, 60, 99, 100, 120] {
                let still = render(&w, Some(&s), width, mode);
                for f in 0..8 {
                    let mut st = with_frame(s.clone(), f);
                    st.motion.flashing = w.steps.iter().map(|x| x.name.clone()).collect();
                    st.motion.back_edge = Some(f);
                    let lines = render(&w, Some(&st), width, mode);
                    assert_eq!(widths(&lines), widths(&still), "{name} {mode:?} {width} {f}");
                    assert_fits(&lines, width);
                }
            }
        }
    }
}

#[test]
fn running_fanout_child_flows_and_the_join_gates_on_required() {
    let (mut w, s) = fanout(6);
    let a = render(&w, Some(&with_frame(s.clone(), 0)), 80, Mode::Full);
    let b = render(&w, Some(&with_frame(s.clone(), 1)), 80, Mode::Full);
    let still = render(&w, Some(&s), 80, Mode::Full);
    let trunk = col_of(find(&a, "discover"), '✓').unwrap();
    let kid = |l: &[Line<'static>], i: usize| char_at(find(l, &format!("item-{i}")), trunk);
    assert!(is_flow(kid(&a, 1)) && is_flow(kid(&b, 1)) && kid(&a, 1) != kid(&b, 1));
    for i in [0, 2, 3, 4, 5] {
        assert_eq!(text(find(&a, &format!("item-{i}"))), text(find(&still, &format!("item-{i}"))));
        assert!(!is_flow(kid(&b, i)), "item-{i}");
    }
    assert_eq!(char_at(below(&a, "├─┘"), trunk), Some('│'));
    assert_eq!(widths(&a), widths(&b));

    if let Some(f) = w.steps.get_mut(1).and_then(|st| st.fanout.as_mut()) {
        f.require = "2".into();
    }
    let spacer = |f| char_at(below(&render(&w, Some(&with_frame(s.clone(), f)), 80, Mode::Full), "├─┘"), trunk);
    assert!((0..3).all(|f| is_flow(spacer(f))));
}

#[test]
fn running_fanout_node_flows() {
    let (w, mut s) = nodes();
    s.children.insert(
        "build".into(),
        vec![
            Child {
                slug: "schema".into(),
                task_id: 1,
                status: Status::Done,
                detail: String::new(),
            },
            Child {
                slug: "api".into(),
                task_id: 2,
                status: Status::Running,
                detail: String::new(),
            },
        ],
    );
    let a = render(&w, Some(&with_frame(s.clone(), 0)), 80, Mode::Full);
    let b = render(&w, Some(&with_frame(s, 1)), 80, Mode::Full);
    let trunk = col_of(find(&a, "build"), '⑂').unwrap();
    let api = |l: &[Line<'static>]| char_at(find(l, "api"), trunk);
    assert!(is_flow(api(&a)) && is_flow(api(&b)) && api(&a) != api(&b));
}

#[test]
fn the_split_row_never_flows() {
    let (w, mut s) = parallel();
    s.nodes.insert(
        "lint".into(),
        NodeRun {
            status: Status::Running,
            detail: String::new(),
        },
    );
    let still = render(&w, Some(&s), 80, Mode::Full);
    for f in 0..2 {
        let l = render(&w, Some(&with_frame(s.clone(), f)), 80, Mode::Full);
        assert_eq!(text(find(&l, "lint")), text(find(&still, "lint")));
    }
}

#[test]
fn back_edge_runs_only_on_a_laned_loop_around_the_current_step() {
    let gutter_dot = |w: &Workflow, s: &RunState| {
        let mut st = with_frame(s.clone(), 0);
        st.motion.back_edge = Some(0);
        let lines = render(w, Some(&st), 80, Mode::Full);
        assert_eq!(lines, render(w, Some(&with_frame(s.clone(), 0)), 80, Mode::Full));
    };
    let (w, mut s) = looped();
    s.current = Some("finalize".into());
    gutter_dot(&w, &s);
    s.current = Some("plan".into());
    gutter_dot(&w, &s);

    let w = wf(vec![step("plan", ""), looping("retry", "retry", 3), step("ship", "")]);
    let s = state(&[("plan", Status::Done, ""), ("retry", Status::Done, "")], "retry");
    gutter_dot(&w, &s);
}

#[test]
fn running_glyph_pulses_on_the_rail_inline_and_branches() {
    let style_of = |l: &Line<'static>| l.spans.iter().find(|sp| sp.content == "●").map(|sp| sp.style);
    let pair = |w: &Workflow, s: &RunState, width, needle: &str| {
        let a = render(w, Some(&with_frame(s.clone(), 0)), width, Mode::Full);
        let b = render(w, Some(&with_frame(s.clone(), PULSE_FRAMES)), width, Mode::Full);
        let (a, b) = (find(&a, needle).clone(), find(&b, needle).clone());
        assert_eq!(text(&a).replace('•', "┆"), text(&b).replace('•', "┆"), "{needle}");
        assert_ne!(style_of(&a), style_of(&b), "{needle}");
    };
    let (w, s) = linear();
    pair(&w, &s, 80, "implement");
    pair(&w, &s, 30, "implement");
    let (w, s) = parallel();
    pair(&w, &s, 80, "security");
}

#[test]
fn preview_never_moves() {
    for (name, w, _) in shapes() {
        for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
            let lines = render(&w, None, 80, mode);
            let moving = lines.iter().flat_map(|l| &l.spans).any(|sp| {
                sp.content.contains(['┆', '•']) || sp.style.add_modifier.contains(Modifier::DIM)
            });
            assert!(!moving, "{name} {mode:?}");
        }
    }
}

#[test]
fn flash_shows_only_on_a_done_step_and_on_group_glyphs() {
    let (w, s) = linear();
    let mut st = with_frame(s, 0);
    st.motion.flashing.insert("implement".into());
    let lines = render(&w, Some(&st), 80, Mode::Full);
    let running = find(&lines, "implement").spans.iter().find(|sp| sp.content == "●").map(|sp| sp.style);
    assert_ne!(running, Some(style::logo()));

    let (w, mut s) = parallel();
    s.nodes.insert(
        "review".into(),
        NodeRun {
            status: Status::Done,
            detail: String::new(),
        },
    );
    s.current = Some("finalize".into());
    let mut st = with_frame(s, 0);
    st.motion.flashing.insert("review".into());
    let lines = render(&w, Some(&st), 80, Mode::Full);
    let group = find(&lines, "review").spans.iter().find(|sp| sp.content == PARALLEL).map(|sp| sp.style);
    assert_eq!(group, Some(style::logo()));
}
