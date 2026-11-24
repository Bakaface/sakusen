//! Syncing configured paths from the project root into a worktree.

use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

/// Copies each `copy` path, then links each `link` path, from `src` into
/// `dst`. A missing source is skipped; a failing entry does not stop the
/// others, and the failures come back joined by newlines. Runs off the
/// async runtime because it blocks on file I/O.
pub async fn sync_paths(src: PathBuf, dst: PathBuf, copy: Vec<String>, link: Vec<String>) -> Result<(), String> {
    let joined = tokio::task::spawn_blocking(move || {
        let mut errs = Vec::new();
        for p in &copy {
            if let Err(e) = copy_path(&src, &dst, p) {
                errs.push(e);
            }
        }
        for p in &link {
            if let Err(e) = link_path(&src, &dst, p) {
                errs.push(e);
            }
        }
        errs
    })
    .await
    .map_err(|e| e.to_string())?;
    if joined.is_empty() {
        Ok(())
    } else {
        Err(joined.join("\n"))
    }
}

fn copy_path(src_root: &Path, dst_root: &Path, p: &str) -> Result<(), String> {
    let src = src_root.join(p);
    let dst = dst_root.join(p);
    match fs::symlink_metadata(&src) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("stat {p}: {e}")),
    }
    // Symlinks are followed; a dangling one fails this entry.
    let info = fs::metadata(&src).map_err(|e| format!("stat {p}: {e}"))?;
    if info.is_dir() {
        sync_dir(&src, &dst, &mut Vec::new()).map_err(|e| format!("sync dir {p}: {e}"))
    } else {
        sync_file(&src, &dst, info.permissions().mode()).map_err(|e| format!("sync file {p}: {e}"))
    }
}

/// Copies a directory tree, following symlinks to files and directories
/// alike; files already in the destination stay.
/// `seen` holds the real paths being copied, so a symlink back into one of
/// them is an error rather than an endless copy.
fn sync_dir(src: &Path, dst: &Path, seen: &mut Vec<PathBuf>) -> io::Result<()> {
    let real = fs::canonicalize(src)?;
    if seen.contains(&real) {
        return Err(io::Error::other(format!("symlink loop at {}", src.display())));
    }
    seen.push(real);
    let info = fs::metadata(src)?;
    fs::create_dir_all(dst)?;
    fs::set_permissions(dst, info.permissions())?;
    let mut entries: Vec<_> = fs::read_dir(src)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        let meta = fs::metadata(&path)?;
        if meta.is_dir() {
            sync_dir(&path, &target, seen)?;
        } else {
            sync_file(&path, &target, meta.permissions().mode())?;
        }
    }
    seen.pop();
    Ok(())
}

/// Copies one file's content, following a symlink, with `mode`.
fn sync_file(src: &Path, dst: &Path, mode: u32) -> io::Result<()> {
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut from = fs::File::open(src)?;
    let mut to = fs::OpenOptions::new().create(true).write(true).truncate(true).open(dst)?;
    to.set_permissions(fs::Permissions::from_mode(mode & 0o7777))?;
    io::copy(&mut from, &mut to)?;
    Ok(())
}

fn link_path(src_root: &Path, dst_root: &Path, p: &str) -> Result<(), String> {
    let src = src_root.join(p);
    let dst = dst_root.join(p);
    let info = match fs::symlink_metadata(&src) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("stat {p}: {e}")),
    };
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("mkdir for link {p}: {e}"))?;
    }
    remove_any(&dst).map_err(|e| format!("remove existing {p}: {e}"))?;
    if info.file_type().is_symlink() {
        let target = fs::read_link(&src).map_err(|e| format!("readlink {p}: {e}"))?;
        return symlink(target, &dst).map_err(|e| format!("symlink {p}: {e}"));
    }
    if info.is_dir() {
        return hard_link_dir(&src, &dst).map_err(|e| e.to_string());
    }
    fs::hard_link(&src, &dst).map_err(|e| format!("hard link {p}: {e}"))
}

fn remove_any(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    }
}

/// Recreates a directory tree, hard-linking files and recreating symlinks.
fn hard_link_dir(src: &Path, dst: &Path) -> io::Result<()> {
    let info = fs::symlink_metadata(src)?;
    fs::create_dir_all(dst)?;
    fs::set_permissions(dst, info.permissions())?;
    let mut entries: Vec<_> = fs::read_dir(src)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            symlink(fs::read_link(&path)?, &target)?;
        } else if meta.is_dir() {
            hard_link_dir(&path, &target)?;
        } else {
            fs::hard_link(&path, &target)?;
        }
    }
    Ok(())
}
