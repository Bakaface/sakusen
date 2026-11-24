//! Track records on the wire and in held output.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
}

/// A track; field order is held output. Create and get carry
/// the full own context; listings carry only the preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackInfo {
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<i64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub global: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parent_slug: String,
    pub name: String,
    pub slug: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub context: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub context_preview: String,
    /// Bytes of own context.
    pub context_len: i64,
    #[serde(with = "crate::task::time")]
    pub created_at: Timestamp,
    #[serde(with = "crate::task::time")]
    pub updated_at: Timestamp,
}

/// A request to create a track.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateTrackRequest {
    pub name: String,
    /// Parent by slug or numeric ID.
    pub parent_track: String,
    /// A global track belongs to no project.
    pub global: bool,
    pub workflow: String,
    pub context: String,
    pub description: String,
    /// Required unless `global`.
    pub project_path: String,
}

/// The reply to a track read: the track with its own
/// context, its ancestor chain root first ending with the track, and the
/// rendered chain exactly as `{{track.context}}` yields it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackDetail {
    pub track: TrackInfo,
    pub chain: Vec<TrackInfo>,
    pub rendered_context: String,
}
