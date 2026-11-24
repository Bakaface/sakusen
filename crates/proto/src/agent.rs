//! The running-agent record of `list_agents` and `agents --json`. Field order
//! and the omitted empty fields are held output.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One agent: a task with a run in progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    /// The task ID as text.
    pub id: String,
    pub task_id: i64,
    pub input: String,
    pub work_dir: String,
    /// `pending`, `starting`, `running`, `waiting_for_input`, `completed`,
    /// `failed` or `stopped`.
    pub state: String,
    /// In the daemon's local zone with full nanoseconds; absent for an
    /// agent that never started.
    #[serde(default, with = "local_time", skip_serializing_if = "Option::is_none")]
    pub started_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// RFC 3339 text with nanoseconds for an instant in the system zone: the fraction
/// trimmed of trailing zeros and omitted when zero, then `Z` for a zero
/// offset, else `±hh:mm`.
pub fn rfc3339nano_local(t: Timestamp) -> String {
    let z = t.to_zoned(TimeZone::system());
    let base = z.strftime("%Y-%m-%dT%H:%M:%S").to_string();
    let nanos = t.subsec_nanosecond();
    let frac = if nanos == 0 {
        String::new()
    } else {
        format!(".{}", format!("{nanos:09}").trim_end_matches('0'))
    };
    let offset = if z.offset().seconds() == 0 {
        "Z".to_owned()
    } else {
        z.strftime("%:z").to_string()
    };
    format!("{base}{frac}{offset}")
}

mod local_time {
    use super::*;

    pub fn serialize<S: Serializer>(t: &Option<Timestamp>, s: S) -> Result<S::Ok, S::Error> {
        match t {
            Some(t) => s.serialize_str(&rfc3339nano_local(*t)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Timestamp>, D::Error> {
        let Some(text) = Option::<String>::deserialize(d)? else {
            return Ok(None);
        };
        text.parse().map(Some).map_err(serde::de::Error::custom)
    }
}
