//! Decoded shapes of the config files, before tiers are merged.
//!
//! Only the keys Sakusen reads are declared. Undeclared keys are ignored on
//! decode, which is ordinary loading's rule; the strict unknown-key check of
//! `sakusen validate` is a separate pass, still to come.
//!
//! Strings are `Option<String>` because a YAML null (`key:`) must read as
//! the empty string, and it is a type error for a Rust `String`.

use serde::de::{self, DeserializeSeed, IgnoredAny, IntoDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

pub use crate::retry::Retry;
pub use crate::retry::{StrictBool, StrictInt};

/// A project-shaped file: `.sakusen.yml` or `~/.sakusen.yml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProjectFile {
    pub on_complete: Option<String>,
    pub default_priority: Option<String>,
    pub tmux_nested_attach_behavior: Option<String>,
    #[serde(rename = "worktree-sync-paths")]
    pub worktree_sync_paths: Option<SyncPaths>,
    #[serde(rename = "tmux-setup-command")]
    pub tmux_setup_command: Option<String>,
    #[serde(rename = "worktree-setup-command")]
    pub worktree_setup_command: Option<String>,
    #[serde(rename = "worktree-setup-commands")]
    pub worktree_setup_commands: Option<Vec<Option<String>>>,
    pub options: Option<OptionsBlock>,
    pub workflows: Option<Vec<WorkflowEntry>>,
    pub agents: Option<BTreeMap<String, AgentBody>>,
    pub agent_aliases: Option<BTreeMap<String, String>>,
    pub default_agent: Option<String>,
    pub poll_interval: Option<String>,
    pub max_workers: Option<i64>,
    pub git: Option<GitBlock>,
    pub merge_conflicts: Option<MergeConflictsBlock>,
    pub summarizer: Option<SummarizerBlock>,
    pub tmux: Option<TmuxBlock>,
    pub merge: Option<MergeBlock>,
    pub retry: Option<Retry>,
    pub idle_timeout: Option<Scalar>,
    /// Workflow invocation bindings.
    pub routines: Option<Vec<RoutineBody>>,
    pub notifications: Option<NotificationsBlock>,
}

/// The `notifications:` switches. A present block replaces the lower tier's as
/// a whole, so a switch left out is false.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct NotificationsBlock {
    pub enabled: bool,
    pub on_complete: bool,
    pub on_failed: bool,
    pub on_waiting_input: bool,
    pub on_merge_blocked: bool,
}

/// One `routines:` entry: a binding of a workflow, its pins, trigger, priority,
/// pause and notification overrides. Unknown keys are tolerated; the
/// workflow-definition keys and the removed mode keys are only recorded as
/// present, and rejected by [`crate::routines::validate_entry`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct RoutineBody {
    pub name: String,
    /// Metadata only: never a pin, never in a prompt.
    pub description: String,
    pub workflow: String,
    pub input: String,
    pub worktree: Option<bool>,
    pub branch: String,
    pub checkout: String,
    pub target: String,
    pub workdir: String,
    pub cadence: String,
    pub after: String,
    pub priority: String,
    pub paused: bool,
    pub notifications: Option<crate::notify::NotificationOverrides>,
    #[serde(deserialize_with = "present")]
    pub steps: bool,
    #[serde(deserialize_with = "present")]
    pub agent: bool,
    #[serde(deserialize_with = "present")]
    pub summarizer_prompt: bool,
    #[serde(deserialize_with = "present")]
    pub exclusive_workdir: bool,
    #[serde(deserialize_with = "present")]
    pub tmux: bool,
    #[serde(deserialize_with = "present")]
    pub print: bool,
}

/// True for any value: the key was written.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(d).map(|_| true)
}

