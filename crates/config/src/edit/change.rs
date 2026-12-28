//! One value set in a YAML text: a scalar replaced, or a missing entry added.
//! Every way of writing it is parsed again and compared with the document as it
//! was, and the first that changes nothing else is taken.

use super::scalar::{self, Style, block_around, block_at, column, cut, eol, line_start, next_line, value_start};
use super::tree::{self, Node, Seg, Value};
use crate::messages;

/// The columns a new nested block is indented by.
const STEP: usize = 2;

/// What to write at a path.
#[derive(Debug, Clone)]
pub(super) enum New {
    /// Prose, as a block scalar where the document allows one.
    Text(String),
    /// A short string.
    Word(String),
    /// A scalar of another type, such as `true`: its source text.
    Typed(String),
    Null,
    Map(Vec<(String, New)>),
    Seq(Vec<New>),
}

/// Why a value cannot be set. The text is about a prompt; an edit of something
/// else words it itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum Fault {
    #[error("{}", messages::EDIT_NOT_FOUND)]
    NotFound,
    #[error("{}", messages::EDIT_ALIAS)]
    Alias,
    #[error("{}", messages::EDIT_NOT_SCALAR)]
    NotScalar,
    #[error("{}", messages::EDIT_UNSAFE)]
    Unsafe,
    /// The text cannot be read as one YAML document.
    #[error("{0}")]
    Yaml(String),
}

/// `src` with the value at `path` set to `new`. The mappings the path runs
/// through are added when missing, but its list positions must exist.
pub(super) fn apply(src: &str, path: &[Seg], new: &New) -> Result<String, Fault> {
    let root = tree::parse(src).map_err(Fault::Yaml)?.ok_or(Fault::NotFound)?;
    let spot = Spot::find(src, &root, path)?;
    let candidates = match (spot.rest, new) {
        ([], New::Text(text)) => spot.replacements(text)?,
        ([], New::Word(_) | New::Typed(_) | New::Null) => spot.tokens(new)?,
        ([], New::Map(_) | New::Seq(_)) => spot.additions(&[], new)?,
        (rest, _) => spot.additions(rest, new)?,
    };
    candidates
        .into_iter()
        .find(|text| tree::parse(text).is_ok_and(|now| now.is_some_and(|now| changed(&root, &now, path, new))))
        .ok_or(Fault::Unsafe)
}

/// Whether `now` is `old` with the value at `path` set to `new` and nothing
/// else different.
fn changed(old: &Node, now: &Node, path: &[Seg], new: &New) -> bool {
    let Some((seg, rest)) = path.split_first() else {
        return holds(now, new);
    };
    match (seg, &old.value, &now.value) {
        (Seg::At(at), Value::Seq(old), Value::Seq(now)) => {
            old.len() == now.len()
                && old.iter().zip(now).enumerate().all(|(i, (old, now))| {
                    if i == *at { changed(old, now, rest, new) } else { tree::same(old, now) }
                })
        }
        (Seg::Key(name), Value::Map(entries), Value::Map(now)) if entries.iter().any(|(k, _)| k.text() == name) => {
            entries.len() == now.len()
                && entries.iter().zip(now).all(|((ok, ov), (nk, nv))| {
                    tree::same(ok, nk) && if ok.text() == name { changed(ov, nv, rest, new) } else { tree::same(ov, nv) }
                })
        }
        (Seg::Key(name), Value::Map(_) | Value::Null, Value::Map(now)) => {
            let entries = if let Value::Map(entries) = &old.value { entries.as_slice() } else { &[] };
            let (added, kept): (Vec<_>, Vec<_>) = now.iter().partition(|(k, _)| k.text() == name);
            let [(k, v)] = added.as_slice() else { return false };
            matches!(k.value, Value::Str(_))
                && holds(v, &nest(rest, new))
                && entries.len() == kept.len()
                && entries.iter().zip(kept).all(|((ok, ov), (nk, nv))| tree::same(ok, nk) && tree::same(ov, nv))
        }
        _ => false,
    }
}

