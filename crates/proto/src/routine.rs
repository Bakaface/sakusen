//! Routine records on the wire.

use serde::{Deserialize, Serialize};

/// One routine as stored, with what the current config says of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineInfo {
    /// The routine's database ID (`tasks --routine-id`).
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub workflow: String,
    #[serde(default)]
    pub cadence: String,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub input: String,
    /// Empty means the project default.
    #[serde(default)]
    pub priority: String,
    #[serde(default)]
    pub requires_input: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default, with = "crate::task::opt_time", skip_serializing_if = "Option::is_none")]
    pub next_fire_at: Option<jiff::Timestamp>,
    #[serde(default, with = "crate::task::opt_time", skip_serializing_if = "Option::is_none")]
    pub last_fired_at: Option<jiff::Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_task_id: Option<i64>,
}

impl RoutineInfo {
    /// `on-demand` with no trigger, else `paused` or `active`.
    pub fn status(&self) -> &'static str {
        if self.cadence.is_empty() && self.after.is_empty() {
            "on-demand"
        } else if self.paused {
            "paused"
        } else {
            "active"
        }
    }
}