/// The global daemon file `~/.config/sakusen/config.yaml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct GlobalFile {
    pub notifications: Option<NotificationsBlock>,
    pub tmux_nested_attach_behavior: Option<String>,
    pub options: Option<OptionsBlock>,
    pub agents: Option<BTreeMap<String, AgentBody>>,
    pub agent_aliases: Option<BTreeMap<String, String>>,
    pub default_agent: Option<String>,
    pub poll_interval: Option<String>,
    pub max_workers: Option<i64>,
    pub merge_conflicts: Option<MergeConflictsBlock>,
    pub summarizer: Option<SummarizerBlock>,
    pub tmux: Option<TmuxBlock>,
    pub merge: Option<MergeBlock>,
    pub retry: Option<Retry>,
    pub idle_timeout: Option<Scalar>,
}

/// One record under `agents:`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AgentBody {
    pub mode: Option<String>,
    pub command: Option<String>,
    pub resume_command: Option<String>,
    pub chat_log_command: Option<String>,
    pub env: Option<BTreeMap<String, String>>,
    /// Named partial records.
    pub variants: Option<BTreeMap<String, AgentBody>>,
}

/// The `merge_conflicts:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MergeConflictsBlock {
    pub agent: Option<String>,
    pub timeout: Option<Scalar>,
    pub prompt: Option<String>,
}

/// The `summarizer:` block. The bare `command` and `slug_command` keys are
/// removed.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SummarizerBlock {
    pub agent: Option<String>,
    pub slug_agent: Option<String>,
    pub max_prompt_bytes: Option<i64>,
    pub title_prompt: Option<String>,
    pub slug_prompt: Option<String>,
}

/// The top-level `tmux:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct TmuxBlock {
    pub hibernate_after: Option<Scalar>,
    pub max_live_sessions: Option<i64>,
}

/// The top-level `merge:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MergeBlock {
    pub clean_target_timeout: Option<Scalar>,
    pub ignore_paths: Option<Vec<String>>,
}

/// The `git:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct GitBlock {
    /// The removed nested key: present at all, it fails the decode.
    #[serde(deserialize_with = "reject_git_on_complete")]
    pub on_complete: Option<()>,
    pub base_branch: Option<String>,
    pub branch_template: Option<String>,
    pub verify_command: Option<String>,
    /// A scalar, since `0` is written unquoted.
    pub verify_timeout: Option<Scalar>,
    pub verify_parent_merges: Option<StrictBool>,
    pub checkpoint_commits: Option<StrictBool>,
    pub push_after_merge: Option<StrictBool>,
    pub verify_retries: Option<StrictInt>,
    pub verify_on_failure: Option<String>,
    pub verify_fix_workflow: Option<String>,
    pub verify_fix_priority: Option<String>,
    pub commit_message_command: Option<String>,
    pub commit_message_timeout: Option<Scalar>,
}

fn reject_git_on_complete<'de, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(crate::messages::GIT_ON_COMPLETE_MOVED))
}

/// `worktree-sync-paths`. Only the `copy`/`link` mapping is accepted: the
/// legacy plain-list form is removed, so a sequence fails to decode. Unknown
/// keys inside the mapping are tolerated.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SyncPaths {
    pub copy: Option<Vec<String>>,
    pub link: Option<Vec<String>>,
}

/// The `options` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct OptionsBlock {
    pub number: Option<bool>,
    pub branch: Option<bool>,
    pub target: Option<bool>,
    pub branchview: Option<bool>,
    pub animation: Option<bool>,
    pub activity: Option<bool>,
    pub priority: Option<bool>,
    pub project: Option<bool>,
    pub status: Option<bool>,
    pub step: Option<bool>,
    pub age: Option<bool>,
    pub theme: Option<String>,
}

/// One item of the `workflows:` list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowEntry {
    /// A name resolved against the workflow file and global pools.
    Ref(String),
    /// An inline definition, from `- name: X` or the `- X: {...}` sugar.
    Inline(Box<WorkflowBody>),
}

