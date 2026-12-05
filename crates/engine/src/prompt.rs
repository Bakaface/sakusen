//! Prompt placeholders.
//!
//! `{{dotted.path}}` with ASCII letters, digits, `_`, `.` and `-` is looked
//! up once; unknown placeholders stay verbatim and substituted values are
//! not scanned again.

use std::collections::BTreeMap;

/// Names that always resolve, empty when the context does not set them.
const KNOWN: [&str; 21] = [
    "now",
    "task.id",
    "task.title",
    "task.input",
    "task.summary",
    "task.slug",
    "task.branch",
    "task.images",
    "task.finalize",
    "git.base_branch",
    "git.target_branch",
    "git.repo_root",
    "git.verify_command",
    "branch.name",
    "branch.agent",
    "item.input",
    "item.slug",
    "item.title",
    "item.index",
    "conflict.files",
    "track.id",
];

/// More names that always resolve (split for readability).
const KNOWN_MORE: [&str; 7] = [
    "track.name",
    "track.context",
    "track.own_context",
    "loop.iteration",
    "loop.max_iterations",
    "task.worktree",
    "git.verify_applies",
];

/// The origin's fields on a follow-up.
const KNOWN_FOLLOW_UP: [&str; 6] = [
    "follow_up.id",
    "follow_up.title",
    "follow_up.input",
    "follow_up.summary",
    "follow_up.branch",
    "follow_up.status",
];

/// The fields of a task another prompt may reference.
#[derive(Debug, Default, Clone)]
pub struct TaskFields {
    pub title: String,
    pub branch: String,
    pub input: String,
    pub summary: String,
}

/// Placeholder values.
#[derive(Debug, Default, Clone)]
pub struct Vars {
    values: BTreeMap<String, String>,
    /// Step and branch outputs by name.
    steps: BTreeMap<String, String>,
    /// Tasks fetched for `{{tasks.<id>.<field>}}`; a missing ID renders empty.
    tasks: BTreeMap<i64, TaskFields>,
}

impl Vars {
    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        self.values.insert(name.to_owned(), value.into());
    }

    /// Records the output of a step or branch.
    pub fn set_step(&mut self, name: &str, output: impl Into<String>) {
        self.steps.insert(name.to_owned(), output.into());
    }

    /// Records a task for cross-task references.
    pub fn set_task(&mut self, id: i64, fields: TaskFields) {
        self.tasks.insert(id, fields);
    }

    /// The values a step's `summarization_prompt` sees: task, git and finalization values stay;
    /// step references and the image and track placeholders render empty and the loop values `0`.
    #[must_use]
    pub fn for_summarization(&self) -> Self {
        let mut v = self.clone();
        v.steps.clear();
        v.values.retain(|k, _| k != "task.images" && !k.starts_with("track."));
        v.set("loop.iteration", "0");
        v.set("loop.max_iterations", "0");
        v
    }

    fn step(&self, name: &str) -> &str {
        self.steps.get(name).map_or("", String::as_str)
    }

    fn get(&self, name: &str) -> Option<&str> {
        if let Some(v) = self.values.get(name) {
            return Some(v);
        }
        if KNOWN.contains(&name) || KNOWN_MORE.contains(&name) || KNOWN_FOLLOW_UP.contains(&name) {
            return Some("");
        }
        if let Some(rest) = name.strip_prefix("steps.") {
            return Some(self.step(rest.strip_suffix(".output").unwrap_or(rest)));
        }
        if name.starts_with("branches.") {
            return Some("");
        }
        if let Some(rest) = name.strip_prefix("tasks.") {
            return self.task_ref(rest);
        }
        None
    }

    /// `<id>.<field>`: malformed stays verbatim (`None`); an unsupported
    /// field or a missing task renders empty.
    fn task_ref(&self, rest: &str) -> Option<&str> {
        let (id, field) = rest.split_once('.')?;
        let id = id.parse::<i64>().ok().filter(|id| *id > 0)?;
        let Some(t) = self.tasks.get(&id) else {
            return Some("");
        };
        Some(match field {
            "title" => &t.title,
            "branch" => &t.branch,
            "input" => &t.input,
            "summary" => &t.summary,
            _ => "",
        })
    }
}

