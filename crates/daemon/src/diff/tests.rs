use super::*;
use tokio::process::Command;

async fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(dir: &Path, path: &str, text: &str) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

async fn commit(dir: &Path, msg: &str) -> String {
    git(dir, &["add", "-A"]).await;
    git(dir, &["commit", "-q", "--allow-empty", "-m", msg]).await;
    git(dir, &["rev-parse", "HEAD"]).await
}

/// A repo on `main` with `base.txt`, a `task/1` branch adding `one.txt` then
/// `two.txt`, and a later `main` commit adding `later.txt`. Returns the two
/// branch commits.
async fn repo(dir: &Path) -> (String, String) {
    git(dir, &["init", "-q", "-b", "main"]).await;
    write(dir, "base.txt", "base\n");
    write(dir, ".gitignore", "*.log\n");
    commit(dir, "base").await;
    git(dir, &["checkout", "-q", "-b", "task/1"]).await;
    write(dir, "one.txt", "one\n");
    let c1 = commit(dir, "add one").await;
    write(dir, "two.txt", "two\n");
    let c2 = commit(dir, "add two").await;
    git(dir, &["checkout", "-q", "main"]).await;
    write(dir, "later.txt", "later\n");
    commit(dir, "later on main").await;
    (c1, c2)
}

fn subject(dir: &Path, worktree: &Path, recorded: &[&str]) -> Subject {
    Subject {
        repo: dir.to_owned(),
        worktree: Some(worktree.to_owned()),
        branch: "task/1".to_owned(),
        target: "main".to_owned(),
        recorded: recorded.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn paths(d: &TaskDiff) -> Vec<&str> {
    d.files.iter().map(|f| f.path.as_str()).collect()
}

async fn branch_diff(s: &Subject) -> TaskDiff {
    task_diff(s, None, &Caps::default()).await.unwrap()
}

#[test]
fn subject_falls_back_to_main_and_rejects_nothing_to_compare() {
    let info = |branch: &str, target: &str, path: &str| TaskInfo {
        branch: branch.into(),
        target_branch: target.into(),
        project_path: path.into(),
        ..TaskInfo::default()
    };
    let s = subject_of(&info("task/1", "", "/p")).unwrap();
    assert_eq!((s.target.as_str(), s.worktree.as_deref()), ("main", None));
    let wt = TaskInfo { worktree_path: "/w".into(), ..info("task/1", "dev", "/p") };
    let s = subject_of(&wt).unwrap();
    assert_eq!((s.target.as_str(), s.worktree.as_deref()), ("dev", Some(Path::new("/w"))));
    for bad in [info("", "main", "/p"), info("main", "", "/p"), info("dev", "dev", "/p"), info("task/1", "main", "")] {
        assert_eq!(subject_of(&bad).unwrap_err(), messages::NOTHING_TO_COMPARE);
    }
}

fn subject_of(info: &TaskInfo) -> Result<Subject, String> {
    super::subject(info)
}

#[tokio::test]
async fn branch_diff_is_against_the_merge_base() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    repo(dir).await;
    // The checkout is on main, so its working tree is not the task's.
    write(dir, "base.txt", "dirty\n");
    let d = branch_diff(&subject(dir, dir, &[])).await;
    assert_eq!((d.state, d.uncommitted, d.untracked_omitted), (DiffState::Diff, false, 0));
    assert_eq!(paths(&d), ["one.txt", "two.txt"]);
    let f = &d.files[0];
    assert_eq!((f.status, f.added, f.removed), (FileStatus::Added, 1, 0));
    assert_eq!(f.hunks[0].lines[0].text, "one");
}

#[tokio::test]
async fn eligible_worktree_adds_uncommitted_and_untracked_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("repo");
    std::fs::create_dir(&dir).unwrap();
    repo(&dir).await;
    let wt = tmp.path().join("wt");
    git(&dir, &["worktree", "add", "-q", wt.to_str().unwrap(), "task/1"]).await;
    write(&wt, "one.txt", "one staged\n");
    git(&wt, &["add", "one.txt"]).await;
    write(&wt, "two.txt", "two unstaged\n");
    write(&wt, "new/untracked.txt", "fresh\n");
    write(&wt, "ignored.log", "noise\n");
    let d = branch_diff(&subject(&dir, &wt, &[])).await;
    assert!(d.uncommitted);
    assert_eq!(paths(&d), ["one.txt", "two.txt", "new/untracked.txt"]);
    assert_eq!(d.files[0].hunks[0].lines[0].text, "one staged");
    assert_eq!(d.files[1].hunks[0].lines[0].text, "two unstaged");
    let u = &d.files[2];
    assert_eq!((u.status, u.added, u.old_path.as_deref()), (FileStatus::Added, 1, None));
    assert_eq!(u.hunks[0].lines[0].text, "fresh");
}

