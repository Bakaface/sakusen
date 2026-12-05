//! Action verbs typed at the command line:
//! `:stop 3`, `:edit 3 title=x` and the rest. A verb is parsed and checked
//! in [`parse`], then run against the daemon by the loop through [`run`].

use crate::service::Service;
use domain::text::quote;
use proto::task::TaskInfo;
use proto::wire::Request;
use std::path::Path;

/// The registered verb names (`internal/action`).
const VERBS: [&str; 14] = [
    "stop",
    "retry",
    "retry-merge",
    "revert",
    "delete",
    "detach",
    "attach-branch",
    "continue",
    "edit",
    "depends-on",
    "create",
    "cleanup",
    "logs",
    "validate",
];

const PRIORITIES: [&str; 4] = ["low", "medium", "high", "urgent"];

/// A parsed and checked verb.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    Stop(i64),
    Retry(i64),
    RetryMerge(i64),
    Revert(i64),
    Delete(i64),
    Detach(i64),
    AttachBranch(i64),
    Continue { id: i64, workflow: String, prompt: String },
    /// The fields to set, in the order title, input, summary, priority.
    Edit { id: i64, fields: Vec<(&'static str, String)> },
    DependsOn { id: i64, blocked_by: i64, add: bool },
    Cleanup(i64),
    Logs { id: i64, tail: i64 },
    Validate(String),
}

/// What a verb did: a status message, the task to update in place and the
/// tasks to drop from the list.
#[derive(Debug, Default)]
pub(crate) struct Done {
    pub(crate) message: String,
    pub(crate) task: Option<TaskInfo>,
    pub(crate) removed: Vec<i64>,
}

/// The verb name and its argument text when `input` is a verb alone or a
/// verb, a space and arguments.
pub(crate) fn split(input: &str) -> Option<(&'static str, &str)> {
    let input = input.trim();
    VERBS.iter().find_map(|&verb| {
        if input == verb {
            return Some((verb, ""));
        }
        let rest = input.strip_prefix(verb)?.strip_prefix(' ')?;
        Some((verb, rest.trim()))
    })
}

/// Whether the verb needs a daemon connection.
pub(crate) fn needs_daemon(verb: &str) -> bool {
    verb != "validate"
}

fn task_id(raw: &str) -> Result<i64, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("expected a task id".to_owned());
    }
    raw.parse::<i64>().map_err(|_| format!("invalid task id {}", quote(raw)))
}

fn positive(id: i64) -> Result<i64, String> {
    if id <= 0 {
        return Err("task id is required".to_owned());
    }
    Ok(id)
}

/// Parses and checks a verb's arguments.
pub(crate) fn parse(verb: &str, raw: &str) -> Result<Verb, String> {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    let verb = match verb {
        "stop" => Verb::Stop(positive(task_id(raw)?)?),
        "retry" => Verb::Retry(positive(task_id(raw)?)?),
        "retry-merge" => Verb::RetryMerge(positive(task_id(raw)?)?),
        "revert" => Verb::Revert(positive(task_id(raw)?)?),
        "delete" => Verb::Delete(positive(task_id(raw)?)?),
        "detach" => Verb::Detach(positive(task_id(raw)?)?),
        "attach-branch" => Verb::AttachBranch(positive(task_id(raw)?)?),
        "continue" => {
            let Some(first) = parts.first() else {
                return Err("expected: continue <task-id> [workflow]".to_owned());
            };
            let id = task_id(first)?;
            let workflow = parts.get(1).map(|w| (*w).to_owned()).unwrap_or_default();
            let prompt = parts.get(2..).map(|p| p.join(" ")).unwrap_or_default();
            Verb::Continue { id: positive(id)?, workflow, prompt }
        }
        "edit" => parse_edit(&parts)?,
        "depends-on" => {
            let (Some(first), Some(second)) = (parts.first(), parts.get(1)) else {
                return Err("expected: depends-on <task-id> <blocked-by-id> [add|remove]".to_owned());
            };
            let id = task_id(first)?;
            let blocked_by = task_id(second)?;
            let direction = parts.get(2).copied().unwrap_or("add");
            positive(id)?;
            if blocked_by <= 0 {
                return Err("blocked-by id is required".to_owned());
            }
            if id == blocked_by {
                return Err("a task cannot depend on itself".to_owned());
            }
            if !matches!(direction, "add" | "remove") {
                return Err(format!("invalid direction {} (allowed: add, remove)", quote(direction)));
            }
            Verb::DependsOn { id, blocked_by, add: direction == "add" }
        }
        // The command line has no project path to create in, so `create`
        // always fails its check.
        "create" => {
            if raw.trim().is_empty() {
                return Err("expected: create <input>".to_owned());
            }
            return Err("project path is required".to_owned());
        }
        "cleanup" => {
            let id = if raw.is_empty() { 0 } else { task_id(raw)? };
            if id < 0 {
                return Err("task id must be >= 0".to_owned());
            }
            Verb::Cleanup(id)
        }
        "logs" => {
            let Some(first) = parts.first() else {
                return Err("expected: logs <task-id> [tail]".to_owned());
            };
            let id = task_id(first)?;
            let tail = match parts.get(1) {
                Some(t) => t.parse::<i64>().ok().filter(|n| *n >= 0).ok_or_else(|| format!("invalid tail {}", quote(t)))?,
                None => 0,
            };
            Verb::Logs { id: positive(id)?, tail }
        }
        "validate" => Verb::Validate(raw.trim().to_owned()),
        _ => return Err("unknown action".to_owned()),
    };
    Ok(verb)
}

