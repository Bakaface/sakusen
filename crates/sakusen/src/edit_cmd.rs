//! `sakusen edit`.

use crate::cli::EditArgs;
use crate::{CliError, Ctx};
use client::Client;
use domain::instance;
use domain::task::Priority;
use proto::Request;
use std::io::Write;

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

/// Applies the given fields one at a time, in the order title, input,
/// context, priority; a failure keeps those already applied.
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
        ("context", args.context.as_str()),
        ("priority", args.priority.as_str()),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .collect();
    if fields.is_empty() {
        return Err(failed(
            "at least one field flag is required (--title, --input, --context, --priority)",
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
        Ok::<usize, CliError>(fields.len())
    })??;
    writeln!(out, "Task #{id} updated ({applied} field(s))")?;
    Ok(())
}
