//! `sakusen edit`.

use crate::cli::EditArgs;
use crate::{CliError, Ctx};
use client::Client;
use domain::instance;
use domain::task::Priority;
use proto::Request;
use std::collections::BTreeMap;
use std::io::Write;

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

/// The `--step-context` values as a step-to-text map, each split on
/// its first `=`.
fn parse_step_context(values: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for value in values {
        let Some((step, text)) = value.split_once('=').filter(|(step, _)| !step.is_empty()) else {
            return Err(format!(
                "invalid --step-context value {}: expected <step>=<text>",
                domain::text::quote(value)
            ));
        };
        if map.insert(step.to_owned(), text.to_owned()).is_some() {
            return Err(format!(
                "--step-context names step {} more than once",
                domain::text::quote(step)
            ));
        }
    }
    Ok(map)
}

/// Applies the given fields one at a time, in the order title, input,
/// summary, priority, step contexts; a failure keeps those already
/// applied.
pub fn edit(ctx: &Ctx, args: &EditArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id: i64 = args
        .task_id
        .parse()
        .map_err(|_| failed(format!("invalid task ID: {}", args.task_id)))?;
    if id <= 0 {
        return Err(failed("task id is required"));
    }
    let fields: Vec<(&str, &str)> = [
        ("title", args.title.as_str()),
        ("input", args.input.as_str()),
        ("summary", args.summary.as_str()),
        ("priority", args.priority.as_str()),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .collect();
    let step_contexts = parse_step_context(&args.step_context).map_err(failed)?;
    if fields.is_empty() && step_contexts.is_empty() {
        return Err(failed(
            "at least one field flag is required (--title, --input, --summary, --priority, --step-context)",
        ));
    }
    if !args.priority.is_empty() && Priority::parse(&args.priority).is_none() {
        return Err(failed(format!(
            "invalid priority {} (allowed: low, medium, high, urgent)",
            domain::text::quote(&args.priority)
        )));
    }
    let applied = crate::block_on(async {
        let client = Client::connect(&instance::socket_path(&ctx.env))
            .await
            .map_err(|e| failed(format!("failed to connect to daemon: {e}")))?;
        for (field, value) in &fields {
            let req = if *field == "priority" {
                Request::UpdatePriority {
                    task_id: id,
                    priority: (*value).to_owned(),
                }
            } else {
                Request::UpdateField {
                    task_id: id,
                    field: (*field).to_owned(),
                    value: (*value).to_owned(),
                }
            };
            client
                .request(req)
                .await
                .map_err(|e| failed(format!("update {field} on task {id}: {e}")))?;
        }
        let mut applied = fields.len();
        if !step_contexts.is_empty() {
            client
                .request(Request::UpdateStepContext { task_id: id, entries: step_contexts })
                .await
                .map_err(|e| failed(format!("update step_context on task {id}: {e}")))?;
            applied += 1;
        }
        Ok::<usize, CliError>(applied)
    })??;
    writeln!(out, "Task #{id} updated ({applied} field(s))")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_step_context;
    use std::collections::BTreeMap;

    fn parse(values: &[&str]) -> Result<BTreeMap<String, String>, String> {
        parse_step_context(&values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn splits_on_the_first_equals() {
        let map = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        assert_eq!(parse(&["a=b"]), Ok(map(&[("a", "b")])));
        assert_eq!(parse(&["a="]), Ok(map(&[("a", "")])));
        assert_eq!(parse(&["a=b=c", "d=e"]), Ok(map(&[("a", "b=c"), ("d", "e")])));
    }

    #[test]
    fn rejects_malformed_and_repeated_steps() {
        assert_eq!(parse(&["ab"]).unwrap_err(), "invalid --step-context value \"ab\": expected <step>=<text>");
        assert_eq!(parse(&["=x"]).unwrap_err(), "invalid --step-context value \"=x\": expected <step>=<text>");
        assert_eq!(parse(&["a=1", "a=2"]).unwrap_err(), "--step-context names step \"a\" more than once");
    }
}