#[tokio::test]
async fn missing_or_wrong_branch_worktree_falls_back_to_the_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("repo");
    std::fs::create_dir(&dir).unwrap();
    repo(&dir).await;
    let d = branch_diff(&subject(&dir, &tmp.path().join("gone"), &[])).await;
    assert!(!d.uncommitted);
    assert_eq!(paths(&d), ["one.txt", "two.txt"]);
    let other = tmp.path().join("other");
    git(&dir, &["worktree", "add", "-q", "-b", "elsewhere", other.to_str().unwrap(), "task/1"]).await;
    write(&other, "stray.txt", "x\n");
    let d = branch_diff(&subject(&dir, &other, &[])).await;
    assert!(!d.uncommitted);
    assert_eq!(paths(&d), ["one.txt", "two.txt"]);
    let detached = tmp.path().join("detached");
    git(&dir, &["worktree", "add", "-q", "--detach", detached.to_str().unwrap(), "task/1"]).await;
    write(&detached, "stray.txt", "x\n");
    let d = branch_diff(&subject(&dir, &detached, &[])).await;
    assert!(!d.uncommitted);
    assert_eq!(paths(&d), ["one.txt", "two.txt"]);
}

#[tokio::test]
async fn deleted_branch_uses_recorded_commits_or_is_gone() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (c1, c2) = repo(dir).await;
    git(dir, &["branch", "-q", "-D", "task/1"]).await;
    let s = subject(dir, dir, &[&c1, &c2]);
    let d = branch_diff(&s).await;
    assert_eq!((d.state, paths(&d)), (DiffState::Diff, vec!["one.txt", "two.txt"]));
    let list = task_commits(&s).await.unwrap();
    assert_eq!(list.commits.iter().map(|c| c.sha.as_str()).collect::<Vec<_>>(), [c2.as_str(), c1.as_str()]);

    let missing = "f".repeat(40);
    for recorded in [vec![c1.as_str(), missing.as_str()], vec![]] {
        let s = subject(dir, dir, &recorded);
        assert_eq!(branch_diff(&s).await, TaskDiff { state: DiffState::Gone, ..TaskDiff::default() });
        assert_eq!(task_commits(&s).await.unwrap(), TaskCommits { state: DiffState::Gone, commits: Vec::new() });
        assert_eq!(task_diff(&s, Some(&c1), &Caps::default()).await.unwrap().state, DiffState::Gone);
    }
}

#[tokio::test]
async fn root_commit_diffs_against_the_empty_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q", "-b", "main"]).await;
    write(dir, "root.txt", "r\n");
    let root = commit(dir, "root").await;
    let s = subject(dir, dir, &[&root]);
    let d = branch_diff(&s).await;
    assert_eq!(paths(&d), ["root.txt"]);
    assert_eq!(d.files[0].status, FileStatus::Added);
    let d = task_diff(&s, Some(&root), &Caps::default()).await.unwrap();
    assert_eq!(paths(&d), ["root.txt"]);
}

#[tokio::test]
async fn commit_list_is_newest_first_with_subjects() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (c1, c2) = repo(dir).await;
    let list = task_commits(&subject(dir, dir, &[])).await.unwrap();
    assert_eq!(list.state, DiffState::Diff);
    let got: Vec<_> = list.commits.iter().map(|c| (c.sha.as_str(), c.short.as_str(), c.subject.as_str())).collect();
    assert_eq!(got, [(c2.as_str(), c2.get(..7).unwrap(), "add two"), (c1.as_str(), c1.get(..7).unwrap(), "add one")]);

    git(dir, &["branch", "-q", "-f", "task/1", "main"]).await;
    let list = task_commits(&subject(dir, dir, &[])).await.unwrap();
    assert_eq!((list.state, list.commits.len()), (DiffState::Diff, 0));
}

