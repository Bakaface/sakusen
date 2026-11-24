//! The located tree of a submitted definition and the strict field and type
//! check over it.
//!
//! serde-saphyr expands aliases and `<<` merges before the tree is built,
//! so a merged key is checked, and located, where the merge places it.

use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_saphyr::Spanned;
use std::fmt;

/// A YAML node with the 1-based lines of its keys and list entries.
#[derive(Debug)]
pub(crate) enum Node {
    Map(Vec<Entry>),
    Seq(Vec<Item>),
    Scalar(ScalarKind, String),
    Null,
}

/// The decoded type of a plain scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScalarKind {
    Str,
    Bool,
    Int,
    Float,
}

/// A mapping entry. `key` is `None` for a non-scalar key.
#[derive(Debug)]
pub(crate) struct Entry {
    pub key: Option<String>,
    pub line: usize,
    pub value: Node,
}

/// A list entry and the line it starts on.
#[derive(Debug)]
pub(crate) struct Item {
    pub line: usize,
    pub value: Node,
}

fn line_of(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX).max(1)
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Node, D::Error> {
        d.deserialize_any(NodeVisitor)
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = Node;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any YAML value")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Bool, v.to_string()))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Int, v.to_string()))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Int, v.to_string()))
    }
    fn visit_i128<E: de::Error>(self, v: i128) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Int, v.to_string()))
    }
    fn visit_u128<E: de::Error>(self, v: u128) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Int, v.to_string()))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Float, v.to_string()))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Str, v.to_owned()))
    }
    fn visit_string<E: de::Error>(self, v: String) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Str, v))
    }
    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Node, E> {
        Ok(Node::Scalar(ScalarKind::Str, String::from_utf8_lossy(v).into_owned()))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }
    fn visit_none<E: de::Error>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Node, D::Error> {
        Node::deserialize(d)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Node, D::Error> {
        Node::deserialize(d)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<Spanned<Node>>()? {
            items.push(Item { line: line_of(item.referenced.line()), value: item.value });
        }
        Ok(Node::Seq(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        let mut entries = Vec::new();
        while let Some(key) = map.next_key::<Spanned<KeyText>>()? {
            let value = map.next_value::<Node>()?;
            entries.push(Entry { key: key.value.0, line: line_of(key.referenced.line()), value });
        }
        Ok(Node::Map(entries))
    }
}

/// A mapping key's scalar text, or `None` for a non-scalar key.
struct KeyText(Option<String>);

impl<'de> Deserialize<'de> for KeyText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<KeyText, D::Error> {
        d.deserialize_any(KeyVisitor)
    }
}

struct KeyVisitor;

impl<'de> Visitor<'de> for KeyVisitor {
    type Value = KeyText;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a mapping key")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<KeyText, E> {
        Ok(KeyText(Some(v.to_string())))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<KeyText, E> {
        Ok(KeyText(Some(v.to_string())))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<KeyText, E> {
        Ok(KeyText(Some(v.to_string())))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<KeyText, E> {
        Ok(KeyText(Some(v.to_string())))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<KeyText, E> {
        Ok(KeyText(Some(v.to_owned())))
    }
    fn visit_unit<E: de::Error>(self) -> Result<KeyText, E> {
        Ok(KeyText(Some(String::new())))
    }
    fn visit_none<E: de::Error>(self) -> Result<KeyText, E> {
        Ok(KeyText(Some(String::new())))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<KeyText, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(KeyText(None))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<KeyText, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(KeyText(None))
    }
}

/// The document as flow YAML without what the walk rejected: removed paths,
/// repeated keys and non-scalar keys. Every scalar keeps its decoded type.
pub(crate) fn pruned_text(root: &Node, removed: &[String]) -> String {
    let mut out = String::new();
    emit(root, "", removed, &mut out);
    out.push('\n');
    out
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_owned())
}

fn emit(node: &Node, path: &str, removed: &[String], out: &mut String) {
    match node {
        Node::Null => out.push_str("null"),
        Node::Scalar(ScalarKind::Str, v) => out.push_str(&json_string(v)),
        Node::Scalar(_, v) => out.push_str(v),
        Node::Seq(items) => {
            out.push('[');
            let mut first = true;
            for (i, item) in items.iter().enumerate() {
                let item_path = format!("{path}[{i}]");
                if removed.contains(&item_path) {
                    continue;
                }
                if !first {
                    out.push_str(", ");
                }
                first = false;
                emit(&item.value, &item_path, removed, out);
            }
            out.push(']');
        }
        Node::Map(entries) => {
            out.push('{');
            let mut seen: Vec<&str> = Vec::new();
            for e in entries {
                let Some(key) = e.key.as_deref() else { continue };
                let key_path = join(path, key);
                if seen.contains(&key) || removed.contains(&key_path) {
                    continue;
                }
                if !seen.is_empty() {
                    out.push_str(", ");
                }
                seen.push(key);
                out.push_str(&json_string(key));
                out.push_str(": ");
                emit(&e.value, &key_path, removed, out);
            }
            out.push('}');
        }
    }
}

/// The line of the key or list entry at `path`, or of its nearest existing
/// ancestor; the root is line 1.
pub(crate) fn line_for_path(root: &Node, path: &str) -> usize {
    let mut line = 1;
    let mut cur = root;
    for seg in path_segments(path) {
        match seg {
            Seg::Index(i) => {
                let Node::Seq(items) = cur else { return line };
                let Some(item) = items.get(i) else { return line };
                line = item.line;
                cur = &item.value;
            }
            Seg::Key(k) => {
                let Node::Map(entries) = cur else { return line };
                let Some(e) = entries.iter().find(|e| e.key.as_deref() == Some(k)) else {
                    return line;
                };
                line = e.line;
                cur = &e.value;
            }
        }
    }
    line
}

enum Seg<'a> {
    Key(&'a str),
    Index(usize),
}

/// Splits `steps[0].loop.goto` into its keys and indexes.
fn path_segments(path: &str) -> Vec<Seg<'_>> {
    let mut out = Vec::new();
    for part in path.split('.') {
        let (key, mut rest) = match part.find('[') {
            Some(at) => (part.get(..at).unwrap_or_default(), part.get(at..).unwrap_or_default()),
            None => (part, ""),
        };
        if !key.is_empty() {
            out.push(Seg::Key(key));
        }
        while let Some(inner) = rest.strip_prefix('[') {
            let Some(close) = inner.find(']') else { break };
            if let Ok(i) = inner.get(..close).unwrap_or_default().parse::<usize>() {
                out.push(Seg::Index(i));
            }
            rest = inner.get(close.saturating_add(1)..).unwrap_or_default();
        }
    }
    out
}

/// The config shape a mapping is checked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Schema {
    Workflow,
    Step,
    Parallel,
    Fanout,
    FanoutNode,
    Loop,
    ExitCondition,
    Retry,
    Notifications,
    NotifyIf,
    SyncPaths,
}

/// A field's value type, as far as the check needs it.
#[derive(Debug, Clone, Copy)]
enum Ty {
    Str,
    Bool,
    Int,
    StrList,
    Struct(Schema),
    StructList(Schema),
}

/// The YAML keys of each shape and their types.
fn fields(s: Schema) -> &'static [(&'static str, Ty)] {
    use Ty::*;
    match s {
        Schema::Workflow => &[
            ("name", Str),
            ("description", Str),
            ("input", Str),
            ("worktree", Bool),
            ("branch", Str),
            ("checkout", Str),
            ("target", Str),
            ("workdir", Str),
            ("exclusive_workdir", Bool),
            ("agent", Str),
            ("on_complete", Str),
            ("steps", StructList(Schema::Step)),
            ("summarizer_prompt", Str),
            ("worktree-sync-paths", Struct(Schema::SyncPaths)),
            ("worktree-setup-command", Str),
            ("worktree-setup-commands", StrList),
            ("tmux-setup-command", Str),
            ("notifications", Struct(Schema::Notifications)),
            ("retry", Struct(Schema::Retry)),
            ("idle_timeout", Str),
        ],
        Schema::Step => &[
            ("name", Str),
            ("description", Str),
            ("prompt", Str),
            ("mode", Str),
            ("agent", Str),
            ("timeout", Str),
            ("idle_timeout", Str),
            ("human", Bool),
            ("advance", Str),
            ("loop", Struct(Schema::Loop)),
            ("summarization_strategy", Str),
            ("summarization_prompt", Str),
            ("require_context", Bool),
            ("parallel", Struct(Schema::Parallel)),
            ("fanout", Struct(Schema::Fanout)),
            ("retry", Struct(Schema::Retry)),
        ],
        Schema::Parallel => &[("require", Str), ("isolation", Str), ("branches", StructList(Schema::Step))],
        Schema::Fanout => &[
            ("from", Str),
            ("nodes", StructList(Schema::FanoutNode)),
            ("workflow", Str),
            ("input", Str),
            ("merge", Str),
            ("require", Str),
            ("retries", Int),
            ("allow_empty", Bool),
        ],
        Schema::FanoutNode => &[("name", Str), ("workflow", Str), ("input", Str), ("needs", StrList), ("retries", Int)],
        Schema::Loop => &[
            ("goto", Str),
            ("max_iterations", Int),
            ("on_max_iterations", Str),
            ("exit_condition", Struct(Schema::ExitCondition)),
        ],
        Schema::ExitCondition => &[
            ("step_context_empty", Str),
            ("step_context_contains", Str),
            ("marker", Str),
            ("command", Str),
            ("stdin_from", Str),
            ("timeout", Str),
        ],
        Schema::Retry => &[
            ("max_attempts", Int),
            ("backoff_min", Str),
            ("backoff_max", Str),
            ("quota_wait", Str),
            ("max_resumes", Int),
            ("max_timeouts", Int),
        ],
        Schema::Notifications => &[
            ("on_complete", Bool),
            ("on_failed", Bool),
            ("on_waiting_input", Bool),
            ("notify_if", Struct(Schema::NotifyIf)),
        ],
        Schema::NotifyIf => &[("step_context_nonempty", Str), ("step_context_contains", Str), ("marker", Str)],
        Schema::SyncPaths => &[("copy", StrList), ("link", StrList)],
    }
}

