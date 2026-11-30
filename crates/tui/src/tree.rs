//! The branch tree view.

use proto::task::TaskInfo;
use std::collections::BTreeMap;

/// Where a row sits in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeEntry {
    pub(crate) depth: usize,
    /// Last of its siblings: `└─`, else `├─`.
    pub(crate) is_last: bool,
    /// Per ancestor level, whether that ancestor has later siblings (`│ `).
    pub(crate) ancestors: Vec<bool>,
}

/// Orders `tasks` depth-first under the task owning each target branch,
/// returning the reordered tasks with one entry per row.
pub(crate) fn build(tasks: Vec<TaskInfo>) -> (Vec<TaskInfo>, Vec<TreeEntry>) {
    // The lowest ID owns a branch several tasks share.
    let mut owner: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, t) in tasks.iter().enumerate() {
        if t.branch.is_empty() {
            continue;
        }
        let e = owner.entry(t.branch.as_str()).or_insert(i);
        if tasks.get(*e).is_some_and(|o| t.id < o.id) {
            *e = i;
        }
    }
    let parents: Vec<Option<usize>> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| owner.get(t.target_branch.as_str()).copied().filter(|p| *p != i && !t.target_branch.is_empty()))
        .collect();
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut is_child = vec![false; tasks.len()];
    for (i, parent) in parents.iter().enumerate() {
        // A task caught in a target-branch cycle is listed as a root.
        if let Some(p) = *parent
            && !in_cycle(&parents, i)
        {
            children.entry(p).or_default().push(i);
            if let Some(c) = is_child.get_mut(i) {
                *c = true;
            }
        }
    }
    let id_of = |i: &usize| tasks.get(*i).map_or(0, |t| t.id);
    let mut roots: Vec<usize> = (0..tasks.len()).filter(|i| !is_child.get(*i).copied().unwrap_or(false)).collect();
    roots.sort_by_key(|i| std::cmp::Reverse(id_of(i)));
    for kids in children.values_mut() {
        kids.sort_by_key(|i| std::cmp::Reverse(id_of(i)));
    }

    let mut walk = Walk { children: &children, visited: vec![false; tasks.len()], order: Vec::new() };
    let last_root = roots.len().saturating_sub(1);
    for (ri, root) in roots.iter().enumerate() {
        walk.dfs(*root, 0, ri == last_root, &[]);
    }
    // Tasks caught in a cycle are never reached from a root.
    for i in 0..tasks.len() {
        walk.dfs(i, 0, true, &[]);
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
    children: &'a BTreeMap<usize, Vec<usize>>,
    visited: Vec<bool>,
    order: Vec<(usize, TreeEntry)>,
}

impl Walk<'_> {
    fn dfs(&mut self, idx: usize, depth: usize, is_last: bool, ancestors: &[bool]) {
        match self.visited.get_mut(idx) {
            Some(v) if !*v => *v = true,
            _ => return,
        }
        self.order.push((idx, TreeEntry { depth, is_last, ancestors: ancestors.to_vec() }));
        let mut next = ancestors.to_vec();
        next.push(!is_last);
        let kids = self.children.get(&idx).cloned().unwrap_or_default();
        let last = kids.len().saturating_sub(1);
        for (ci, kid) in kids.into_iter().enumerate() {
            self.dfs(kid, depth + 1, ci == last, &next);
        }
    }
}

impl TreeEntry {
    /// The connectors, then the branch cut or padded to the rest of `width`.
    pub(crate) fn branch_cell(&self, branch: &str, width: usize) -> String {
        let mut prefix: String = self.ancestors.iter().map(|more| if *more { "│ " } else { "  " }).collect();
        prefix.push_str(if self.is_last { "└─" } else { "├─" });
        let rest = width.saturating_sub(crate::chrome::str_width(&prefix));
        prefix + &crate::list::truncate_or_pad(branch, rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: i64, branch: &str, target: &str) -> TaskInfo {
        TaskInfo { id, branch: branch.into(), target_branch: target.into(), ..TaskInfo::default() }
    }

    #[test]
    fn nests_children_under_branch_owner() {
        let tasks = vec![t(5, "tail", "main"), t(4, "g", "f"), t(3, "s", "r"), t(2, "f", "r"), t(1, "r", "main")];
        let (ordered, entries) = build(tasks);
        let ids: Vec<i64> = ordered.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![5, 1, 3, 2, 4]);
        let cells: Vec<String> = entries.iter().map(|e| e.branch_cell("", 6).trim_end().to_owned()).collect();
        assert_eq!(cells, vec!["├─", "└─", "  ├─", "  └─", "    └─"]);
    }

    #[test]
    fn cycle_members_are_roots() {
        let (ordered, entries) = build(vec![t(3, "c", "b"), t(2, "b", "a"), t(1, "a", "b")]);
        let ids: Vec<i64> = ordered.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![2, 3, 1]);
        let depths: Vec<usize> = entries.iter().map(|e| e.depth).collect();
        assert_eq!(depths, vec![0, 1, 0]);
    }
}
