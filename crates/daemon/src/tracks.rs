//! Track create and reference resolution.

use crate::messages;
use domain::text::quote;
use domain::instance::Env;
use proto::{CreateTrackRequest, TrackDetail, TrackInfo};
use std::path::PathBuf;
use store::{NewTrack, Store, Track};

/// Resolves a slug-or-ID reference visible from `project_id`: a project
/// track shadows a global one of the same slug, and with no project only
/// global tracks resolve.
pub(crate) async fn resolve_ref(store: &Store, project_id: Option<i64>, reference: &str) -> Result<Track, String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err(messages::TRACK_REF_REQUIRED.to_owned());
    }
    if let Ok(id) = reference.parse::<i64>() {
        let track = store
            .get_track(id)
            .await
            .map_err(|_| messages::track_not_found(reference))?;
        if let Some(owner) = track.project_id
            && project_id != Some(owner)
        {
            return Err(format!("track #{id} belongs to a different project"));
        }
        return Ok(track);
    }
    match store.get_track_by_slug(project_id, reference.to_owned()).await {
        Ok(Some(track)) => Ok(track),
        _ => Err(messages::track_not_found(reference)),
    }
}

/// The wire form of a track, with the parent's slug when it can be read.
pub(crate) async fn track_info(store: &Store, t: &Track, include_context: bool) -> TrackInfo {
    let parent_slug = match t.parent_id {
        Some(p) => store.get_track(p).await.map(|p| p.slug).unwrap_or_default(),
        None => String::new(),
    };
    TrackInfo {
        id: t.id,
        project_id: t.project_id,
        global: t.project_id.is_none(),
        parent_id: t.parent_id,
        parent_slug,
        name: t.name.clone(),
        slug: t.slug.clone(),
        description: t.description.clone(),
        workflow: t.workflow.clone(),
        context: if include_context { t.context.clone() } else { String::new() },
        context_preview: String::new(),
        context_len: i64::try_from(t.context.len()).unwrap_or(i64::MAX),
        created_at: t.created_at,
        updated_at: t.updated_at,
    }
}

/// Creates a track.
pub(crate) async fn create(store: &Store, req: CreateTrackRequest) -> Result<TrackInfo, String> {
    let name = req.name.trim();
    if name.is_empty() {
        return Err(messages::TRACK_NAME_REQUIRED.to_owned());
    }
    let slug = domain::task::slugify(name);
    if slug.is_empty() {
        return Err(messages::TRACK_EMPTY_SLUG.to_owned());
    }
    let project_id = if req.global {
        None
    } else {
        if req.project_path.is_empty() {
            return Err(messages::TRACK_PROJECT_PATH_REQUIRED.to_owned());
        }
        let project = store
            .get_or_create_project(PathBuf::from(&req.project_path))
            .await
            .map_err(|e| messages::failed_to_resolve_project(&e.to_string()))?;
        Some(project.id)
    };
    let parent_id = if req.parent_track.is_empty() {
        None
    } else {
        Some(resolve_ref(store, project_id, &req.parent_track).await?.id)
    };
    let track = store
        .create_track(NewTrack {
            project_id,
            parent_id,
            name: name.to_owned(),
            slug,
            workflow: req.workflow,
            context: req.context,
            description: req.description,
        })
        .await
        .map_err(|e| format!("failed to create track: {e}"))?;
    Ok(track_info(store, &track, true).await)
}

/// The project id of `project_path`, registering a new project; `None`
/// for an empty path.
async fn project_id_of(store: &Store, project_path: &str) -> Result<Option<i64>, String> {
    if project_path.is_empty() {
        return Ok(None);
    }
    let project = store
        .get_or_create_project(PathBuf::from(project_path))
        .await
        .map_err(|e| messages::failed_to_resolve_project(&e.to_string()))?;
    Ok(Some(project.id))
}

/// Reads one track with its chain and rendered context.
pub(crate) async fn get(store: &Store, project_path: &str, reference: &str) -> Result<TrackDetail, String> {
    let project_id = project_id_of(store, project_path).await?;
    let track = resolve_ref(store, project_id, reference).await?;
    let chain = store
        .track_chain(track.id)
        .await
        .map_err(|e| format!("failed to load track chain: {e}"))?;
    let rendered_context =
        engine::format_track_chain(chain.iter().map(|t| (t.name.as_str(), t.context.as_str())));
    let mut infos = Vec::with_capacity(chain.len());
    for t in &chain {
        infos.push(track_info(store, t, true).await);
    }
    Ok(TrackDetail {
        track: track_info(store, &track, true).await,
        chain: infos,
        rendered_context,
    })
}

