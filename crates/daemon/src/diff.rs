//! A task's changes against its target and its commit list, for the TUI's
//! diff view. Every git call is a read-only query: nothing here writes the
//! index, a ref or the working tree.

use crate::diff_parse::{self, FileCaps};
use crate::handlers::Handlers;
use crate::{messages, tasks};
use proto::task::{CommitEntry, DiffFile, DiffState, FileStatus, TaskCommits, TaskDiff, TaskInfo};
use domain::instance::Env;
use engine::config_cache::ConfigCache;
use std::path::{Path, PathBuf};
use std::time::Duration;
use store::Store;

/// How much one diff may show. Past a cap a file keeps its counts and drops
/// its lines; untracked files past `untracked_files` or `untracked_time`,
/// and files past `files`, are only counted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Caps {
    pub(crate) file: FileCaps,
    pub(crate) total_lines: usize,
    pub(crate) total_bytes: usize,
    pub(crate) untracked_files: usize,
    /// How long reading untracked files, one git call each, may take.
    pub(crate) untracked_time: Duration,
    /// Files in one reply, which keeps it under the frame limit.
    pub(crate) files: usize,
}

impl Default for Caps {
    fn default() -> Self {
        Caps {
            file: FileCaps::default(),
            total_lines: 20_000,
            total_bytes: 4 * 1024 * 1024,
            untracked_files: 1000,
            untracked_time: Duration::from_secs(5),
            files: 5000,
        }
    }
}

/// Flags that keep the patch text in the one shape the parser reads,
/// whatever the repository's config says.
const PATCH_FLAGS: &[&str] = &["--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/"];

/// What a task's diff compares.
#[derive(Debug)]
struct Subject {
    repo: PathBuf,
    /// The task's own worktree, where its uncommitted work may be. A task
    /// without one has no working tree to diff: the main checkout's edits are
    /// never the task's.
    worktree: Option<PathBuf>,
    branch: String,
    target: String,
    /// The task's recorded commits, oldest first.
    recorded: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    /// The branch exists; `base` is its merge base with the target.
    Branch { base: String, tip: String },
    /// The branch is gone but its recorded commits are still present.
    Recorded(Vec<String>),
    Gone,
}

pub(crate) async fn commits(h: &Handlers, task_id: i64) -> Result<TaskCommits, String> {
    let s = load(&h.store, &h.env, &h.config_cache, task_id).await?;
    task_commits(&s).await
}

pub(crate) async fn diff(h: &Handlers, task_id: i64, commit: Option<&str>) -> Result<TaskDiff, String> {
    if let Some(c) = commit {
        check_sha(c)?;
    }
    let s = load(&h.store, &h.env, &h.config_cache, task_id).await?;
    task_diff(&s, commit, &Caps::default()).await
}

async fn load(store: &Store, env: &Env, cache: &ConfigCache, task_id: i64) -> Result<Subject, String> {
    let mut info = tasks::get(store, task_id).await?;
    tasks::fill_config_fields(env, cache, std::slice::from_mut(&mut info)).await;
    subject(&info)
}

fn subject(info: &TaskInfo) -> Result<Subject, String> {
    let (branch, target) = crate::branch_graph::refs(info).ok_or_else(|| messages::NOTHING_TO_COMPARE.to_owned())?;
    let worktree = (!info.worktree_path.is_empty()).then(|| PathBuf::from(&info.worktree_path));
    Ok(Subject {
        repo: PathBuf::from(&info.project_path),
        worktree,
        branch: branch.to_owned(),
        target: target.to_owned(),
        recorded: info.commits.clone(),
    })
}

fn is_sha(c: &str) -> bool {
    matches!(c.len(), 40 | 64) && c.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Only a full lowercase SHA reaches git, so a request cannot pass a
/// revision expression or an option.
fn check_sha(c: &str) -> Result<(), String> {
    if is_sha(c) { Ok(()) } else { Err(messages::invalid_commit(c)) }
}

async fn query(dir: &Path, args: &[&str]) -> Result<exec::process::Output, String> {
    exec::git::diff_query(dir, args).await.map_err(|e| messages::diff_failed(&e))
}

/// stdout of a query that must succeed.
async fn query_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = query(dir, args).await?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(messages::diff_failed(String::from_utf8_lossy(&out.stderr).trim()))
    }
}