/// An inline workflow definition. Unknown keys are ignored here even under
/// `sakusen validate`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct WorkflowBody {
    pub name: Option<String>,
    /// Human-readable metadata, not a pin.
    pub description: Option<String>,
    pub agent: Option<String>,
    pub on_complete: Option<String>,
    pub steps: Option<Vec<StepEntry>>,
    /// Pins applied at task creation.
    pub input: Option<String>,
    pub worktree: Option<bool>,
    pub branch: Option<String>,
    pub checkout: Option<String>,
    pub target: Option<String>,
    pub workdir: Option<String>,
    pub retry: Option<Box<Retry>>,
    pub idle_timeout: Option<Scalar>,
    #[serde(rename = "worktree-setup-command")]
    pub worktree_setup_command: Option<String>,
    #[serde(rename = "worktree-setup-commands")]
    pub worktree_setup_commands: Option<Vec<Option<String>>>,
    #[serde(rename = "worktree-sync-paths")]
    pub worktree_sync_paths: Option<SyncPaths>,
    pub summarizer_prompt: Option<String>,
    #[serde(rename = "tmux-setup-command")]
    pub tmux_setup_command: Option<String>,
    pub notifications: Option<crate::notify::NotificationOverrides>,
    pub exclusive_workdir: Option<bool>,
    /// A delta on the same-named global workflow.
    pub overlay: Option<OverlayValue>,
    /// Removed: decoding it fails with its migration message.
    #[serde(deserialize_with = "reject_workflow_tmux")]
    pub tmux: Option<()>,
    /// Removed, like `tmux`.
    #[serde(deserialize_with = "reject_workflow_print")]
    pub print: Option<()>,
}

fn reject_workflow_tmux<'de, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(crate::messages::removed_mode_field("workflow", "tmux")))
}

fn reject_workflow_print<'de, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(crate::messages::removed_mode_field("workflow", "print")))
}

fn reject_step_tmux<'de, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(crate::messages::removed_mode_field("step", "tmux")))
}

fn reject_step_print<'de, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(crate::messages::removed_mode_field("step", "print")))
}

fn reject_step_summarization_models<'de, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(crate::messages::REMOVED_STEP_SUMMARIZATION_MODELS))
}

fn reject_step_require_context<'de, D: Deserializer<'de>>(_: D) -> Result<Option<()>, D::Error> {
    Err(de::Error::custom(crate::messages::REMOVED_STEP_REQUIRE_CONTEXT))
}

/// One item of a workflow's `steps:` list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepEntry {
    /// A bare-string reference to a step of the same-named global workflow.
    Ref(String),
    /// A step mapping.
    Inline(Box<StepBody>),
}

/// A step mapping. Unknown keys are ignored on ordinary loading.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct StepBody {
    pub name: Option<String>,
    pub prompt: Option<String>,
    pub agent: Option<String>,
    pub timeout: Option<String>,
    pub human: Option<bool>,
    pub summarization_strategy: Option<String>,
    pub summarization_prompt: Option<String>,
    pub description: Option<String>,
    pub idle_timeout: Option<Scalar>,
    pub advance: Option<String>,
    pub require_output: Option<bool>,
    /// The block of a parallel group.
    pub parallel: Option<ParallelBody>,
    /// The block of a fanout step.
    pub fanout: Option<FanoutBody>,
    /// The loop of a looping step.
    #[serde(rename = "loop")]
    pub loop_block: Option<Box<LoopBody>>,
    pub retry: Option<Box<Retry>>,
    /// Read only in an overlay patch, where it records the base step's
    /// fingerprint the patch was written against.
    pub based_on: Option<String>,
    /// Read only in an overlay patch, where it is appended to the base step's
    /// prompt.
    pub prompt_append: Option<String>,
    /// Removed keys: decoding one fails with its migration message.
    #[serde(deserialize_with = "reject_step_tmux")]
    pub tmux: Option<()>,
    #[serde(deserialize_with = "reject_step_print")]
    pub print: Option<()>,
    #[serde(deserialize_with = "reject_step_summarization_models")]
    pub allowed_summarization_models: Option<()>,
    #[serde(deserialize_with = "reject_step_require_context")]
    pub require_context: Option<()>,
}

/// A group's `parallel:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ParallelBody {
    pub require: Option<Scalar>,
    pub isolation: Option<String>,
    pub branches: Option<Vec<StepEntry>>,
}

