//! The task tree: follow-ups and fanout children under the task they came
//! from, and in the branch view also tasks under the task owning their
//! target branch.

use crate::style;
use proto::task::TaskInfo;
use ratatui::style::Style;
use ratatui::text::Span;
use std::collections::BTreeMap;

/// Why a row sits under its parent, in the order children are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Edge {
    /// The parent owns the child's target branch.
    Branch,
    /// The child was spawned by the parent's fanout step.
    Fanout,
    /// The child follows up the parent.
    FollowUp,
}

impl Edge {
    /// The connector of a middle and of a last child.
    fn glyphs(self) -> (&'static str, &'static str) {
        match self {
            Edge::Branch => ("├─", "└─"),
            Edge::Fanout => ("├═", "└═"),
            Edge::FollowUp => ("├┄", "└┄"),
        }
    }

    fn style(self) -> Style {
        match self {
            Edge::Branch => style::subtle(),
            Edge::Fanout => style::accent(),
            Edge::FollowUp => style::active(),
        }
    }
}

/// Which edges make a parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Fanout, then follow-up. Roots keep their input order.
    Relation,
    /// Branch, then fanout, then follow-up. Roots are ordered ID
    /// descending and draw a branch connector too.
    Merged,
}

/// Where a row sits in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeEntry {
    pub(crate) depth: usize,
    /// Last of its siblings: `└`, else `├`.
    pub(crate) is_last: bool,
    /// Per ancestor level, whether that ancestor has later siblings (`│ `).
    pub(crate) ancestors: Vec<bool>,
    /// The edge to the parent; `None` on a root.
    pub(crate) edge: Option<Edge>,
}

/// Orders `tasks` depth-first under their parents, returning the reordered
/// tasks with one entry per row.
pub(crate) fn build(tasks: Vec<TaskInfo>, mode: Mode) -> (Vec<TaskInfo>, Vec<TreeEntry>) {
    let index: BTreeMap<i64, usize> = tasks.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let listed = |id: Option<i64>, me: usize| id.and_then(|id| index.get(&id).copied()).filter(|p| *p != me);
    // The lowest ID owns a branch several tasks share.
    let mut owner: BTreeMap<&str, usize> = BTreeMap::new();
    if mode == Mode::Merged {
        for (i, t) in tasks.iter().enumerate() {
            if t.branch.is_empty() {
                continue;
            }
            let e = owner.entry(t.branch.as_str()).or_insert(i);
            if tasks.get(*e).is_some_and(|o| t.id < o.id) {
                *e = i;
            }
        }
    }
    let links: Vec<Option<(usize, Edge)>> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let branch = owner.get(t.target_branch.as_str()).copied().filter(|p| *p != i && !t.target_branch.is_empty());
            branch
                .map(|p| (p, Edge::Branch))
                .or_else(|| listed(t.fanout_parent.as_ref().map(|f| f.task_id), i).map(|p| (p, Edge::Fanout)))
                .or_else(|| listed(t.follow_up_of, i).map(|p| (p, Edge::FollowUp)))
        })
        .collect();
    let parents: Vec<Option<usize>> = links.iter().map(|l| l.map(|(p, _)| p)).collect();
    let mut children: BTreeMap<usize, Vec<(usize, Edge)>> = BTreeMap::new();
    let mut is_child = vec![false; tasks.len()];
    for (i, link) in links.iter().enumerate() {
        // A task caught in a parent cycle is listed as a root.
        if let Some((p, edge)) = *link
            && !in_cycle(&parents, i)
        {
            children.entry(p).or_default().push((i, edge));
            if let Some(c) = is_child.get_mut(i) {
                *c = true;
            }
        }
    }
    let id_of = |i: &usize| tasks.get(*i).map_or(0, |t| t.id);
    let mut roots: Vec<usize> = (0..tasks.len()).filter(|i| !is_child.get(*i).copied().unwrap_or(false)).collect();
    if mode == Mode::Merged {
        roots.sort_by_key(|i| std::cmp::Reverse(id_of(i)));
    }
    for kids in children.values_mut() {
        kids.sort_by_key(|(i, edge)| (*edge, std::cmp::Reverse(id_of(i))));
    }

    let mut walk = Walk { children: &children, visited: vec![false; tasks.len()], order: Vec::new() };
    let last_root = roots.len().saturating_sub(1);
    for (ri, root) in roots.iter().enumerate() {
        walk.dfs(*root, None, 0, ri == last_root, &[]);
    }
    // Tasks caught in a cycle are never reached from a root.
    for i in 0..tasks.len() {
        walk.dfs(i, None, 0, true, &[]);
    }

    let mut slots: Vec<Option<TaskInfo>> = tasks.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(slots.len());
    let mut entries = Vec::with_capacity(slots.len());
    for (idx, entry) in walk.order {
        if let Some(t) = slots.get_mut(idx).and_then(Option::take) {
            ordered.push(t);
            entries.push(entry);
        }
    }
    (ordered, entries)
}

