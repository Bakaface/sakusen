//! Task status, priority, and the title, slug and project-name rules.

use std::fmt;
use std::path::Path;

/// A task's stored status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Pending,
    Init,
    Running,
    AwaitingApproval,
    AwaitingChildren,
    Tmux,
    Finalizing,
    Summarizing,
    SummarizingStep,
    MergeBlocked,
    ResolvingConflicts,
    Completed,
    Failed,
    MergeFailed,
}

impl Status {
    pub const ALL: [Status; 14] = [
        Status::Pending,
        Status::Init,
        Status::Running,
        Status::AwaitingApproval,
        Status::AwaitingChildren,
        Status::Tmux,
        Status::Finalizing,
        Status::Summarizing,
        Status::SummarizingStep,
        Status::MergeBlocked,
        Status::ResolvingConflicts,
        Status::Completed,
        Status::Failed,
        Status::MergeFailed,
    ];

    /// The stored and wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Init => "init",
            Status::Running => "running",
            Status::AwaitingApproval => "awaiting-approval",
            Status::AwaitingChildren => "awaiting-children",
            Status::Tmux => "tmux",
            Status::Finalizing => "finalizing",
            Status::Summarizing => "summarizing",
            Status::SummarizingStep => "summarizing_step",
            Status::MergeBlocked => "merge-blocked",
            Status::ResolvingConflicts => "resolving-conflicts",
            Status::Completed => "completed",
            Status::Failed => "failed",
            Status::MergeFailed => "merge-failed",
        }
    }

    /// Parses a stored spelling.
    pub fn parse(s: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|st| st.as_str() == s)
    }

    /// `completed`, `failed` and `merge-failed`.
    pub fn is_terminal(self) -> bool {
        matches!(self, Status::Completed | Status::Failed | Status::MergeFailed)
    }

    /// `finalizing`, `summarizing`, `summarizing_step`, `merge-blocked` and
    /// `resolving-conflicts`.
    pub fn is_phase(self) -> bool {
        matches!(
            self,
            Status::Finalizing
                | Status::Summarizing
                | Status::SummarizingStep
                | Status::MergeBlocked
                | Status::ResolvingConflicts
        )
    }

    /// Claimed by the engine and not terminal.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Status::Running | Status::AwaitingApproval | Status::AwaitingChildren | Status::Tmux
        ) || self.is_phase()
    }

    /// Whether an ordinary status write may move from `self` to `to`. Force and
    /// resume resets are separate operations.
    pub fn can_move_to(self, to: Status) -> bool {
        if self == to {
            return true;
        }
        let phase_or_terminal = to.is_phase() || to.is_terminal();
        match self {
            Status::Init => matches!(to, Status::Pending | Status::Tmux | Status::Failed),
            Status::Pending => matches!(to, Status::Running | Status::Failed),
            Status::Running => {
                matches!(to, Status::AwaitingApproval | Status::Tmux | Status::AwaitingChildren) || phase_or_terminal
            }
            Status::AwaitingApproval | Status::Tmux => to == Status::Running || phase_or_terminal,
            Status::AwaitingChildren => to == Status::Pending || phase_or_terminal,
            Status::Finalizing
            | Status::Summarizing
            | Status::SummarizingStep
            | Status::MergeBlocked
            | Status::ResolvingConflicts => to.is_active() || to.is_terminal(),
            Status::Completed => to == Status::Tmux,
            Status::MergeFailed => matches!(to, Status::Tmux | Status::Finalizing),
            Status::Failed => false,
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A task priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Medium,
    High,
    Urgent,
}

impl Priority {
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Medium => "medium",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }

    /// Parses one of the four valid spellings.
    pub fn parse(s: &str) -> Option<Priority> {
        [Priority::Low, Priority::Medium, Priority::High, Priority::Urgent]
            .into_iter()
            .find(|p| p.as_str() == s)
    }
}

impl fmt::Display for Priority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The longest title in bytes.
pub const MAX_TITLE_LENGTH: usize = 80;
/// The mark that ends a title cut to `MAX_TITLE_LENGTH`.
const TITLE_ELLIPSIS: char = '…';
/// The longest slug in bytes.
pub const MAX_SLUG_LENGTH: usize = 24;

/// Truncates to at most `max` bytes, dropping a character the cut would
/// split.
fn cut_bytes(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or(s)
}

/// The title derived from text: first line, tabs as spaces, other control
/// characters dropped, whitespace collapsed. A longer title is cut to fit 80
/// bytes with a trailing `…`, back to a word boundary past half, so a cut never
/// reads as a whole title.
pub fn sanitize_title(text: &str) -> String {
    let first = text.split(['\n', '\r']).next().unwrap_or("");
    let cleaned: String = first
        .chars()
        .filter_map(|c| match c {
            '\t' => Some(' '),
            c if c >= ' ' => Some(c),
            _ => None,
        })
        .collect();
    let mut title = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.len() > MAX_TITLE_LENGTH {
        let budget = MAX_TITLE_LENGTH - TITLE_ELLIPSIS.len_utf8();
        let cut = cut_bytes(&title, budget);
        let cut = match cut.rfind(' ') {
            Some(idx) if idx > budget / 2 => cut.get(..idx).unwrap_or(cut),
            _ => cut,
        };
        title = format!("{}{TITLE_ELLIPSIS}", cut.trim_end());
    }
    title
}

