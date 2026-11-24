//! Workflow pools: the files under a tier's `.sakusen/workflows/` and the
//! workflows the global tier resolved. Blocking file I/O, like the rest of
//! loading.

use crate::file::WorkflowBody;
use crate::messages;
use crate::workflow::Workflow;
use crate::yaml::decode_first;
use domain::instance;
use serde::de::IgnoredAny;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Workflows keyed by name. A `BTreeMap` keeps the alphabetical order hidden
/// files are appended in.
pub(crate) type Pool = BTreeMap<String, Workflow>;

/// A tier's workflow files by name, decoded but not compiled: an overlay
/// compiles only against its global base.
pub(crate) type Files = BTreeMap<String, FileWorkflow>;

/// One workflow file.
#[derive(Debug, Clone)]
pub(crate) struct FileWorkflow {
    pub(crate) path: String,
    pub(crate) body: WorkflowBody,
}

/// Reads the workflow files beside the project-shaped file in `base_dir`.
/// A missing directory, or a path that is not one, is an empty pool.
pub(crate) fn load_files(base_dir: &Path) -> Result<Files, String> {
    load_dir(&base_dir.join(instance::PROJECT_DIR).join("workflows"))
}

/// Reads the workflow files directly under `root`, under the rules of
/// `.sakusen/workflows/`: flat, `.yml` or `.yaml`, kebab-case base names, no
/// `name:` key. Also used for track workflow directories.
pub(crate) fn load_dir(root: &Path) -> Result<Files, String> {
    let mut pool = Files::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.kind() == io::ErrorKind::NotADirectory => {
            return Ok(pool);
        }
        Err(e) => return Err(format!("read {}: {e}", root.display())),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("read {}: {e}", root.display()))?;
        files.push(entry);
    }
    files.sort_by_key(std::fs::DirEntry::file_name);
    for entry in files {
        let fname = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir() {
            return Err(messages::workflow_subdirectory(&fname));
        }
        let Some((base, _)) = fname.rsplit_once('.').filter(|(_, e)| *e == "yml" || *e == "yaml") else {
            return Err(messages::workflow_file_extension(&fname));
        };
        if !is_kebab(base) {
            return Err(messages::workflow_file_name(&fname));
        }
        let path = root.join(&fname);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        if sets_name(&text) {
            return Err(messages::workflow_file_sets_name(&path));
        }
        let body: WorkflowBody = decode_first(&text)
            .map_err(|e| format!("parse {}: {e}", path.display()))?
            .unwrap_or_default();
        if pool.contains_key(base) {
            return Err(messages::duplicate_workflow_file(base));
        }
        pool.insert(
            base.to_owned(),
            FileWorkflow {
                path: path.to_string_lossy().into_owned(),
                body,
            },
        );
    }
    Ok(pool)
}

/// `^[a-z0-9][a-z0-9-]*$`.
pub(crate) fn is_kebab(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Whether the document's top-level mapping has a `name` key. A document
/// that is not a mapping, or fails to parse, is left to the main decode.
fn sets_name(text: &str) -> bool {
    matches!(
        decode_first::<BTreeMap<String, IgnoredAny>>(text),
        Ok(Some(map)) if map.contains_key("name")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kebab_names() {
        assert!(is_kebab("from-file"));
        assert!(is_kebab("1a"));
        assert!(!is_kebab("-a"));
        assert!(!is_kebab("Upper"));
        assert!(!is_kebab(""));
    }

    #[test]
    fn name_key_is_detected() {
        assert!(sets_name("name: x\nsteps: []\n"));
        assert!(!sets_name("steps: []\n"));
        assert!(!sets_name("- a\n"));
    }
}
