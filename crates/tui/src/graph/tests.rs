use super::*;
use config::{FanoutNode, LoopSpec, StepKind};

mod details;

fn wf(steps: Vec<Step>) -> Workflow {
    Workflow {
        steps,
        ..Workflow::builtin()
    }
}

fn step(name: &str, agent: &str) -> Step {
    Step {
        agent: agent.into(),
        ..Step::pseudo(name)
    }
}

fn looping(name: &str, goto: &str, max: i64) -> Step {
    Step {
        loop_spec: Some(LoopSpec {
            goto: goto.into(),
            max_iterations: max,
            on_max_iterations: String::new(),
            exit_condition: None,
        }),
        ..Step::pseudo(name)
    }
}

fn group(name: &str, require: &str, branches: &[(&str, &str)]) -> Step {
    Step {
        kind: StepKind::Parallel,
        parallel: Some(Parallel {
            require: require.into(),
            branches: branches.iter().map(|(n, a)| step(n, a)).collect(),
            ..Default::default()
        }),
        ..Step::pseudo(name)
    }
}

fn fanout_from(name: &str) -> Step {
    Step {
        kind: StepKind::Fanout,
        fanout: Some(Fanout {
            from: "discover".into(),
            workflow: "port-module".into(),
            ..Default::default()
        }),
        ..Step::pseudo(name)
    }
}

