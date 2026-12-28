//! Writing an edited file: atomically, through symlinks, with its permissions,
//! and undoing it. Blocking file I/O.

use super::SaveError;
use crate::messages;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A file as it is now; `None` when it does not exist.
pub(super) fn read(path: &Path) -> Result<Option<String>, SaveError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        // A dangling symlink is there, but holds nothing to read.
        Err(e) if e.kind() == io::ErrorKind::NotFound && path.symlink_metadata().is_err() => Ok(None),
        Err(e) => Err(SaveError::Io(messages::edit_read_failed(path, &e.to_string()))),
    }
}

/// A write that can be taken back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undo {
    pub(super) file: PathBuf,
    pub(super) workflow_file: bool,
    /// `None` when the edit created the file.
    pub(super) before: Option<String>,
    pub(super) after: String,
}

impl Undo {
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Restores the file as it was before the edit, or deletes one the edit
    /// created; [`SaveError::Changed`] when it no longer holds the edit.
    pub fn revert(&self) -> Result<(), SaveError> {
        if read(&self.file)?.as_ref() != Some(&self.after) {
            return Err(SaveError::Changed);
        }
        match &self.before {
            Some(text) => write(&self.file, text, self.workflow_file),
            None => std::fs::remove_file(&self.file).map_err(|e| io_error(&self.file, &e)),
        }
    }
}

fn io_error(path: &Path, e: &io::Error) -> SaveError {
    SaveError::Io(messages::edit_write_failed(path, &e.to_string()))
}

/// Replaces an existing file's text.
pub(super) fn write(path: &Path, text: &str, workflow_file: bool) -> Result<(), SaveError> {
    let fail = |e: &io::Error| io_error(path, e);
    let real = path.canonicalize().map_err(|e| fail(&e))?;
    let permissions = std::fs::metadata(&real).map_err(|e| fail(&e))?.permissions();
    if permissions.readonly() {
        return Err(SaveError::Io(messages::edit_read_only(path)));
    }
    replace(&real, text, workflow_file, Some(permissions)).map_err(|e| fail(&e))
}

/// Creates a file and its missing directories.
pub(super) fn create(path: &Path, text: &str, workflow_file: bool) -> Result<(), SaveError> {
    let fail = |e: &io::Error| io_error(path, e);
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(fail(&io::ErrorKind::InvalidInput.into()));
    };
    std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
    let real = dir.canonicalize().map_err(|e| fail(&e))?.join(name);
    if real.symlink_metadata().is_ok() {
        return Err(SaveError::Changed);
    }
    replace(&real, text, workflow_file, None).map_err(|e| fail(&e))
}

/// Writes a temporary file and renames it to `real`. Loading fails on a stray
/// file in a workflows directory, so a workflow's goes one directory up.
fn replace(real: &Path, text: &str, workflow_file: bool, permissions: Option<std::fs::Permissions>) -> io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let own = real.parent().unwrap_or(Path::new("/"));
    let dir = if workflow_file { own.parent().unwrap_or(own) } else { own };
    let temp = dir.join(format!(
        ".{}.{}-{}.tmp",
        real.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
    let written = (|| {
        // Before the text, which a private file must not show meanwhile.
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, real)
    })();
    if written.is_err() {
        // The write's own error is the one to report.
        let _removed = std::fs::remove_file(&temp);
    }
    written
}
