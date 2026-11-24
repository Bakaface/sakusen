//! Tracks: named, hierarchical context containers tasks attach to.

use crate::tasks::{parse_time, time_text};
use crate::{Store, StoreError};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, params};

/// The longest ancestor chain, the new leaf included.
pub const MAX_TRACK_DEPTH: usize = 10;

const TRACK_COLUMNS: &str =
    "id, project_id, parent_id, name, slug, workflow, context, description, created_at, updated_at";

/// One stored track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    /// `None` for a global track.
    pub project_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub name: String,
    pub slug: String,
    pub workflow: String,
    pub context: String,
    pub description: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What a new track holds.
#[derive(Debug, Clone, Default)]
pub struct NewTrack {
    pub project_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub name: String,
    pub slug: String,
    pub workflow: String,
    pub context: String,
    pub description: String,
}

/// Why a track was not created; the text is the held cause.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CreateTrackError {
    #[error("track slug cannot be empty")]
    EmptySlug,
    #[error("track slug {} cannot be purely numeric (numeric references resolve as track IDs)", domain::text::quote(.0))]
    NumericSlug(String),
    #[error("parent track #{0} not found")]
    ParentNotFound(i64),
    #[error("global track cannot have a project-scoped parent (track {})", domain::text::quote(.0))]
    GlobalUnderProject(String),
    #[error("parent track {} belongs to a different project", domain::text::quote(.0))]
    ForeignParent(String),
    #[error("track chain would exceed max depth {MAX_TRACK_DEPTH}")]
    TooDeep,
    #[error("track {} already exists in this scope", domain::text::quote(.0))]
    Exists(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for CreateTrackError {
    fn from(e: rusqlite::Error) -> CreateTrackError {
        CreateTrackError::Store(e.into())
    }
}

fn scan_track(row: &Row<'_>) -> rusqlite::Result<Track> {
    let created: String = row.get(8)?;
    let updated: String = row.get(9)?;
    Ok(Track {
        id: row.get(0)?,
        project_id: row.get(1)?,
        parent_id: row.get(2)?,
        name: row.get(3)?,
        slug: row.get(4)?,
        workflow: row.get(5)?,
        context: row.get(6)?,
        description: row.get(7)?,
        created_at: parse_time(&created)?,
        updated_at: parse_time(&updated)?,
    })
}

fn get_track(conn: &Connection, id: i64) -> Result<Track, StoreError> {
    Ok(conn.query_row(
        &format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE id = ?1"),
        [id],
        scan_track,
    )?)
}

/// The track and its ancestors, root first.
fn chain(conn: &Connection, id: i64) -> Result<Vec<Track>, StoreError> {
    let mut out = Vec::new();
    let mut current = id;
    for _ in 0..MAX_TRACK_DEPTH {
        let track = get_track(conn, current)
            .map_err(|e| StoreError::Sql(format!("track #{current} not found in chain: {e}")))?;
        let parent = track.parent_id;
        out.push(track);
        match parent {
            None => {
                out.reverse();
                return Ok(out);
            }
            Some(p) => current = p,
        }
    }
    Err(StoreError::Sql(format!(
        "track chain exceeds max depth {MAX_TRACK_DEPTH} (possible cycle)"
    )))
}

fn create_track(conn: &Connection, new: NewTrack) -> Result<Track, CreateTrackError> {
    if new.slug.trim().is_empty() {
        return Err(CreateTrackError::EmptySlug);
    }
    if new.slug.parse::<i64>().is_ok() {
        return Err(CreateTrackError::NumericSlug(new.slug));
    }
    if let Some(parent_id) = new.parent_id {
        let parent = get_track(conn, parent_id).map_err(|_| CreateTrackError::ParentNotFound(parent_id))?;
        if let Some(parent_project) = parent.project_id {
            match new.project_id {
                None => return Err(CreateTrackError::GlobalUnderProject(parent.slug)),
                Some(p) if p != parent_project => return Err(CreateTrackError::ForeignParent(parent.slug)),
                Some(_) => {}
            }
        }
        if chain(conn, parent_id)?.len() >= MAX_TRACK_DEPTH {
            return Err(CreateTrackError::TooDeep);
        }
    }
    let now = time_text(Timestamp::now());
    let inserted = conn.execute(
        "INSERT INTO tracks (project_id, parent_id, name, slug, workflow, context, description, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            new.project_id,
            new.parent_id,
            new.name,
            new.slug,
            new.workflow,
            new.context,
            new.description,
            now
        ],
    );
    match inserted {
        Ok(_) => {}
        Err(e) if e.to_string().contains("UNIQUE") => return Err(CreateTrackError::Exists(new.slug)),
        Err(e) => return Err(e.into()),
    }
    Ok(get_track(conn, conn.last_insert_rowid())?)
}