/// Kebab-case slug of at most 24 bytes.
pub fn slugify(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut s = String::with_capacity(lower.len());
    let mut in_run = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            s.push(c);
            in_run = false;
        } else if !in_run {
            s.push('-');
            in_run = true;
        }
    }
    let mut s = s.trim_matches('-').to_owned();
    if s.len() > MAX_SLUG_LENGTH {
        // The slug is ASCII, so byte offsets are char boundaries.
        let mut cut = s.get(..MAX_SLUG_LENGTH).unwrap_or(&s);
        if s.as_bytes().get(MAX_SLUG_LENGTH) != Some(&b'-')
            && let Some(idx) = cut.rfind('-').filter(|&i| i > MAX_SLUG_LENGTH / 2)
        {
            cut = cut.get(..idx).unwrap_or(cut);
        }
        s = cut.trim_end_matches('-').to_owned();
    }
    s
}

/// A task's branch from its own `branch_name` template, or from the project's
/// `git.branch_template` when it has none. The task's template also knows
/// `{{task.id}}`, `{{task.title}}` and `{{task.slug}}`. Substitution is plain
/// text; unknown placeholders stay as written.
pub fn render_branch(task_template: &str, project_template: &str, id: i64, slug: &str, title: &str) -> String {
    let id = id.to_string();
    if task_template.is_empty() {
        return project_template
            .replace("{{task_id}}", &id)
            .replace("{{task_slug}}", slug);
    }
    task_template
        .replace("{{task_id}}", &id)
        .replace("{{task_slug}}", slug)
        .replace("{{task.id}}", &id)
        .replace("{{task.title}}", title)
        .replace("{{task.slug}}", slug)
}

/// A `{{tasks.<id>.<field>}}` reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRef {
    pub id: i64,
    pub field: String,
    /// The placeholder as written.
    pub raw: String,
}

/// Fields a task reference may name.
pub const TASK_REF_FIELDS: [&str; 4] = ["title", "branch", "input", "context"];

/// Every well-formed task reference in `text`: a positive numeric ID and
/// a field with no further dots.
pub fn extract_task_refs(text: &str) -> Vec<TaskRef> {
    let mut refs = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = rest.get(start + 2..).unwrap_or_default();
        let Some(end) = after.find("}}") else { break };
        let key = after.get(..end).unwrap_or_default();
        let valid = !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if !valid {
            rest = after;
            continue;
        }
        if let Some((id, field)) = key.strip_prefix("tasks.").and_then(|r| r.split_once('.'))
            && !field.contains('.')
            && let Ok(id) = id.parse::<i64>()
            && id > 0
        {
            refs.push(TaskRef {
                id,
                field: field.to_owned(),
                raw: format!("{{{{{key}}}}}"),
            });
        }
        rest = after.get(end + 2..).unwrap_or_default();
    }
    refs
}

/// Conventional commit types.
const COMMIT_TYPES: [&str; 11] = [
    "feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert",
];

/// Whether `title` already reads `<type>[(<scope>)][!]: <text>`.
fn is_conventional(title: &str) -> bool {
    let Some(colon) = title.find(": ") else { return false };
    let head = title.get(..colon).unwrap_or_default();
    let head = head.strip_suffix('!').unwrap_or(head);
    let ty = match head.find('(') {
        Some(open) if head.ends_with(')') => head.get(..open).unwrap_or_default(),
        Some(_) => return false,
        None => head,
    };
    COMMIT_TYPES.contains(&ty)
}

/// The commit message derived from a task title.
pub fn commit_message(title: &str) -> String {
    if is_conventional(title) {
        return title.to_owned();
    }
    const PREFIXES: [(&str, &str); 12] = [
        ("fix", "fix"),
        ("bugfix", "fix"),
        ("repair", "fix"),
        ("refactor", "refactor"),
        ("rework", "refactor"),
        ("restructure", "refactor"),
        ("test", "test"),
        ("document", "docs"),
        ("style", "style"),
        ("optimize", "perf"),
        ("revert", "revert"),
        ("", "feat"),
    ];
    let (ty, rest) = title
        .split_once(' ')
        .and_then(|(word, rest)| {
            PREFIXES
                .iter()
                .find(|(w, _)| !w.is_empty() && word.eq_ignore_ascii_case(w))
                .map(|(_, ty)| (*ty, rest))
        })
        .unwrap_or(("feat", title));
    let mut chars = rest.chars();
    let lowered: String = match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    };
    format!("{ty}: {lowered}")
}

/// The `n`th candidate for a held slug: `<slug>-<n>` shortened to fit
/// [`MAX_SLUG_LENGTH`], with dashes left at the cut removed.
pub fn suffixed_slug(slug: &str, n: u32) -> String {
    let suffix = format!("-{n}");
    let room = MAX_SLUG_LENGTH.saturating_sub(suffix.len());
    let base = cut_bytes(slug, room).trim_end_matches('-');
    format!("{base}{suffix}")
}

