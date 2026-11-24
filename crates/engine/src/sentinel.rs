//! Turn-end sentinels of tmux steps: files named `<prefix>-<timestamp>.json` under
//! `<checkout>/.sakusen/step-done`.

use domain::instance;
use std::path::{Path, PathBuf};

/// The sentinel directory of a checkout, exported as `SAKUSEN_DONE_DIR`.
pub fn done_dir(checkout: &Path) -> PathBuf {
    checkout.join(instance::PROJECT_DIR).join("step-done")
}

/// The step name with every byte outside `A-Za-z0-9_-` as `_`, or `step`
/// when empty; exported as `SAKUSEN_DONE_PREFIX`.
pub fn prefix(step: &str) -> String {
    if step.is_empty() {
        return "step".to_owned();
    }
    step.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' { char::from(b) } else { '_' })
        .collect()
}

/// Whether `file` is a sentinel of the step whose prefix is `prefix`: not
/// hidden, `.json`, and the rest after `<prefix>-` starts with a digit and
/// holds no `-`.
fn matches(file: &str, prefix: &str) -> bool {
    if file.starts_with('.') {
        return false;
    }
    let Some(rest) = file
        .strip_suffix(".json")
        .and_then(|base| base.strip_prefix(prefix))
        .and_then(|r| r.strip_prefix('-'))
    else {
        return false;
    };
    rest.starts_with(|c: char| c.is_ascii_digit()) && !rest.contains('-')
}

/// The optional payload of a sentinel.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Payload {
    pub session_id: String,
    pub transcript_path: String,
}

fn step_files(checkout: &Path, step: &str) -> Vec<(PathBuf, std::fs::Metadata)> {
    let Ok(entries) = std::fs::read_dir(done_dir(checkout)) else {
        return Vec::new();
    };
    let prefix = prefix(step);
    entries
        .filter_map(Result::ok)
        .filter(|e| matches(&e.file_name().to_string_lossy(), &prefix))
        .filter_map(|e| e.metadata().ok().filter(|m| !m.is_dir()).map(|m| (e.path(), m)))
        .collect()
}

/// The step's newest sentinel by modification time and its payload; an
/// unreadable or unparseable file still counts, with an empty payload.
pub async fn latest(checkout: &Path, step: &str) -> Option<(PathBuf, Payload)> {
    let (checkout, step) = (checkout.to_path_buf(), step.to_owned());
    tokio::task::spawn_blocking(move || latest_now(&checkout, &step)).await.ok().flatten()
}

fn latest_now(checkout: &Path, step: &str) -> Option<(PathBuf, Payload)> {
    let (path, _) = step_files(checkout, step)
        .into_iter()
        .max_by_key(|(_, m)| m.modified().ok())?;
    let payload = std::fs::read(&path)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default();
    Some((path, payload))
}

/// Removes the step's sentinels; other steps' stay. Errors are ignored.
pub async fn clear(checkout: &Path, step: &str) {
    let (checkout, step) = (checkout.to_path_buf(), step.to_owned());
    let _done = tokio::task::spawn_blocking(move || clear_now(&checkout, &step)).await;
}

fn clear_now(checkout: &Path, step: &str) {
    for (path, _) in step_files(checkout, step) {
        let _removed = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        assert!(matches("reviewing-1700000000N.json", "reviewing"));
        assert!(!matches("reviewing-tests-1.json", "reviewing"));
        assert!(!matches(".reviewing-1.json", "reviewing"));
        assert!(!matches("reviewing-x1.json", "reviewing"));
        assert!(!matches("reviewing-1.txt", "reviewing"));
    }

    /// The sentinel the shipped Stop hook writes on macOS (`date +%s%N` has no `%N` there, so the
    /// stamp ends in a literal `N`) with the payload Claude Code pipes to a Stop hook yields the
    /// session id that the chat row records.
    #[test]
    fn stop_hook_payload_reports_the_session() {
        let checkout = std::env::temp_dir().join(format!("sakusen-sentinel-{}", std::process::id()));
        let dir = done_dir(&checkout);
        std::fs::create_dir_all(&dir).unwrap();
        let payload = r#"{"session_id":"0b3f6c1e-aaaa-bbbb-cccc-123456789abc","transcript_path":"/home/u/.claude/projects/p/0b3f.jsonl","cwd":"/work","permission_mode":"bypassPermissions","hook_event_name":"Stop","stop_hook_active":false}"#;
        std::fs::write(dir.join(".1.1763800000N.tmp"), "ignored").unwrap();
        std::fs::write(dir.join("e2e-verifying-1763800000N.json"), payload).unwrap();
        let (_, got) = latest_now(&checkout, "e2e-verifying").unwrap();
        assert_eq!(got.session_id, "0b3f6c1e-aaaa-bbbb-cccc-123456789abc");
        assert_eq!(got.transcript_path, "/home/u/.claude/projects/p/0b3f.jsonl");
        assert!(latest_now(&checkout, "other").is_none());
        std::fs::remove_dir_all(&checkout).unwrap();
    }

    #[test]
    fn prefixes() {
        assert_eq!(prefix("a b/c"), "a_b_c");
        assert_eq!(prefix(""), "step");
    }
}
