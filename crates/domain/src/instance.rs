//! The product name and every name or path derived from it.
//!
//! No other module may hard-code a derived name (binary, MCP server, service
//! unit, data directory, global and repo-local paths, tmux prefix, default
//! branch names); derive it here.
//!
//! # Environment variables not honoured
//!
//! `XDG_STATE_HOME` is not read: the state directory is the global data
//! directory. `TMUX_TMPDIR` is not read either: tmux uses it to place its
//! server socket, and task sessions are told apart by
//! [`tmux_session_prefix`].

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The product name, also exchanged as `instance` in the socket handshake.
pub const INSTANCE: &str = "sakusen";

/// Project config file name.
pub const PROJECT_CONFIG_FILE: &str = ".sakusen.yml";
/// Repo-local directory name: project definitions and runtime state.
pub const PROJECT_DIR: &str = ".sakusen";

/// Snapshot of the environment the derived paths depend on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Env {
    home: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
    temp_dir: PathBuf,
}

impl Env {
    /// Builds a snapshot from explicit values. Empty values count as unset, so an
    /// empty `XDG_CONFIG_HOME` is ignored and an empty `HOME` is an unknown home
    /// directory. An empty `temp_dir` becomes `/tmp`; Rust's `temp_dir` returns an
    /// empty path for an empty `TMPDIR`, which would make the data dir relative.
    pub fn from_vars(
        home: Option<OsString>,
        xdg_config_home: Option<OsString>,
        temp_dir: PathBuf,
    ) -> Env {
        let non_empty = |v: Option<OsString>| v.filter(|s| !s.is_empty()).map(PathBuf::from);
        Env {
            home: non_empty(home),
            xdg_config_home: non_empty(xdg_config_home),
            temp_dir: if temp_dir.as_os_str().is_empty() {
                PathBuf::from("/tmp")
            } else {
                temp_dir
            },
        }
    }

    /// Snapshot of `HOME`, `XDG_CONFIG_HOME` and the system temp directory.
    pub fn from_process() -> Env {
        Env::from_vars(
            std::env::var_os("HOME"),
            std::env::var_os("XDG_CONFIG_HOME"),
            std::env::temp_dir(),
        )
    }

    /// The home directory, `None` when `HOME` is unset or empty.
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// `$XDG_CONFIG_HOME`, else `$HOME/.config`.
    fn config_home(&self) -> Option<PathBuf> {
        self.xdg_config_home
            .clone()
            .or_else(|| self.home.as_ref().map(|h| h.join(".config")))
    }
}

/// Installed binary name.
pub fn binary_name() -> &'static str {
    INSTANCE
}

/// MCP server name registered with agents.
pub fn mcp_server_name() -> &'static str {
    INSTANCE
}

/// launchd job label.
pub fn launchd_label() -> String {
    format!("com.bakaface.{INSTANCE}.daemon")
}

/// systemd user unit name.
pub fn systemd_unit_name() -> String {
    format!("{INSTANCE}.service")
}

/// Prefix of every task tmux session for a project: `<project>-`.
/// `sanitized_project` must already be sanitised.
pub fn tmux_session_prefix(sanitized_project: &str) -> String {
    format!("{sanitized_project}-")
}

/// Default `git.branch_template`.
pub fn default_branch_template() -> String {
    format!("{INSTANCE}/{{{{task_id}}}}-{{{{task_slug}}}}")
}

/// Branch used when the template yields no usable name.
pub fn fallback_branch_name(task_id: i64) -> String {
    format!("{INSTANCE}-task-{task_id}")
}

/// Global data directory, which is also the state directory:
/// `$XDG_CONFIG_HOME/sakusen`, else `$HOME/.config/sakusen`, else
/// `<temp>/sakusen`.
pub fn data_dir(env: &Env) -> PathBuf {
    env.config_home()
        .unwrap_or_else(|| env.temp_dir.clone())
        .join(INSTANCE)
}

/// Task database, under [`data_dir`].
pub fn db_path(env: &Env) -> PathBuf {
    data_dir(env).join("tasks.db")
}

/// Daemon socket, under [`data_dir`].
pub fn socket_path(env: &Env) -> PathBuf {
    data_dir(env).join("daemon.sock")
}

/// Daemon pid file, under [`data_dir`].
pub fn pid_path(env: &Env) -> PathBuf {
    data_dir(env).join("daemon.pid")
}

/// Daemon log, under [`data_dir`].
pub fn daemon_log_path(env: &Env) -> PathBuf {
    data_dir(env).join("daemon.log")
}

/// Fallback task-log root under [`data_dir`]; a task's logs go in `<it>/<id>`.
pub fn global_logs_dir(env: &Env) -> PathBuf {
    data_dir(env).join("logs")
}

/// Global `config.yaml`: `$XDG_CONFIG_HOME/sakusen/config.yaml`, else
/// `$HOME/.config/sakusen/config.yaml`; `None` with neither.
pub fn global_config_yaml_path(env: &Env) -> Option<PathBuf> {
    env.config_home()
        .map(|c| c.join(INSTANCE).join("config.yaml"))
}

