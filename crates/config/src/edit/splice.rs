//! Structural changes to a YAML text: entries and list items removed, inserted
//! and moved. Like [`super::change`], every way of writing one is parsed again
//! and taken only when the document holds exactly the intended change.

use super::change::{self, Fault, New, Prose, block_items, floor, flow_value, word};
use super::scalar::{blanks_after, column, cut, eol, flow_end, indent_of, line_start, next_line};
use super::tree::{self, Node, Seg, Value};
use crate::fanout_check::step_refs;
use crate::messages;

/// A text under edit. Paths refer to the text as it is at each call.
#[derive(Debug, Clone)]
pub(super) struct Editor {
    pub(super) text: String,
}

/// A stretch of the text.
type Range = (usize, usize);

fn not_safe() -> String {
    messages::EDIT_UNSAFE.to_owned()
}

/// The text of `fault` for an edit of something other than a prompt.
fn reworded(fault: Fault) -> String {
    match fault {
        Fault::NotFound => messages::EDIT_PLACE_NOT_FOUND.to_owned(),
        Fault::Alias => messages::EDIT_PLACE_ALIAS.to_owned(),
        Fault::NotScalar => messages::EDIT_PLACE_NOT_SCALAR.to_owned(),
        Fault::Unsafe => not_safe(),
        Fault::Yaml(e) => e,
    }
}

impl Editor {
    pub(super) fn new(text: &str) -> Editor {
        Editor { text: text.to_owned() }
    }

    pub(super) fn root(&self) -> Result<Node, String> {
        tree::parse(&self.text)?.ok_or_else(|| messages::EDIT_PLACE_NOT_FOUND.to_owned())
    }

    /// Whether `path` leads to a value other than null.
    pub(super) fn has(&self, path: &[Seg]) -> Result<bool, String> {
        Ok(self.root()?.follow(path).is_some_and(|n| !n.is_null()))
    }

    /// Sets the value at `path`, adding the mappings that lead to it.
    pub(super) fn set(&mut self, path: &[Seg], new: &New) -> Result<(), String> {
        self.text = change::apply(&self.text, path, new).map_err(reworded)?;
        Ok(())
    }

    /// Takes the first of `write`'s candidates that turns the document into
    /// `want`. The text it sees ends with a line break, whose lack is restored.
    fn take(&mut self, want: &Node, write: impl FnOnce(&str) -> Option<Vec<String>>) -> Result<(), String> {
        let end = eol(&self.text);
        let open = !self.text.ends_with('\n');
        let source = if open { format!("{}{end}", self.text) } else { self.text.clone() };
        self.text = write(&source)
            .into_iter()
            .flatten()
            .map(|t| if open { t.strip_suffix(end).unwrap_or(&t).to_owned() } else { t })
            .find(|t| matches!(tree::parse(t), Ok(Some(now)) if tree::same(&now, want)))
            .ok_or_else(not_safe)?;
        Ok(())
    }

    /// Removes the mapping entry or list item at `path`. A mapping left empty
    /// becomes `{}`; a list keeps at least one item.
    pub(super) fn remove(&mut self, path: &[Seg]) -> Result<(), String> {
        let root = self.root()?;
        let (last, above) = owned(&root, path)?;
        let parent = root.follow(above).ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        let mut want = root.clone();
        let list = follow_mut(&mut want, above).ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        match (last, &mut list.value) {
            (Seg::At(i), Value::Seq(items)) if items.len() > 1 => {
                let at = *i;
                items.remove(at);
                self.take(&want, |src| {
                    if parent.is_flow() {
                        let ranges = flow_items(src, parent)?;
                        return uncommented(src, parent, &ranges).then_some(vec![without(src, joined_range(&ranges, at)?)]);
                    }
                    Some(vec![without(src, *block_ranges(src, parent)?.get(at)?)])
                })
            }
            (Seg::Key(name), Value::Map(entries)) => {
                entries.retain(|(k, _)| k.text() != name);
                let key = match above.split_last() {
                    Some((Seg::Key(key), rest)) => root.follow(rest).and_then(|n| n.entry(key)).map(|(_, k, _)| k),
                    _ => None,
                };
                self.take(&want, |src| remove_entry(src, parent, name, key).map(|t| vec![t]))
            }
            _ => Err(not_safe()),
        }
    }