fn fanout_nodes(name: &str, nodes: &[(&str, &[&str])]) -> Step {
    Step {
        kind: StepKind::Fanout,
        fanout: Some(Fanout {
            nodes: nodes
                .iter()
                .map(|(n, needs)| FanoutNode {
                    name: (*n).into(),
                    needs: needs.iter().map(|s| (*s).into()).collect(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        ..Step::pseudo(name)
    }
}

fn state(nodes: &[(&str, Status, &str)], current: &str) -> RunState {
    RunState {
        nodes: nodes
            .iter()
            .map(|(n, s, d)| {
                (
                    (*n).into(),
                    NodeRun {
                        status: *s,
                        detail: (*d).into(),
                    },
                )
            })
            .collect(),
        current: Some(current.into()),
        ..Default::default()
    }
}

fn kids(statuses: &[Status]) -> Vec<Child> {
    statuses
        .iter()
        .enumerate()
        .map(|(i, s)| Child {
            slug: format!("item-{i}"),
            task_id: 40 + i64::try_from(i).unwrap(),
            status: *s,
            detail: String::new(),
        })
        .collect()
}

fn text(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn col_of(line: &Line, ch: char) -> Option<usize> {
    let t = text(line);
    let i = t.find(ch)?;
    Some(Span::raw(t.get(..i)?.to_owned()).width())
}

fn char_at(line: &Line, col: usize) -> Option<char> {
    let mut at = 0;
    for c in text(line).chars() {
        if at == col {
            return Some(c);
        }
        at += Span::raw(c.to_string()).width();
    }
    None
}

/// The text after the first `col` display columns.
fn rest(line: &Line, col: usize) -> String {
    let mut at = 0;
    text(line)
        .chars()
        .skip_while(|c| {
            let skip = at < col;
            at += Span::raw(c.to_string()).width();
            skip
        })
        .collect()
}

fn assert_fits(lines: &[Line], width: usize) {
    for l in lines {
        assert!(
            l.width() <= width,
            "{:?} is {} wide, over {width}",
            text(l),
            l.width()
        );
    }
}

fn find<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Line<'static> {
    lines
        .iter()
        .find(|l| text(l).contains(needle))
        .unwrap_or_else(|| panic!("no line with {needle:?}"))
}

fn linear() -> (Workflow, RunState) {
    let w = wf(vec![
        step("plan", "claude:opus"),
        step("implement", "claude"),
        Step {
            human: true,
            ..Step::pseudo("approve")
        },
        step("finalize", ""),
    ]);
    let s = state(
        &[
            ("plan", Status::Done, "2m ago"),
            ("implement", Status::Running, "running 4m"),
            ("approve", Status::NeedsYou, ""),
        ],
        "implement",
    );
    (w, s)
}

fn parallel() -> (Workflow, RunState) {
    let w = wf(vec![
        step("plan", ""),
        group(
            "review",
            "2",
            &[
                ("lint", "claude:haiku"),
                ("security", "claude:opus"),
                ("docs", "claude"),
            ],
        ),
        step("finalize", ""),
    ]);
    let s = state(
        &[
            ("plan", Status::Done, ""),
            ("review", Status::Running, ""),
            ("lint", Status::Done, "1m12s"),
            ("security", Status::Running, "4m"),
        ],
        "review",
    );
    (w, s)
}

fn fanout(n: usize) -> (Workflow, RunState) {
    let w = wf(vec![
        step("discover", ""),
        fanout_from("migrate"),
        step("summarize", ""),
    ]);
    let mut s = state(
        &[
            ("discover", Status::Done, "published items"),
            ("migrate", Status::Running, ""),
        ],
        "migrate",
    );
    let cycle = [
        Status::Done,
        Status::Running,
        Status::Failed,
        Status::Pending,
        Status::Done,
        Status::NeedsYou,
    ];
    let statuses: Vec<Status> = cycle.iter().copied().cycle().take(n).collect();
    s.children.insert("migrate".into(), kids(&statuses));
    (w, s)
}

fn nodes() -> (Workflow, RunState) {
    let w = wf(vec![fanout_nodes(
        "build",
        &[
            ("e2e", &["ui"]),
            ("ui", &["api"]),
            ("api", &["schema"]),
            ("schema", &[]),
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
        vec![child("schema", Status::Done), child("api", Status::Failed)],
    );
    (w, s)
}

fn looped() -> (Workflow, RunState) {
    let w = wf(vec![
        step("plan", ""),
        step("implement", ""),
        step("test", ""),
        looping("review", "implement", 5),
        step("finalize", ""),
    ]);
    let mut s = state(
        &[
            ("plan", Status::Done, ""),
            ("implement", Status::Done, ""),
            ("test", Status::Running, "pass 2 of 5"),
        ],
        "test",
    );
    s.loop_iteration = 2;
    (w, s)
}

fn mixed() -> (Workflow, RunState) {
    let (p, ps) = parallel();
    let (f, fs) = fanout(12);
    let mut steps = vec![step("intro", "claude:opus")];
    steps.extend(p.steps.into_iter().filter(|s| s.name == "review"));
    steps.extend(f.steps.into_iter().filter(|s| s.name == "migrate"));
    steps.extend([
        step("implement", "claude"),
        looping("test", "implement", 3),
        step("ship", ""),
    ]);
    let mut s = ps;
    s.nodes.extend(fs.nodes);
    s.children = fs.children;
    s.current = Some("test".into());
    s.loop_iteration = 1;
    (wf(steps), s)
}

fn shapes() -> Vec<(&'static str, Workflow, RunState)> {
    let (l, ls) = linear();
    let (p, ps) = parallel();
    let (f, fs) = fanout(12);
    let (f25, fs25) = fanout(25);
    let (n, ns) = nodes();
    let (lp, lps) = looped();
    let (m, ms) = mixed();
    vec![
        ("linear", l, ls),
        ("parallel", p, ps),
        ("fanout", f, fs),
        ("fanout25", f25, fs25),
        ("nodes", n, ns),
        ("loop", lp, lps),
        ("mixed", m, ms),
    ]
}

const NODE_GLYPHS: &str = "✓●✗◆○⊘⑃⑂";

#[test]
fn every_shape_fits_every_width_and_mode() {
    for (name, w, s) in shapes() {
        for width in [36, 50, 60, 80, 120] {
            for mode in [Mode::Full, Mode::Compact, Mode::Mini] {
                for st in [Some(&s), None] {
                    let lines = render(&w, st, width, mode);
                    assert!(!lines.is_empty(), "{name} {width} {mode:?}");
                    assert_fits(&lines, width);
                    if mode == Mode::Mini {
                        assert_eq!(lines.len(), 1, "{name} {width}");
                    }
                }
            }
        }
    }
}

#[test]
fn glyphs_per_status() {
    let all = [
        Status::Done,
        Status::Running,
        Status::Failed,
        Status::NeedsYou,
        Status::Pending,
        Status::Skipped,
    ];
    let w = wf((0..6).map(|i| step(&format!("s{i}"), "")).collect());
    let nodes: Vec<(String, Status)> = all
        .iter()
        .enumerate()
        .map(|(i, s)| (format!("s{i}"), *s))
        .collect();
    let refs: Vec<(&str, Status, &str)> =
        nodes.iter().map(|(n, s)| (n.as_str(), *s, "")).collect();
    let s = state(&refs, "s1");
    let lines = render(&w, Some(&s), 80, Mode::Compact);
    assert_eq!(lines.len(), 6);
    let want = [
        style::success(),
        style::active(),
        style::danger(),
        style::accent().add_modifier(ratatui::style::Modifier::BOLD),
        style::subtle(),
        style::subtle(),
    ];
    for (i, line) in lines.iter().enumerate() {
        let glyph = all[i].glyph();
        assert_eq!(char_at(line, 2).map(String::from).as_deref(), Some(glyph));
        let span = line.spans.iter().find(|sp| sp.content == glyph).unwrap();
        assert_eq!(span.style, want[i], "{glyph}");
    }
    let name = lines[1].spans.iter().find(|sp| sp.content == "s1").unwrap();
    assert_eq!(name.style, style::strong());
    let done = lines[0].spans.iter().find(|sp| sp.content == "s0").unwrap();
    assert_eq!(done.style, style::fg());
    let skipped = lines[5].spans.iter().find(|sp| sp.content == "s5").unwrap();
    assert_eq!(skipped.style, style::muted());
}

#[test]
fn connectors_line_up() {
    for (name, w, s) in shapes() {
        for width in [60, 80, 120] {
            let full = render(&w, Some(&s), width, Mode::Full);
            for l in &full {
                let c = char_at(l, 2).unwrap_or(' ');
                assert!(
                    NODE_GLYPHS.contains(c) || "│├└".contains(c),
                    "{name} {width}: {:?} has {c:?} at the rail",
                    text(l)
                );
            }
            let spacer = |l: &Line| char_at(l, 2) == Some('│') && rest(l, 3).is_empty();
            let node = |l: &Line| char_at(l, 2).is_some_and(|c| NODE_GLYPHS.contains(c));
            assert_eq!(
                full.iter().filter(|l| spacer(l)).count(),
                w.steps.len() - 1,
                "{name}"
            );
            assert_eq!(
                full.iter().filter(|l| node(l)).count(),
                w.steps.len(),
                "{name}"
            );
            // Exactly one spacer between consecutive nodes: the line before
            // every node but the first is a spacer.
            for (i, l) in full.iter().enumerate().skip(1) {
                if node(l) {
                    assert!(
                        spacer(&full[i - 1]),
                        "{name}: no spacer before {:?}",
                        text(l)
                    );
                }
            }
            let compact = render(&w, Some(&s), width, Mode::Compact);
            assert!(
                !compact.iter().any(|l| text(l).trim() == "│" || spacer(l)),
                "{name}"
            );
        }
    }
    let (l, ls) = linear();
    let full = render(&l, Some(&ls), 80, Mode::Full);
    let kinds: Vec<bool> = full.iter().map(|l| char_at(l, 2) == Some('│')).collect();
    assert_eq!(kinds, [false, true, false, true, false, true, false]);
}

#[test]
fn parallel_group() {
    let (w, s) = parallel();
    let lines = render(&w, Some(&s), 80, Mode::Full);
    let header = find(&lines, "review");
    assert!(text(header).contains("1/3") && text(header).contains("require 2"));
    assert!(rest(find(&lines, "lint"), 2).starts_with("├─┬ ✓ lint"));
    assert!(rest(find(&lines, "security"), 2).starts_with("│ ├ ● security"));
    assert!(rest(find(&lines, "docs"), 2).starts_with("│ └ ○ docs"));
    assert!(lines.iter().any(|l| rest(l, 2) == "├─┘"));

    let last = wf(w.steps.iter().take(2).cloned().collect());
    let lines = render(&last, Some(&s), 80, Mode::Full);
    assert_eq!(rest(lines.last().unwrap(), 2), "└─┘");

    let mut failed = s.clone();
    failed.nodes.insert(
        "docs".into(),
        NodeRun {
            status: Status::Failed,
            detail: "boom".into(),
        },
    );
    let lines = render(&w, Some(&failed), 80, Mode::Full);
    let docs = find(&lines, "docs");
    assert!(text(docs).contains("failed · tolerated"));
    let glyph = docs.spans.iter().find(|sp| sp.content == "✗").unwrap();
    assert_eq!(glyph.style, style::muted());

    let preview = render(&w, None, 80, Mode::Full);
    assert!(text(find(&preview, "review")).contains("3 branches"));
}

#[test]
fn group_detail_follows_group_meta() {
    let (w, mut s) = parallel();
    if let Some(n) = s.nodes.get_mut("review") {
        n.detail = "isolated".into();
    }
    let lines = render(&w, Some(&s), 80, Mode::Compact);
    assert!(text(find(&lines, "review")).contains("1/3 · require 2  isolated"));
    assert!(!text(&render(&w, None, 80, Mode::Compact)[1]).contains("isolated"));

    let (w, mut s) = fanout(3);
    if let Some(n) = s.nodes.get_mut("migrate") {
        n.detail = "note".into();
    }
    let lines = render(&w, Some(&s), 120, Mode::Compact);
    assert!(text(find(&lines, "migrate")).ends_with("1/3 · all  note"));
}

fn bar_cells(line: &Line) -> usize {
    text(line)
        .chars()
        .filter(|c| *c == '▰' || *c == '▱')
        .count()
}

#[test]
fn fanout_rows() {
    let (w, s) = fanout(12);
    assert_eq!(
        bar_cells(find(&render(&w, Some(&s), 120, Mode::Full), "migrate")),
        12
    );
    assert_eq!(
        bar_cells(find(&render(&w, Some(&s), 80, Mode::Full), "migrate")),
        8
    );
    for width in [36, 50] {
        let lines = render(&w, Some(&s), width, Mode::Full);
        assert!(lines.iter().all(|l| bar_cells(l) == 0), "{width}");
    }

    let lines = render(&w, Some(&s), 80, Mode::Full);
    let child_glyphs: Vec<char> = lines
        .iter()
        .filter(|l| text(l).contains('#'))
        .filter_map(|l| char_at(l, 6))
        .collect();
    assert_eq!(child_glyphs.len(), 12);
    let rank = |c: &char| match c {
        '✗' => 0,
        '✓' => 2,
        _ => 1,
    };
    assert!(
        child_glyphs.windows(2).all(|p| rank(&p[0]) <= rank(&p[1])),
        "{child_glyphs:?}"
    );
    assert_eq!(child_glyphs.first(), Some(&'✗'));
    assert_eq!(child_glyphs.last(), Some(&'✓'));

    let (w, s) = fanout(25);
    let lines = render(&w, Some(&s), 80, Mode::Full);
    let rows: Vec<usize> = (0..lines.len())
        .filter(|&i| text(&lines[i]).contains('#'))
        .collect();
    assert_eq!(rows.len(), 20);
    let summary = &lines[rows[19] + 1];
    assert!(text(summary).contains("+5 more"), "{:?}", text(summary));
    assert!(rest(summary, 2).starts_with("│ └ "));
}

#[test]
fn fanout_nodes_form() {
    let (w, s) = nodes();
    let lines = render(&w, Some(&s), 80, Mode::Full);
    assert!(text(&lines[0]).contains("build (nodes)"));
    let order: Vec<String> = lines
        .iter()
        .skip(1)
        .filter_map(|l| rest(l, 8).split(' ').next().map(str::to_owned))
        .filter(|n| !n.is_empty())
        .collect();
    assert_eq!(order, ["schema", "api", "ui", "e2e"]);
    let e2e = find(&lines, "e2e");
    assert_eq!(char_at(e2e, 6), Some('⊘'));
    assert!(text(e2e).contains("skipped · ui failed"));
    assert!(text(find(&lines, " ui")).contains("skipped · api failed"));

    let preview = render(&w, None, 80, Mode::Full);
    assert!(text(find(&preview, " ui ")).contains("needs api"));
    assert!(text(&preview[0]).contains("4 nodes"));
}

#[test]
fn loop_back_edge() {
    let (w, s) = looped();
    let lines = render(&w, Some(&s), 80, Mode::Full);
    let start = lines
        .iter()
        .position(|l| text(l).contains("implement"))
        .unwrap();
    let end = lines
        .iter()
        .position(|l| text(l).contains("review"))
        .unwrap();
    assert!(text(&lines[start]).starts_with("╭▶"));
    assert!(text(&lines[end]).starts_with("╰─"));
    for l in &lines[start + 1..end] {
        assert!(text(l).starts_with('│'), "{:?}", text(l));
    }
    assert_eq!(col_of(&lines[start], '╭'), Some(0));
    assert_eq!(col_of(&lines[end], '╰'), Some(0));
    assert_eq!(col_of(&lines[start], '▶'), Some(1));
    assert_eq!(char_at(&lines[start], 2), Some('✓'));
    assert!(text(&lines[end]).contains("↺ 2/5"));
    let preview = render(&w, None, 80, Mode::Full);
    assert!(text(find(&preview, "review")).contains("↺ ×5"));
}

#[test]
fn loops_sharing_an_endpoint_take_two_lanes() {
    let w = wf(vec![
        step("a", ""),
        looping("b", "a", 2),
        looping("c", "b", 3),
    ]);
    for width in [36, 60, 80, 120] {
        assert_fits(&render(&w, None, width, Mode::Full), width);
    }
    let lines = render(&w, None, 80, Mode::Full);
    for name in ["a", "b", "c"] {
        let row = lines
            .iter()
            .find(|l| rest(l, 7).split(' ').next() == Some(name))
            .unwrap();
        assert_eq!(char_at(row, 4), Some('○'), "{:?}", text(row));
    }
    let b = lines.iter().find(|l| rest(l, 7).starts_with("b ")).unwrap();
    assert!(text(b).starts_with("╰─╭▶"), "{:?}", text(b));
}

#[test]
fn loops_past_two_lanes_collapse() {
    let w = wf(vec![
        step("a", ""),
        step("b", ""),
        looping("c", "a", 2),
        looping("d", "b", 2),
        looping("e", "c", 2),
    ]);
    let lines = render(&w, None, 80, Mode::Full);
    assert!(text(find(&lines, " e ")).contains("↺ ×2 → c"));
    assert!(!text(find(&lines, " d ")).contains('→'));
    assert_fits(&lines, 80);
}
