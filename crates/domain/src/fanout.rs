//! Published fanout items: normalization, dependency order and the aggregate a
//! fanout step leaves as its context.

use crate::text::quote;

/// Nested fanouts stop at this depth.
pub const MAX_FANOUT_DEPTH: i64 = 3;

/// The start of the error of a task failed because its blocker failed; such a
/// task never ran.
pub const CASCADE_FAILURE_PREFIX: &str = "blocker task #";

/// Each item's summary in the aggregate is cut to this many characters, and
/// further so that no item line exceeds [`LINE_CHARS`].
const SUMMARY_CHARS: usize = 120;
const LINE_CHARS: usize = 200;

/// One item a step published for a fanout step.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Item {
    pub slug: String,
    pub title: String,
    pub input: String,
    pub needs: Vec<String>,
}

/// Whether `slug` has the item slug shape: 1 to 64 letters, digits, `.`, `_` or
/// `-`, starting with a letter or digit. Fanout node names share it.
pub fn valid_slug(slug: &str) -> bool {
    let mut chars = slug.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && slug.chars().count() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Validates a published list and returns it normalized: missing slugs become
/// `item-<n>` and repeated needs are dropped.
pub fn normalize(items: Vec<Item>) -> Result<Vec<Item>, String> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    for (i, mut it) in items.into_iter().enumerate() {
        let n = i.saturating_add(1);
        if it.input.trim().is_empty() {
            return Err(format!("item {n}: input is empty"));
        }
        if it.slug.is_empty() {
            it.slug = format!("item-{n}");
        }
        if !valid_slug(&it.slug) {
            return Err(format!(
                "item {n}: invalid slug {} (letters, digits, '.', '_', '-'; must start with a letter or digit; max 64 chars)",
                quote(&it.slug)
            ));
        }
        if let Some(prev) = out.iter().position(|o| o.slug == it.slug) {
            return Err(format!(
                "item {n}: duplicate slug {} (also item {})",
                quote(&it.slug),
                prev.saturating_add(1)
            ));
        }
        out.push(it);
    }
    let slugs: Vec<String> = out.iter().map(|o| o.slug.clone()).collect();
    for it in &mut out {
        let mut needs: Vec<String> = Vec::new();
        for need in &it.needs {
            if needs.contains(need) {
                continue;
            }
            if *need == it.slug {
                return Err(format!("item {} needs itself", quote(need)));
            }
            if !slugs.contains(need) {
                return Err(format!("item {} needs unknown item {}", quote(&it.slug), quote(need)));
            }
            needs.push(need.clone());
        }
        it.needs = needs;
    }
    if let Some(cycle) = find_cycle(&out) {
        return Err(format!("cycle: {}", cycle.join(" -> ")));
    }
    Ok(out)
}

fn index_of(items: &[Item], slug: &str) -> Option<usize> {
    items.iter().position(|it| it.slug == slug)
}

/// The slugs along a dependency cycle, closed with its first slug, or
/// `None` when the graph is acyclic.
pub fn find_cycle(items: &[Item]) -> Option<Vec<String>> {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Unvisited,
        OnStack,
        Done,
    }
    fn visit(items: &[Item], i: usize, state: &mut [State], stack: &mut Vec<String>) -> Option<Vec<String>> {
        let it = items.get(i)?;
        if let Some(s) = state.get_mut(i) {
            *s = State::OnStack;
        }
        stack.push(it.slug.clone());
        for need in &it.needs {
            let Some(j) = index_of(items, need) else {
                continue;
            };
            match state.get(j).copied() {
                Some(State::OnStack) => {
                    let k = stack.iter().position(|s| s == need)?;
                    let mut cycle: Vec<String> = stack.get(k..).unwrap_or_default().to_vec();
                    cycle.push(need.clone());
                    return Some(cycle);
                }
                Some(State::Unvisited) => {
                    if let Some(c) = visit(items, j, state, stack) {
                        return Some(c);
                    }
                }
                _ => {}
            }
        }
        stack.pop();
        if let Some(s) = state.get_mut(i) {
            *s = State::Done;
        }
        None
    }
    let mut state = vec![State::Unvisited; items.len()];
    let mut stack = Vec::new();
    for i in 0..items.len() {
        if state.get(i) == Some(&State::Unvisited)
            && let Some(c) = visit(items, i, &mut state, &mut stack)
        {
            return Some(c);
        }
    }
    None
}