    /// Inserts `new` into the list at `path` before position `at`, on the side
    /// of the item before it when `after`. A missing or empty list is written.
    pub(super) fn insert(&mut self, path: &[Seg], at: usize, new: &New, after: bool) -> Result<(), String> {
        let root = self.root()?;
        let list = root.follow(path);
        if list.is_none_or(|n| n.is_null() || matches!(&n.value, Value::Seq(items) if items.is_empty())) {
            return self.set(path, &New::Seq(vec![new.clone()]));
        }
        let list = list.ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        let count = list.items().len();
        if count == 0 || at > count || list.foreign {
            return Err(messages::EDIT_PLACE_NOT_FOUND.to_owned());
        }
        let after = at == count || (after && at > 0);
        let mut want = root.clone();
        if let Some(Value::Seq(items)) = follow_mut(&mut want, path).map(|n| &mut n.value) {
            items.insert(at, node_of(new));
        }
        self.take(&want, |src| {
            if list.is_flow() {
                let ranges = flow_items(src, list)?;
                // A comment beside the new item would seem to be about it.
                let from = at.checked_sub(1).and_then(|i| ranges.get(i)).map_or(list.end, |r| r.1);
                let to = ranges.get(at).map(|r| r.0).or_else(|| flow_end(src, list.start))?;
                if cut(src, from, to).contains('#') {
                    return None;
                }
                let text = flow_value(new);
                return Some(vec![if after {
                    put(src, ranges.get(at.checked_sub(1)?)?.1, &format!(", {text}"))
                } else {
                    put(src, ranges.get(at)?.0, &format!("{text}, "))
                }]);
            }
            let ranges = block_ranges(src, list)?;
            let indent = dash(src, list.items().first()?).map(|d| column(src, d))?;
            let pos = if after { ranges.get(at.checked_sub(1)?)?.1 } else { ranges.get(at)?.0 };
            // Items set apart by blank lines stay so.
            let apart = ranges.windows(2).any(|w| matches!(w, [a, b] if cut(src, a.1, b.0).trim_matches(' ').starts_with(['\n', '\r'])));
            let eol = eol(src);
            let mut out = Vec::new();
            for gap in [apart, false] {
                let blanks = if after { blanks_after(src, pos) } else { usize::from(gap) };
                for prose in Prose::ALL {
                    let Some(lines) = block_items(std::slice::from_ref(new), indent, prose, blanks) else { continue };
                    let text = format!("{}{eol}", lines.join(eol));
                    let gap = if gap { eol } else { "" };
                    out.push(put(src, pos, &if after { format!("{gap}{text}") } else { format!("{text}{gap}") }));
                }
            }
            Some(out)
        })
    }

    /// Moves item `from` of the list at `path` to position `to`. Comments right
    /// above an item go with it; what separates the items stays.
    pub(super) fn shift(&mut self, path: &[Seg], from: usize, to: usize) -> Result<(), String> {
        if from == to {
            return Ok(());
        }
        let root = self.root()?;
        let list = root.follow(path).ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        let count = list.items().len();
        if from >= count || to >= count || list.foreign {
            return Err(messages::EDIT_PLACE_NOT_FOUND.to_owned());
        }
        let mut order: Vec<usize> = (0..count).collect();
        let moved = order.remove(from);
        order.insert(to, moved);
        let mut want = root.clone();
        if let Some(Value::Seq(items)) = follow_mut(&mut want, path).map(|n| &mut n.value) {
            let moved = items.remove(from);
            items.insert(to, moved);
        }
        self.take(&want, |src| {
            let ranges = if list.is_flow() {
                flow_items(src, list).filter(|ranges| uncommented(src, list, ranges))?
            } else {
                block_ranges(src, list)?
            };
            // A block scalar that keeps its trailing lines cannot come before
            // a separator, so the separators may also go with their items.
            Some([false, true].into_iter().filter_map(|carry| reordered(src, &ranges, &order, carry)).collect())
        })
    }