pub(super) fn holds(node: &Node, new: &New) -> bool {
    match (new, &node.value) {
        (New::Text(want) | New::Word(want), Value::Str(got)) | (New::Typed(want), Value::Typed(got)) => want == got,
        (New::Null, Value::Null) => true,
        (New::Map(want), Value::Map(got)) => {
            want.len() == got.len()
                && want.iter().zip(got).all(|((name, new), (k, v))| {
                    matches!(&k.value, Value::Str(k) if k == name) && holds(v, new)
                })
        }
        (New::Seq(want), Value::Seq(got)) => want.len() == got.len() && want.iter().zip(got).all(|(new, v)| holds(v, new)),
        _ => false,
    }
}

/// A whole document holding `new`.
pub(super) fn document(new: &New) -> Result<String, String> {
    let New::Map(entries) = new else { return Err(messages::EDIT_UNSAFE.to_owned()) };
    Prose::ALL
        .into_iter()
        .filter_map(|p| block_entries(entries, 0, p, 0))
        .map(|lines| format!("{}\n", lines.join("\n")))
        .find(|text| matches!(tree::parse(text), Ok(Some(root)) if holds(&root, new)))
        .ok_or_else(|| messages::EDIT_UNSAFE.to_owned())
}

/// `new` inside a mapping for each key of `path`.
fn nest(path: &[Seg], new: &New) -> New {
    path.iter().rev().fold(new.clone(), |inner, seg| match seg {
        Seg::Key(name) => New::Map(vec![(name.clone(), inner)]),
        Seg::At(_) => inner,
    })
}

/// The deepest existing node on a path.
struct Spot<'a> {
    src: &'a str,
    node: &'a Node,
    /// The node's key, when it is a mapping's value.
    key: Option<&'a Node>,
    /// The nodes above, each with the start of its child on the path.
    above: Vec<(&'a Node, usize)>,
    /// Whether the node is inside a flow collection.
    flow: bool,
    /// The missing end of the path.
    rest: &'a [Seg],
}