/// Item positions with every item after the items it needs; among ready items
/// the published order wins.
pub fn topo_order(items: &[Item]) -> Vec<usize> {
    let mut placed = vec![false; items.len()];
    let mut order = Vec::with_capacity(items.len());
    while order.len() < items.len() {
        let next = items.iter().enumerate().position(|(i, it)| {
            !placed.get(i).copied().unwrap_or(true)
                && it.needs.iter().all(|n| {
                    index_of(items, n).is_none_or(|j| placed.get(j).copied().unwrap_or(true))
                })
        });
        let Some(i) = next else {
            break;
        };
        if let Some(p) = placed.get_mut(i) {
            *p = true;
        }
        order.push(i);
    }
    order
}

/// What the aggregate knows about one item's child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildState {
    pub id: i64,
    /// The child's status, as its wire name.
    pub status: String,
    pub completed: bool,
    pub context: String,
    pub error: String,
}

/// One item of the aggregate: its child, or why it has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Child(ChildState),
    /// Never spawned because this need failed.
    Skipped(String),
    NotSpawned,
}

/// The first non-empty line of `s` with whitespace collapsed, cut to `limit`
/// characters with a trailing `…`.
pub fn summary_line(s: &str, limit: usize) -> String {
    let limit = limit.max(1);
    for line in s.split('\n') {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            continue;
        }
        if line.chars().count() > limit {
            let mut cut: String = line.chars().take(limit.saturating_sub(1)).collect();
            cut.push('…');
            return cut;
        }
        return line;
    }
    String::new()
}

/// The aggregate context of a fanout step: a header, then one line per item in
/// published or declared order.
pub fn aggregate(step: &str, policy: &str, entries: &[(String, Entry)]) -> String {
    let completed = entries
        .iter()
        .filter(|(_, e)| matches!(e, Entry::Child(c) if c.completed))
        .count();
    let mut lines = vec![format!("fanout {step}: {completed}/{} completed (require {policy})", entries.len())];
    for (slug, entry) in entries {
        let c = match entry {
            Entry::Skipped(need) => {
                lines.push(format!("- {slug} (skipped: need {need} failed)"));
                continue;
            }
            Entry::NotSpawned => {
                lines.push(format!("- {slug} (not spawned)"));
                continue;
            }
            Entry::Child(c) => c,
        };
        let prefix = format!("- {slug} #{} {} — ", c.id, c.status);
        let budget = LINE_CHARS.saturating_sub(prefix.chars().count());
        let summary = if c.completed {
            let s = summary_line(&c.context, SUMMARY_CHARS.min(budget));
            if s.is_empty() { "(no context)".to_owned() } else { s }
        } else {
            let wrap = "(failed: )".len();
            let mut reason = summary_line(&c.error, SUMMARY_CHARS.min(budget.saturating_sub(wrap)));
            if reason.is_empty() {
                reason.clone_from(&c.status);
            }
            format!("(failed: {reason})")
        };
        lines.push(format!("{prefix}{summary}"));
    }
    lines.join("\n")
}

/// The aggregate of an `allow_empty` fanout whose source published nothing.
pub fn empty_aggregate(step: &str) -> String {
    format!("fanout {step}: 0 items published (allow_empty)")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(slug: &str, needs: &[&str]) -> Item {
        Item {
            slug: slug.to_owned(),
            title: String::new(),
            input: "x".to_owned(),
            needs: needs.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn normalizes_and_rejects() {
        let out = normalize(vec![item("", &[]), item("b", &["item-1", "item-1"])]).unwrap_or_default();
        assert_eq!(out.first().map(|i| i.slug.as_str()), Some("item-1"));
        assert_eq!(out.get(1).map(|i| i.needs.len()), Some(1));
        let err = normalize(vec![item("a", &["b"]), item("b", &["a"])]).err().unwrap_or_default();
        assert_eq!(err, "cycle: a -> b -> a");
        assert!(!valid_slug("-bad"));
        assert!(!valid_slug(&"a".repeat(65)));
    }

    #[test]
    fn topo_breaks_ties_by_order() {
        let items = vec![item("late", &["early"]), item("early", &[])];
        assert_eq!(topo_order(&items), vec![1, 0]);
    }

    #[test]
    fn summary_cuts() {
        assert_eq!(summary_line("\n\n  a   b \nc", 120), "a b");
        assert_eq!(summary_line("abcdef", 4), "abc…");
    }
}
