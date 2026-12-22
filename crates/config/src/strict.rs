//! Raw-document checks that typed decoding cannot make: the removed top-level
//! keys and `sakusen validate`'s strict unknown-key check.
//!
//! Both walk a generic [`Node`] tree of the first YAML document. The strict
//! check skips the blocks with their own decoding (`git`, `workflows`,
//! `routines`, `retry`, `worktree-sync-paths`), so unknown keys inside them
//! stay tolerated.

use crate::messages;
use crate::yaml::decode_first;
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_saphyr::Spanned;
use std::fmt;

/// A YAML node, reduced to what the key checks need.
#[derive(Debug)]
enum Node {
    Map(Vec<(Key, Node)>),
    Other,
}

/// A mapping key: its scalar text and 1-based line.
#[derive(Debug)]
struct Key {
    name: String,
    line: u64,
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

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_i128<E: de::Error>(self, _: i128) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_u128<E: de::Error>(self, _: u128) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_bytes<E: de::Error>(self, _: &[u8]) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_unit<E: de::Error>(self) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_none<E: de::Error>(self) -> Result<Node, E> {
        Ok(Node::Other)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Node, D::Error> {
        Node::deserialize(d)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, d: D) -> Result<Node, D::Error> {
        Node::deserialize(d)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Node::Other)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        let mut entries = Vec::new();
        while let Some(key) = map.next_key::<Spanned<KeyText>>()? {
            let value = map.next_value::<Node>()?;
            entries.push((
                Key {
                    name: key.value.0,
                    line: key.referenced.line(),
                },
                value,
            ));
        }
        Ok(Node::Map(entries))
    }
}

/// A scalar key's text.
struct KeyText(String);

impl<'de> Deserialize<'de> for KeyText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<KeyText, D::Error> {
        d.deserialize_any(KeyVisitor)
    }
}

struct KeyVisitor;

impl<'de> Visitor<'de> for KeyVisitor {
    type Value = KeyText;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a scalar mapping key")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<KeyText, E> {
        Ok(KeyText(v.to_string()))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<KeyText, E> {
        Ok(KeyText(v.to_string()))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<KeyText, E> {
        Ok(KeyText(v.to_string()))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<KeyText, E> {
        Ok(KeyText(v.to_string()))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<KeyText, E> {
        Ok(KeyText(v.to_owned()))
    }
    fn visit_unit<E: de::Error>(self) -> Result<KeyText, E> {
        Ok(KeyText(String::new()))
    }
    fn visit_none<E: de::Error>(self) -> Result<KeyText, E> {
        Ok(KeyText(String::new()))
    }
}

/// The migration error of the first removed top-level key, in document
/// order. Text that is not valid
/// YAML, or whose root is not a mapping, yields `None`: its own parse
/// result is reported instead.
pub(crate) fn removed_key(text: &str) -> Option<&'static str> {
    let Ok(Some(Node::Map(entries))) = decode_first::<Node>(text) else {
        return None;
    };
    entries
        .iter()
        .find_map(|(key, _)| messages::removed_key(&key.name))
}

/// The keys of one strictly decoded type, and the type name its errors show.
struct Shape {
    type_name: &'static str,
    keys: &'static [&'static str],
    /// Keys whose value is itself strictly decoded.
    nested: &'static [(&'static str, Nested)],
}