/// One rejection from the walk. `line` 0 means "the line of `path`".
#[derive(Debug, Clone)]
pub(crate) struct Rejection {
    pub kind: &'static str,
    pub path: String,
    pub line: usize,
    pub message: String,
    pub value: String,
    pub did_you_mean: String,
    pub valid_values: Vec<String>,
}

impl Rejection {
    fn new(kind: &'static str, path: &str, line: usize, message: String) -> Rejection {
        Rejection {
            kind,
            path: path.to_owned(),
            line,
            message,
            value: String::new(),
            did_you_mean: String::new(),
            valid_values: Vec::new(),
        }
    }
}

/// The walk's findings: what it rejected and the paths it left out of the
/// later checks.
#[derive(Debug, Default)]
pub(crate) struct Walk {
    pub errors: Vec<Rejection>,
    pub removed: Vec<String>,
}

/// Checks the document root against the workflow schema.
pub(crate) fn walk(root: &Node) -> Walk {
    let mut w = Walk::default();
    w.mapping(root, Schema::Workflow, "");
    w
}

fn join(parent: &str, key: &str) -> String {
    if parent.is_empty() { key.to_owned() } else { format!("{parent}.{key}") }
}

impl Walk {
    fn mapping(&mut self, node: &Node, schema: Schema, path: &str) {
        let Node::Map(entries) = node else { return };
        let known = fields(schema);
        let mut seen: Vec<&str> = Vec::new();
        for e in entries {
            let Some(key) = e.key.as_deref() else {
                self.errors.push(Rejection::new(
                    "unknown_field",
                    path,
                    e.line,
                    "mapping keys must be plain field names".to_owned(),
                ));
                continue;
            };
            let key_path = join(path, key);
            if seen.contains(&key) {
                self.errors.push(Rejection::new("syntax", &key_path, e.line, format!("duplicate key {}", domain::text::quote(key))));
                continue;
            }
            seen.push(key);
            let ty = self.field_allowed(key, schema, &key_path, known);
            if !ty.is_some_and(|t| self.value(&e.value, t, &key_path)) {
                self.removed.push(key_path);
            }
        }
    }