/// A step's `fanout:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FanoutBody {
    pub from: Option<String>,
    pub workflow: Option<String>,
    pub input: Option<String>,
    pub merge: Option<String>,
    pub require: Option<Scalar>,
    pub retries: Option<Scalar>,
    pub allow_empty: Option<bool>,
    pub nodes: Option<Vec<FanoutNodeBody>>,
}

/// One entry of a fanout's `nodes:` list.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FanoutNodeBody {
    pub name: Option<String>,
    pub workflow: Option<String>,
    pub input: Option<String>,
    pub needs: Option<Vec<String>>,
    pub retries: Option<Scalar>,
}

/// A workflow's `overlay:` value as written. A malformed value still decodes,
/// so resolution can report it with the workflow's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayValue {
    Mapping(OverlayBody),
    /// Any value that is not a mapping.
    NotMapping,
    /// A mapping with a key other than `patch`, `remove` and `insert`: the
    /// first such key.
    UnknownKey(String),
}

/// A well-formed `overlay:` mapping.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OverlayBody {
    /// Base step name and the fields replacing its own (`prompt_append`
    /// extends the prompt instead), in listing order.
    pub patch: Vec<(String, StepBody)>,
    pub remove: Vec<String>,
    pub insert: Vec<InsertBody>,
}

/// One `overlay.insert` entry.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct InsertBody {
    pub after: Option<String>,
    pub before: Option<String>,
    pub step: Option<StepBody>,
}

impl<'de> Deserialize<'de> for OverlayValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(OverlayVisitor)
    }
}

struct OverlayVisitor;

impl<'de> Visitor<'de> for OverlayVisitor {
    type Value = OverlayValue;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an overlay mapping")
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(OverlayValue::NotMapping)
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(OverlayValue::NotMapping)
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(OverlayValue::NotMapping)
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(OverlayValue::NotMapping)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(OverlayValue::NotMapping)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(OverlayValue::NotMapping)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut body = OverlayBody::default();
        let mut unknown = None;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "patch" => body.patch = map.next_value::<Option<Ordered<StepBody>>>()?.unwrap_or_default().0,
                "remove" => body.remove = map.next_value::<Option<Vec<String>>>()?.unwrap_or_default(),
                "insert" => body.insert = map.next_value::<Option<Vec<InsertBody>>>()?.unwrap_or_default(),
                _ => {
                    map.next_value::<IgnoredAny>()?;
                    unknown.get_or_insert(key);
                }
            }
        }
        Ok(match unknown {
            Some(key) => OverlayValue::UnknownKey(key),
            None => OverlayValue::Mapping(body),
        })
    }
}

/// A mapping decoded in listing order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ordered<V>(Vec<(String, V)>);

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Ordered(Vec::new())
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Ordered<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(OrderedVisitor(std::marker::PhantomData))
    }
}

struct OrderedVisitor<V>(std::marker::PhantomData<V>);

impl<'de, V: Deserialize<'de>> Visitor<'de> for OrderedVisitor<V> {
    type Value = Ordered<V>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a mapping")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(entry) = map.next_entry::<String, V>()? {
            out.push(entry);
        }
        Ok(Ordered(out))
    }
}

/// A scalar read as its text, so any YAML scalar decodes into a string
/// field (`require: 2`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Scalar(pub String);

impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ScalarVisitor)
    }
}

struct ScalarVisitor;

impl Visitor<'_> for ScalarVisitor {
    type Value = Scalar;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a scalar")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Scalar(v.to_owned()))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        Ok(Scalar(v.to_string()))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Scalar(v.to_string()))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Scalar(v.to_string()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(Scalar(String::new()))
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.visit_unit()
    }
}

/// A step's `loop:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LoopBody {
    pub goto: Option<String>,
    pub max_iterations: Option<i64>,
    pub on_max_iterations: Option<String>,
    pub exit_condition: Option<ExitConditionBody>,
}

/// A loop's `exit_condition:` block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ExitConditionBody {
    pub step_output_empty: Option<String>,
    pub step_output_contains: Option<String>,
    pub marker: Option<String>,
    pub command: Option<String>,
    pub stdin_from: Option<String>,
    pub timeout: Option<String>,
}

/// A key whose value is not read, only whether it is set.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Present;

