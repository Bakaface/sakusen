//! Track workflows: files under `<project>/.sakusen/tracks/<slug>/workflows/`
//! and `~/.sakusen/tracks/<slug>/workflows/`, registered as hidden
//! `<slug>:<name>` workflows after the project tier resolves.

use crate::Config;
use crate::messages;
use crate::pool;
use crate::workflow::Workflow;
use domain::instance::{self, Env};
use std::collections::BTreeSet;
use std::io;
use std::path::Path;

/// Appends the project tier's track workflows, then the global tier's. A
/// project track workflow shadows a global one of the same name; one that
/// collides with an already resolved workflow is an error. Each passes the
/// same checks as every other workflow.
pub(crate) fn append(env: &Env, cfg: &mut Config) -> Result<(), String> {
    let mut seen: BTreeSet<String> = cfg.workflows.iter().map(|w| w.name.clone()).collect();
    let mut tiers = Vec::new();
    if let Some(dir) = &cfg.project_dir {
        tiers.push((dir.join(instance::PROJECT_DIR).join("tracks"), true));
    }
    if let Some(dir) = instance::global_tracks_dir(env) {
        tiers.push((dir, false));
    }
    for (dir, project_tier) in tiers {
        for mut wf in load(&dir)? {
            if seen.contains(&wf.name) {
                if project_tier {
                    return Err(messages::track_workflow_collision(&wf.name));
                }
                continue;
            }
            wf.from_global = !project_tier;
            crate::check::check_workflow(&wf)?;
            seen.insert(wf.name.clone());
            cfg.workflows.push(wf);
        }
    }
    Ok(())
}

/// The workflows of every track under `tracks_dir`, by slug then file name.
/// A missing directory is empty and non-directory entries are skipped.
fn load(tracks_dir: &Path) -> Result<Vec<Workflow>, String> {
    let entries = match std::fs::read_dir(tracks_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.kind() == io::ErrorKind::NotADirectory => {
            return Ok(Vec::new());
        }
        Err(e) => return Err(format!("read {}: {e}", tracks_dir.display())),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", tracks_dir.display()))?;
        if entry.path().is_dir() {
            dirs.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    dirs.sort();
    let mut out = Vec::new();
    for slug in dirs {
        if !pool::is_kebab(&slug) {
            return Err(messages::invalid_track_dir(&slug));
        }
        for (base, file) in pool::load_dir(&tracks_dir.join(&slug).join("workflows"))? {
            let mut wf = Workflow::compile(format!("{slug}:{base}"), &file.body);
            wf.source = file.path;
            wf.hidden = true;
            out.push(wf);
        }
    }
    Ok(out)
}