    fn field_allowed(&mut self, key: &str, schema: Schema, path: &str, known: &[(&str, Ty)]) -> Option<Ty> {
        if schema == Schema::Workflow && key == "name" {
            self.errors.push(Rejection::new("name_forbidden", "name", 0, crate::messages::DYN_NAME_FORBIDDEN.to_owned()));
            return None;
        }
        if let Some(msg) = removed_field_message(key, schema) {
            self.errors.push(Rejection::new("removed_field", path, 0, msg));
            return None;
        }
        if let Some((_, ty)) = known.iter().find(|(k, _)| *k == key) {
            return Some(*ty);
        }
        let mut names: Vec<String> = known.iter().map(|(k, _)| (*k).to_owned()).collect();
        names.sort();
        let closest = closest_match(key, &names);
        let list = names.join(", ");
        let message = if closest.is_empty() {
            format!("unknown field {}; valid fields: {list}", domain::text::quote(key))
        } else {
            format!(
                "unknown field {} (did you mean {}?); valid fields: {list}",
                domain::text::quote(key),
                domain::text::quote(&closest)
            )
        };
        let mut r = Rejection::new("unknown_field", path, 0, message);
        r.value = key.to_owned();
        r.did_you_mean = closest;
        r.valid_values = names;
        self.errors.push(r);
        None
    }