    /// Renames the key at `path`.
    pub(super) fn rename_key(&mut self, path: &[Seg], name: &str) -> Result<(), String> {
        let root = self.root()?;
        let (Seg::Key(old), above) = owned(&root, path)? else { return Err(not_safe()) };
        let (_, key, _) = root.follow(above).and_then(|n| n.entry(old)).ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        let mut want = root.clone();
        if let Some(Value::Map(entries)) = follow_mut(&mut want, above).map(|n| &mut n.value) {
            entries.iter_mut().filter(|(k, _)| k.text() == old).for_each(|(k, _)| k.value = Value::Str(name.to_owned()));
        }
        self.take(&want, |src| Some(vec![replaced(src, (key.start, key.end), &word(name))]))
    }

    /// Points every `{{steps.<old>}}` placeholder under `path` at `new`.
    pub(super) fn rename_refs(&mut self, path: &[Seg], old: &str, new: &str) -> Result<(), String> {
        let root = self.root()?;
        let body = root.follow(path).ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        let mut ranges = Vec::new();
        placeholders(&self.text, body, None, old, &mut ranges);
        if ranges.is_empty() {
            return Ok(());
        }
        ranges.sort_unstable();
        let mut want = root.clone();
        if let Some(body) = follow_mut(&mut want, path) {
            rename_strings(body, old, new);
        }
        self.take(&want, |src| {
            let text = ranges.iter().rev().fold(src.to_owned(), |text, range| {
                let part = renamed(cut(&text, range.0, range.1), old, new);
                replaced(&text, *range, &part)
            });
            Some(vec![text])
        })
    }
}

/// `text` with its `{{steps.<old>}}` placeholders naming `new`.
pub(super) fn renamed(text: &str, old: &str, new: &str) -> String {
    ["}}", ".output}}"]
        .iter()
        .fold(text.to_owned(), |text, end| text.replace(&format!("{{{{steps.{old}{end}"), &format!("{{{{steps.{new}{end}")))
}

/// Whether `text` has a `{{steps.<name>}}` placeholder for one of `names`.
pub(super) fn refers(text: &str, names: &[String]) -> bool {
    step_refs(text).iter().any(|r| {
        let step = r.strip_suffix(".output").unwrap_or(r);
        names.iter().any(|n| n == step || n == r)
    })
}

fn rename_strings(node: &mut Node, old: &str, new: &str) {
    match &mut node.value {
        Value::Str(text) => *text = renamed(text, old, new),
        Value::Seq(items) => items.iter_mut().for_each(|n| rename_strings(n, old, new)),
        Value::Map(entries) => entries.iter_mut().for_each(|(_, v)| rename_strings(v, old, new)),
        Value::Null | Value::Typed(_) => {}
    }
}

/// The source ranges of the strings under `node` that refer to `old`.
fn placeholders(src: &str, node: &Node, key: Option<&Node>, old: &str, out: &mut Vec<Range>) {
    if node.foreign {
        return;
    }
    match &node.value {
        Value::Str(text) if renamed(text, old, "") != *text => out.push((node.start, floor(src, node, key))),
        Value::Seq(items) => items.iter().for_each(|n| placeholders(src, n, None, old, out)),
        Value::Map(entries) => entries.iter().for_each(|(k, v)| placeholders(src, v, Some(k), old, out)),
        Value::Null | Value::Str(_) | Value::Typed(_) => {}
    }
}