/// Whether following parents from `start` leads back to it.
fn in_cycle(parents: &[Option<usize>], start: usize) -> bool {
    let mut at = parents.get(start).copied().flatten();
    for _ in 0..parents.len() {
        match at {
            Some(p) if p == start => return true,
            Some(p) => at = parents.get(p).copied().flatten(),
            None => return false,
        }
    }
    false
}

struct Walk<'a> {
    children: &'a BTreeMap<usize, Vec<(usize, Edge)>>,
    visited: Vec<bool>,
    order: Vec<(usize, TreeEntry)>,
}

impl Walk<'_> {
    fn dfs(&mut self, idx: usize, edge: Option<Edge>, depth: usize, is_last: bool, ancestors: &[bool]) {
        match self.visited.get_mut(idx) {
            Some(v) if !*v => *v = true,
            _ => return,
        }
        self.order.push((idx, TreeEntry { depth, is_last, ancestors: ancestors.to_vec(), edge }));
        let mut next = ancestors.to_vec();
        next.push(!is_last);
        let kids = self.children.get(&idx).cloned().unwrap_or_default();
        let last = kids.len().saturating_sub(1);
        for (ci, (kid, kind)) in kids.into_iter().enumerate() {
            self.dfs(kid, Some(kind), depth + 1, ci == last, &next);
        }
    }
}