#[tokio::test]
async fn one_commit_shows_only_its_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (c1, _) = repo(dir).await;
    let d = task_diff(&subject(dir, dir, &[]), Some(&c1), &Caps::default()).await.unwrap();
    assert_eq!((d.uncommitted, paths(&d)), (false, vec!["one.txt"]));
}

#[tokio::test]
async fn commits_outside_the_list_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (c1, _) = repo(dir).await;
    let main_sha = git(dir, &["rev-parse", "main"]).await;
    let out = tmp.path().join("out");
    let output = format!("--output={}", out.display());
    let s = subject(dir, dir, &[]);
    for bad in ["HEAD~1", output.as_str(), c1.get(..7).unwrap(), main_sha.as_str(), &c1.to_uppercase()] {
        let err = task_diff(&s, Some(bad), &Caps::default()).await.unwrap_err();
        assert_eq!(err, messages::invalid_commit(bad));
    }
    assert!(!out.exists());
}

/// Every piece of repository state a read could change.
async fn snapshot(dir: &Path, wt: &Path) -> (Vec<u8>, Vec<u8>, String, String, String) {
    let index = |p: &Path| std::fs::read(p).unwrap();
    let wt_index = git(wt, &["rev-parse", "--git-path", "index"]).await;
    let wt_index = if Path::new(&wt_index).is_absolute() { PathBuf::from(wt_index) } else { wt.join(wt_index) };
    (
        index(&dir.join(".git/index")),
        index(&wt_index),
        git(dir, &["status", "--porcelain=v1", "-uall"]).await,
        git(wt, &["status", "--porcelain=v1", "-uall"]).await,
        git(dir, &["for-each-ref"]).await,
    )
}

#[tokio::test]
async fn requests_leave_the_repository_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("repo");
    std::fs::create_dir(&dir).unwrap();
    let (c1, _) = repo(&dir).await;
    let wt = tmp.path().join("wt");
    git(&dir, &["worktree", "add", "-q", wt.to_str().unwrap(), "task/1"]).await;
    write(&wt, "one.txt", "staged\n");
    git(&wt, &["add", "one.txt"]).await;
    write(&wt, "two.txt", "unstaged\n");
    write(&wt, "untracked.txt", "u\n");
    // Same content, new mtime: a diff that refreshed the index would rewrite it.
    for d in [&dir, &wt] {
        let out = Command::new("touch").args(["-t", "200001010000"]).arg(d.join("base.txt")).status().await.unwrap();
        assert!(out.success());
    }
    let s = subject(&dir, &wt, &[]);
    let before = snapshot(&dir, &wt).await;
    branch_diff(&s).await;
    task_commits(&s).await.unwrap();
    task_diff(&s, Some(&c1), &Caps::default()).await.unwrap();
    let cut = Caps { total_bytes: 10, file: FileCaps { lines: 5000, bytes: 10 }, ..Caps::default() };
    task_diff(&subject(&dir, &tmp.path().join("none"), &[]), None, &cut).await.unwrap();
    assert_eq!(snapshot(&dir, &wt).await, before);
}