/// Global `.sakusen.yml` candidates in lookup order:
/// `$XDG_CONFIG_HOME/sakusen/config.yml`, then `$HOME/.sakusen.yml`. The caller uses
/// the first that exists.
pub fn global_sakusen_yml_candidates(env: &Env) -> Vec<PathBuf> {
    let xdg = env
        .xdg_config_home
        .as_ref()
        .map(|x| x.join(INSTANCE).join("config.yml"));
    let home = env
        .home
        .as_ref()
        .map(|h| h.join(format!(".{INSTANCE}.yml")));
    xdg.into_iter().chain(home).collect()
}

/// Global workflows directory beside the resolved global `.sakusen.yml`:
/// `<parent>/.sakusen/workflows`.
pub fn global_workflows_dir(resolved_global_yml: &Path) -> PathBuf {
    let parent = resolved_global_yml.parent().unwrap_or(Path::new(""));
    workflows_dir(parent)
}

/// The workflows directory beside the `.sakusen.yml` in `base_dir`, of a
/// project or the global tier: `<base_dir>/.sakusen/workflows`.
pub fn workflows_dir(base_dir: &Path) -> PathBuf {
    dot_dir(base_dir).join("workflows")
}

/// Global prompts directory `$HOME/.sakusen/prompts`; ignores `XDG_CONFIG_HOME`,
/// `None` without `HOME`.
pub fn global_prompts_dir(env: &Env) -> Option<PathBuf> {
    env.home.as_deref().map(|h| dot_dir(h).join("prompts"))
}

/// Global tracks directory `$HOME/.sakusen/tracks`; ignores `XDG_CONFIG_HOME`,
/// `None` without `HOME`.
pub fn global_tracks_dir(env: &Env) -> Option<PathBuf> {
    env.home.as_deref().map(|h| dot_dir(h).join("tracks"))
}

/// launchd plist `$HOME/Library/LaunchAgents/<label>.plist`; ignores
/// `XDG_CONFIG_HOME`, `None` without `HOME`.
pub fn launchd_plist_path(env: &Env) -> Option<PathBuf> {
    env.home.as_ref().map(|h| {
        h.join("Library")
            .join("LaunchAgents")
            .join(format!("{}.plist", launchd_label()))
    })
}

/// systemd unit file `$XDG_CONFIG_HOME/systemd/user/<unit>`, else
/// `$HOME/.config/systemd/user/<unit>`. `None` without `HOME` even when
/// `XDG_CONFIG_HOME` is set, because the service manager refuses to start
/// without a home directory.
pub fn systemd_unit_path(env: &Env) -> Option<PathBuf> {
    env.home.as_ref()?;
    env.config_home()
        .map(|c| c.join("systemd").join("user").join(systemd_unit_name()))
}

/// Repo-local state root `<repo>/.sakusen`, under the `.sakusen/` ignore rule
/// that `sakusen init` writes.
pub fn repo_state_dir(repo_root: &Path) -> PathBuf {
    repo_root.join(PROJECT_DIR)
}

/// Repo-local task-log root; a task's logs go in `<it>/<id>`.
pub fn repo_logs_dir(repo_root: &Path) -> PathBuf {
    repo_state_dir(repo_root).join("logs")
}

/// Repo-local worktree root.
pub fn repo_worktrees_dir(repo_root: &Path) -> PathBuf {
    repo_state_dir(repo_root).join("worktrees")
}