impl<'de> Deserialize<'de> for Present {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        IgnoredAny::deserialize(deserializer).map(|_| Present)
    }
}

impl<'de> Deserialize<'de> for StepEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StepVisitor)
    }
}

struct StepVisitor;

impl<'de> Visitor<'de> for StepVisitor {
    type Value = StepEntry;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a step name or a step mapping")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(StepEntry::Ref(v.to_owned()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(StepEntry::Ref(String::new()))
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.visit_unit()
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        StepBody::deserialize(de::value::MapAccessDeserializer::new(map))
            .map(|body| StepEntry::Inline(Box::new(body)))
    }
}

/// The keys of a workflow definition. A mapping entry whose single key is not
/// one of these is the named-body sugar `- <name>: <body>`. The pin keys,
/// `exclusive_workdir` and `idle_timeout` are listed too.
pub(crate) const WORKFLOW_KEYS: &[&str] = &[
    "name",
    "description",
    "input",
    "agent",
    "on_complete",
    "steps",
    "summarizer_prompt",
    "worktree-sync-paths",
    "worktree-setup-command",
    "worktree-setup-commands",
    "tmux-setup-command",
    "workdir",
    "notifications",
    "retry",
    "tmux",
    "print",
    "overlay",
    "worktree",
    "branch",
    "checkout",
    "target",
    "exclusive_workdir",
    "idle_timeout",
];

impl<'de> Deserialize<'de> for WorkflowEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(EntryVisitor)
    }
}

struct EntryVisitor;

impl<'de> Visitor<'de> for EntryVisitor {
    type Value = WorkflowEntry;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a workflow name or an inline workflow mapping")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(WorkflowEntry::Ref(v.to_owned()))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        Ok(WorkflowEntry::Ref(v.to_string()))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        Ok(WorkflowEntry::Ref(v.to_string()))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(WorkflowEntry::Ref(v.to_string()))
    }

    /// A null item (`-`) is an empty ref, reported as an empty entry.
    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(WorkflowEntry::Ref(String::new()))
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.visit_unit()
    }

    /// A sequence entry: YAML node kind 2.
    fn visit_seq<A: de::SeqAccess<'de>>(self, _: A) -> Result<Self::Value, A::Error> {
        Err(de::Error::custom(crate::messages::workflow_entry_kind(2)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let Some(first) = map.next_key::<String>()? else {
            return Ok(WorkflowEntry::Inline(Box::default()));
        };
        if WORKFLOW_KEYS.contains(&first.as_str()) {
            return inline_from(Some(first), map);
        }
        // The body is decoded before the next key is known, so a non-mapping
        // value beside a `name:` fails the decode.
        let body: Option<WorkflowBody> = map.next_value()?;
        match map.next_key::<String>()? {
            None => Ok(match body {
                None => WorkflowEntry::Ref(first),
                Some(mut body) => {
                    body.name = Some(first);
                    WorkflowEntry::Inline(Box::new(body))
                }
            }),
            Some(second) => inline_from(Some(second), map),
        }
    }
}

/// Decodes the rest of a mapping as a [`WorkflowBody`], starting from a key
/// already taken off the map.
fn inline_from<'de, A: MapAccess<'de>>(
    pending: Option<String>,
    map: A,
) -> Result<WorkflowEntry, A::Error> {
    let rest = Replay { pending, map };
    WorkflowBody::deserialize(de::value::MapAccessDeserializer::new(rest))
        .map(|body| WorkflowEntry::Inline(Box::new(body)))
}