#[tokio::test]
async fn hostile_repository_config_does_not_change_the_parse() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    repo(dir).await;
    for (key, value) in [
        ("diff.external", "sh -c 'echo EXTERNAL'"),
        ("color.ui", "always"),
        ("color.diff", "always"),
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.relative", "true"),
        ("core.quotePath", "true"),
    ] {
        git(dir, &["config", key, value]).await;
    }
    let d = branch_diff(&subject(dir, dir, &[])).await;
    assert_eq!(paths(&d), ["one.txt", "two.txt"]);
    assert_eq!(d.files[0].hunks[0].lines[0].text, "one");

    // The worktree, untracked, commit-list and one-commit reads too.
    let wt = dir.join("wt");
    git(dir, &["worktree", "add", "-q", wt.to_str().unwrap(), "task/1"]).await;
    write(&wt, "one.txt", "staged\n");
    git(&wt, &["add", "one.txt"]).await;
    write(&wt, "ü f.txt", "fresh\n");
    let s = subject(dir, &wt, &[]);
    let d = branch_diff(&s).await;
    assert!(d.uncommitted);
    assert_eq!(paths(&d), ["one.txt", "two.txt", "ü f.txt"]);
    assert_eq!(d.files[0].hunks[0].lines[0].text, "staged");
    assert_eq!(d.files[2].hunks[0].lines[0].text, "fresh");
    let list = task_commits(&s).await.unwrap();
    assert_eq!(list.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["add two", "add one"]);
    let one = task_diff(&s, Some(&list.commits[1].sha), &Caps::default()).await.unwrap();
    assert_eq!(paths(&one), ["one.txt"]);
    assert_eq!(one.files[0].hunks[0].lines[0].text, "one");
}

#[tokio::test]
async fn git_failure_is_a_diff_failed_error() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    repo(dir).await;
    let s = Subject { target: "no-such-branch".to_owned(), ..subject(dir, dir, &[]) };
    assert!(task_diff(&s, None, &Caps::default()).await.unwrap_err().starts_with("diff failed: "));
    assert!(task_commits(&s).await.unwrap_err().starts_with("diff failed: "));
}

#[test]
fn shas_are_full_lowercase_hex() {
    assert!(is_sha(&"a".repeat(40)) && is_sha(&"0".repeat(64)));
    for bad in ["a".repeat(39), "a".repeat(63), "a".repeat(65), "A".repeat(40), "g".repeat(40)] {
        assert!(!is_sha(&bad), "{bad}");
    }
}

#[tokio::test]
async fn untracked_reads_skip_what_they_cannot_show() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("repo");
    std::fs::create_dir(&dir).unwrap();
    repo(&dir).await;
    let wt = tmp.path().join("wt");
    git(&dir, &["worktree", "add", "-q", wt.to_str().unwrap(), "task/1"]).await;
    std::fs::write(wt.join("blob.bin"), b"a\0b\0c").unwrap();
    let fifo = Command::new("mkfifo").arg(wt.join("pipe")).status().await.unwrap();
    assert!(fifo.success());
    let s = subject(&dir, &wt, &[]);
    let d = branch_diff(&s).await;
    // git does not list a FIFO as untracked; were it listed, it would be skipped, not read.
    assert_eq!(paths(&d), ["one.txt", "two.txt", "blob.bin"]);
    let b = &d.files[2];
    assert_eq!((b.binary, b.too_large, b.status, b.hunks.len()), (true, false, FileStatus::Added, 0));

    // A file gone between listing and reading prints nothing: skipped.
    let caps = FileCaps::default();
    assert_eq!(untracked_patch(&wt, "vanished.txt", caps).await.unwrap(), None);
    assert_eq!(untracked_counts(&wt, "vanished.txt").await.unwrap(), None);

    // Past the time budget the rest are only counted as omitted.
    let caps = Caps { untracked_time: Duration::ZERO, ..Caps::default() };
    let d = task_diff(&s, None, &caps).await.unwrap();
    assert_eq!((paths(&d), d.untracked_omitted), (vec!["one.txt", "two.txt"], 1));

    let caps = Caps { files: 1, ..Caps::default() };
    let d = task_diff(&s, None, &caps).await.unwrap();
    assert_eq!((paths(&d), d.files_omitted), (vec!["one.txt"], 2));
}