/// `path` split at its end, after checking that nothing on it is shared.
fn owned<'p>(root: &Node, path: &'p [Seg]) -> Result<(&'p Seg, &'p [Seg]), String> {
    let mut node = root;
    for seg in path {
        let (key, next) = match seg {
            Seg::Key(name) => node.entry(name).map(|(_, k, v)| (Some(k), v)),
            Seg::At(i) => node.items().get(*i).map(|v| (None, v)),
        }
        .ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        if node.foreign || key.is_some_and(|k| k.foreign) {
            return Err(messages::EDIT_PLACE_ALIAS.to_owned());
        }
        node = next;
    }
    path.split_last().ok_or_else(|| messages::EDIT_PLACE_NOT_FOUND.to_owned())
}

fn follow_mut<'a>(node: &'a mut Node, path: &[Seg]) -> Option<&'a mut Node> {
    path.iter().try_fold(node, |node, seg| match (seg, &mut node.value) {
        (Seg::Key(name), Value::Map(entries)) => entries.iter_mut().find(|(k, _)| k.text() == name).map(|(_, v)| v),
        (Seg::At(i), Value::Seq(items)) => items.get_mut(*i),
        _ => None,
    })
}

/// `new` as a parsed node, with no place in a text.
fn node_of(new: &New) -> Node {
    let node = |value| Node { start: 0, end: 0, line: 0, foreign: false, value };
    node(match new {
        New::Text(text) | New::Word(text) => Value::Str(text.clone()),
        New::Typed(text) => Value::Typed(text.clone()),
        New::Null => Value::Null,
        New::Map(entries) => {
            Value::Map(entries.iter().map(|(k, v)| (node(Value::Str(k.clone())), node_of(v))).collect())
        }
        New::Seq(items) => Value::Seq(items.iter().map(node_of).collect()),
    })
}

fn put(src: &str, at: usize, text: &str) -> String {
    replaced(src, (at, at), text)
}

fn without(src: &str, range: Range) -> String {
    replaced(src, range, "")
}

fn replaced(src: &str, (from, to): Range, text: &str) -> String {
    format!("{}{text}{}", cut(src, 0, from), cut(src, to, src.len()))
}

/// `pos`, or the start of the next line when it is inside one.
fn line_end(src: &str, pos: usize) -> usize {
    if cut(src, 0, pos).ends_with('\n') { pos } else { next_line(src, pos) }
}

/// The dash of a block list's `item`.
fn dash(src: &str, item: &Node) -> Option<usize> {
    let mut before = cut(src, 0, item.start).trim_end();
    // Past an anchor or a tag.
    while let Some(at) = before.rfind(char::is_whitespace).map(|i| i + 1)
        && cut(before, at, before.len()).starts_with(['&', '!'])
    {
        before = cut(before, 0, at).trim_end();
    }
    let at = before.strip_suffix('-')?.len();
    cut(src, line_start(src, at), at).chars().all(|c| c == ' ' || c == '\u{feff}').then_some(at)
}

/// The whole lines of each item of a block list, with the comment lines right
/// above it that are indented no deeper than its dash, and the deeper ones
/// right below it.
fn block_ranges(src: &str, list: &Node) -> Option<Vec<Range>> {
    let comment = |from: usize, to: usize| {
        let line = cut(src, from, to);
        line.trim_start().starts_with('#').then(|| indent_of(line))
    };
    let mut out: Vec<Range> = Vec::new();
    for item in list.items() {
        let dash = dash(src, item)?;
        let indent = column(src, dash);
        let limit = out.last().map_or(0, |r| r.1);
        let mut start = line_start(src, dash);
        while start > limit {
            let above = line_start(src, start - 1);
            if above < limit || comment(above, start).is_none_or(|i| i > indent) {
                break;
            }
            start = above;
        }
        let mut end = line_end(src, floor(src, item, None).max(dash + 1));
        while end < src.len() && comment(end, next_line(src, end)).is_some_and(|i| i > indent) {
            end = next_line(src, end);
        }
        out.push((start, end));
    }
    Some(out)
}