impl<'a> Spot<'a> {
    fn find(src: &'a str, root: &'a Node, path: &'a [Seg]) -> Result<Spot<'a>, Fault> {
        let mut spot = Spot { src, node: root, key: None, above: Vec::new(), flow: false, rest: path };
        while let Some((seg, rest)) = spot.rest.split_first() {
            let (key, child) = match (seg, &spot.node.value) {
                (Seg::Key(name), Value::Map(_)) => match spot.node.entry(name) {
                    Some((_, k, v)) => (Some(k), v),
                    None => break,
                },
                (Seg::Key(_), Value::Null) => break,
                (Seg::At(i), Value::Seq(items)) => (None, items.get(*i).ok_or(Fault::NotFound)?),
                _ => return Err(Fault::NotFound),
            };
            if child.foreign || key.is_some_and(|k| k.foreign) {
                return Err(Fault::Alias);
            }
            spot.above.push((spot.node, key.unwrap_or(child).start));
            spot.flow |= spot.node.is_flow();
            (spot.key, spot.node, spot.rest) = (key, child, rest);
        }
        Ok(spot)
    }

    /// The texts with the scalar here replaced by `text`, in order of
    /// preference: its own style, then the ones that hold more.
    fn replacements(&self, text: &str) -> Result<Vec<String>, Fault> {
        if matches!(self.node.value, Value::Seq(_) | Value::Map(_)) {
            return Err(Fault::NotScalar);
        }
        let key = self.key.ok_or(Fault::NotScalar)?;
        let start = value_start(self.src, key.end).ok_or(Fault::Unsafe)?;
        let parent = column(self.src, key.start);
        if !self.flow
            && !self.node.is_null()
            && let Some(block) = block_at(self.src, start, parent)
        {
            return Ok(self.reblock(text, start, parent, block));
        }
        // A value that is not written goes right after the colon.
        let (from, to, lead) = if self.node.is_null() && self.node.end == self.node.start {
            let colon = cut(self.src, key.end, self.src.len()).find(':').ok_or(Fault::Unsafe)?;
            let at = key.end + colon + 1;
            (at, at, " ")
        } else {
            (self.node.start, self.node.end, "")
        };
        let inline = |value: String| format!("{}{lead}{value}{}", cut(self.src, 0, from), cut(self.src, to, self.src.len()));
        let one_line = !text.contains('\n');
        let old = cut(self.src, from, to);
        let mut out = Vec::new();
        if one_line && old.starts_with('\'') {
            out.push(inline(scalar::single_quoted(text)));
        } else if one_line && !old.starts_with('"') {
            out.push(inline(text.to_owned()));
        }
        if !self.flow && !old.starts_with('"') {
            for digit in [None, Some(STEP)] {
                let style = Style { folded: false, indent: parent + STEP, digit };
                out.extend(self.with_body(text, (from, to), lead, style));
            }
        }
        out.push(inline(scalar::double_quoted(text)));
        Ok(out)
    }

    /// The texts with the scalar here replaced by the one-line `new`.
    fn tokens(&self, new: &New) -> Result<Vec<String>, Fault> {
        if matches!(self.node.value, Value::Seq(_) | Value::Map(_)) {
            return Err(Fault::NotScalar);
        }
        if let (New::Word(text), Some(key)) = (new, self.key)
            && !self.flow
            && !self.node.is_null()
            && let Some(start) = value_start(self.src, key.end)
            && block_at(self.src, start, column(self.src, key.start)).is_some()
        {
            return self.replacements(text);
        }
        let old = cut(self.src, self.node.start, self.node.end);
        let (from, to, lead) = if self.node.is_null() && old.is_empty() {
            let key = self.key.ok_or(Fault::NotScalar)?;
            let colon = cut(self.src, key.end, self.src.len()).find(':').ok_or(Fault::Unsafe)?;
            (key.end + colon + 1, key.end + colon + 1, " ")
        } else {
            (self.node.start, self.node.end, "")
        };
        let tokens = match new {
            New::Word(text) if old.starts_with('\'') => vec![scalar::single_quoted(text), scalar::double_quoted(text)],
            New::Word(text) if old.starts_with('"') => vec![scalar::double_quoted(text)],
            New::Word(text) => vec![text.clone(), scalar::double_quoted(text)],
            other => vec![flow_value(other)],
        };
        let head = cut(self.src, 0, from);
        let tail = cut(self.src, to, self.src.len());
        Ok(tokens.into_iter().map(|t| format!("{head}{lead}{t}{tail}")).collect())
    }

    /// The token `from..to` replaced by a block scalar whose content starts on
    /// the next line, so a comment after the token stays.
    fn with_body(&self, text: &str, (from, to): (usize, usize), lead: &str, style: Style) -> Option<String> {
        let src = self.src;
        let next = next_line(src, to);
        let tail = cut(src, to, next);
        scalar::ends_line(tail).then_some(())?;
        let lines = scalar::body(text, style, scalar::keeps(text), scalar::blanks_after(src, next))?;
        let header = scalar::header(text, style);
        Some(format!("{}{lead}{header}{}", cut(src, 0, from), self.joined(tail, &lines, next)))
    }

    /// `tail`, the end of a line, then `lines`, then the source from `next`. A
    /// source that ends without a line break still does.
    fn joined(&self, tail: &str, lines: &[String], next: usize) -> String {
        let eol = eol(self.src);
        let ended = tail.ends_with('\n');
        let first = if ended { "" } else { eol };
        let last = if ended { eol } else { "" };
        format!("{tail}{first}{}{last}{}", lines.join(eol), cut(self.src, next, self.src.len()))
    }

    /// The block scalar `block`, whose header starts at `start`, rewritten.
    fn reblock(&self, text: &str, start: usize, parent: usize, block: scalar::Block) -> Vec<String> {
        let src = self.src;
        let tail = cut(src, block.header_end, block.body);
        let had_eol = block.end == block.body || cut(src, 0, block.end).ends_with('\n');
        let after = cut(src, block.end, src.len());
        let eol = eol(src);
        let write = |header: &str, lines: &[String], ended: bool| {
            let gap = if tail.ends_with('\n') { "" } else { eol };
            let last = if ended { eol } else { "" };
            format!("{}{header}{tail}{gap}{}{last}{after}", cut(src, 0, start), lines.join(eol))
        };
        let blanks = scalar::blanks_after(src, block.end);
        let indent = block.indent.unwrap_or(parent + STEP);
        let digit = block.indicators.chars().find(char::is_ascii_digit).and(Some(indent.saturating_sub(parent)));
        let mut out = Vec::new();
        let own = Style { folded: block.folded, indent, digit };
        // As it is written: the indicators keep their order.
        let keep = block.indicators.contains('+');
        if let Some(lines) = scalar::body(text, own, keep, blanks) {
            out.push(write(cut(src, start, block.header_end), &lines, had_eol));
        }
        let explicit = Some(indent.saturating_sub(parent)).filter(|d| (1..=9).contains(d));
        for folded in [block.folded, false] {
            for digit in [digit, explicit] {
                let style = Style { folded, indent, digit };
                if let Some(lines) = scalar::body(text, style, scalar::keeps(text), blanks) {
                    out.push(write(&scalar::header(text, style), &lines, had_eol));
                    out.push(write(&scalar::header(text, style), &lines, true));
                }
            }
        }
        let tail = if had_eol { tail } else { tail.trim_end_matches(['\n', '\r']) };
        out.push(format!("{}{}{tail}{after}", cut(src, 0, start), scalar::double_quoted(text)));
        out
    }

    /// The texts with `rest`, holding `new`, added to the mapping here.
    fn additions(&self, rest: &[Seg], new: &New) -> Result<Vec<String>, Fault> {
        let value = nest(rest, new);
        let node = self.node;
        let empty = match &node.value {
            Value::Null => true,
            Value::Map(entries) => entries.is_empty(),
            Value::Seq(items) if items.is_empty() => true,
            Value::Str(_) | Value::Typed(_) | Value::Seq(_) => return Err(Fault::NotFound),
        };
        if empty && !self.flow && self.key.is_some() {
            return Ok(self.fill(&value));
        }
        let inner = match &value {
            New::Map(entries) => flow_entries(entries),
            New::Seq(items) => flow_items(items),
            New::Text(_) | New::Word(_) | New::Typed(_) | New::Null => return Err(Fault::NotFound),
        };
        if node.is_flow() {
            let after = node.start + 1;
            let next = cut(self.src, after, self.src.len());
            let gap = if next.starts_with(' ') { " " } else { "" };
            let comma = match empty {
                true => "",
                false if next.starts_with(char::is_whitespace) => ",",
                false => ", ",
            };
            return Ok(vec![self.insert(after, &format!("{gap}{inner}{comma}"))]);
        }
        if node.is_null() {
            let key = self.key.ok_or(Fault::NotFound)?;
            let (from, to) = self.empty_token(key).ok_or(Fault::Unsafe)?;
            let text = format!(" {}", flow_value(&value));
            return Ok(vec![format!("{}{text}{}", cut(self.src, 0, from), cut(self.src, to, self.src.len()))]);
        }
        let (Value::Map(present), New::Map(entries)) = (&node.value, &value) else { return Err(Fault::NotFound) };
        let first = present.iter().map(|(k, _)| k).find(|k| !k.foreign).ok_or(Fault::Alias)?;
        let indent = column(self.src, first.start);
        let at = self.end();
        let blanks = scalar::blanks_after(self.src, at);
        let write = |lines: Vec<String>| {
            let ended = cut(self.src, 0, at).ends_with('\n');
            let eol = eol(self.src);
            let text = lines.join(eol);
            self.insert(at, &if ended { format!("{text}{eol}") } else { format!("{eol}{text}") })
        };
        Ok(Prose::ALL.into_iter().filter_map(|p| block_entries(entries, indent, p, blanks)).map(write).collect())
    }

    fn insert(&self, at: usize, text: &str) -> String {
        format!("{}{text}{}", cut(self.src, 0, at), cut(self.src, at, self.src.len()))
    }

    /// The empty value after `key`, from its colon: nothing, `~`, `{}` or `[]`.
    fn empty_token(&self, key: &Node) -> Option<(usize, usize)> {
        let colon = key.end + cut(self.src, key.end, self.src.len()).find(':')? + 1;
        if self.node.end == self.node.start {
            return Some((colon, colon));
        }
        let to = if self.node.is_flow() {
            let inner = cut(self.src, self.node.end, self.src.len());
            let close = inner.find(['}', ']']).filter(|i| cut(inner, 0, *i).chars().all(|c| c == ' '))?;
            self.node.end + close + 1
        } else {
            self.node.end
        };
        cut(self.src, colon, self.node.start).trim().is_empty().then_some((colon, to))
    }

    /// The empty value here replaced by a block collection.
    fn fill(&self, new: &New) -> Vec<String> {
        let Some(key) = self.key else { return Vec::new() };
        let Some((from, to)) = self.empty_token(key) else { return Vec::new() };
        let next = next_line(self.src, to);
        let tail = cut(self.src, to, next);
        if !scalar::ends_line(tail) {
            return Vec::new();
        }
        let indent = column(self.src, key.start);
        let blanks = scalar::blanks_after(self.src, next);
        Prose::ALL
            .into_iter()
            .filter_map(|p| block_value(new, indent, p, blanks))
            .map(|(_, lines)| format!("{}{}", cut(self.src, 0, from), self.joined(tail, &lines, next)))
            .collect()
    }

    /// The end of the block mapping here: the start of the line after its last
    /// content. Blank and comment lines before the next node are left after it.
    fn end(&self) -> usize {
        let after = |(node, child): &(&Node, usize)| {
            let starts: Vec<usize> = match &node.value {
                Value::Seq(items) => items.iter().map(|n| n.start).collect(),
                Value::Map(entries) => entries.iter().map(|(k, _)| k.start).collect(),
                Value::Null | Value::Str(_) | Value::Typed(_) => Vec::new(),
            };
            starts.into_iter().filter(|s| s > child).min()
        };
        let next = self.above.iter().rev().find_map(after);
        let mut end = next.map_or(self.src.len(), |n| line_start(self.src, n));
        let floor = floor(self.src, self.node, None);
        while end > floor {
            let start = line_start(self.src, end.saturating_sub(1).max(floor));
            let line = cut(self.src, start, end).trim();
            let skipped =
                line.is_empty() || line.starts_with('#') || line.starts_with("...") || line.chars().all(|c| c == '-' || c == ' ');
            if !skipped || start < floor {
                break;
            }
            end = start;
        }
        end
    }
}

/// A position at or before the end of `node` that is past any trailing scalar,
/// whose content can look like comments and blank lines.
pub(super) fn floor(src: &str, node: &Node, key: Option<&Node>) -> usize {
    match &node.value {
        _ if node.foreign => node.end,
        _ if node.is_flow() => scalar::flow_end(src, node.start).unwrap_or(node.end),
        Value::Map(entries) => entries
            .iter()
            .filter(|(k, _)| !k.foreign)
            .max_by_key(|(k, _)| k.start)
            .map_or(node.end, |(k, v)| if v.foreign { k.end } else { floor(src, v, Some(k)) }),
        Value::Seq(items) => items.iter().max_by_key(|n| n.start).filter(|n| !n.foreign).map_or(node.end, |n| floor(src, n, None)),
        Value::Null => node.start,
        Value::Str(_) | Value::Typed(_) => {
            let block = match key {
                Some(k) => value_start(src, k.end).and_then(|at| block_at(src, at, column(src, k.start))),
                None => block_around(src, node.start),
            };
            block.map_or(node.end, |b| b.end)
        }
    }
}

/// How prose is written in a new entry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Prose {
    Literal,
    /// A literal block with an indentation indicator.
    Indicated,
    Quoted,
}

