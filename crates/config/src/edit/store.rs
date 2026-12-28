//! Writing edited files: each atomically, through symlinks, with its
//! permissions; several together or not at all; and undoing them. Blocking file
//! I/O.

use super::SaveError;
use crate::messages;
use crate::origin::Tier;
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

/// One file's text before and after a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileChange {
    pub(super) file: PathBuf,
    pub(super) tier: Tier,
    pub(super) workflow_file: bool,
    /// `None` when the change creates the file.
    pub(super) before: Option<String>,
    pub(super) after: String,
}

impl FileChange {
    /// Whether the file is what it was when the change was planned.
    fn check_fresh(&self) -> Result<(), SaveError> {
        if read(&self.file)? == self.before { Ok(()) } else { Err(SaveError::Changed) }
    }

    fn apply(&self) -> Result<(), SaveError> {
        match &self.before {
            Some(_) => write(&self.file, &self.after, self.workflow_file),
            None => create(&self.file, &self.after, self.workflow_file),
        }
    }

    fn revert(&self) -> Result<(), SaveError> {
        match &self.before {
            Some(text) => write(&self.file, text, self.workflow_file),
            None => std::fs::remove_file(&self.file).map_err(|e| io_error(&self.file, &e)),
        }
    }
}

/// The files as if they were written, for [`crate::inputs::with_files`].
pub(super) fn texts(files: &[FileChange]) -> impl Iterator<Item = (&Path, &str)> {
    files.iter().map(|c| (c.file.as_path(), c.after.as_str()))
}

pub(super) fn check_fresh(files: &[FileChange]) -> Result<(), SaveError> {
    files.iter().try_for_each(FileChange::check_fresh)
}

/// Runs `apply` on each file in order; when one fails, runs `back` on those
/// before it, the last first.
fn all_or_none<'a>(
    files: impl Iterator<Item = &'a FileChange>,
    apply: fn(&FileChange) -> Result<(), SaveError>,
    back: fn(&FileChange) -> Result<(), SaveError>,
) -> Result<(), SaveError> {
    let mut done: Vec<&FileChange> = Vec::new();
    for change in files {
        if let Err(e) = apply(change) {
            for change in done.into_iter().rev() {
                if let Err(stuck) = back(change) {
                    return Err(SaveError::Io(messages::edit_half_done(&e.to_string(), &stuck.to_string())));
                }
            }
            return Err(e);
        }
        done.push(change);
    }
    Ok(())
}

/// Writes every file, in order, or none.
pub(super) fn commit(files: Vec<FileChange>) -> Result<Undo, SaveError> {
    check_fresh(&files)?;
    all_or_none(files.iter(), FileChange::apply, FileChange::revert)?;
    Ok(Undo { files })
}

/// A write, of one file or several, that can be taken back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undo {
    files: Vec<FileChange>,
}

impl Undo {
    /// The files the edit wrote.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|c| c.file.as_path())
    }

    /// Restores every file as it was before the edit, or deletes one the edit
    /// created; [`SaveError::Changed`] when one no longer holds the edit.
    pub fn revert(&self) -> Result<(), SaveError> {
        for change in &self.files {
            if read(&change.file)?.as_ref() != Some(&change.after) {
                return Err(SaveError::Changed);
            }
        }
        all_or_none(self.files.iter().rev(), FileChange::revert, FileChange::apply)
    }
}

fn io_error(path: &Path, e: &io::Error) -> SaveError {
    SaveError::Io(messages::edit_write_failed(path, &e.to_string()))
}

/// Replaces an existing file's text.
fn write(path: &Path, text: &str, workflow_file: bool) -> Result<(), SaveError> {
    let fail = |e: &io::Error| io_error(path, e);
    let real = path.canonicalize().map_err(|e| fail(&e))?;
    let permissions = std::fs::metadata(&real).map_err(|e| fail(&e))?.permissions();
    if permissions.readonly() {
        return Err(SaveError::Io(messages::edit_read_only(path)));
    }
    replace(&real, text, workflow_file, Some(permissions)).map_err(|e| fail(&e))
}

/// Creates a file and its missing directories.
fn create(path: &Path, text: &str, workflow_file: bool) -> Result<(), SaveError> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rollback_that_fails_reports_both_errors() {
        let file = |name: &str| FileChange {
            file: name.into(),
            tier: Tier::Project,
            workflow_file: false,
            before: None,
            after: String::new(),
        };
        let files = [file("one"), file("two")];
        let apply = |c: &FileChange| if c.file.ends_with("two") { Err(SaveError::Io("no two".into())) } else { Ok(()) };
        let got = all_or_none(files.iter(), apply, |_| Err(SaveError::Io("one stays".into())));
        assert_eq!(got, Err(SaveError::Io(messages::edit_half_done("no two", "one stays"))));
    }
}