/// The text of each item of a flow list.
fn flow_items(src: &str, list: &Node) -> Option<Vec<Range>> {
    let ranges: Vec<Range> = list.items().iter().map(|n| (n.start, floor(src, n, None))).collect();
    ranges.iter().all(|(a, b)| a < b).then_some(ranges)
}

/// Whether the flow collection `node` has no comment between its `parts`. One
/// there may be about either neighbour, so no part can go or move without it.
fn uncommented(src: &str, node: &Node, parts: &[Range]) -> bool {
    let Some(end) = flow_end(src, node.start) else { return false };
    let mut from = node.end;
    parts.iter().chain([&(end, end)]).all(|(start, stop)| {
        let clear = from <= *start && !cut(src, from, *start).contains('#');
        from = *stop;
        clear
    })
}

/// The range of part `at` of a flow collection with one of its commas.
fn joined_range(ranges: &[Range], at: usize) -> Option<Range> {
    let own = *ranges.get(at)?;
    match (ranges.get(at + 1), at.checked_sub(1).and_then(|i| ranges.get(i))) {
        (Some(next), _) => Some((own.0, next.0)),
        (None, Some(before)) => Some((before.1, own.1)),
        (None, None) => Some(own),
    }
}

/// `src` with its `ranges` in `order`. What lies between them stays in place,
/// or follows the range before it when `carry`.
fn reordered(src: &str, ranges: &[Range], order: &[usize], carry: bool) -> Option<String> {
    let gap = |i: usize| ranges.get(i + 1).map_or("", |next| cut(src, ranges.get(i).map_or(0, |r| r.1), next.0));
    let mut out = cut(src, 0, ranges.first()?.0).to_owned();
    for (slot, item) in order.iter().enumerate() {
        let (from, to) = *ranges.get(*item)?;
        out.push_str(cut(src, from, to));
        out.push_str(gap(if carry { *item } else { slot }));
    }
    out.push_str(cut(src, ranges.last()?.1, src.len()));
    Some(out)
}

/// `src` without entry `name` of `map`, whose own key is `parent`.
fn remove_entry(src: &str, map: &Node, name: &str, parent: Option<&Node>) -> Option<String> {
    let Value::Map(entries) = &map.value else { return None };
    let own: Vec<&(Node, Node)> = entries.iter().filter(|(k, _)| !k.foreign).collect();
    let at = own.iter().position(|(k, _)| k.text() == name)?;
    let (key, value) = own.get(at)?;
    if map.is_flow() {
        let ranges: Vec<Range> = own.iter().map(|(k, v)| (k.start, floor(src, v, Some(k)).max(k.end))).collect();
        return uncommented(src, map, &ranges).then_some(without(src, joined_range(&ranges, at)?));
    }
    let start = line_start(src, key.start);
    let end = line_end(src, floor(src, value, Some(key)).max(key.end));
    let lead = cut(src, start, key.start);
    let blank = lead.chars().all(|c| c == ' ' || c == '\u{feff}');
    let from = if lead.contains('\u{feff}') { key.start } else { start };
    let Some((next, _)) = own.get(at + 1).copied() else {
        if entries.len() > 1 {
            return blank.then(|| without(src, (from, end)));
        }
        let parent = parent.filter(|_| blank)?;
        let colon = parent.end + cut(src, parent.end, src.len()).find(':')? + 1;
        return Some(put(&without(src, (from, end)), colon, " {}"));
    };
    if blank {
        return Some(without(src, (from, end)));
    }
    // The entry shares its line with a list's dash, which the next one takes.
    if line_start(src, next.start) == end {
        return Some(without(src, (key.start, next.start)));
    }
    Some(format!("{}{}{}", cut(src, 0, key.start).trim_end_matches(' '), eol(src), cut(src, end, src.len())))
}
