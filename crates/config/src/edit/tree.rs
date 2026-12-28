//! A YAML document with the byte range of every node, and the paths to the
//! prompts in it.

use crate::file::WORKFLOW_KEYS;
use crate::messages;
use crate::yaml::decode_all;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_saphyr::Spanned;
use std::fmt;

/// One YAML node.
#[derive(Debug, Clone)]
pub(super) struct Node {
    /// The byte range of a scalar's token. A block scalar starts at its first
    /// non-blank character; a block collection is empty at its first child; a
    /// flow collection covers only its opening bracket.
    pub(super) start: usize,
    pub(super) end: usize,
    /// 1-based.
    pub(super) line: usize,
    /// Reached through an alias or a `<<` merge.
    pub(super) foreign: bool,
    pub(super) value: Value,
}

#[derive(Debug, Clone)]
pub(super) enum Value {
    Null,
    Str(String),
    /// A scalar YAML gives another type, such as `1` or `y`: its source text.
    Typed(String),
    Seq(Vec<Node>),
    Map(Vec<(Node, Node)>),
}

/// One step from a node to a child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Seg {
    Key(String),
    At(usize),
}

pub(super) fn key(name: &str) -> Seg {
    Seg::Key(name.to_owned())
}

/// The root of the only document of `src`; `None` when it has no document.
pub(super) fn parse(src: &str) -> Result<Option<Node>, String> {
    let mut docs = decode_all::<Spanned<Raw>>(src).map_err(|e| e.to_string())?.into_iter();
    let root = docs.next().map(|raw| node(src, raw)).transpose()?;
    if docs.next().is_some() {
        return Err(messages::EDIT_MULTIPLE_DOCUMENTS.to_owned());
    }
    Ok(root)
}

impl Node {
    /// A scalar's text as typed decoding reads it; empty for anything else.
    pub(super) fn text(&self) -> &str {
        match &self.value {
            Value::Str(s) | Value::Typed(s) => s,
            Value::Null | Value::Seq(_) | Value::Map(_) => "",
        }
    }

    pub(super) fn is_null(&self) -> bool {
        matches!(self.value, Value::Null)
    }

    /// Whether this is a collection in flow style.
    pub(super) fn is_flow(&self) -> bool {
        matches!(self.value, Value::Seq(_) | Value::Map(_)) && self.end > self.start
    }

    /// The key and value under `name`.
    pub(super) fn entry(&self, name: &str) -> Option<(usize, &Node, &Node)> {
        let Value::Map(entries) = &self.value else { return None };
        entries.iter().enumerate().find(|(_, (k, _))| k.text() == name).map(|(i, (k, v))| (i, k, v))
    }

    pub(super) fn get(&self, name: &str) -> Option<&Node> {
        self.entry(name).map(|(_, _, v)| v)
    }

    pub(super) fn items(&self) -> &[Node] {
        match &self.value {
            Value::Seq(items) => items,
            Value::Null | Value::Str(_) | Value::Typed(_) | Value::Map(_) => &[],
        }
    }

    pub(super) fn follow(&self, path: &[Seg]) -> Option<&Node> {
        path.iter().try_fold(self, |node, seg| match seg {
            Seg::Key(name) => node.get(name),
            Seg::At(i) => node.items().get(*i),
        })
    }

    /// The position of the item whose `name:` is `name`.
    pub(super) fn named(&self, name: &str) -> Option<usize> {
        self.items().iter().position(|n| n.get("name").is_some_and(|v| v.text() == name))
    }
}

