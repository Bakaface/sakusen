//! Project root discovery shared by the CLI, TUI and MCP server.

use domain::instance;
use std::path::{Path, PathBuf};

/// How [`find_project_root`] found the root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectRootKind {
    /// A directory holding `.sakusen.yml`.
    Marker,
    /// The git toplevel, with no marker below it.
    GitToplevel,
}

/// The symlink-resolved absolute path, else the absolute path as given.
pub fn canonical_path(path: &Path) -> std::io::Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    Ok(std::fs::canonicalize(&abs).unwrap_or(abs))
}

fn has_marker(dir: &Path) -> bool {
    dir.join(instance::PROJECT_CONFIG_FILE).exists()
}

/// The git toplevel containing `dir`: the nearest ancestor holding `.git`.
fn git_toplevel(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The nearest ancestor of `start` holding `.sakusen.yml`, not crossing the
/// git toplevel, else the toplevel; `None` outside a repository with no
/// marker in `start` itself.
pub fn find_project_root(start: &Path) -> std::io::Result<Option<(PathBuf, ProjectRootKind)>> {
    let abs = canonical_path(start)?;
    let Some(top) = git_toplevel(&abs) else {
        return Ok(has_marker(&abs).then_some((abs, ProjectRootKind::Marker)));
    };
    let found = abs
        .ancestors()
        .take_while(|d| d.starts_with(&top))
        .find(|d| has_marker(d))
        .map(|d| (d.to_path_buf(), ProjectRootKind::Marker));
    Ok(Some(found.unwrap_or((top, ProjectRootKind::GitToplevel))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_marker_then_toplevel() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical_path(dir.path()).unwrap();
        let repo = root.join("repo");
        let sub = repo.join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(repo.join(".git")).unwrap();
        assert_eq!(find_project_root(&sub).unwrap(), Some((repo.clone(), ProjectRootKind::GitToplevel)));
        std::fs::write(repo.join("a/.sakusen.yml"), "").unwrap();
        assert_eq!(find_project_root(&sub).unwrap(), Some((repo.join("a"), ProjectRootKind::Marker)));
        let outside = root.join("plain");
        std::fs::create_dir(&outside).unwrap();
        assert_eq!(find_project_root(&outside).unwrap(), None);
        std::fs::write(outside.join(".sakusen.yml"), "").unwrap();
        assert_eq!(find_project_root(&outside).unwrap(), Some((outside, ProjectRootKind::Marker)));
    }
}
