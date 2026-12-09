//! The task tree: follow-ups and fanout children under the task they came
//! from, and in the branch view also tasks under the task owning their
//! target branch. A folded row hides its subtree and counts it in a marker.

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
    /// Descendants hidden under this folded row; 0 when expanded or childless.
    pub(crate) hidden: usize,
}

/// Orders `tasks` depth-first under their parents, returning the reordered
/// tasks with one entry per row. Siblings are listed by edge, then oldest
/// first.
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
            // A follow-up targeting its origin's own branch is drawn as a follow-up.
            let onto_origin = listed(t.follow_up_of, i)
                .and_then(|o| tasks.get(o))
                .is_some_and(|o| !o.branch.is_empty() && o.branch == t.target_branch);
            let branch = owner
                .get(t.target_branch.as_str())
                .copied()
                .filter(|p| *p != i && !t.target_branch.is_empty() && !onto_origin);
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
        kids.sort_by_key(|(i, edge)| (*edge, id_of(i)));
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

/// Drops the subtree of every row with children that `folded` picks, given
/// the row and its descendants, and counts the dropped rows on it. The kept
/// rows' connectors stay right, because whole subtrees go.
pub(crate) fn fold(
    tasks: Vec<TaskInfo>,
    entries: Vec<TreeEntry>,
    folded: impl Fn(&TaskInfo, &[TaskInfo]) -> bool,
) -> (Vec<TaskInfo>, Vec<TreeEntry>) {
    // Per row: 0 when dropped, else 1 plus the rows it hides.
    let mut keep = vec![0; entries.len()];
    let mut i = 0;
    while let Some(e) = entries.get(i) {
        let end = entries.iter().skip(i + 1).position(|d| d.depth <= e.depth).map_or(entries.len(), |n| i + 1 + n);
        let hidden = end - i - 1;
        let fold = hidden > 0
            && match (tasks.get(i), tasks.get(i + 1..end)) {
                (Some(t), Some(desc)) => folded(t, desc),
                _ => false,
            };
        if let Some(k) = keep.get_mut(i) {
            *k = if fold { hidden + 1 } else { 1 };
        }
        i = if fold { end } else { i + 1 };
    }
    tasks
        .into_iter()
        .zip(entries)
        .zip(keep)
        .filter(|(_, k)| *k > 0)
        .map(|((t, e), k)| (t, TreeEntry { hidden: k - 1, ..e }))
        .unzip()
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
        self.order.push((idx, TreeEntry { depth, is_last, ancestors: ancestors.to_vec(), edge, hidden: 0 }));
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
        let mut prefix = self.connectors(false);
        prefix.extend(self.marker());
        self.cell(prefix, title, width, Style::new())
    }

    /// The fold marker then the title, without connectors.
    pub(crate) fn marked_cell(&self, title: &str, width: usize) -> Vec<Span<'static>> {
        self.cell(self.marker().into_iter().collect(), title, width, Style::new())
    }

    /// `▸n ` on a folded row.
    fn marker(&self) -> Option<Span<'static>> {
        (self.hidden > 0).then(|| Span::styled(format!("▸{} ", self.hidden), style::subtle()))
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
            // Connector and marker glyphs are one cell each.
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
        assert_eq!(ids(&ordered), vec![5, 1, 2, 4, 3]);
        let cells: Vec<String> = entries.iter().map(|e| text(&e.branch_cell("", 6)).trim_end().to_owned()).collect();
        assert_eq!(cells, vec!["├─", "└─", "  ├─", "  │ └─", "  └─"]);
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
        assert_eq!(order, vec![5, 1, 2, 3, 4]);
        assert_eq!(cells, vec!["", "", "├═", "├═", "└┄"]);
    }

    #[test]
    fn children_are_oldest_first_under_newest_first_roots() {
        let tasks = vec![t(9, "", ""), follow(5, 1), follow(4, 1), fan(3, 1), fan(2, 1), t(1, "", ""), follow(8, 9), follow(7, 9)];
        let (ordered, _) = build(tasks.clone(), Mode::Merged);
        assert_eq!(ids(&ordered), vec![9, 7, 8, 1, 2, 3, 4, 5]);
        let (order, _) = relation(tasks);
        assert_eq!(order, vec![9, 7, 8, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn nesting_is_full_depth() {
        let (order, cells) =
            relation(vec![t(1, "", ""), fan(2, 1), fan(3, 2), fan(4, 1), follow(5, 1), follow(6, 5), follow(7, 6)]);
        assert_eq!(order, vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(cells, vec!["", "├═", "│ └═", "├═", "└┄", "  └┄", "    └┄"]);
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
    fn follow_up_targeting_its_origin_branch_keeps_the_follow_up_glyph() {
        let mut next = follow(2, 1);
        next.branch = "b2".into();
        next.target_branch = "b1".into();
        let mut after = follow(3, 2);
        after.target_branch = "b2".into();
        let (ordered, entries) = build(vec![t(1, "b1", ""), next, after, t(4, "b4", "b1")], Mode::Merged);
        assert_eq!(ids(&ordered), vec![1, 4, 2, 3]);
        let cells: Vec<String> = entries.iter().map(|e| text(&e.branch_cell("", 8)).trim_end().to_owned()).collect();
        assert_eq!(cells, vec!["└─", "  ├─", "  └┄", "    └┄"]);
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

    /// Folds the rows whose IDs are in `fold_ids`, recording every row the
    /// predicate is asked about.
    fn folded(tasks: Vec<TaskInfo>, fold_ids: &[i64]) -> (Vec<i64>, Vec<TreeEntry>, Vec<i64>) {
        let mut sorted = tasks;
        sorted.sort_by_key(|t| std::cmp::Reverse(t.id));
        let (ordered, entries) = build(sorted, Mode::Relation);
        let asked = std::cell::RefCell::new(Vec::new());
        let (kept, entries) = fold(ordered, entries, |t, _| {
            asked.borrow_mut().push(t.id);
            fold_ids.contains(&t.id)
        });
        (ids(&kept), entries, asked.into_inner())
    }

    #[test]
    fn fold_drops_the_subtree_and_counts_it() {
        // 1 ├═2 (└═3), ├═4, └┄5 (└┄6)
        let tasks = vec![t(1, "", ""), fan(2, 1), fan(3, 2), fan(4, 1), follow(5, 1), follow(6, 5)];
        let (kept, entries, _) = folded(tasks.clone(), &[1]);
        assert_eq!(kept, vec![1]);
        assert_eq!(entries[0].hidden, 5, "grandchildren count too");

        let (kept, entries, _) = folded(tasks, &[4, 2]);
        assert_eq!(kept, vec![1, 2, 4, 5, 6]);
        assert_eq!(entries.iter().map(|e| e.hidden).collect::<Vec<_>>(), vec![0, 1, 0, 0, 0]);
        assert_eq!(titles(&entries), vec!["", "├═▸1", "├═", "└┄", "  └┄"]);
    }

    #[test]
    fn fold_keeps_the_connectors_of_remaining_rows() {
        // 1 ├═2 (└┄7), ├═3 (└┄5 └┄6), └═4
        let tasks = vec![t(1, "", ""), fan(2, 1), fan(3, 1), fan(4, 1), follow(5, 3), follow(6, 5), follow(7, 2)];
        let (open_ids, open, _) = folded(tasks.clone(), &[]);
        assert_eq!(open_ids, vec![1, 2, 7, 3, 5, 6, 4]);
        let (kept, entries, _) = folded(tasks, &[3]);
        assert_eq!(kept, vec![1, 2, 7, 3, 4]);
        assert_eq!(titles(&entries), vec!["", "├═", "│ └┄", "├═▸2", "└═"]);
        for (id, e) in kept.iter().zip(&entries) {
            let before = open_ids.iter().position(|o| o == id).and_then(|i| open.get(i)).unwrap();
            assert_eq!(&TreeEntry { hidden: 0, ..e.clone() }, before, "row {id}");
        }
    }

    #[test]
    fn nested_folds() {
        let tasks = vec![t(1, "", ""), fan(2, 1), fan(3, 2), fan(4, 2)];
        let (kept, entries, _) = folded(tasks.clone(), &[2]);
        assert_eq!(kept, vec![1, 2]);
        assert_eq!((entries[0].hidden, entries[1].hidden), (0, 2));
        let (kept, entries, asked) = folded(tasks, &[1, 2]);
        assert_eq!(kept, vec![1]);
        assert_eq!(entries[0].hidden, 3);
        assert_eq!(asked, vec![1], "a hidden row is not asked");
    }

    #[test]
    fn childless_rows_are_never_asked() {
        let (_, _, asked) = folded(vec![t(1, "", ""), fan(2, 1), t(3, "", ""), follow(4, 2)], &[]);
        assert_eq!(asked, vec![1, 2]);
    }

    #[test]
    fn marker_renders_before_the_title() {
        let (_, entries, _) = folded(vec![t(1, "", ""), fan(2, 1), fan(3, 2), fan(4, 2), fan(5, 1)], &[1, 2]);
        let root = &entries[0];
        assert_eq!(text(&root.title_cell("title", 12)), "▸4 title    ");
        assert_eq!(text(&root.marked_cell("title", 12)), "▸4 title    ");
        let (_, entries, _) = folded(vec![t(1, "", ""), fan(2, 1), fan(3, 2), fan(4, 2), fan(5, 1)], &[2]);
        let mid = entries.iter().find(|e| e.hidden > 0).unwrap();
        let cell = mid.title_cell("title", 12);
        assert_eq!(text(&cell), "├═▸2 title  ");
        assert_eq!(cell.iter().find(|s| s.content.starts_with('▸')).unwrap().style, style::subtle());
        assert_eq!(text(&mid.marked_cell("title", 12)), "▸2 title    ");
        assert!(!text(&mid.branch_cell("b", 12)).contains('▸'), "no marker on the branch");
        assert!(!text(&entries[0].title_cell("t", 6)).contains('▸'), "an open parent has none");
    }

    #[test]
    fn marked_cells_keep_their_width() {
        let deep: Vec<TaskInfo> = (1..=14).map(|i| if i == 1 { t(1, "", "") } else { follow(i, i - 1) }).collect();
        let (_, entries, _) = folded(deep, &[12]);
        let e = entries.last().unwrap();
        assert_eq!(e.hidden, 2);
        for width in 0..30 {
            for title in ["日本語のタイトルがとても長い", "🚀 deploy 🚀 now", "plain"] {
                for cell in [e.title_cell(title, width), e.marked_cell(title, width)] {
                    let w: usize = cell.iter().map(Span::width).sum();
                    assert_eq!(w, width, "{:?}", text(&cell));
                }
            }
        }
    }
}
