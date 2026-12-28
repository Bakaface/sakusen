//! Records every file-system input a load reads, so a cached result can later
//! be checked against the files as they are now.
//!
//! Loading is synchronous on one blocking thread, so the recorder is per
//! thread. Outside [`record`] the wrappers behave exactly like the std calls
//! and record nothing. [`with_files`] makes them answer as if some files already
//! held other text, so a change can be loaded before it is written.

use std::cell::RefCell;
use std::ffi::OsString;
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
    static VIRTUAL: RefCell<Vec<Virtual>> = const { RefCell::new(Vec::new()) };
}

/// A file [`with_files`] stands in for.
struct Virtual {
    /// Resolved, so another spelling of the path finds it too.
    path: PathBuf,
    text: String,
}

/// `path` with the part of it that exists made canonical.
fn resolve(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => resolve(dir).join(name),
        _ => path.to_path_buf(),
    }
}

/// The first virtual file `f` makes something of.
fn virtual_file<T>(f: impl FnMut(&Virtual) -> Option<T>) -> Option<T> {
    VIRTUAL.with_borrow(|v| v.iter().find_map(f))
}

/// The names of the virtual files directly in `dir`.
fn virtual_entries(dir: &Path) -> Vec<OsString> {
    VIRTUAL.with_borrow(|v| {
        if v.is_empty() {
            return Vec::new();
        }
        let dir = resolve(dir);
        let mut names: Vec<OsString> =
            v.iter().filter(|v| v.path.parent() == Some(&dir)).filter_map(|v| v.path.file_name().map(Into::into)).collect();
        names.sort();
        names
    })
}

/// Clears the virtual files when dropped, even on panic.
struct VirtualGuard;

impl Drop for VirtualGuard {
    fn drop(&mut self) {
        VIRTUAL.with_borrow_mut(Vec::clear);
    }
}

/// [`with_files`] for one file.
pub(crate) fn with_file<T>(path: &Path, text: &str, f: impl FnOnce() -> T) -> T {
    with_files([(path, text)], f)
}

/// Runs `f` as if each path held its text, whether or not it exists. Nothing is
/// written. Do not nest calls.
pub(crate) fn with_files<'a, T>(files: impl IntoIterator<Item = (&'a Path, &'a str)>, f: impl FnOnce() -> T) -> T {
    let files = files.into_iter().map(|(path, text)| Virtual { path: resolve(path), text: text.to_owned() }).collect();
    VIRTUAL.with_borrow_mut(|v| *v = files);
    let _guard = VirtualGuard;
    f()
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
    Listing(Option<Vec<OsString>>),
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
fn list(path: &Path) -> io::Result<Option<Vec<OsString>>> {
    match read_dir_raw(path) {
        Ok(entries) => Ok(Some(sorted_names(&entries))),
        Err(e) if is_absent(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn is_absent(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.kind() == io::ErrorKind::NotADirectory
}

fn sorted_names(entries: &[std::fs::DirEntry]) -> Vec<OsString> {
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
    if let Some(text) = virtual_file(|v| (v.path == resolve(path)).then(|| v.text.clone())) {
        push(path, || Answer::Unknown);
        return Ok(text);
    }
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
    let answer = path.exists() || virtual_file(|v| v.path.starts_with(resolve(path)).then_some(())).is_some();
    push(path, || Answer::Exists(answer));
    answer
}

/// `Path::is_dir`, recorded.
pub(crate) fn is_dir(path: &Path) -> bool {
    let answer = path.is_dir();
    push(path, || Answer::IsDir(answer));
    answer
}

/// The sorted names in a directory, recorded. Opening errors are returned as
/// `read_dir` gives them; an error while listing has kind `Other`, so callers
/// never mistake it for a missing directory.
pub(crate) fn read_dir_names(path: &Path) -> io::Result<Vec<OsString>> {
    let extra = virtual_entries(path);
    let iter = match std::fs::read_dir(path) {
        Ok(iter) => iter,
        Err(e) if is_absent(&e) && !extra.is_empty() => return Ok(extra),
        Err(e) => {
            if is_absent(&e) {
                push(path, || Answer::Listing(None));
            }
            return Err(e);
        }
    };
    let entries = iter.collect::<io::Result<Vec<_>>>().map_err(io::Error::other)?;
    let mut names = sorted_names(&entries);
    push(path, || Answer::Listing(Some(names.clone())));
    for name in extra {
        if let Err(at) = names.binary_search(&name) {
            names.insert(at, name);
        }
    }
    Ok(names)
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

    #[test]
    fn a_virtual_file_is_loaded_and_cleared_on_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p/.sakusen/workflows");
        std::fs::create_dir_all(tmp.path().join("p")).unwrap();
        std::fs::write(tmp.path().join("p/.sakusen.yml"), "workflows: [old]\n").unwrap();
        let env = domain::instance::Env::from_vars(Some(tmp.path().join("home").into()), None, tmp.path().to_path_buf());
        let names = |cfg: crate::Config| cfg.workflows.into_iter().map(|w| w.name).collect::<Vec<_>>();
        let load = || crate::load(&env, &tmp.path().join("p")).map(names).map_err(|e| e.to_string());

        let file = dir.join("new.yml");
        assert!(with_file(&file, "steps: [{name: a, prompt: x}]\n", load).is_err(), "`old` is still missing");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.yml"), "steps: [\n").unwrap();
        let fixed = with_file(&dir.join("old.yml"), "steps: [{name: a, prompt: x}]\n", load);
        assert_eq!(fixed, Ok(vec!["old".to_owned()]));
        assert!(!file.exists() && load().is_err());

        // Several files stand in together, in directories that do not exist too.
        let (one, listing) = (tmp.path().join("q/.sakusen/workflows/one.yml"), tmp.path().join("q/.sakusen.yml"));
        let step = "steps: [{name: a, prompt: x}]\n";
        let q = || crate::load(&env, &tmp.path().join("q")).map(names).map_err(|e| e.to_string());
        assert_eq!(with_files([(one.as_path(), step), (listing.as_path(), "workflows: [one]\n")], q), Ok(vec!["one".to_owned()]));
        assert!(!exists(&listing));

        let caught = std::panic::catch_unwind(|| with_file(&file, "", || panic!("load failed")));
        assert!(caught.is_err());
        assert!(VIRTUAL.with_borrow(Vec::is_empty) && !exists(&file));
    }
}