/// `edit <id> <field>=<value>...`; a later value for a field wins.
fn parse_edit(parts: &[&str]) -> Result<Verb, String> {
    let [first, pairs @ ..] = parts else {
        return Err("expected: edit <task-id> <field>=<value>".to_owned());
    };
    if pairs.is_empty() {
        return Err("expected: edit <task-id> <field>=<value>".to_owned());
    }
    let id = task_id(first)?;
    let mut values: [Option<String>; 4] = Default::default();
    const FIELDS: [&str; 4] = ["title", "input", "summary", "priority"];
    for kv in pairs {
        let Some((key, value)) = kv.split_once('=').filter(|(k, _)| !k.is_empty()) else {
            return Err(format!("expected field=value, got {}", quote(kv)));
        };
        let Some(slot) = FIELDS.iter().position(|f| *f == key) else {
            return Err(format!("unknown field {} (allowed: title, input, summary, priority)", quote(key)));
        };
        if let Some(v) = values.get_mut(slot) {
            *v = Some(value.to_owned());
        }
    }
    positive(id)?;
    if let Some(Some(p)) = values.get(3)
        && !PRIORITIES.contains(&p.as_str())
    {
        return Err(format!("invalid priority {} (allowed: low, medium, high, urgent)", quote(p)));
    }
    let fields = FIELDS.iter().zip(values).filter_map(|(f, v)| v.map(|v| (*f, v))).collect();
    Ok(Verb::Edit { id, fields })
}