#[tokio::test]
async fn total_and_untracked_caps_apply() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("repo");
    std::fs::create_dir(&dir).unwrap();
    repo(&dir).await;
    let wt = tmp.path().join("wt");
    git(&dir, &["worktree", "add", "-q", wt.to_str().unwrap(), "task/1"]).await;
    for name in ["a.txt", "b.txt", "c.txt"] {
        write(&wt, name, "x\ny\n");
    }
    let caps = Caps { total_lines: 3, untracked_files: 2, ..Caps::default() };
    let d = task_diff(&subject(&dir, &wt, &[]), None, &caps).await.unwrap();
    assert_eq!(d.untracked_omitted, 1);
    assert_eq!(paths(&d), ["one.txt", "two.txt", "a.txt", "b.txt"]);
    let large: Vec<_> = d.files.iter().map(|f| (f.too_large, f.added)).collect();
    assert_eq!(large, [(false, 1), (false, 1), (true, 2), (true, 2)]);
    assert!(d.files[2].hunks.is_empty());

    let caps = Caps { file: FileCaps { lines: 100, bytes: 1 }, ..Caps::default() };
    let d = task_diff(&subject(&dir, &wt, &[]), None, &caps).await.unwrap();
    let u = d.files.iter().find(|f| f.path == "a.txt").unwrap();
    assert_eq!((u.too_large, u.added, u.hunks.len()), (true, 2, 0), "oversized untracked file is counted only");
}

#[tokio::test]
async fn no_worktree_never_diffs_the_main_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    repo(dir).await;
    git(dir, &["checkout", "-q", "task/1"]).await;
    write(dir, "one.txt", "uncommitted\n");
    write(dir, "stray.txt", "untracked\n");
    let info = TaskInfo {
        branch: "task/1".into(),
        project_path: dir.to_str().unwrap().into(),
        ..TaskInfo::default()
    };
    let s = subject_of(&info).unwrap();
    assert_eq!(s.worktree, None);
    let d = branch_diff(&s).await;
    assert!(!d.uncommitted);
    assert_eq!(paths(&d), ["one.txt", "two.txt"]);
    assert_eq!(d.files[0].hunks[0].lines[0].text, "one");
}

#[tokio::test]
async fn unknown_task_id_is_the_task_lookup_error() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, thread) = store::open(&tmp.path().join("db.sqlite")).await.unwrap();
    let env = Env::from_vars(Some(tmp.path().into()), None, tmp.path().to_owned());
    let (cache, _inbox) = engine::config_cache::channel();
    let want = tasks::get(&store, 4242).await.unwrap_err();
    assert_eq!(load(&store, &env, &cache, 4242).await.unwrap_err(), want);
    drop(store);
    thread.join().await;
}

#[tokio::test]
async fn huge_patch_is_read_only_up_to_the_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    repo(dir).await;
    git(dir, &["checkout", "-q", "task/1"]).await;
    let body: String = (0..50).map(|i| format!("line {i:02} of a big file\n")).collect();
    let big = ["big/a.txt", "big/b.txt", "big/c.txt", "big/d.txt", "big/e.txt"];
    for name in big {
        write(dir, name, &body);
    }
    commit(dir, "add big").await;
    git(dir, &["checkout", "-q", "main"]).await;
    let caps = Caps { total_bytes: 1000, file: FileCaps { lines: 5000, bytes: 2000 }, ..Caps::default() };
    let limit = caps.total_bytes + caps.file.bytes;

    let base = git(dir, &["merge-base", "main", "task/1"]).await;
    let mut args = vec!["diff", "-M", "--no-relative"];
    args.extend_from_slice(PATCH_FLAGS);
    args.extend(["--end-of-options", base.as_str(), "task/1", "--"]);
    let (out, truncated) = exec::git::diff_query_bounded(dir, &args, limit).await.unwrap();
    assert!(truncated);
    assert!(out.stdout.len() <= limit);

    let s = subject(dir, &dir.join("no-worktree"), &[]);
    let d = task_diff(&s, None, &caps).await.unwrap();
    assert_eq!(paths(&d), ["big/a.txt", "big/b.txt", "big/c.txt", "big/d.txt", "big/e.txt", "one.txt", "two.txt"]);
    let unread: Vec<_> = d.files.iter().filter(|f| f.path.starts_with("big/")).skip(2).collect();
    assert_eq!(unread.len(), 3);
    for f in unread {
        assert_eq!((f.too_large, f.status, f.added, f.removed, f.hunks.len()), (true, FileStatus::Added, 50, 0, 0), "{}", f.path);
    }
    let small: Vec<_> = d.files[5..].iter().map(|f| (f.too_large, f.added)).collect();
    assert_eq!(small, [(true, 1), (true, 1)]);
}