    /// Checks `node` against `ty`; false when it must leave the tree.
    fn value(&mut self, node: &Node, ty: Ty, path: &str) -> bool {
        if matches!(node, Node::Null) {
            return true;
        }
        let ok = match ty {
            Ty::Str => matches!(node, Node::Scalar(..)),
            Ty::Bool => matches!(node, Node::Scalar(ScalarKind::Bool, _)),
            Ty::Int => matches!(node, Node::Scalar(ScalarKind::Int, _)),
            Ty::StrList => match node {
                Node::Seq(items) => items.iter().all(|i| matches!(i.value, Node::Scalar(..) | Node::Null)),
                _ => false,
            },
            // `worktree-sync-paths` may also be a list.
            Ty::Struct(Schema::SyncPaths) if matches!(node, Node::Seq(_)) => {
                return self.value(node, Ty::StrList, path);
            }
            Ty::Struct(s) => {
                if matches!(node, Node::Map(_)) {
                    self.mapping(node, s, path);
                    return true;
                }
                false
            }
            Ty::StructList(s) => {
                let Node::Seq(items) = node else {
                    self.type_error(node, ty, path);
                    return false;
                };
                for (i, item) in items.iter().enumerate() {
                    let item_path = format!("{path}[{i}]");
                    // A bare step reference.
                    if s == Schema::Step && matches!(item.value, Node::Scalar(..)) {
                        continue;
                    }
                    if !self.value(&item.value, Ty::Struct(s), &item_path) {
                        self.removed.push(item_path);
                    }
                }
                return true;
            }
        };
        if !ok {
            self.type_error(node, ty, path);
        }
        ok
    }

    fn type_error(&mut self, node: &Node, ty: Ty, path: &str) {
        let want = match ty {
            Ty::Str => "string",
            Ty::Bool => "boolean",
            Ty::Int => "integer",
            Ty::StrList | Ty::StructList(_) => "a list",
            Ty::Struct(_) => "a mapping",
        };
        let got = match node {
            Node::Map(_) => "a mapping".to_owned(),
            Node::Seq(_) => "a list".to_owned(),
            Node::Scalar(_, v) => domain::text::quote(v),
            Node::Null => domain::text::quote(""),
        };
        self.errors.push(Rejection::new("invalid_type", path, 0, format!("expected {want}, got {got}")));
    }
}