/// Bytes of own context a listed track previews.
const CONTEXT_PREVIEW_LEN: usize = 200;

/// Lists the tracks visible from a project, each with a preview of its
/// own context in place of the context.
pub(crate) async fn list(store: &Store, project_path: &str) -> Result<Vec<TrackInfo>, String> {
    let Some(project_id) = project_id_of(store, project_path).await? else {
        return Err(messages::PROJECT_PATH_REQUIRED.to_owned());
    };
    let tracks = store
        .list_tracks(project_id)
        .await
        .map_err(|e| format!("failed to list tracks: {e}"))?;
    let mut infos = Vec::with_capacity(tracks.len());
    for t in &tracks {
        let mut info = track_info(store, t, false).await;
        // Whole characters only, so the preview stays valid UTF-8.
        info.context_preview = t
            .context
            .char_indices()
            .take_while(|(i, c)| i + c.len_utf8() <= CONTEXT_PREVIEW_LEN)
            .map(|(_, c)| c)
            .collect();
        infos.push(info);
    }
    Ok(infos)
}

/// Whether a context write mode appends: trimmed, case-insensitive,
/// empty meaning replace.
fn append_mode(mode: &str) -> Result<bool, String> {
    match mode.trim().to_lowercase().as_str() {
        "" | "replace" => Ok(false),
        "append" => Ok(true),
        _ => Err(format!("invalid mode {}: must be \"replace\" or \"append\"", quote(mode))),
    }
}

/// Replaces the description of any track visible from the project. Returns the reply message.
pub(crate) async fn set_description(
    store: &Store,
    project_path: &str,
    reference: &str,
    description: String,
) -> Result<String, String> {
    let project_id = project_id_of(store, project_path).await?;
    let track = resolve_ref(store, project_id, reference).await?;
    store
        .set_track_description(track.id, description)
        .await
        .map_err(|e| format!("failed to update track description: {e}"))?;
    Ok(format!("track {} description updated", quote(&track.slug)))
}

/// The track a task may write: its own, and only while the task is
/// actively in a step.
async fn own_track(store: &Store, env: &Env, task_id: i64) -> Result<i64, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task #{task_id}: {e}"))?;
    let Some(track_id) = task.track_id else {
        return Err(format!("task #{task_id} has no track"));
    };
    if !task.status.is_active() {
        return Err(format!("task #{task_id} has no active step (status {})", task.status));
    }
    let (_, workflow) = crate::steps::config_and_workflow(store, env, &task).await;
    crate::steps::active_step(&task, workflow.as_ref())?;
    Ok(track_id)
}

/// Writes the context of a task's own track.
pub(crate) async fn update_task_context(
    store: &Store,
    env: &Env,
    task_id: i64,
    context: String,
    mode: &str,
) -> Result<String, String> {
    if task_id <= 0 {
        return Err(messages::TASK_ID_REQUIRED.to_owned());
    }
    let append = append_mode(mode)?;
    let track_id = own_track(store, env, task_id).await?;
    store
        .set_track_context(track_id, context, append)
        .await
        .map_err(|e| format!("failed to update track context: {e}"))?;
    let mode = if append { "append" } else { "replace" };
    Ok(format!("track context updated ({mode})"))
}

/// Replaces the description of a task's own track.
pub(crate) async fn update_task_description(
    store: &Store,
    env: &Env,
    task_id: i64,
    description: String,
) -> Result<String, String> {
    if task_id <= 0 {
        return Err(messages::TASK_ID_REQUIRED.to_owned());
    }
    let track_id = own_track(store, env, task_id).await?;
    store
        .set_track_description(track_id, description)
        .await
        .map_err(|e| format!("failed to update track description: {e}"))?;
    Ok("track description updated".to_owned())
}

/// Writes a track's own context. The mode is trimmed and
/// case-insensitive, empty meaning replace. Returns the reply message.
pub(crate) async fn set_context(
    store: &Store,
    project_path: &str,
    reference: &str,
    context: String,
    mode: &str,
) -> Result<String, String> {
    let append = append_mode(mode)?;
    let project_id = project_id_of(store, project_path).await?;
    let track = resolve_ref(store, project_id, reference).await?;
    store
        .set_track_context(track.id, context, append)
        .await
        .map_err(|e| format!("failed to update track context: {e}"))?;
    let mode = if append { "append" } else { "replace" };
    Ok(format!("track {} context updated ({mode})", quote(&track.slug)))
}

/// A track's workflow that does not resolve in the task's project.
pub(crate) fn unknown_track_workflow(slug: &str, workflow: &str) -> String {
    format!("track {} references unknown workflow {}", quote(slug), quote(workflow))
}