/// `{{track.context}}`: each track of the root-first chain with non-blank context as `## Track:
/// <name>`, a blank line and the trimmed context, separated by blank lines. Takes `(name, context)`
/// pairs.
pub fn format_track_chain<'a>(chain: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    chain
        .into_iter()
        .filter_map(|(name, context)| {
            let context = context.trim();
            (!context.is_empty()).then(|| format!("## Track: {name}\n\n{context}"))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Resolves only the `{{tasks.<id>.<field>}}` references in `text`, as a task's own input and
/// summary are before they are inlined.
pub fn render_task_refs(text: &str, vars: &Vars) -> String {
    replace(text, |name| if name.starts_with("tasks.") { vars.get(name) } else { None })
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Resolves every known placeholder in one pass.
pub fn render(template: &str, vars: &Vars) -> String {
    replace(template, |name| vars.get(name))
}

/// One left-to-right pass: each well-formed placeholder `lookup` knows is
/// replaced; everything else stays as written.
fn replace<'v>(template: &str, lookup: impl Fn(&str) -> Option<&'v str>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let (before, from) = rest.split_at(start);
        out.push_str(before);
        let inner = from.get(2..).unwrap_or_default();
        let resolved = inner.find("}}").and_then(|end| {
            let name = inner.get(..end)?;
            if name.is_empty() || !name.chars().all(is_name_char) {
                return None;
            }
            lookup(name).map(|v| (v, end + 4))
        });
        match resolved {
            Some((value, consumed)) => {
                out.push_str(value);
                rest = from.get(consumed..).unwrap_or_default();
            }
            None => {
                out.push_str("{{");
                rest = inner;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_known_and_keeps_unknown() {
        let mut v = Vars::default();
        v.set("task.id", "7");
        v.set_step("final-plan", "ctx {{task.id}}");
        assert_eq!(
            render(
                "a {{task.id}} {{steps.final-plan.output}} {{steps.final-plan}} {{nope}} {{ task.id }} {{branch.name}}|{{",
                &v
            ),
            "a 7 ctx {{task.id}} ctx {{task.id}} {{nope}} {{ task.id }} |{{"
        );
    }

    #[test]
    fn follow_up_names_are_known_and_not_rescanned() {
        let tpl = "[{{follow_up.id}}][{{follow_up.title}}][{{follow_up.input}}][{{follow_up.summary}}][{{follow_up.branch}}][{{follow_up.status}}][{{follow_up.nope}}]";
        assert_eq!(render(tpl, &Vars::default()), "[][][][][][][{{follow_up.nope}}]");
        let mut v = Vars::default();
        v.set("task.id", "9");
        for (name, value) in KNOWN_FOLLOW_UP.iter().zip(["4", "T", "in {{task.id}}", "sum", "b", "completed"]) {
            v.set(name, value);
        }
        assert_eq!(render(tpl, &v), "[4][T][in {{task.id}}][sum][b][completed][{{follow_up.nope}}]");
    }

    #[test]
    fn missing_step_references_render_empty() {
        let mut v = Vars::default();
        v.set_step("plan", "P");
        assert_eq!(render("[{{steps.later.output}}][{{steps.plan.context}}]", &v), "[][]");
    }

    #[test]
    fn removed_names_stay_verbatim() {
        let mut v = Vars::default();
        v.set_step("plan", "P");
        assert_eq!(
            render("[{{artifacts.plan}}][{{task.context}}][{{follow_up.context}}]", &v),
            "[{{artifacts.plan}}][{{task.context}}][{{follow_up.context}}]"
        );
    }

    #[test]
    fn summarization_view_drops_run_state() {
        let mut v = Vars::default();
        v.set("task.id", "3");
        v.set("loop.iteration", "2");
        v.set("track.context", "T");
        v.set_step("plan", "P");
        assert_eq!(
            render("{{task.id}}[{{steps.plan.output}}][{{loop.iteration}}][{{track.context}}]", &v.for_summarization()),
            "3[][0][]"
        );
    }

    #[test]
    fn track_chain_skips_blank_contexts() {
        let chain = [("root", " root ctx \n"), ("blank", "  "), ("leaf", "leaf")];
        assert_eq!(format_track_chain(chain), "## Track: root\n\nroot ctx\n\n## Track: leaf\n\nleaf");
        assert_eq!(format_track_chain([("x", "")]), "");
    }

    #[test]
    fn task_refs() {
        let mut v = Vars::default();
        v.set_task(1, TaskFields { title: "T {{tasks.1.input}}".into(), ..TaskFields::default() });
        assert_eq!(
            render("{{tasks.1.title}}|{{tasks.abc.title}}|{{tasks.0.title}}|{{tasks.1}}|[{{tasks.1.status}}][{{tasks.9.title}}][{{tasks.1.title.x}}]", &v),
            "T {{tasks.1.input}}|{{tasks.abc.title}}|{{tasks.0.title}}|{{tasks.1}}|[][][]"
        );
        assert_eq!(render_task_refs("{{task.id}} {{tasks.1.title}}", &v), "{{task.id}} T {{tasks.1.input}}");
        v.set_task(2, TaskFields { summary: "S".into(), ..TaskFields::default() });
        assert_eq!(render("[{{tasks.2.summary}}][{{tasks.2.context}}]", &v), "[S][]");
        v.set("task.summary", "TS");
        v.set("follow_up.summary", "FS");
        assert_eq!(render("{{task.summary}} {{follow_up.summary}}", &v), "TS FS");
    }
}