impl Prose {
    pub(super) const ALL: [Prose; 3] = [Prose::Literal, Prose::Indicated, Prose::Quoted];
}

/// The lines of a block mapping's `entries`; `blanks` blank lines follow them.
fn block_entries(entries: &[(String, New)], indent: usize, prose: Prose, blanks: usize) -> Option<Vec<String>> {
    let pad = " ".repeat(indent);
    let mut out = Vec::new();
    for (i, (name, new)) in entries.iter().enumerate() {
        let blanks = if i + 1 == entries.len() { blanks } else { 0 };
        let (head, lines) = block_value(new, indent, prose, blanks)?;
        out.push(format!("{pad}{}:{head}", word(name)));
        out.extend(lines);
    }
    Some(out)
}

/// The lines of a block sequence's `items`, their dashes at column `indent`.
pub(super) fn block_items(items: &[New], indent: usize, prose: Prose, blanks: usize) -> Option<Vec<String>> {
    let pad = " ".repeat(indent);
    let mut out = Vec::new();
    for (i, new) in items.iter().enumerate() {
        let blanks = if i + 1 == items.len() { blanks } else { 0 };
        let nested = match new {
            New::Map(entries) if !entries.is_empty() => block_entries(entries, indent + STEP, prose, blanks)?,
            New::Seq(items) if !items.is_empty() => block_items(items, indent + STEP, prose, blanks)?,
            _ => {
                let (head, lines) = block_value(new, indent, prose, blanks)?;
                out.push(format!("{pad}-{head}"));
                out.extend(lines);
                continue;
            }
        };
        let mut lines = nested.into_iter();
        out.push(format!("{pad}- {}", lines.next()?.trim_start()));
        out.extend(lines);
    }
    Some(out)
}