/// Runs a verb; the error carries the CLI's wording.
pub(crate) fn run(service: &Service, verb: Verb) -> Result<Done, String> {
    let task = |req: Request, prefix: String, message: String| -> Result<Done, String> {
        let task = service.task_request(req).map_err(|e| format!("{prefix}: {e}"))?;
        Ok(Done { message, task, removed: Vec::new() })
    };
    match verb {
        Verb::Stop(id) => task(Request::StopTask { task_id: id }, format!("stop task {id}"), format!("Stopped task {id}")),
        Verb::Retry(id) => task(
            Request::RetryTask { task_id: id, step_name: String::new(), resume: false },
            format!("retry task {id}"),
            format!("Task #{id} reset for retry"),
        ),
        Verb::RetryMerge(id) => task(
            Request::RetryMerge { task_id: id },
            format!("retry merge of task {id}"),
            format!("Task #{id} retrying merge"),
        ),
        Verb::Revert(id) => {
            task(Request::RevertTask { task_id: id }, format!("revert task {id}"), format!("Task #{id} reverted"))
        }
        Verb::Delete(id) => {
            service.task_request(Request::DeleteTask { task_id: id }).map_err(|e| format!("delete task {id}: {e}"))?;
            Ok(Done { message: format!("Task #{id} deleted"), task: None, removed: vec![id] })
        }
        Verb::Detach(id) => task(
            Request::DetachBranch { task_id: id },
            format!("detach task {id}"),
            format!("Branch detached from task #{id} worktree"),
        ),
        Verb::AttachBranch(id) => task(
            Request::AttachBranch { task_id: id },
            format!("attach branch on task {id}"),
            format!("Branch reattached to task #{id} worktree"),
        ),
        Verb::Continue { id, workflow, prompt } => {
            let message = if workflow.is_empty() {
                format!("Continue session started for task #{id}")
            } else {
                format!("Task #{id} continuing with workflow {}", quote(&workflow))
            };
            let req = Request::ContinueTask { task_id: id, workflow, prompt, terminal_only: false };
            task(req, format!("continue task {id}"), message)
        }
        Verb::Edit { id, fields } => {
            let mut done = Done::default();
            let count = fields.len();
            for (field, value) in fields {
                let (req, prefix) = if field == "priority" {
                    (Request::UpdatePriority { task_id: id, priority: value }, format!("update priority on task {id}"))
                } else {
                    let req = Request::UpdateField { task_id: id, field: field.to_owned(), value };
                    (req, format!("update {field} on task {id}"))
                };
                done.task = service.task_request(req).map_err(|e| format!("{prefix}: {e}"))?;
            }
            done.message = format!("Task #{id} updated ({count} field(s))");
            Ok(done)
        }
        Verb::DependsOn { id, blocked_by, add } => {
            let action = if add { "add" } else { "remove" }.to_owned();
            let message = if add {
                format!("Task #{id} now blocked by #{blocked_by}")
            } else {
                format!("Task #{id} no longer blocked by #{blocked_by}")
            };
            task(Request::UpdateDependency { task_id: id, blocked_by, action }, format!("update dependency for task {id}"), message)
        }
        Verb::Cleanup(id) => {
            let (count, tasks) = service.cleanup(id).map_err(|e| format!("cleanup: {e}"))?;
            let message = match (id, count) {
                (0, 0) => "Nothing to clean up".to_owned(),
                (0, n) => format!("Cleaned up {n} task(s)"),
                (id, 0) => format!("Nothing to clean up for task #{id}"),
                (id, _) => format!("Cleaned up task #{id}"),
            };
            Ok(Done { message, task: None, removed: tasks.iter().map(|t| t.id).collect() })
        }
        Verb::Logs { id, tail } => {
            let lines = service.tail_logs(id, tail).map_err(|e| format!("get logs for task {id}: {e}"))?;
            let message = if lines.is_empty() { "No logs available".to_owned() } else { lines.join("\n") };
            Ok(Done { message, ..Done::default() })
        }
        Verb::Validate(path) => validate(&path).map(|message| Done { message, ..Done::default() }),
    }
}

/// `validate [path]`: the named file, else the working directory's
/// project file, checked with the merged configuration.
fn validate(arg: &str) -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let path = if arg.is_empty() {
        let candidate = cwd.join(domain::instance::PROJECT_CONFIG_FILE);
        if !candidate.exists() {
            return Err(format!("no .sakusen.yml found in {} — pass a path explicitly", cwd.display()));
        }
        candidate
    } else {
        let abs = cwd.join(Path::new(arg));
        if !abs.exists() {
            return Err(format!("config file not found: {}", abs.display()));
        }
        abs
    };
    let shown = path.display();
    let env = domain::instance::Env::from_process();
    let diagnostics =
        config::diagnose(&env, &path, config::Scope::Merged).map_err(|e| format!("{shown}: {e}"))?;
    let mut out = String::new();
    for d in &diagnostics {
        out.push_str(&format!("{shown}: {}: {}\n", d.severity, d.message));
    }
    out.push_str(&format!("{shown} is valid"));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_verbs_literally() {
        assert_eq!(split("stop 3"), Some(("stop", "3")));
        assert_eq!(split("stop"), Some(("stop", "")));
        assert_eq!(split("retry-merge 2"), Some(("retry-merge", "2")));
        assert_eq!(split("stopx 3"), None);
        assert_eq!(split("Stop 3"), None);
    }

    #[test]
    fn parses_arguments() {
        assert_eq!(parse("stop", ""), Err("expected a task id".to_owned()));
        assert_eq!(parse("stop", "abc"), Err("invalid task id \"abc\"".to_owned()));
        assert_eq!(parse("stop", "0"), Err("task id is required".to_owned()));
        assert_eq!(
            parse("edit", "3 title=a priority=high title=b"),
            Ok(Verb::Edit { id: 3, fields: vec![("title", "b".to_owned()), ("priority", "high".to_owned())] })
        );
        assert!(parse("edit", "3 priority=meh").is_err());
        assert_eq!(parse("edit", "3 summary=s"), Ok(Verb::Edit { id: 3, fields: vec![("summary", "s".to_owned())] }));
        assert_eq!(
            parse("edit", "3 context=s"),
            Err("unknown field \"context\" (allowed: title, input, summary, priority)".to_owned())
        );
        assert_eq!(parse("depends-on", "2 2"), Err("a task cannot depend on itself".to_owned()));
        assert_eq!(parse("cleanup", ""), Ok(Verb::Cleanup(0)));
    }
}