async fn source(s: &Subject) -> Result<Source, String> {
    let tip = format!("refs/heads/{}^{{commit}}", s.branch);
    let out = query(&s.repo, &["rev-parse", "--verify", "-q", "--end-of-options", &tip]).await?;
    if out.status.success() {
        let tip = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let base = query_ok(&s.repo, &["merge-base", "--end-of-options", &s.target, &tip]).await?;
        return Ok(Source::Branch { base: base.trim().to_owned(), tip });
    }
    if s.recorded.is_empty() {
        return Ok(Source::Gone);
    }
    for c in &s.recorded {
        if !is_sha(c) {
            return Ok(Source::Gone);
        }
        let present = query(&s.repo, &["cat-file", "-e", "--end-of-options", &format!("{c}^{{commit}}")]).await?;
        if !present.status.success() {
            return Ok(Source::Gone);
        }
    }
    Ok(Source::Recorded(s.recorded.clone()))
}

async fn task_commits(s: &Subject) -> Result<TaskCommits, String> {
    match source(s).await? {
        Source::Gone => Ok(TaskCommits { state: DiffState::Gone, commits: Vec::new() }),
        src => Ok(TaskCommits { state: DiffState::Diff, commits: commit_list(&s.repo, &src).await? }),
    }
}

/// The commits of `src`, newest first.
async fn commit_list(repo: &Path, src: &Source) -> Result<Vec<CommitEntry>, String> {
    let mut args = vec![
        "log",
        "--no-color",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%H%x1f%s",
    ];
    let range;
    match src {
        Source::Branch { base, tip } => {
            range = format!("{base}..{tip}");
            args.extend(["--end-of-options", range.as_str()]);
        }
        Source::Recorded(commits) => {
            args.extend(["--no-walk=unsorted", "--end-of-options"]);
            args.extend(commits.iter().rev().map(String::as_str));
        }
        Source::Gone => return Ok(Vec::new()),
    }
    args.push("--");
    let out = query_ok(repo, &args).await?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let (sha, subject) = l.split_once('\x1f')?;
            Some(CommitEntry { sha: sha.to_owned(), short: sha.chars().take(7).collect(), subject: subject.to_owned() })
        })
        .collect())
}

async fn task_diff(s: &Subject, commit: Option<&str>, caps: &Caps) -> Result<TaskDiff, String> {
    if let Some(c) = commit {
        check_sha(c)?;
    }
    let src = source(s).await?;
    if src == Source::Gone {
        return Ok(TaskDiff { state: DiffState::Gone, ..TaskDiff::default() });
    }
    let mut budget = Budget::new(caps);
    let mut diff = TaskDiff::default();
    if let Some(c) = commit {
        if !commit_list(&s.repo, &src).await?.iter().any(|e| e.sha == c) {
            return Err(messages::invalid_commit(c));
        }
        let from = parent_or_empty(&s.repo, c).await?;
        diff.files = patch(&s.repo, &[&from, c], caps).await?;
        budget.admit_all(&mut diff.files);
        cap_files(&mut diff, caps);
        return Ok(diff);
    }
    match src {
        Source::Recorded(commits) => {
            let (Some(first), Some(last)) = (commits.first(), commits.last()) else {
                return Ok(TaskDiff { state: DiffState::Gone, ..TaskDiff::default() });
            };
            let from = parent_or_empty(&s.repo, first).await?;
            diff.files = patch(&s.repo, &[&from, last], caps).await?;
            budget.admit_all(&mut diff.files);
        }
        Source::Branch { base, tip } => match eligible_worktree(s).await {
            Some(top) => {
                diff.files = patch(&top, &[&base], caps).await?;
                budget.admit_all(&mut diff.files);
                let (files, omitted) = untracked(&top, caps, &mut budget).await?;
                diff.files.extend(files);
                diff.untracked_omitted = u32::try_from(omitted).unwrap_or(u32::MAX);
                diff.uncommitted = true;
            }
            None => {
                diff.files = patch(&s.repo, &[&base, &tip], caps).await?;
                budget.admit_all(&mut diff.files);
            }
        },
        Source::Gone => {}
    }
    cap_files(&mut diff, caps);
    Ok(diff)
}