/// Whether two nodes hold the same value, wherever they are written.
pub(super) fn same(a: &Node, b: &Node) -> bool {
    match (&a.value, &b.value) {
        (Value::Null, Value::Null) => true,
        (Value::Str(a), Value::Str(b)) | (Value::Typed(a), Value::Typed(b)) => a == b,
        (Value::Seq(a), Value::Seq(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Map(a), Value::Map(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|((ak, av), (bk, bv))| same(ak, bk) && same(av, bv))
        }
        (Value::Null | Value::Str(_) | Value::Typed(_) | Value::Seq(_) | Value::Map(_), _) => false,
    }
}

/// The path to the definition of `workflow`: the root of its own file, or its
/// entry in the `workflows:` list, in the shapes [`crate::file::WorkflowEntry`]
/// decodes.
pub(super) fn definition(root: &Node, workflow: &str, inline: bool) -> Option<Vec<Seg>> {
    if !inline {
        return Some(Vec::new());
    }
    let entries = root.get("workflows")?.items();
    entries.iter().enumerate().find_map(|(i, entry)| {
        let Value::Map(keys) = &entry.value else { return None };
        let (first, body) = keys.first()?;
        let mut path = vec![key("workflows"), Seg::At(i)];
        if keys.len() == 1 && !WORKFLOW_KEYS.contains(&first.text()) {
            path.push(key(first.text()));
            return (first.text() == workflow && !body.is_null()).then_some(path);
        }
        entry.get("name").is_some_and(|n| n.text() == workflow).then_some(path)
    })
}

/// The path from a definition to the mapping of its step `name`, listed or
/// inserted by its overlay.
pub(super) fn step(body: &Node, name: &str) -> Option<Vec<Seg>> {
    if let Some(i) = body.get("steps").and_then(|s| s.named(name)) {
        return Some(vec![key("steps"), Seg::At(i)]);
    }
    let i = inserted(body, name)?;
    Some(vec![key("overlay"), key("insert"), Seg::At(i), key("step")])
}

/// The position of step `name` in a definition's own list, as a mapping or a
/// bare reference.
pub(super) fn listed(body: &Node, name: &str) -> Option<usize> {
    let bare = |n: &Node| !matches!(n.value, Value::Map(_)) && n.text() == name;
    let steps = body.get("steps")?;
    steps.named(name).or_else(|| steps.items().iter().position(bare))
}

/// The position of the overlay entry inserting step `name`.
pub(super) fn inserted(body: &Node, name: &str) -> Option<usize> {
    let inserts = body.follow(&[key("overlay"), key("insert")])?.items();
    inserts.iter().position(|n| n.follow(&[key("step"), key("name")]).is_some_and(|v| v.text() == name))
}

/// The line of the bare reference to step `name`.
pub(super) fn reference_line(body: &Node, name: &str) -> Option<usize> {
    let steps = body.get("steps")?.items();
    steps.iter().find(|n| !matches!(n.value, Value::Map(_)) && n.text() == name).map(|n| n.line)
}

/// The path from a step to the mapping of its branch or fanout node `name`.
pub(super) fn child(step: &Node, name: &str) -> Option<Vec<Seg>> {
    [("parallel", "branches"), ("fanout", "nodes")].into_iter().find_map(|(block, list)| {
        let i = step.follow(&[key(block), key(list)])?.named(name)?;
        Some(vec![key(block), key(list), Seg::At(i)])
    })
}

/// A decoded node before its source text is looked up.
#[derive(Debug)]
enum Raw {
    Null,
    Str(String),
    Typed,
    Seq(Vec<Spanned<Raw>>),
    Map(Vec<(Spanned<Raw>, Spanned<Raw>)>),
}

fn node(src: &str, raw: Spanned<Raw>) -> Result<Node, String> {
    let range = |span: serde_saphyr::Span| {
        let start = usize::try_from(span.byte_offset()?).ok()?;
        Some((start, start.checked_add(usize::try_from(span.byte_len()?).ok()?)?))
    };
    let unknown = || messages::EDIT_NO_POSITION.to_owned();
    let (start, end) = range(raw.referenced.span()).ok_or_else(unknown)?;
    let value = match raw.value {
        Raw::Null => Value::Null,
        Raw::Str(s) => Value::Str(s),
        Raw::Typed => {
            let (from, to) = range(raw.defined.span()).ok_or_else(unknown)?;
            Value::Typed(src.get(from..to).ok_or_else(unknown)?.to_owned())
        }
        Raw::Seq(items) => Value::Seq(items.into_iter().map(|n| node(src, n)).collect::<Result<_, _>>()?),
        Raw::Map(entries) => Value::Map(
            entries.into_iter().map(|(k, v)| Ok((node(src, k)?, node(src, v)?))).collect::<Result<_, String>>()?,
        ),
    };
    let line = usize::try_from(raw.referenced.line()).unwrap_or(1);
    Ok(Node { start, end, line, foreign: raw.referenced != raw.defined, value })
}

impl<'de> Deserialize<'de> for Raw {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Raw, D::Error> {
        d.deserialize_any(RawVisitor)
    }
}

struct RawVisitor;

impl<'de> Visitor<'de> for RawVisitor {
    type Value = Raw;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any YAML value")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Raw, E> {
        Ok(Raw::Typed)
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Raw, E> {
        Ok(Raw::Typed)
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Raw, E> {
        Ok(Raw::Typed)
    }
    fn visit_i128<E: de::Error>(self, _: i128) -> Result<Raw, E> {
        Ok(Raw::Typed)
    }
    fn visit_u128<E: de::Error>(self, _: u128) -> Result<Raw, E> {
        Ok(Raw::Typed)
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Raw, E> {
        Ok(Raw::Typed)
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Raw, E> {
        Ok(Raw::Str(v.to_owned()))
    }
    fn visit_bytes<E: de::Error>(self, _: &[u8]) -> Result<Raw, E> {
        Ok(Raw::Typed)
    }
    fn visit_unit<E: de::Error>(self) -> Result<Raw, E> {
        Ok(Raw::Null)
    }
    fn visit_none<E: de::Error>(self) -> Result<Raw, E> {
        Ok(Raw::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Raw, D::Error> {
        Raw::deserialize(d)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Raw, A::Error> {
        let mut out = Vec::new();
        while let Some(item) = seq.next_element()? {
            out.push(item);
        }
        Ok(Raw::Seq(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Raw, A::Error> {
        let mut out = Vec::new();
        while let Some(entry) = map.next_entry()? {
            out.push(entry);
        }
        Ok(Raw::Map(out))
    }
}