/// `new` after the colon or dash of a parent at column `indent`: the rest of
/// that line, then the lines below it.
fn block_value(new: &New, indent: usize, prose: Prose, blanks: usize) -> Option<(String, Vec<String>)> {
    Some(match new {
        New::Text(text) if prose != Prose::Quoted => {
            let digit = (prose == Prose::Indicated).then_some(STEP);
            let style = Style { folded: false, indent: indent + STEP, digit };
            (format!(" {}", scalar::header(text, style)), scalar::body(text, style, scalar::keeps(text), blanks)?)
        }
        New::Map(entries) if !entries.is_empty() => {
            (String::new(), block_entries(entries, indent + STEP, prose, blanks)?)
        }
        New::Seq(items) if !items.is_empty() => (String::new(), block_items(items, indent + STEP, prose, blanks)?),
        New::Null => (String::new(), Vec::new()),
        New::Text(_) | New::Word(_) | New::Typed(_) | New::Map(_) | New::Seq(_) => {
            (format!(" {}", flow_value(new)), Vec::new())
        }
    })
}

fn flow_entries(entries: &[(String, New)]) -> String {
    entries.iter().map(|(name, new)| format!("{}: {}", word(name), flow_value(new))).collect::<Vec<_>>().join(", ")
}

fn flow_items(items: &[New]) -> String {
    items.iter().map(flow_value).collect::<Vec<_>>().join(", ")
}

/// `new` on one line.
pub(super) fn flow_value(new: &New) -> String {
    match new {
        New::Word(text) => word(text),
        New::Text(text) => scalar::double_quoted(text),
        New::Typed(text) => text.clone(),
        New::Null => "null".to_owned(),
        New::Map(entries) => format!("{{{}}}", flow_entries(entries)),
        New::Seq(items) => format!("[{}]", flow_items(items)),
    }
}

/// `text` plain when it reads back as the same string, else quoted.
pub(super) fn word(text: &str) -> String {
    let simple = text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let plain = simple && matches!(tree::parse(text), Ok(Some(Node { value: Value::Str(got), .. })) if got == text);
    if plain { text.to_owned() } else { scalar::double_quoted(text) }
}