/// Drops the files past the file-count cap and says how many.
fn cap_files(diff: &mut TaskDiff, caps: &Caps) {
    let omitted = diff.files.len().saturating_sub(caps.files);
    diff.files.truncate(caps.files);
    diff.files_omitted = u32::try_from(omitted).unwrap_or(u32::MAX);
}

async fn eligible_worktree(s: &Subject) -> Option<PathBuf> {
    worktree_top(s.worktree.as_deref()?, &s.branch).await
}

/// The worktree's top level when it has the task's branch checked out, so
/// its uncommitted work belongs to the task.
async fn worktree_top(path: &Path, branch: &str) -> Option<PathBuf> {
    if path.as_os_str().is_empty() || !tokio::fs::metadata(path).await.is_ok_and(|m| m.is_dir()) {
        return None;
    }
    let inside = query_ok(path, &["rev-parse", "--is-inside-work-tree"]).await.ok()?;
    let head = query_ok(path, &["symbolic-ref", "--short", "-q", "HEAD"]).await.ok()?;
    if inside.trim() != "true" || head.trim() != branch {
        return None;
    }
    let top = query_ok(path, &["rev-parse", "--show-toplevel"]).await.ok()?;
    Some(PathBuf::from(top.trim_end_matches('\n')))
}

/// `c`'s first parent, or the empty tree for a root commit.
async fn parent_or_empty(repo: &Path, c: &str) -> Result<String, String> {
    let out = query(repo, &["rev-parse", "--verify", "-q", "--end-of-options", &format!("{c}^1^{{commit}}")]).await?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
    }
    // Hashing empty stdin writes nothing and fits the repository's hash.
    Ok(query_ok(repo, &["hash-object", "-t", "tree", "--stdin"]).await?.trim().to_owned())
}

