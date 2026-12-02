//! Reusing a loaded configuration while nothing it read has changed.
//!
//! [`load_tracked`] loads and records every input the load read; a
//! [`Snapshot`] is fresh while each of them still gives the same answer.
//! [`Cache`] is a bounded map of snapshots for one owner; it does no I/O.

use crate::inputs::{self, Inputs};
use crate::load::{LoadError, load, load_for_run};
use crate::resolved::Config;
use domain::instance::Env;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Which load: [`crate::load`] or [`crate::load_for_run`]. They read
/// different inputs, so each has its own snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Load,
    LoadForRun,
}

/// A successful load and the inputs it read.
#[derive(Debug)]
pub struct Snapshot {
    config: Arc<Config>,
    inputs: Inputs,
    env: Env,
}

/// Loads like [`crate::load`] or [`crate::load_for_run`], recording what the
/// load read. Blocking I/O.
pub fn load_tracked(env: &Env, cwd: &Path, mode: Mode) -> Result<Snapshot, LoadError> {
    let (result, inputs) = inputs::record(|| match mode {
        Mode::Load => load(env, cwd),
        Mode::LoadForRun => load_for_run(env, cwd),
    });
    Ok(Snapshot {
        config: Arc::new(result?),
        inputs,
        env: env.clone(),
    })
}

impl Snapshot {
    pub fn config(&self) -> &Arc<Config> {
        &self.config
    }

    /// Whether a load under `env` now would read exactly the same inputs.
    /// Blocking I/O: call it off the async runtime.
    pub fn is_fresh(&self, env: &Env) -> bool {
        self.env == *env && self.inputs.is_fresh()
    }
}

/// Snapshots by project root and mode, keeping the [`Cache::CAPACITY`] most
/// recently used.
#[derive(Default)]
pub struct Cache {
    entries: BTreeMap<(PathBuf, Mode), (Arc<Snapshot>, u64)>,
    next: u64,
}

impl Cache {
    pub const CAPACITY: usize = 64;

