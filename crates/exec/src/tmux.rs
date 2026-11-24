//! tmux sessions of tmux-mode agents. Every lookup and kill targets an exact
//! session name, so `proj-1` never hits `proj-10`.

use crate::process::{self, HelperError, Output};
use std::path::Path;
use std::time::Duration;

/// The longest one tmux call may take.
const TMUX_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest a setup command may take.
const SETUP_TIMEOUT: Duration = Duration::from_secs(60);

/// Whether a `tmux` binary is on `PATH`.
pub async fn available() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path) {
        if tokio::fs::metadata(dir.join("tmux")).await.is_ok_and(|m| m.is_file()) {
            return true;
        }
    }
    false
}

/// A target matching `name` exactly; a bare name lets tmux prefix-match.
fn exact(name: &str) -> String {
    format!("={name}")
}

fn describe(result: &Result<Output, HelperError>) -> String {
    match result {
        Ok(out) => {
            let status = match out.status.code() {
                Some(code) => format!("exit status {code}"),
                None => "signal: killed".to_owned(),
            };
            format!("{status} (stderr: {})", String::from_utf8_lossy(&out.stderr))
        }
        Err(e) => e.to_string(),
    }
}

/// Whether the session exists.
pub async fn exists(name: &str) -> bool {
    let target = exact(name);
    process::run("tmux", &["has-session", "-t", &target], TMUX_TIMEOUT)
        .await
        .is_ok_and(|out| out.status.success())
}

/// Kills the session.
pub async fn kill(name: &str) -> Result<(), String> {
    let target = exact(name);
    let result = process::run("tmux", &["kill-session", "-t", &target], TMUX_TIMEOUT).await;
    match &result {
        Ok(out) if out.status.success() => Ok(()),
        _ => Err(format!("failed to kill tmux session: {}", describe(&result))),
    }
}

/// The names of every live session; none when no server runs.
pub async fn list_sessions() -> Result<Vec<String>, String> {
    let result = process::run("tmux", &["list-sessions", "-F", "#{session_name}"], TMUX_TIMEOUT).await;
    match &result {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if stderr.contains("no server running") || stderr.contains("no sessions") {
                Ok(Vec::new())
            } else {
                Err(format!("failed to list sessions: {}", describe(&result)))
            }
        }
        Err(_) => Err(format!("failed to list sessions: {}", describe(&result))),
    }
}

/// Kills each named session that exists; a missing one is not an error.
pub async fn kill_all(names: &[String]) -> Result<(), String> {
    let mut errors = Vec::new();
    for name in names {
        if exists(name).await
            && let Err(e) = kill(name).await
        {
            errors.push(e);
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

/// Creates a detached session started in `cwd`, running `command` when
/// given, else a shell. The error is the cause, without the
/// `failed to create tmux session: ` prefix.
pub async fn create(name: &str, cwd: &Path, command: &[&str]) -> Result<(), String> {
    let dir = cwd.to_string_lossy();
    let mut args = vec!["new-session", "-d", "-s", name, "-c", &dir];
    args.extend_from_slice(command);
    let result = process::run("tmux", &args, TMUX_TIMEOUT).await;
    match &result {
        Ok(out) if out.status.success() => Ok(()),
        _ => Err(describe(&result)),
    }
}

/// Whether a setup command places the agent itself.
pub fn setup_places_agent(command: &str) -> bool {
    command.contains("{{run_agent}}") || command.contains("{{agent_command}}")
}

/// The values a setup command's templates take.
pub struct SetupVars<'a> {
    pub session_name: &'a str,
    pub worktree_path: &'a Path,
    pub agent_command: &'a str,
    pub run_agent: &'a Path,
}

/// Runs a setup command through `sh -c` in `cwd` with its templates
/// replaced.
pub async fn run_setup(command: &str, cwd: &Path, vars: &SetupVars<'_>) -> Result<(), String> {
    let resolved = command
        .replace("{{session_name}}", vars.session_name)
        .replace("{{worktree_path}}", &vars.worktree_path.to_string_lossy())
        .replace("{{agent_command}}", vars.agent_command)
        .replace("{{run_agent}}", &vars.run_agent.to_string_lossy());
    let result = process::run_in("sh", &["-c", &resolved], Some(cwd), SETUP_TIMEOUT).await;
    match &result {
        Ok(out) if out.status.success() => Ok(()),
        _ => Err(format!("tmux setup command failed: {}", describe(&result))),
    }
}

/// A bash script that exports `env` single-quoted in sorted key order, runs
/// `command`, then `exec bash` so the pane outlives the agent.
pub fn wrapper_script(command: &str, env: &std::collections::BTreeMap<String, String>) -> String {
    let mut script = String::from("#!/bin/bash\n");
    for (k, v) in env {
        script.push_str(&format!("export {k}={}\n", shell_quote(v)));
    }
    script.push_str(command);
    script.push_str("\nexec bash\n");
    script
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The pane's visible lines plus `scrollback` lines of history; none when
/// the pane printed nothing.
pub async fn capture_pane(name: &str, scrollback: u32) -> Result<Vec<String>, String> {
    let target = format!("={name}:");
    let start = format!("-{scrollback}");
    let result = process::run("tmux", &["capture-pane", "-t", &target, "-p", "-S", &start], TMUX_TIMEOUT).await;
    match &result {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            if text.is_empty() {
                return Ok(Vec::new());
            }
            Ok(text.trim_end_matches('\n').split('\n').map(str::to_owned).collect())
        }
        _ => Err(format!("failed to capture pane: {}", describe(&result))),
    }
}

/// The live session among a task's names: the slugged name, else the
/// legacy bare one.
pub async fn find_session(names: &[String]) -> Option<String> {
    for name in names {
        if exists(name).await {
            return Some(name.clone());
        }
    }
    None
}

/// Whether a client is attached to the session; an error when the query
/// fails or the exact session is gone.
pub async fn attached(name: &str) -> Result<bool, String> {
    let target = format!("={name}:");
    let result = process::run("tmux", &["display-message", "-p", "-t", &target, "#{session_attached}"], TMUX_TIMEOUT).await;
    match &result {
        Ok(out) if out.status.success() => {
            let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if value.is_empty() {
                return Err(format!("no tmux session named \"{name}\""));
            }
            value
                .parse::<i64>()
                .map(|n| n > 0)
                .map_err(|e| format!("failed to parse session_attached {value:?}: {e}"))
        }
        _ => Err(format!("failed to query session_attached: {}", describe(&result))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_shape() {
        let env = [("B".to_owned(), "it's $x".to_owned()), ("A".to_owned(), "1".to_owned())]
            .into_iter()
            .collect();
        assert_eq!(
            wrapper_script("run", &env),
            "#!/bin/bash\nexport A='1'\nexport B='it'\\''s $x'\nrun\nexec bash\n"
        );
    }

    #[test]
    fn placement() {
        assert!(setup_places_agent("tmux split-window {{run_agent}}"));
        assert!(!setup_places_agent("tmux new-window"));
    }
}
