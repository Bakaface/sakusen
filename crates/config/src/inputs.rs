//! Records every file-system input a load reads, so a cached result can later
//! be checked against the files as they are now.
//!
//! Loading is synchronous on one blocking thread, so the recorder is per
//! thread. Outside [`record`] the wrappers behave exactly like the std calls
//! and record nothing.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A file modified this close to when it was read may change again without
/// its length or mtime changing (git's racy-clean rule), so its content is
/// re-hashed on every check.
const RACY_WINDOW: Duration = Duration::from_secs(2);

thread_local! {
    static RECORDER: RefCell<Option<Vec<Probe>>> = const { RefCell::new(None) };
}

/// What a read file looked like.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    len: u64,
    modified: Option<SystemTime>,
    hash: u64,
    recorded_at: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    /// A file read: its fingerprint, or `None` when it did not exist.
    Text(Option<Fingerprint>),
    Exists(bool),
    IsDir(bool),
    /// A directory listing: sorted names, or `None` when it was missing or
    /// not a directory.
    Listing(Option<Vec<std::ffi::OsString>>),
    /// A file read but not statted: never fresh.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Probe {
    path: PathBuf,
    answer: Answer,
}

/// The inputs one load read, in order.
#[derive(Debug, Clone, Default)]
pub(crate) struct Inputs {
    probes: Vec<Probe>,
}

impl Inputs {
    /// Whether every input still gives the answer it gave. Blocking I/O.
    pub(crate) fn is_fresh(&self) -> bool {
        self.probes.iter().all(Probe::is_fresh)
    }
}

impl Probe {
    fn is_fresh(&self) -> bool {
        let path = &self.path;
        match &self.answer {
            Answer::Exists(was) => path.exists() == *was,
            Answer::IsDir(was) => path.is_dir() == *was,
            Answer::Listing(was) => match list(path) {
                Ok(now) => now == *was,
                Err(_) => false,
            },
            Answer::Text(None) => matches!(std::fs::metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound),
            Answer::Text(Some(fp)) => text_is_fresh(path, fp),
            Answer::Unknown => false,
        }
    }
}

fn text_is_fresh(path: &Path, fp: &Fingerprint) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() != fp.len || meta.modified().ok() != fp.modified {
        return false;
    }
    let racy = fp
        .modified
        .is_none_or(|m| fp.recorded_at.duration_since(m).map_or(true, |d| d < RACY_WINDOW));
    if !racy {
        return true;
    }
    std::fs::read_to_string(path).is_ok_and(|text| hash(&text) == fp.hash)
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Sorted entry names; `None` when missing or not a directory.
fn list(path: &Path) -> io::Result<Option<Vec<std::ffi::OsString>>> {
    match read_dir_raw(path) {
        Ok(entries) => Ok(Some(sorted_names(&entries))),
        Err(e) if is_absent(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn is_absent(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.kind() == io::ErrorKind::NotADirectory
}

fn sorted_names(entries: &[std::fs::DirEntry]) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = entries.iter().map(std::fs::DirEntry::file_name).collect();
    names.sort();
    names
}

fn read_dir_raw(path: &Path) -> io::Result<Vec<std::fs::DirEntry>> {
    std::fs::read_dir(path)?.collect()
}

fn push(path: &Path, answer: impl FnOnce() -> Answer) {
    RECORDER.with_borrow_mut(|rec| {
        if let Some(probes) = rec {
            probes.push(Probe {
                path: path.to_path_buf(),
                answer: answer(),
            });
        }
    });
}

fn recording() -> bool {
    RECORDER.with_borrow(Option::is_some)
}

/// `std::fs::read_to_string`, recorded.
pub(crate) fn read_to_string(path: &Path) -> io::Result<String> {
    if !recording() {
        return std::fs::read_to_string(path);
    }
    // Stat before reading, so an edit landing between the two leaves a stale
    // fingerprint rather than a fresh-looking one.
    let meta = std::fs::metadata(path);
    let result = std::fs::read_to_string(path);
    match (&result, meta) {
        (Ok(text), Ok(meta)) => push(path, || {
            Answer::Text(Some(Fingerprint {
                len: meta.len(),
                modified: meta.modified().ok(),
                hash: hash(text),
                recorded_at: SystemTime::now(),
            }))
        }),
        (Ok(_), Err(_)) => push(path, || Answer::Unknown),
        (Err(e), _) if e.kind() == io::ErrorKind::NotFound => push(path, || Answer::Text(None)),
        // A failed read fails the load, which is never cached.
        (Err(_), _) => {}
    }
    result
}

/// `Path::exists`, recorded.
pub(crate) fn exists(path: &Path) -> bool {
    let answer = path.exists();
    push(path, || Answer::Exists(answer));
    answer
}

/// `Path::is_dir`, recorded.
pub(crate) fn is_dir(path: &Path) -> bool {
    let answer = path.is_dir();
    push(path, || Answer::IsDir(answer));
    answer
}

/// `std::fs::read_dir` with the entries collected, recorded. Opening errors
/// are returned as `read_dir` gives them; an error while listing has kind
/// `Other`, so callers never mistake it for a missing directory.
pub(crate) fn read_dir_entries(path: &Path) -> io::Result<Vec<std::fs::DirEntry>> {
    let iter = match std::fs::read_dir(path) {
        Ok(iter) => iter,
        Err(e) => {
            if is_absent(&e) {
                push(path, || Answer::Listing(None));
            }
            return Err(e);
        }
    };
    let entries = iter.collect::<io::Result<Vec<_>>>().map_err(io::Error::other)?;
    push(path, || Answer::Listing(Some(sorted_names(&entries))));
    Ok(entries)
}

/// Clears the recorder when dropped, even on panic.
struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        RECORDER.with_borrow_mut(|rec| *rec = None);
    }
}

/// Runs `f` and returns what it read.
pub(crate) fn record<T>(f: impl FnOnce() -> T) -> (T, Inputs) {
    RECORDER.with_borrow_mut(|rec| *rec = Some(Vec::new()));
    let guard = Guard;
    let out = f();
    let probes = RECORDER.with_borrow_mut(Option::take).unwrap_or_default();
    drop(guard);
    (out, Inputs { probes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_clears_the_recorder_on_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().to_path_buf();
        let caught = std::panic::catch_unwind(|| {
            record(|| {
                exists(&path);
                panic!("load failed");
            })
        });
        assert!(caught.is_err());
        assert!(RECORDER.with_borrow(Option::is_none));
        exists(&path);
        let ((), inputs) = record(|| ());
        assert!(inputs.probes.is_empty());
    }
}