impl Store {
    /// Inserts a track after the slug, scope and depth checks.
    pub async fn create_track(&self, new: NewTrack) -> Result<Track, CreateTrackError> {
        self.call(move |conn| Ok(create_track(conn, new))).await?
    }

    /// The track with `id`.
    pub async fn get_track(&self, id: i64) -> Result<Track, StoreError> {
        self.call(move |conn| get_track(conn, id)).await
    }

    /// The track with `slug` visible from `project_id`: the project's own
    /// first, then a global one. With no project only global tracks
    /// resolve.
    pub async fn get_track_by_slug(&self, project_id: Option<i64>, slug: String) -> Result<Option<Track>, StoreError> {
        self.call(move |conn| {
            let found = match project_id {
                Some(p) => conn
                    .query_row(
                        &format!(
                            "SELECT {TRACK_COLUMNS} FROM tracks WHERE slug = ?1 AND (project_id = ?2 OR project_id IS NULL) \
                             ORDER BY project_id IS NULL LIMIT 1"
                        ),
                        params![slug, p],
                        scan_track,
                    )
                    .optional()?,
                None => conn
                    .query_row(
                        &format!("SELECT {TRACK_COLUMNS} FROM tracks WHERE slug = ?1 AND project_id IS NULL"),
                        params![slug],
                        scan_track,
                    )
                    .optional()?,
            };
            Ok(found)
        })
        .await
    }

    /// The tracks visible from a project: its own, then the global ones,
    /// each group by slug.
    pub async fn list_tracks(&self, project_id: i64) -> Result<Vec<Track>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {TRACK_COLUMNS} FROM tracks WHERE project_id = ?1 OR project_id IS NULL \
                 ORDER BY project_id IS NULL, slug"
            ))?;
            let rows = stmt.query_map([project_id], scan_track)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The track with `id` and its ancestors, root first.
    pub async fn track_chain(&self, id: i64) -> Result<Vec<Track>, StoreError> {
        self.call(move |conn| chain(conn, id)).await
    }

    /// Replaces a track's own context, or with `append` adds `context`
    /// after a blank line (sets it when empty), in one statement so
    /// concurrent appends keep each other's text; bumps the updated time.
    pub async fn set_track_context(&self, id: i64, context: String, append: bool) -> Result<(), StoreError> {
        self.call(move |conn| {
            let now = time_text(Timestamp::now());
            let sql = if append {
                "UPDATE tracks SET context = CASE WHEN context = '' THEN ?1 ELSE context || char(10) || char(10) || ?1 END, \
                 updated_at = ?2 WHERE id = ?3"
            } else {
                "UPDATE tracks SET context = ?1, updated_at = ?2 WHERE id = ?3"
            };
            match conn.execute(sql, params![context, now, id])? {
                0 => Err(StoreError::NotFound),
                _ => Ok(()),
            }
        })
        .await
    }

    /// Replaces a track's description; bumps the updated time.
    pub async fn set_track_description(&self, id: i64, description: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            let now = time_text(Timestamp::now());
            match conn.execute(
                "UPDATE tracks SET description = ?1, updated_at = ?2 WHERE id = ?3",
                params![description, now, id],
            )? {
                0 => Err(StoreError::NotFound),
                _ => Ok(()),
            }
        })
        .await
    }

    /// Attaches a task to a track, or detaches it with `None`.
    pub async fn set_task_track(&self, task_id: i64, track_id: Option<i64>) -> Result<(), StoreError> {
        self.call(move |conn| {
            match conn.execute("UPDATE tasks SET track_id = ?1 WHERE id = ?2", params![track_id, task_id])? {
                0 => Err(StoreError::NotFound),
                _ => Ok(()),
            }
        })
        .await
    }
}
