use super::*;

type Tags = BTreeMap<Node, &'static str>;

fn rows(w: &Workflow, width: usize, mode: Mode, tags: &Tags) -> Vec<(Option<Node>, Line<'static>)> {
    outline(w, width, mode, tags, "merge")
}

/// Each selectable row's node beside its text, checked to be the only rows
/// that carry one.
fn nodes(w: &Workflow) -> Vec<Node> {
    let compact = rows(w, 80, Mode::Compact, &Tags::new());
    for (node, line) in &compact {
        let connector = text(line).chars().all(|c| " │├└─┬┘╭╰▶".contains(c));
        assert_eq!(node.is_none(), connector, "{:?}", text(line));
    }
    let got: Vec<Node> = compact.into_iter().filter_map(|(n, _)| n).collect();
    for (width, mode) in [(80, Mode::Full), (12, Mode::Compact), (45, Mode::Full)] {
        let other: Vec<Node> = rows(w, width, mode, &Tags::new()).into_iter().filter_map(|(n, _)| n).collect();
        assert_eq!(other, got, "{width} {mode:?}");
    }
    got
}

fn row_of(w: &Workflow, node: Node) -> String {
    let all = rows(w, 80, Mode::Full, &Tags::new());
    text(&all.iter().find(|(n, _)| *n == Some(node)).unwrap().1)
}

#[test]
fn linear_steps_then_on_complete() {
    let (w, _) = linear();
    assert_eq!(nodes(&w), [Node::Step(0), Node::Step(1), Node::Step(2), Node::Step(3), Node::OnComplete]);
    let all = rows(&w, 80, Mode::Full, &Tags::new());
    let shown: Vec<String> = all.iter().map(|(_, l)| text(l)).collect();
    assert_eq!(shown[shown.len() - 2].trim(), "│", "the rail reaches on_complete");
    assert_eq!(shown[shown.len() - 1].trim(), "■  on_complete: merge");
    assert!(shown.iter().any(|l| l.contains("approve") && l.ends_with("human")), "{shown:?}");
}

#[test]
fn parallel_branches_in_order() {
    let (w, _) = parallel();
    let branch = |index| Node::Branch { step: 1, index };
    assert_eq!(nodes(&w), [Node::Step(0), Node::Step(1), branch(0), branch(1), branch(2), Node::Step(2), Node::OnComplete]);
    assert!(row_of(&w, branch(1)).contains("security"));
}

#[test]
fn a_last_group_joins_the_rail_to_on_complete() {
    let w = wf(vec![group("review", "", &[("a", ""), ("b", "")])]);
    nodes(&w);
    let all = rows(&w, 80, Mode::Compact, &Tags::new());
    assert!(all.iter().any(|(n, l)| n.is_none() && text(l).trim() == "├─┘"));
}

#[test]
fn fanout_nodes_keep_their_declaration_index() {
    let w = wf(vec![fanout_from("split"), fanout_nodes("port", &[("late", &["early"]), ("early", &[]), ("last", &["late"])])]);
    let node = |index| Node::FanoutChild { step: 1, index };
    assert_eq!(nodes(&w), [Node::Step(0), Node::Step(1), node(1), node(0), node(2), Node::OnComplete]);
    assert!(row_of(&w, node(0)).contains("late") && row_of(&w, node(1)).contains("early"));
}

#[test]
fn loops_around_groups_and_fanouts() {
    let w = wf(vec![
        step("plan", ""),
        group("review", "", &[("a", ""), ("b", "")]),
        fanout_nodes("port", &[("x", &[])]),
        looping("fix", "review", 3),
        looping("polish", "polish", 2),
    ]);
    assert_eq!(
        nodes(&w),
        [
            Node::Step(0),
            Node::Step(1),
            Node::Branch { step: 1, index: 0 },
            Node::Branch { step: 1, index: 1 },
            Node::Step(2),
            Node::FanoutChild { step: 2, index: 0 },
            Node::Step(3),
            Node::Step(4),
            Node::OnComplete,
        ]
    );
    assert!(row_of(&w, Node::Step(3)).contains("↺ ×3"));
}

#[test]
fn marks_outlast_names_and_replace_human() {
    let approve = Step { human: true, ..Step::pseudo("承認する🚀とても長い名前-with-a-long-tail") };
    let w = wf(vec![looping("implementing-a-long-name", "implementing-a-long-name", 3), approve]);
    let tags = Tags::from([(Node::Step(0), "+ project"), (Node::Step(1), "~ project"), (Node::OnComplete, "~ project")]);
    for width in 8..70 {
        for (node, line) in rows(&w, width, Mode::Compact, &tags) {
            assert!(line.width() <= width, "{width}: {:?}", text(&line));
            let Some(node) = node else { continue };
            let mark = if node == Node::Step(0) { '+' } else { '~' };
            assert!(text(&line).contains(mark), "{width}: {:?}", text(&line));
            assert!(!text(&line).contains("human"));
        }
    }
    let wide = rows(&w, 34, Mode::Compact, &tags);
    assert!(text(&wide[0].1).ends_with("+ project") && wide[0].1.width() == 34, "{:?}", text(&wide[0].1));
}