#[derive(Clone, Copy)]
enum Nested {
    /// A mapping of this shape.
    One(&'static Shape),
    /// A mapping of names to mappings of this shape.
    Each(&'static Shape),
}

/// A project-shaped file, less `verification`, which is unsupported.
static PROJECT: Shape = Shape {
    type_name: "config.ProjectConfig",
    keys: &[
        "max_workers",
        "default_priority",
        "poll_interval",
        "git",
        "agents",
        "agent_aliases",
        "default_agent",
        "merge_conflicts",
        "summarizer",
        "on_complete",
        "workflows",
        "notifications",
        "tmux_nested_attach_behavior",
        "worktree-sync-paths",
        "worktree-setup-command",
        "worktree-setup-commands",
        "tmux-setup-command",
        "options",
        "routines",
        "tmux",
        "merge",
        "retry",
        "idle_timeout",
    ],
    nested: &[
        ("agents", Nested::Each(&AGENT)),
        ("merge_conflicts", Nested::One(&MERGE_CONFLICTS)),
        ("summarizer", Nested::One(&SUMMARIZER)),
        ("notifications", Nested::One(&NOTIFICATIONS)),
        ("options", Nested::One(&OPTIONS)),
        ("tmux", Nested::One(&TMUX)),
        ("merge", Nested::One(&MERGE)),
    ],
};

/// An agent record.
static AGENT: Shape = Shape {
    type_name: "config.AgentConfig",
    keys: &[
        "mode",
        "command",
        "resume_command",
        "chat_log_command",
        "env",
        "variants",
    ],
    nested: &[("variants", Nested::Each(&AGENT))],
};

/// The `merge_conflicts:` block.
static MERGE_CONFLICTS: Shape = Shape {
    type_name: "config.MergeConflictsConfig",
    keys: &["agent", "timeout", "prompt"],
    nested: &[],
};

/// The `summarizer:` block, less the removed bare `command` and
/// `slug_command`.
static SUMMARIZER: Shape = Shape {
    type_name: "config.SummarizerConfig",
    keys: &[
        "agent",
        "slug_agent",
        "max_prompt_bytes",
        "title_prompt",
        "slug_prompt",
    ],
    nested: &[],
};

/// The `notifications:` block.
static NOTIFICATIONS: Shape = Shape {
    type_name: "config.NotificationsConfig",
    keys: &[
        "enabled",
        "on_complete",
        "on_failed",
        "on_waiting_input",
        "on_merge_blocked",
    ],
    nested: &[],
};

/// The `options:` block.
static OPTIONS: Shape = Shape {
    type_name: "config.OptionsConfig",
    keys: &["number", "branch", "target", "branchview", "animation", "activity", "priority", "project", "status", "step", "age", "theme"],
    nested: &[],
};

/// The `tmux:` block.
static TMUX: Shape = Shape {
    type_name: "config.TmuxConfig",
    keys: &["hibernate_after", "max_live_sessions"],
    nested: &[],
};

/// The `merge:` block.
static MERGE: Shape = Shape {
    type_name: "config.MergeConfig",
    keys: &["clean_target_timeout", "ignore_paths"],
    nested: &[],
};

/// `sakusen validate`'s unknown-key check over a project-shaped file. Returns
/// every unknown key in document order: `yaml: unmarshal errors:\n  line N:
/// field K not found in type T`. Text that does not decode yields `None`; the
/// typed decode reports it.
pub(crate) fn unknown_keys(text: &str) -> Option<String> {
    let Ok(Some(root)) = decode_first::<Node>(text) else {
        return None;
    };
    let mut found = Vec::new();
    walk(&root, &PROJECT, &mut found);
    if found.is_empty() {
        return None;
    }
    Some(messages::unmarshal_errors(&found))
}

fn walk(node: &Node, shape: &Shape, found: &mut Vec<String>) {
    let Node::Map(entries) = node else {
        return;
    };
    for (key, value) in entries {
        if !shape.keys.contains(&key.name.as_str()) {
            found.push(messages::field_not_found(key.line, &key.name, shape.type_name));
            continue;
        }
        let nested = shape
            .nested
            .iter()
            .find(|(name, _)| *name == key.name)
            .map(|(_, n)| *n);
        match (nested, value) {
            (Some(Nested::One(inner)), _) => walk(value, inner, found),
            (Some(Nested::Each(inner)), Node::Map(items)) => {
                for (_, item) in items {
                    walk(item, inner, found);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_key_is_first_in_document_order() {
        let text = "max_workers: 2\nyolo: true\nclaude: {}\n";
        assert_eq!(removed_key(text), messages::removed_key("yolo"));
        assert_eq!(removed_key("- claude\n"), None);
        assert_eq!(removed_key("claude: [\n"), None);
        assert_eq!(removed_key(""), None);
    }

    #[test]
    fn unknown_keys_name_line_and_type() {
        let text = "max_workers: 2\nbogus: 1\noptions:\n  number: true\n  bogus: {}\nagents:\n  a:\n    command: x\n    variants:\n      v:\n        nope: 1\ngit:\n  anything: 1\n";
        assert_eq!(
            unknown_keys(text).as_deref(),
            Some(
                "yaml: unmarshal errors:\n  line 2: field bogus not found in type config.ProjectConfig\n  line 5: field bogus not found in type config.OptionsConfig\n  line 11: field nope not found in type config.AgentConfig"
            )
        );
        assert_eq!(unknown_keys("workflows:\n  - name: w\n    zz: 1\n"), None);
        assert_eq!(unknown_keys("options:\n  animation: true\n"), None);
        assert_eq!(unknown_keys("options:\n  activity: true\n"), None);
        assert_eq!(
            unknown_keys("options:\n  priority: true\n  project: true\n  status: true\n  step: true\n  age: true\n  theme: dark\n"),
            None
        );
    }
}

#[cfg(test)]
mod git_tests {
    use crate::file::ProjectFile;
    use crate::messages;
    use crate::yaml::decode_first;

    #[test]
    fn git_on_complete_fails_the_decode() {
        for text in ["git:\n  on_complete: merge\n", "git:\n  on_complete:\n"] {
            let err = decode_first::<ProjectFile>(text).err().map(|e| e.to_string());
            assert!(
                err.as_deref().is_some_and(|e| e.contains(messages::GIT_ON_COMPLETE_MOVED)),
                "{text:?}: {err:?}"
            );
        }
        assert!(decode_first::<ProjectFile>("git:\n  base_branch: x\n").is_ok());
    }
}
