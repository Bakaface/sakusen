//! The verify, commit-message and checkpoint keys of the `git:` block.

use crate::file::GitBlock;
use crate::messages;
use domain::duration;
use std::time::Duration;

/// `git.verify_timeout` when no tier sets it.
pub const DEFAULT_VERIFY_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// `git.commit_message_timeout` when no tier sets it.
pub const DEFAULT_COMMIT_MESSAGE_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// The resolved keys. Each tier overrides per key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSettings {
    /// Empty disables verification.
    pub verify_command: String,
    /// `None` means no limit (`verify_timeout: 0`).
    pub verify_timeout: Option<Duration>,
    pub verify_parent_merges: bool,
    pub checkpoint_commits: bool,
    /// After a merge into the base checkout, or a follow-up's merge into its origin's branch that
    /// is already on origin, push the target branch to `origin` when that remote exists.
    pub push_after_merge: bool,
    pub verify_retries: i64,
    /// Empty means `block`.
    pub verify_on_failure: String,
    pub verify_fix_workflow: String,
    pub verify_fix_priority: String,
    pub commit_message_command: String,
    pub commit_message_timeout: Duration,
}

impl Default for GitSettings {
    fn default() -> GitSettings {
        GitSettings {
            verify_command: String::new(),
            verify_timeout: Some(DEFAULT_VERIFY_TIMEOUT),
            verify_parent_merges: true,
            checkpoint_commits: true,
            push_after_merge: true,
            verify_retries: 0,
            verify_on_failure: String::new(),
            verify_fix_workflow: String::new(),
            verify_fix_priority: String::new(),
            commit_message_command: String::new(),
            commit_message_timeout: DEFAULT_COMMIT_MESSAGE_TIMEOUT,
        }
    }
}

fn set_non_empty(target: &mut String, value: Option<&String>) {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        v.clone_into(target);
    }
}

impl GitSettings {
    /// Applies one tier's block; the first failing key, in the order below,
    /// is the error.
    pub(crate) fn apply(&mut self, git: &GitBlock) -> Result<(), String> {
        set_non_empty(&mut self.verify_command, git.verify_command.as_ref());
        if let Some(text) = git.verify_timeout.as_ref().map(|s| s.0.as_str()).filter(|t| !t.is_empty()) {
            self.verify_timeout = parse_verify_timeout(text)?;
        }
        if let Some(b) = git.verify_parent_merges {
            self.verify_parent_merges = b.0;
        }
        if let Some(b) = git.checkpoint_commits {
            self.checkpoint_commits = b.0;
        }
        if let Some(b) = git.push_after_merge {
            self.push_after_merge = b.0;
        }
        if let Some(n) = git.verify_retries {
            if n.0 < 0 {
                return Err(messages::invalid_verify_retries(n.0));
            }
            self.verify_retries = n.0;
        }
        check_failure_keys(git)?;
        set_non_empty(&mut self.verify_on_failure, git.verify_on_failure.as_ref());
        set_non_empty(&mut self.verify_fix_workflow, git.verify_fix_workflow.as_ref());
        set_non_empty(&mut self.verify_fix_priority, git.verify_fix_priority.as_ref());
        set_non_empty(&mut self.commit_message_command, git.commit_message_command.as_ref());
        if let Some(text) = git
            .commit_message_timeout
            .as_ref()
            .map(|s| s.0.as_str())
            .filter(|t| !t.is_empty())
        {
            self.commit_message_timeout = parse_commit_message_timeout(text)?;
        }
        Ok(())
    }

    /// The effective `verify_on_failure` mode.
    pub fn verify_on_failure(&self) -> &str {
        if self.verify_on_failure.is_empty() { "block" } else { &self.verify_on_failure }
    }
}

fn parse_verify_timeout(text: &str) -> Result<Option<Duration>, String> {
    let d = duration::parse(text).map_err(|e| messages::invalid_verify_timeout(text, &e))?;
    if d.0 < 0 {
        return Err(messages::invalid_verify_timeout(text, "must not be negative"));
    }
    Ok(d.positive())
}

fn parse_commit_message_timeout(text: &str) -> Result<Duration, String> {
    let d = duration::parse(text).map_err(|e| messages::invalid_commit_message_timeout(text, &e))?;
    d.positive()
        .ok_or_else(|| messages::invalid_commit_message_timeout(text, "must be positive"))
}

/// The `verify_on_failure` and `verify_fix_priority` enumerations.
fn check_failure_keys(git: &GitBlock) -> Result<(), String> {
    let mode = git.verify_on_failure.as_deref().unwrap_or_default();
    if !["", "block", "ignore", "fix_task"].contains(&mode) {
        return Err(messages::invalid_verify_on_failure(mode));
    }
    let priority = git.verify_fix_priority.as_deref().unwrap_or_default();
    if !["", "low", "medium", "high", "urgent"].contains(&priority) {
        return Err(messages::invalid_verify_fix_priority(priority));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{StrictBool, StrictInt, Scalar};

    #[test]
    fn defaults_and_overrides() {
        let mut g = GitSettings::default();
        assert_eq!(g.verify_timeout, Some(DEFAULT_VERIFY_TIMEOUT));
        assert_eq!(g.verify_on_failure(), "block");
        assert!(g.push_after_merge);
        g.apply(&GitBlock {
            verify_command: Some("make test".into()),
            verify_timeout: Some(Scalar("0".into())),
            verify_parent_merges: Some(StrictBool(false)),
            verify_retries: Some(StrictInt(2)),
            push_after_merge: Some(StrictBool(false)),
            commit_message_timeout: Some(Scalar("30s".into())),
            ..GitBlock::default()
        })
        .unwrap();
        assert_eq!(g.verify_command, "make test");
        assert_eq!(g.verify_timeout, None);
        assert!(!g.verify_parent_merges);
        assert_eq!(g.verify_retries, 2);
        assert!(!g.push_after_merge);
        assert_eq!(g.commit_message_timeout, Duration::from_secs(30));
        // An explicit zero overrides an inherited count.
        g.apply(&GitBlock { verify_retries: Some(StrictInt(0)), ..GitBlock::default() }).unwrap();
        assert_eq!(g.verify_retries, 0);
    }

    #[test]
    fn violations() {
        let fails = |b: GitBlock| GitSettings::default().apply(&b).unwrap_err();
        assert_eq!(
            fails(GitBlock { verify_timeout: Some(Scalar("-1s".into())), ..GitBlock::default() }),
            r#"invalid git.verify_timeout "-1s": must not be negative"#
        );
        assert!(fails(GitBlock { verify_timeout: Some(Scalar("nope".into())), ..GitBlock::default() })
            .starts_with(r#"invalid git.verify_timeout "nope": "#));
        assert_eq!(
            fails(GitBlock { commit_message_timeout: Some(Scalar("0s".into())), ..GitBlock::default() }),
            r#"invalid git.commit_message_timeout "0s": must be positive"#
        );
        assert_eq!(
            fails(GitBlock { verify_retries: Some(StrictInt(-1)), ..GitBlock::default() }),
            "invalid git.verify_retries -1: must not be negative"
        );
        assert_eq!(
            fails(GitBlock { verify_on_failure: Some("merge".into()), ..GitBlock::default() }),
            r#"git.verify_on_failure: invalid value "merge" (must be "block", "ignore", or "fix_task")"#
        );
        assert_eq!(
            fails(GitBlock { verify_fix_priority: Some("critical".into()), ..GitBlock::default() }),
            r#"git.verify_fix_priority: invalid value "critical" (must be "low", "medium", "high", or "urgent")"#
        );
    }
}