/// The patch from `revs` (one rev: against the working tree), parsed.
/// At most `caps.total_bytes + caps.file.bytes` of it is read; a file not
/// read in full keeps only its counts.
async fn patch(dir: &Path, revs: &[&str], caps: &Caps) -> Result<Vec<DiffFile>, String> {
    let mut args = vec!["diff", "-M", "--no-relative"];
    args.extend_from_slice(PATCH_FLAGS);
    args.push("--end-of-options");
    args.extend_from_slice(revs);
    args.push("--");
    let limit = caps.total_bytes.saturating_add(caps.file.bytes);
    let (out, truncated) = exec::git::diff_query_bounded(dir, &args, limit).await.map_err(|e| messages::diff_failed(&e))?;
    if !truncated && !out.status.success() {
        return Err(messages::diff_failed(String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = if truncated { whole_files(&out.stdout) } else { &out.stdout[..] };
    let mut files = diff_parse::parse(&String::from_utf8_lossy(text), caps.file).map_err(|e| messages::diff_failed(&e.to_string()))?;
    if truncated {
        let rest: Vec<DiffFile> = counts(dir, revs)
            .await?
            .into_iter()
            .filter(|f| !files.iter().any(|shown| shown.path == f.path))
            .map(|f| DiffFile { too_large: !f.binary, ..f })
            .collect();
        files.extend(rest);
    }
    Ok(files)
}

/// The files of a cut patch that were read in full: everything before the
/// last file header, since the file it starts may be partial.
fn whole_files(text: &[u8]) -> &[u8] {
    const HEADER: &[u8] = b"\ndiff --git ";
    let end = text.windows(HEADER.len()).rposition(|w| w == HEADER).map_or(0, |i| i + 1);
    text.get(..end).unwrap_or_default()
}

/// Every file of the diff from `revs` with its counts and no lines.
async fn counts(dir: &Path, revs: &[&str]) -> Result<Vec<DiffFile>, String> {
    let mut args = vec!["diff", "-M", "--no-relative", "--raw", "--numstat", "-z"];
    args.extend_from_slice(PATCH_FLAGS);
    args.push("--end-of-options");
    args.extend_from_slice(revs);
    args.push("--");
    Ok(diff_parse::counts(&query_ok(dir, &args).await?))
}

/// Untracked, not ignored files as added files, and how many were left out
/// past the untracked-file cap or its time budget. A file that is not a
/// regular file or a symlink (a FIFO would block the read), or that is gone
/// or unreadable by the time it is read, is skipped.
async fn untracked(top: &Path, caps: &Caps, budget: &mut Budget) -> Result<(Vec<DiffFile>, usize), String> {
    let out = query_ok(top, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;
    let paths: Vec<&str> = out.split('\0').filter(|p| !p.is_empty()).collect();
    let deadline = tokio::time::Instant::now() + caps.untracked_time;
    let mut omitted = paths.len().saturating_sub(caps.untracked_files);
    let mut files = Vec::new();
    for (i, path) in paths.iter().copied().take(caps.untracked_files).enumerate() {
        if tokio::time::Instant::now() >= deadline {
            omitted += caps.untracked_files.min(paths.len()) - i;
            break;
        }
        let Ok(meta) = tokio::fs::symlink_metadata(top.join(path)).await else {
            continue;
        };
        if !(meta.is_file() || meta.is_symlink()) {
            continue;
        }
        let oversized = usize::try_from(meta.len()).map_or(true, |n| n > caps.file.bytes);
        let file = if budget.full || oversized {
            untracked_counts(top, path).await?
        } else {
            untracked_patch(top, path, caps.file).await?
        };
        if let Some(mut file) = file {
            budget.admit(&mut file);
            files.push(file);
        }
    }
    Ok((files, omitted))
}

/// `git diff --no-index` exits 1 when the files differ, and also when it
/// cannot read the file, which prints nothing: then `None`.
async fn no_index(top: &Path, extra: &[&str], path: &str) -> Result<Option<String>, String> {
    let mut args = vec!["diff", "--no-index"];
    args.extend_from_slice(PATCH_FLAGS);
    args.extend_from_slice(extra);
    args.extend(["--", "/dev/null", path]);
    let out = query(top, &args).await?;
    match out.status.code() {
        Some(1) if out.stdout.is_empty() => Ok(None),
        Some(0 | 1) => Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned())),
        _ => Err(messages::diff_failed(String::from_utf8_lossy(&out.stderr).trim())),
    }
}

async fn untracked_patch(top: &Path, path: &str, caps: FileCaps) -> Result<Option<DiffFile>, String> {
    let Some(text) = no_index(top, &[], path).await? else {
        return Ok(None);
    };
    diff_parse::untracked(&text, path, caps).map(Some).map_err(|e| messages::diff_failed(&e.to_string()))
}

/// Counts alone, for a file too large to show.
async fn untracked_counts(top: &Path, path: &str) -> Result<Option<DiffFile>, String> {
    let Some(text) = no_index(top, &["--numstat"], path).await? else {
        return Ok(None);
    };
    let mut fields = text.split('\t');
    let (added, removed) = (fields.next().unwrap_or("-"), fields.next().unwrap_or("-"));
    let binary = added == "-";
    Ok(Some(DiffFile {
        path: path.to_owned(),
        status: FileStatus::Added,
        binary,
        too_large: !binary,
        added: added.parse().unwrap_or(0),
        removed: removed.parse().unwrap_or(0),
        ..DiffFile::default()
    }))
}

/// What is left of the total cap. Once a file does not fit, it and every
/// later file keep only their counts.
struct Budget {
    lines: usize,
    bytes: usize,
    full: bool,
}

impl Budget {
    fn new(caps: &Caps) -> Budget {
        Budget { lines: caps.total_lines, bytes: caps.total_bytes, full: false }
    }

    fn admit(&mut self, file: &mut DiffFile) {
        if file.hunks.is_empty() {
            return;
        }
        let (lines, bytes) = diff_parse::size(file);
        if self.full || lines > self.lines || bytes > self.bytes {
            self.full = true;
            file.too_large = true;
            file.hunks.clear();
        } else {
            self.lines -= lines;
            self.bytes -= bytes;
        }
    }

    fn admit_all(&mut self, files: &mut [DiffFile]) {
        files.iter_mut().for_each(|f| self.admit(f));
    }
}

#[cfg(test)]
mod tests;