fn dot_dir(base: &Path) -> PathBuf {
    base.join(format!(".{INSTANCE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn env(home: Option<&str>, xdg: Option<&str>) -> Env {
        Env::from_vars(home.map(OsString::from), xdg.map(OsString::from), p("/t"))
    }

    fn xdg_env() -> Env {
        env(Some("/h"), Some("/x"))
    }

    fn home_env() -> Env {
        env(Some("/h"), None)
    }

    fn bare_env() -> Env {
        env(None, None)
    }

    #[test]
    fn instance_and_binary_names() {
        assert_eq!(INSTANCE, "sakusen");
        assert_eq!(binary_name(), "sakusen");
        assert_eq!(mcp_server_name(), "sakusen");
    }

    #[test]
    fn service_and_branch_names() {
        assert_eq!(launchd_label(), "com.bakaface.sakusen.daemon");
        assert_eq!(systemd_unit_name(), "sakusen.service");
        assert_eq!(
            default_branch_template(),
            "sakusen/{{task_id}}-{{task_slug}}"
        );
        assert_eq!(fallback_branch_name(42), "sakusen-task-42");
    }

    #[test]
    fn tmux_prefix() {
        assert_eq!(tmux_session_prefix("proj"), "proj-");
    }

    #[test]
    fn data_dir_resolution() {
        assert_eq!(data_dir(&xdg_env()), p("/x/sakusen"));
        assert_eq!(data_dir(&home_env()), p("/h/.config/sakusen"));
        assert_eq!(data_dir(&bare_env()), p("/t/sakusen"));
    }

    #[test]
    fn empty_values_count_as_unset() {
        assert_eq!(
            data_dir(&env(Some("/h"), Some(""))),
            p("/h/.config/sakusen")
        );
        assert_eq!(data_dir(&env(Some(""), None)), p("/t/sakusen"));
        assert_eq!(
            data_dir(&Env::from_vars(None, None, PathBuf::new())),
            p("/tmp/sakusen")
        );
    }

    #[test]
    fn data_dir_files() {
        let x = xdg_env();
        let h = home_env();
        assert_eq!(db_path(&x), p("/x/sakusen/tasks.db"));
        assert_eq!(db_path(&h), p("/h/.config/sakusen/tasks.db"));
        assert_eq!(socket_path(&x), p("/x/sakusen/daemon.sock"));
        assert_eq!(socket_path(&h), p("/h/.config/sakusen/daemon.sock"));
        assert_eq!(pid_path(&x), p("/x/sakusen/daemon.pid"));
        assert_eq!(pid_path(&h), p("/h/.config/sakusen/daemon.pid"));
        assert_eq!(daemon_log_path(&x), p("/x/sakusen/daemon.log"));
        assert_eq!(daemon_log_path(&h), p("/h/.config/sakusen/daemon.log"));
        assert_eq!(global_logs_dir(&x), p("/x/sakusen/logs"));
        assert_eq!(global_logs_dir(&h), p("/h/.config/sakusen/logs"));
    }

    #[test]
    fn global_config_yaml() {
        assert_eq!(
            global_config_yaml_path(&xdg_env()),
            Some(p("/x/sakusen/config.yaml"))
        );
        assert_eq!(
            global_config_yaml_path(&home_env()),
            Some(p("/h/.config/sakusen/config.yaml"))
        );
        assert_eq!(global_config_yaml_path(&bare_env()), None);
    }

    #[test]
    fn global_sakusen_yml() {
        let xdg_yml = p("/x/sakusen/config.yml");
        let home_yml = p("/h/.sakusen.yml");
        assert_eq!(
            global_sakusen_yml_candidates(&xdg_env()),
            vec![xdg_yml.clone(), home_yml.clone()]
        );
        assert_eq!(global_sakusen_yml_candidates(&home_env()), vec![home_yml]);
        assert_eq!(
            global_sakusen_yml_candidates(&env(None, Some("/x"))),
            vec![xdg_yml]
        );
        assert!(global_sakusen_yml_candidates(&bare_env()).is_empty());
    }

    #[test]
    fn global_workflows() {
        assert_eq!(
            global_workflows_dir(&p("/h/.sakusen.yml")),
            p("/h/.sakusen/workflows")
        );
        assert_eq!(
            global_workflows_dir(&p("/x/sakusen/config.yml")),
            p("/x/sakusen/.sakusen/workflows")
        );
        assert_eq!(workflows_dir(&p("/r")), p("/r/.sakusen/workflows"));
    }

    #[test]
    fn global_prompts_and_tracks_ignore_xdg() {
        let prompts = Some(p("/h/.sakusen/prompts"));
        let tracks = Some(p("/h/.sakusen/tracks"));
        assert_eq!(global_prompts_dir(&home_env()), prompts);
        assert_eq!(global_prompts_dir(&xdg_env()), prompts);
        assert_eq!(global_prompts_dir(&env(None, Some("/x"))), None);
        assert_eq!(global_tracks_dir(&home_env()), tracks);
        assert_eq!(global_tracks_dir(&xdg_env()), tracks);
        assert_eq!(global_tracks_dir(&env(None, Some("/x"))), None);
    }

    #[test]
    fn launchd_plist() {
        let want = Some(p(
            "/h/Library/LaunchAgents/com.bakaface.sakusen.daemon.plist",
        ));
        assert_eq!(launchd_plist_path(&home_env()), want);
        assert_eq!(launchd_plist_path(&xdg_env()), want);
        assert_eq!(launchd_plist_path(&env(None, Some("/x"))), None);
    }

    #[test]
    fn systemd_unit() {
        assert_eq!(
            systemd_unit_path(&xdg_env()),
            Some(p("/x/systemd/user/sakusen.service"))
        );
        assert_eq!(
            systemd_unit_path(&home_env()),
            Some(p("/h/.config/systemd/user/sakusen.service"))
        );
        assert_eq!(systemd_unit_path(&env(None, Some("/x"))), None);
    }

    #[test]
    fn repo_local_dirs() {
        let r = p("/r");
        assert_eq!(repo_state_dir(&r), p("/r/.sakusen"));
        assert_eq!(repo_logs_dir(&r), p("/r/.sakusen/logs"));
        assert_eq!(repo_worktrees_dir(&r), p("/r/.sakusen/worktrees"));
    }

    #[test]
    fn project_names() {
        assert_eq!(PROJECT_CONFIG_FILE, ".sakusen.yml");
        assert_eq!(PROJECT_DIR, ".sakusen");
    }
}
