//! `sakusen init`:
//! scaffolds `.sakusen.yml` and the user-owned agent scripts in the working
//! directory.

use crate::{CliError, Ctx};
use domain::instance::PROJECT_CONFIG_FILE;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::Duration;

/// The shipped `.sakusen.yml` template, written unchanged.
const CONFIG_TEMPLATE: &str = include_str!("../scaffold/sakusen.yml");

/// The scaffolded agent files, in the order they are written.
const AGENT_FILES: [(&str, &str); 5] = [
    ("claude-chat-log.sh", include_str!("../scaffold/agents/claude-chat-log.sh")),
    ("claude-headless.sh", include_str!("../scaffold/agents/claude-headless.sh")),
    ("claude-settings.json", include_str!("../scaffold/agents/claude-settings.json")),
    ("claude-stream-format.sh", include_str!("../scaffold/agents/claude-stream-format.sh")),
    ("claude-tmux.sh", include_str!("../scaffold/agents/claude-tmux.sh")),
];

/// The lines init keeps in `.gitignore`: the work directory and
/// the per-checkout raw agent output.
const GITIGNORE_ENTRIES: [&str; 2] = [".sakusen/", ".sakusen-output.log"];

const NOTE: &str = "Note: the scaffolded agent scripts require `claude` and `jq` on PATH. Steps reference them via $SAKUSEN_PROJECT_PATH, so worktrees share the project-root copies (`git add -f .sakusen/agents` to share them with teammates).";

pub fn init(ctx: &Ctx, out: &mut dyn Write) -> Result<(), CliError> {
    let cwd = &ctx.cwd;
    if !crate::block_on(is_git_repo(cwd))? {
        return Err(CliError::Failed("not a git repository".to_owned()));
    }
    let config_path = cwd.join(PROJECT_CONFIG_FILE);
    if config_path.exists() {
        writeln!(out, "{PROJECT_CONFIG_FILE} already exists")?;
        return Ok(());
    }
    let sakusen_dir = cwd.join(".sakusen");
    make_dir(&sakusen_dir).map_err(|e| failed("failed to create .sakusen directory", &e))?;
    let detected = config::detect::detect_project(cwd);
    write_new(&config_path, CONFIG_TEMPLATE, 0o644).map_err(|e| failed("failed to write .sakusen.yml", &e))?;

    let agents_dir = sakusen_dir.join("agents");
    make_dir(&agents_dir).map_err(|e| failed("failed to create .sakusen/agents", &e))?;
    let mut scaffolded = 0;
    for (name, body) in AGENT_FILES {
        let dst = agents_dir.join(name);
        if dst.exists() {
            continue;
        }
        let mode = if name.ends_with(".sh") { 0o755 } else { 0o644 };
        write_new(&dst, body, mode).map_err(|e| failed("failed to scaffold agent scripts", &e))?;
        scaffolded += 1;
    }

    if let Err(e) = ensure_gitignore_entries(cwd, &GITIGNORE_ENTRIES) {
        writeln!(out, "Warning: failed to update .gitignore: {e}")?;
    }

    writeln!(out, "Initialized Sakusen")?;
    writeln!(out, "  Config: {}", config_path.display())?;
    writeln!(
        out,
        "  Agents: {}/ ({scaffolded} scaffolded scripts — user-owned, edit freely)",
        agents_dir.display()
    )?;
    writeln!(out, "Detected project type: {}", detected.kind)?;
    if !detected.test.is_empty() {
        writeln!(out, "  Test command: {}", detected.test)?;
    }
    if !detected.lint.is_empty() {
        writeln!(out, "  Lint command: {}", detected.lint)?;
    }
    writeln!(out, "{NOTE}")?;
    Ok(())
}

fn failed(prefix: &str, e: &std::io::Error) -> CliError {
    CliError::Failed(format!("{prefix}: {e}"))
}

/// Whether `dir` is inside a git repository: `git rev-parse --git-dir`
/// succeeds there.
async fn is_git_repo(dir: &Path) -> bool {
    let dir = dir.to_string_lossy();
    exec::process::run("git", &["-C", dir.as_ref(), "rev-parse", "--git-dir"], Duration::from_secs(30))
        .await
        .is_ok_and(|o| o.status.success())
}

fn make_dir(path: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o755).create(path)
}

/// Writes `body` to `path`, creating it with `mode` (before the umask) or
/// truncating an existing file, which keeps its mode.
fn write_new(path: &Path, body: &str, mode: u32) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(path)?;
    file.write_all(body.as_bytes())
}

/// Appends each entry missing from `<dir>/.gitignore` (compared after
/// trimming each line), creating the file when needed. Nothing missing
/// leaves the file untouched.
fn ensure_gitignore_entries(dir: &Path, entries: &[&str]) -> std::io::Result<()> {
    let path = dir.join(".gitignore");
    let data = match std::fs::read(&path) {
        Ok(data) => String::from_utf8_lossy(&data).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let present: std::collections::BTreeSet<&str> = data.split('\n').map(str::trim).collect();
    let missing: Vec<&str> = entries.iter().copied().filter(|e| !present.contains(e)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let mut body = data;
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(&missing.join("\n"));
    body.push('\n');
    write_new(&path, &body, 0o644)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitignore_appends_only_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".gitignore");
        std::fs::write(&path, "target\n  .sakusen/  ").unwrap();
        ensure_gitignore_entries(dir.path(), &GITIGNORE_ENTRIES).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "target\n  .sakusen/  \n.sakusen-output.log\n");
        ensure_gitignore_entries(dir.path(), &GITIGNORE_ENTRIES).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "target\n  .sakusen/  \n.sakusen-output.log\n");
    }

    #[test]
    fn gitignore_created_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        ensure_gitignore_entries(dir.path(), &GITIGNORE_ENTRIES).unwrap();
        let body = std::fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert_eq!(body, ".sakusen/\n.sakusen-output.log\n");
    }

    #[test]
    fn template_has_no_summarizer_command() {
        assert!(!CONFIG_TEMPLATE.contains("`command:`"));
    }
}