/// A worktree's directory name: the branch with every `/` as `-`.
pub fn worktree_dir_name(branch: &str) -> String {
    branch.replace('/', "-")
}

/// Project or tmux name with `.` replaced by `_`.
pub fn sanitize_name(name: &str) -> String {
    name.replace('.', "_")
}

/// The names a task's tmux session may have: `<prefix><id>-<slug>` with the
/// slug cleaned by [`slugify`], then the legacy bare `<prefix><id>` when that
/// differs.
pub fn tmux_session_names(project_name: &str, task_id: i64, slug: &str) -> Vec<String> {
    let bare = format!("{}{task_id}", crate::instance::tmux_session_prefix(&sanitize_name(project_name)));
    let slug = slugify(slug);
    if slug.is_empty() {
        vec![bare]
    } else {
        vec![format!("{bare}-{slug}"), bare]
    }
}

/// The task ID a session of `project_name` encodes: the digits between the
/// project's prefix and the next `-`. A session
/// that only shares the prefix, such as `<project>-em`, has none.
pub fn tmux_session_task_id(project_name: &str, session: &str) -> Option<i64> {
    let rest = session.strip_prefix(&crate::instance::tmux_session_prefix(&sanitize_name(project_name)))?;
    let id = match rest.find('-') {
        Some(i) if i > 0 => rest.get(..i)?,
        _ => rest,
    };
    id.parse().ok()
}

/// A project's name: its directory's base name, sanitized.
pub fn project_name_from_path(path: &Path) -> String {
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    sanitize_name(&base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_round_trip() {
        for st in Status::ALL {
            assert_eq!(Status::parse(st.as_str()), Some(st));
        }
        assert_eq!(Status::parse("bogus"), None);
    }

    #[test]
    fn transitions() {
        assert!(Status::Pending.can_move_to(Status::Running));
        assert!(Status::Running.can_move_to(Status::Finalizing));
        assert!(Status::Finalizing.can_move_to(Status::Completed));
        assert!(!Status::Completed.can_move_to(Status::Running));
        assert!(!Status::Running.can_move_to(Status::Pending));
        assert!(!Status::Pending.can_move_to(Status::Tmux));
        assert!(!Status::AwaitingChildren.can_move_to(Status::Running));
        assert!(!Status::Failed.can_move_to(Status::Pending));
        assert!(Status::Failed.can_move_to(Status::Failed));
    }

    #[test]
    fn branches_and_suffixes() {
        assert_eq!(render_branch("", "s/{{task_id}}-{{task_slug}}", 7, "fix", "T"), "s/7-fix");
        assert_eq!(render_branch("b/{{task.id}}-{{task.title}}-{{x}}", "p", 7, "fix", "T"), "b/7-T-{{x}}");
        assert_eq!(suffixed_slug("abcdefghij-klmnopqrstuvw", 2), "abcdefghij-klmnopqrstu-2");
        assert_eq!(suffixed_slug("fix", 3), "fix-3");
        assert_eq!(worktree_dir_name("a/b"), "a-b");
        let refs = extract_task_refs("x {{tasks.3.title}} {{tasks.0.title}} {{tasks.4}} {{tasks.5.a.b}} {{tasks.9.nope}}");
        assert_eq!(
            refs.iter().map(|r| (r.id, r.field.as_str(), r.raw.as_str())).collect::<Vec<_>>(),
            vec![(3, "title", "{{tasks.3.title}}"), (9, "nope", "{{tasks.9.nope}}")]
        );
        assert_eq!(commit_message("Fix the login bug"), "fix: the login bug");
        assert_eq!(commit_message("Add widget"), "feat: add widget");
        assert_eq!(commit_message("fix(ui)!: keep"), "fix(ui)!: keep");
        assert_eq!(commit_message("Document API"), "docs: aPI");
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Hello, World!"), "hello-world");
        assert_eq!(slugify("--a--b--"), "a-b");
        assert_eq!(slugify("title-0"), "title-0");
        // Cut mid-word trims back to the last dash past half.
        assert_eq!(slugify("implement the frobnicator quickly"), "implement-the");
        // Cut on a boundary keeps the whole last word.
        assert_eq!(slugify("abcdefghij abcdefghij ab cd"), "abcdefghij-abcdefghij-ab");
    }

    #[test]
    fn titles() {
        assert_eq!(sanitize_title("  a\tb  c \nsecond"), "a b c");
        assert_eq!(sanitize_title("x\u{1}y"), "xy");
        let long = "word ".repeat(30);
        let t = sanitize_title(&long);
        assert!(t.len() <= MAX_TITLE_LENGTH && t.ends_with("word…"), "{t:?}");
        assert_eq!(sanitize_title(&"a".repeat(80)), "a".repeat(80));
        assert_eq!(sanitize_title(&format!("{}é tail", "a".repeat(79))), format!("{}…", "a".repeat(77)));
    }

    #[test]
    fn project_names() {
        assert_eq!(project_name_from_path(Path::new("/x/.pai")), "_pai");
        assert_eq!(project_name_from_path(Path::new("/x/repo")), "repo");
    }
}