impl TreeEntry {
    /// The Branch cell of the branch view: connectors from the root level,
    /// then the branch.
    pub(crate) fn branch_cell(&self, branch: &str, width: usize) -> Vec<Span<'static>> {
        self.cell(self.connectors(true), branch, width, style::muted())
    }

    /// The Title cell of the list: connectors from the first child level,
    /// so a root has none, then the title.
    pub(crate) fn title_cell(&self, title: &str, width: usize) -> Vec<Span<'static>> {
        self.cell(self.connectors(false), title, width, Style::new())
    }

    fn connectors(&self, from_root: bool) -> Vec<Span<'static>> {
        if !from_root && self.depth == 0 {
            return Vec::new();
        }
        let skip = usize::from(!from_root);
        let mut out: Vec<Span<'static>> = self
            .ancestors
            .iter()
            .skip(skip)
            .map(|more| Span::styled(if *more { "│ " } else { "  " }, style::subtle()))
            .collect();
        let edge = self.edge.unwrap_or(Edge::Branch);
        let (mid, last) = edge.glyphs();
        out.push(Span::styled(if self.is_last { last } else { mid }, edge.style()));
        out
    }

    /// `prefix` then `text` cut or padded to exactly `width` cells; a
    /// prefix wider than the cell is clipped.
    fn cell(&self, prefix: Vec<Span<'static>>, text: &str, width: usize, style: Style) -> Vec<Span<'static>> {
        let mut out = Vec::with_capacity(prefix.len() + 1);
        let mut room = width;
        for span in prefix {
            if room == 0 {
                break;
            }
            // Connector glyphs are one cell each.
            let kept: String = span.content.chars().take(room).collect();
            room -= crate::chrome::str_width(&kept);
            out.push(Span::styled(kept, span.style));
        }
        out.push(Span::styled(crate::list::truncate_or_pad(text, room), style));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::task::FanoutParentInfo;

    fn t(id: i64, branch: &str, target: &str) -> TaskInfo {
        TaskInfo { id, branch: branch.into(), target_branch: target.into(), ..TaskInfo::default() }
    }

    fn fan(id: i64, parent: i64) -> TaskInfo {
        TaskInfo {
            id,
            fanout_parent: Some(FanoutParentInfo { task_id: parent, step: "s".into(), item: format!("i{id}") }),
            ..TaskInfo::default()
        }
    }

    fn follow(id: i64, origin: i64) -> TaskInfo {
        TaskInfo { id, follow_up_of: Some(origin), ..TaskInfo::default() }
    }

    use crate::list::spans_text as text;

    fn ids(ordered: &[TaskInfo]) -> Vec<i64> {
        ordered.iter().map(|t| t.id).collect()
    }

    fn titles(entries: &[TreeEntry]) -> Vec<String> {
        entries.iter().map(|e| text(&e.title_cell("", 12)).trim_end().to_owned()).collect()
    }

    /// Input as the list feeds it: ID descending.
    fn relation(mut tasks: Vec<TaskInfo>) -> (Vec<i64>, Vec<String>) {
        tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
        let (ordered, entries) = build(tasks, Mode::Relation);
        (ids(&ordered), titles(&entries))
    }

    #[test]
    fn nests_children_under_branch_owner() {
        let tasks = vec![t(5, "tail", "main"), t(4, "g", "f"), t(3, "s", "r"), t(2, "f", "r"), t(1, "r", "main")];
        let (ordered, entries) = build(tasks, Mode::Merged);
        assert_eq!(ids(&ordered), vec![5, 1, 3, 2, 4]);
        let cells: Vec<String> = entries.iter().map(|e| text(&e.branch_cell("", 6)).trim_end().to_owned()).collect();
        assert_eq!(cells, vec!["├─", "└─", "  ├─", "  └─", "    └─"]);
    }

    #[test]
    fn cycle_members_are_roots() {
        let (ordered, entries) = build(vec![t(3, "c", "b"), t(2, "b", "a"), t(1, "a", "b")], Mode::Merged);
        assert_eq!(ids(&ordered), vec![2, 3, 1]);
        let depths: Vec<usize> = entries.iter().map(|e| e.depth).collect();
        assert_eq!(depths, vec![0, 1, 0]);
    }

    #[test]
    fn fanout_and_follow_up_children_nest_with_their_glyphs() {
        let (order, cells) = relation(vec![t(1, "", ""), fan(2, 1), fan(3, 1), follow(4, 1), t(5, "", "")]);
        assert_eq!(order, vec![5, 1, 3, 2, 4]);
        assert_eq!(cells, vec!["", "", "├═", "├═", "└┄"]);
    }

    #[test]
    fn nesting_is_full_depth() {
        let (order, cells) =
            relation(vec![t(1, "", ""), fan(2, 1), fan(3, 2), fan(4, 1), follow(5, 1), follow(6, 5), follow(7, 6)]);
        assert_eq!(order, vec![1, 4, 2, 3, 5, 6, 7]);
        assert_eq!(cells, vec!["", "├═", "├═", "│ └═", "└┄", "  └┄", "    └┄"]);
    }

    #[test]
    fn fanout_wins_over_follow_up() {
        let mut both = fan(3, 1);
        both.follow_up_of = Some(2);
        let (order, cells) = relation(vec![t(1, "", ""), t(2, "", ""), both]);
        assert_eq!(order, vec![2, 1, 3]);
        assert_eq!(cells, vec!["", "", "└═"]);
    }

    #[test]
    fn unlisted_parent_leaves_a_root() {
        let (order, cells) = relation(vec![fan(3, 1), follow(4, 2)]);
        assert_eq!(order, vec![4, 3]);
        assert_eq!(cells, vec!["", ""]);
    }

    #[test]
    fn relation_roots_keep_input_order() {
        let (ordered, _) = build(vec![t(2, "", ""), t(5, "", ""), fan(6, 2), t(1, "", "")], Mode::Relation);
        assert_eq!(ids(&ordered), vec![2, 6, 5, 1]);
    }

    #[test]
    fn merged_prefers_branch_then_fanout_then_follow_up() {
        let mut branch_child = fan(3, 1);
        branch_child.target_branch = "b2".into();
        let mut both = follow(5, 1);
        both.fanout_parent = Some(FanoutParentInfo { task_id: 2, step: "s".into(), item: "x".into() });
        let tasks = vec![t(1, "b1", ""), t(2, "b2", ""), branch_child, follow(4, 1), both];
        let (ordered, entries) = build(tasks, Mode::Merged);
        assert_eq!(ids(&ordered), vec![2, 3, 5, 1, 4]);
        let cells: Vec<String> = entries.iter().map(|e| text(&e.branch_cell("", 8)).trim_end().to_owned()).collect();
        assert_eq!(cells, vec!["├─", "│ ├─", "│ └═", "└─", "  └┄"]);
    }

    #[test]
    fn mixed_cycle_lists_every_task_once() {
        // 2 targets 1's branch; 1 follows up 2.
        let mut one = follow(1, 2);
        one.branch = "a".into();
        let (ordered, entries) = build(vec![t(2, "b", "a"), one, t(3, "c", "")], Mode::Merged);
        assert_eq!(ids(&ordered), vec![3, 2, 1]);
        assert!(entries.iter().all(|e| e.depth == 0 && e.edge.is_none()), "{entries:?}");
    }

    #[test]
    fn connectors_are_styled_by_edge() {
        let (_, entries) = build(vec![t(1, "", ""), fan(2, 1), follow(3, 1), t(4, "x", ""), t(5, "", "x")], Mode::Merged);
        let style_of = |depth_edge: Edge| {
            let e = entries.iter().find(|e| e.edge == Some(depth_edge)).unwrap();
            e.branch_cell("", 6).iter().find(|s| s.content.contains(['─', '═', '┄'])).unwrap().style
        };
        let (b, f, u) = (style_of(Edge::Branch), style_of(Edge::Fanout), style_of(Edge::FollowUp));
        assert!(b != f && f != u && b != u, "{b:?} {f:?} {u:?}");
        assert_eq!(b, style::subtle());
    }

    #[test]
    fn cells_keep_their_width() {
        let deep: Vec<TaskInfo> = (1..=12).map(|i| if i == 1 { t(1, "", "") } else { follow(i, i - 1) }).collect();
        let (_, entries) = build(deep, Mode::Relation);
        for e in &entries {
            for width in 0..30 {
                for title in ["日本語のタイトルがとても長い", "🚀 deploy 🚀 now", "plain"] {
                    let cell = e.title_cell(title, width);
                    let w: usize = cell.iter().map(Span::width).sum();
                    assert_eq!(w, width, "{:?}", text(&cell));
                }
            }
        }
        let last = entries.last().unwrap();
        assert_eq!(text(&last.title_cell("abcdefghij", 28)), "                    └┄abc...");
        assert_eq!(text(&last.title_cell("abcdefghij", 10)), "          ");
    }
}