/// A [`MapAccess`] that yields one already-read key before the inner map's.
struct Replay<A> {
    pending: Option<String>,
    map: A,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Replay<A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        match self.pending.take() {
            Some(key) => seed
                .deserialize(IntoDeserializer::<A::Error>::into_deserializer(key))
                .map(Some),
            None => self.map.next_key_seed(seed),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        self.map.next_value_seed(seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml::decode_first;

    fn entries(yaml: &str) -> Vec<WorkflowEntry> {
        let file: ProjectFile = decode_first(yaml).unwrap().unwrap();
        // Only the entry shape and name matter here.
        file.workflows
            .unwrap()
            .into_iter()
            .map(|e| match e {
                WorkflowEntry::Inline(body) => inline(body.name.as_deref()),
                other => other,
            })
            .collect()
    }

    fn inline(name: Option<&str>) -> WorkflowEntry {
        WorkflowEntry::Inline(Box::new(WorkflowBody {
            name: name.map(str::to_owned),
            ..WorkflowBody::default()
        }))
    }

    #[test]
    fn steps_decode_by_kind() {
        let file: ProjectFile = decode_first(
            "workflows:\n  - name: w\n    steps:\n      - {name: a, prompt: p, agent: x}\n      - name: g\n        parallel: {branches: []}\n      - ref\n",
        )
        .unwrap()
        .unwrap();
        let Some(WorkflowEntry::Inline(body)) = file.workflows.unwrap().into_iter().next() else {
            panic!("inline workflow expected");
        };
        let steps = body.steps.unwrap();
        assert!(matches!(&steps[0], StepEntry::Inline(s) if s.prompt.as_deref() == Some("p") && s.parallel.is_none()));
        assert!(matches!(&steps[1], StepEntry::Inline(s) if s.parallel.is_some()));
        assert_eq!(steps[2], StepEntry::Ref("ref".into()));
    }

    #[test]
    fn workflow_entry_shapes() {
        assert_eq!(
            entries("workflows:\n  - shared\n"),
            vec![WorkflowEntry::Ref("shared".into())]
        );
        assert_eq!(
            entries("workflows:\n  - name: w\n    steps: []\n"),
            vec![inline(Some("w"))]
        );
        assert_eq!(
            entries("workflows:\n  - w:\n      steps: []\n"),
            vec![inline(Some("w"))]
        );
        assert_eq!(
            entries("workflows:\n  - w:\n"),
            vec![WorkflowEntry::Ref("w".into())]
        );
        assert_eq!(
            entries("workflows:\n  - steps: []\n    name: w\n"),
            vec![inline(Some("w"))]
        );
        assert_eq!(
            entries("workflows:\n  - extra:\n    name: w\n"),
            vec![inline(Some("w"))]
        );
    }

    #[test]
    fn definition_keys_are_not_named_bodies() {
        // `tmux` and `print` are removed keys whose presence fails the decode.
        for key in WORKFLOW_KEYS.iter().filter(|k| !["name", "tmux", "print"].contains(*k)) {
            assert_eq!(
                entries(&format!("workflows:\n  - {key}:\n")),
                vec![inline(None)],
                "{key}"
            );
        }
    }

    #[test]
    fn sync_paths_list_form_is_rejected() {
        assert!(decode_first::<ProjectFile>("worktree-sync-paths: [a]\n").is_err());
        let file: ProjectFile =
            decode_first("worktree-sync-paths:\n  copy: [a]\n  link: [b]\n  other: 1\n")
                .unwrap()
                .unwrap();
        assert_eq!(
            file.worktree_sync_paths,
            Some(SyncPaths {
                copy: Some(vec!["a".into()]),
                link: Some(vec!["b".into()]),
            })
        );
    }

    #[test]
    fn options_must_be_booleans() {
        assert!(decode_first::<ProjectFile>("options:\n  number: maybe\n").is_err());
        assert!(decode_first::<ProjectFile>("options:\n  animation: {enabled: false}\n").is_err());
        let file = decode_first::<ProjectFile>("options:\n  animation: false\n").unwrap().unwrap();
        assert_eq!(file.options.and_then(|o| o.animation), Some(false));
        assert!(decode_first::<ProjectFile>("options:\n  activity: maybe\n").is_err());
        let file = decode_first::<ProjectFile>("options:\n  activity: false\n").unwrap().unwrap();
        assert_eq!(file.options.and_then(|o| o.activity), Some(false));
        assert!(decode_first::<ProjectFile>("options:\n  age: maybe\n").is_err());
        let file = decode_first::<ProjectFile>("options:\n  age: false\n").unwrap().unwrap();
        assert_eq!(file.options.and_then(|o| o.age), Some(false));
    }
}