    fn tick(&mut self) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.next
    }

    /// The entry for `root` and `mode`, marked as just used.
    pub fn get(&mut self, root: &Path, mode: Mode) -> Option<Arc<Snapshot>> {
        let now = self.tick();
        let (snap, used) = self.entries.get_mut(&(root.to_path_buf(), mode))?;
        *used = now;
        Some(Arc::clone(snap))
    }

    /// Inserts or replaces the entry, evicting the least recently used one
    /// above capacity.
    pub fn put(&mut self, root: PathBuf, mode: Mode, snap: Arc<Snapshot>) {
        let now = self.tick();
        self.entries.insert((root, mode), (snap, now));
        while self.entries.len() > Self::CAPACITY {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone()) else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    pub fn remove(&mut self, root: &Path, mode: Mode) {
        self.entries.remove(&(root.to_path_buf(), mode));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        _tmp: tempfile::TempDir,
        env: Env,
        home: PathBuf,
        project: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        let env = Env::from_vars(Some(home.clone().into_os_string()), None, tmp.path().to_path_buf());
        fs::write(project.join(".sakusen.yml"), "git:\n  base_branch: main\n").unwrap();
        Fixture {
            _tmp: tmp,
            env,
            home,
            project,
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn snap(f: &Fixture, mode: Mode) -> Snapshot {
        load_tracked(&f.env, &f.project, mode).unwrap()
    }

    const WORKFLOW: &str = "steps:\n  - name: one\n    prompt: hi\n";

    #[test]
    fn unchanged_inputs_are_fresh_and_hit() {
        let f = fixture();
        write(&f.project.join(".sakusen/workflows/a.yml"), WORKFLOW);
        let s = Arc::new(snap(&f, Mode::Load));
        assert!(s.is_fresh(&f.env));
        let mut cache = Cache::default();
        cache.put(f.project.clone(), Mode::Load, Arc::clone(&s));
        let got = cache.get(&f.project, Mode::Load).unwrap();
        assert!(Arc::ptr_eq(&got, &s));
        assert!(got.is_fresh(&f.env));
        assert!(cache.get(&f.project, Mode::LoadForRun).is_none());
    }

    #[test]
    fn project_file_edit_is_stale() {
        let f = fixture();
        let s = snap(&f, Mode::Load);
        write(&f.project.join(".sakusen.yml"), "git:\n  base_branch: develop\n");
        assert!(!s.is_fresh(&f.env));
        assert_eq!(snap(&f, Mode::Load).config().base_branch, "develop");
    }

    #[test]
    fn project_file_creation_is_stale() {
        let f = fixture();
        fs::remove_file(f.project.join(".sakusen.yml")).unwrap();
        let s = snap(&f, Mode::Load);
        write(&f.project.join(".sakusen.yml"), "git:\n  base_branch: develop\n");
        assert!(!s.is_fresh(&f.env));
        assert_eq!(snap(&f, Mode::Load).config().base_branch, "develop");
    }

    #[test]
    fn old_file_is_checked_by_len_and_mtime() {
        let f = fixture();
        let path = f.project.join(".sakusen.yml");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let set_mtime = |t| fs::File::options().write(true).open(&path).unwrap().set_modified(t).unwrap();
        set_mtime(old);
        let s = snap(&f, Mode::Load);
        assert!(s.is_fresh(&f.env));
        write(&path, "git:\n  base_branch: mian\n");
        set_mtime(old + std::time::Duration::from_secs(1));
        assert!(!s.is_fresh(&f.env));
    }

    #[test]
    fn global_daemon_config_edit_is_stale() {
        let f = fixture();
        let path = domain::instance::global_config_yaml_path(&f.env).unwrap();
        write(&path, "# a\n");
        let s = snap(&f, Mode::Load);
        write(&path, "# bb\n");
        assert!(!s.is_fresh(&f.env));
    }

    #[test]
    fn global_file_edit_or_creation_is_stale() {
        let f = fixture();
        let s = snap(&f, Mode::Load);
        write(&f.home.join(".sakusen.yml"), "git:\n  base_branch: g\n");
        assert!(!s.is_fresh(&f.env));
        let s = snap(&f, Mode::Load);
        assert!(s.is_fresh(&f.env));
        write(&f.home.join(".sakusen.yml"), "git:\n  base_branch: h\n");
        assert!(!s.is_fresh(&f.env));
    }

    #[test]
    fn project_workflow_edit_add_and_remove_are_stale() {
        let f = fixture();
        let dir = f.project.join(".sakusen/workflows");
        write(&dir.join("a.yml"), WORKFLOW);
        let s = snap(&f, Mode::Load);
        write(&dir.join("a.yml"), "steps:\n  - name: two\n    prompt: hi\n");
        assert!(!s.is_fresh(&f.env));

        let s = snap(&f, Mode::Load);
        write(&dir.join("b.yml"), WORKFLOW);
        assert!(!s.is_fresh(&f.env));

        let s = snap(&f, Mode::Load);
        assert!(s.config().workflow("b").is_some());
        fs::remove_file(dir.join("b.yml")).unwrap();
        assert!(!s.is_fresh(&f.env));
        assert!(snap(&f, Mode::Load).config().workflow("b").is_none());
    }

    #[test]
    fn global_pool_workflow_added_is_stale() {
        let f = fixture();
        write(&f.home.join(".sakusen.yml"), "git:\n  base_branch: main\n");
        let s = snap(&f, Mode::Load);
        write(&f.home.join(".sakusen/workflows/g.yml"), WORKFLOW);
        assert!(!s.is_fresh(&f.env));
    }

    #[test]
    fn track_workflow_added_is_stale() {
        let f = fixture();
        fs::create_dir_all(f.project.join(".sakusen/tracks/t")).unwrap();
        let s = snap(&f, Mode::Load);
        write(&f.project.join(".sakusen/tracks/t/workflows/w.yml"), WORKFLOW);
        assert!(!s.is_fresh(&f.env));
        assert!(snap(&f, Mode::Load).config().workflow("t:w").is_some());
    }

    #[test]
    fn prompt_includes_are_tracked_only_where_read() {
        let f = fixture();
        write(&f.project.join(".sakusen/workflows/a.yml"), "steps:\n  - name: one\n    prompt: \"{{prompt.p}}\"\n");
        write(&f.home.join(".sakusen/prompts/p.md"), "global\n");
        let load = snap(&f, Mode::Load);
        let run = snap(&f, Mode::LoadForRun);

        write(&f.home.join(".sakusen/prompts/p.md"), "global edited\n");
        assert!(!load.is_fresh(&f.env));
        assert!(run.is_fresh(&f.env));

        let load = snap(&f, Mode::Load);
        write(&f.project.join(".sakusen/prompts/p.md"), "project\n");
        assert!(!load.is_fresh(&f.env));
        assert!(run.is_fresh(&f.env));
    }

    #[test]
    fn invalid_file_is_stale_and_fails_like_load() {
        let f = fixture();
        let s = snap(&f, Mode::Load);
        write(&f.project.join(".sakusen.yml"), "git:\n  base_branch: [\n");
        assert!(!s.is_fresh(&f.env));
        let tracked = load_tracked(&f.env, &f.project, Mode::Load).unwrap_err().to_string();
        let plain = crate::load(&f.env, &f.project).unwrap_err().to_string();
        assert_eq!(tracked, plain);
    }

    #[test]
    fn same_size_edit_with_same_mtime_is_stale() {
        let f = fixture();
        let path = f.project.join(".sakusen.yml");
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let s = snap(&f, Mode::Load);
        write(&path, "git:\n  base_branch: mian\n");
        fs::File::options().write(true).open(&path).unwrap().set_modified(before).unwrap();
        assert!(!s.is_fresh(&f.env));
    }

    #[test]
    fn other_env_is_not_fresh() {
        let f = fixture();
        let s = snap(&f, Mode::Load);
        let other = Env::from_vars(Some(f.project.clone().into_os_string()), None, f.home.clone());
        assert!(!s.is_fresh(&other));
    }

    #[test]
    fn cache_is_bounded_lru() {
        let f = fixture();
        let s = Arc::new(snap(&f, Mode::Load));
        let root = |i: usize| PathBuf::from(format!("/p/{i}"));
        let mut cache = Cache::default();
        for i in 0..Cache::CAPACITY {
            cache.put(root(i), Mode::Load, Arc::clone(&s));
        }
        assert!(cache.get(&root(0), Mode::Load).is_some());
        cache.put(root(Cache::CAPACITY), Mode::Load, Arc::clone(&s));
        assert_eq!(cache.entries.len(), Cache::CAPACITY);
        assert!(cache.get(&root(0), Mode::Load).is_some());
        assert!(cache.get(&root(1), Mode::Load).is_none());

        let other = Arc::new(snap(&f, Mode::LoadForRun));
        cache.put(root(0), Mode::Load, Arc::clone(&other));
        assert!(Arc::ptr_eq(&cache.get(&root(0), Mode::Load).unwrap(), &other));
        assert_eq!(cache.entries.len(), Cache::CAPACITY);

        cache.remove(&root(0), Mode::Load);
        assert!(cache.get(&root(0), Mode::Load).is_none());
        assert_eq!(cache.entries.len(), Cache::CAPACITY - 1);
    }
}