/// The migration text of a key removed from a workflow or step.
fn removed_field_message(key: &str, schema: Schema) -> Option<String> {
    let scope = match schema {
        Schema::Workflow => "workflow",
        Schema::Step => {
            if key == "allowed_summarization_models" {
                return Some(crate::messages::REMOVED_STEP_SUMMARIZATION_MODELS.to_owned());
            }
            "step"
        }
        _ => return None,
    };
    match key {
        "tmux" => Some(format!(
            "{scope} field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"tmux\" or \"headless\""
        )),
        "print" => Some(format!(
            "{scope} field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"headless\" (print) or \"tmux\""
        )),
        _ => None,
    }
}

/// Whether `path` is at or beneath a removed path.
pub(crate) fn under_removed(path: &str, removed: &[String]) -> bool {
    removed.iter().any(|r| {
        path == r
            || path.strip_prefix(r.as_str()).is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
    })
}

/// The candidate nearest to `value` by case-insensitive edit distance, within
/// `max(2, len/3)`, ties alphabetical; empty when none is close or `value` is
/// itself a candidate.
pub fn closest_match(value: &str, candidates: &[String]) -> String {
    if value.is_empty() || candidates.iter().any(|c| c == value) {
        return String::new();
    }
    let mut sorted: Vec<&String> = candidates.iter().collect();
    sorted.sort();
    let limit = (value.len() / 3).max(2);
    let lower = value.to_lowercase();
    let mut best = String::new();
    let mut best_dist = limit.saturating_add(1);
    for c in sorted {
        let d = levenshtein(&lower, &c.to_lowercase());
        if d < best_dist {
            best = c.clone();
            best_dist = d;
        }
    }
    best
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = Vec::with_capacity(b.len().saturating_add(1));
        cur.push(i.saturating_add(1));
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            let del = prev.get(j.saturating_add(1)).copied().unwrap_or(usize::MAX).saturating_add(1);
            let ins = cur.get(j).copied().unwrap_or(usize::MAX).saturating_add(1);
            let sub = prev.get(j).copied().unwrap_or(usize::MAX).saturating_add(cost);
            cur.push(del.min(ins).min(sub));
        }
        prev = cur;
    }
    prev.last().copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(text: &str) -> Node {
        crate::yaml::decode_first::<Node>(text).unwrap().unwrap()
    }

    #[test]
    fn lines_by_path() {
        let root = tree("steps:\n  - name: a\n    agent: stb\n    prompt: x\n  - name: b\n    bogus: 1\n");
        assert_eq!(line_for_path(&root, "steps[0].agent"), 3);
        assert_eq!(line_for_path(&root, "steps[1].bogus"), 6);
        assert_eq!(line_for_path(&root, "steps[1].missing"), 5);
        assert_eq!(line_for_path(&root, ""), 1);
    }

    #[test]
    fn unknown_field_is_suggested() {
        let w = walk(&tree("steps:\n  - name: a\n    promt: x\n"));
        assert_eq!(w.errors.len(), 1);
        assert_eq!(w.errors[0].path, "steps[0].promt");
        assert_eq!(w.errors[0].did_you_mean, "prompt");
        assert!(w.errors[0].message.starts_with("unknown field \"promt\" (did you mean \"prompt\"?); valid fields: advance, agent,"));
        assert_eq!(w.removed, vec!["steps[0].promt".to_owned()]);
    }

    #[test]
    fn wrong_types() {
        let w = walk(&tree("steps:\n  - name: a\n    loop: 3\n    human: \"yes\"\n"));
        let msgs: Vec<&str> = w.errors.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(msgs, ["expected a mapping, got \"3\"", "expected boolean, got \"yes\""]);
    }

    #[test]
    fn closest() {
        let c = |v: &str, cs: &[&str]| closest_match(v, &cs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(c("stb", &["stub", "other"]), "stub");
        assert_eq!(c("pln", &["plan", "b"]), "plan");
        assert_eq!(c("zzzzzz", &["plan"]), "");
        assert_eq!(c("plan", &["plan"]), "");
    }
}
