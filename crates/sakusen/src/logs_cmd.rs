//! `sakusen logs`, `sakusen step-context` and
//! `sakusen publish-items`.

use crate::cli::{LogsArgs, PublishItemsArgs, StepContextArgs};
use crate::{CliError, Ctx};
use client::Client;
use domain::text::quote;
use domain::instance;
use proto::{Reply, Request};
use std::io::Write;

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

fn parse_id(arg: &str) -> Result<i64, CliError> {
    arg.parse().map_err(|_| failed(format!("invalid task ID: {arg}")))
}

async fn connect(ctx: &Ctx) -> Result<Client, CliError> {
    Client::connect(&instance::socket_path(&ctx.env))
        .await
        .map_err(|e| failed(format!("failed to connect to daemon: {e}")))
}

/// A one-time snapshot of a task's log.
pub fn logs(ctx: &Ctx, args: &LogsArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    let lines = crate::block_on(async {
        let client = connect(ctx).await?;
        if id <= 0 {
            return Err(failed("task id is required"));
        }
        if args.tail < 0 {
            return Err(failed("tail must be >= 0"));
        }
        match client.request(Request::GetLogs { task_id: id, tail: args.tail, offset: 0 }).await {
            Ok(Reply::Logs { lines, .. }) => Ok(lines),
            Ok(_) => Err(failed(format!(
                "get logs for task {id}: {}",
                proto::messages::UNEXPECTED_REPLY
            ))),
            Err(e) => Err(failed(format!("get logs for task {id}: {e}"))),
        }
    })??;
    if lines.is_empty() {
        writeln!(out, "No logs available")?;
    } else {
        writeln!(out, "{}", lines.join("\n"))?;
    }
    Ok(())
}

/// Prints one saved step context byte for byte, or all as JSON.
pub fn step_context(ctx: &Ctx, args: &StepContextArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    if args.step.is_empty() && !args.all {
        return Err(failed("either --step <name> or --all is required"));
    }
    if !args.step.is_empty() && args.all {
        return Err(failed("--step and --all are mutually exclusive"));
    }
    let contexts = crate::block_on(async {
        let client = connect(ctx).await?;
        if let Err(e) = client.request(Request::GetTask { task_id: id }).await {
            return Err(failed(format!("task #{id} not found: {e}")));
        }
        match client.request(Request::GetStepContexts { task_id: id }).await {
            Ok(Reply::StepContexts { contexts }) => Ok(contexts),
            Ok(_) => Err(failed(format!(
                "failed to get step contexts: {}",
                proto::messages::UNEXPECTED_REPLY
            ))),
            Err(e) => Err(failed(format!("failed to get step contexts: {e}"))),
        }
    })??;
    if args.all {
        proto::json::compact_line(out, &contexts)?;
        return Ok(());
    }
    let Some(text) = contexts.get(&args.step) else {
        let names = if contexts.is_empty() {
            "(none)".to_owned()
        } else {
            contexts.keys().cloned().collect::<Vec<_>>().join(", ")
        };
        return Err(failed(format!(
            "step {} not found; available steps: {names}",
            quote(&args.step)
        )));
    };
    out.write_all(text.as_bytes())?;
    Ok(())
}

/// `--task` and `--step`, defaulted from `$SAKUSEN_TASK_ID` and
/// `$SAKUSEN_STEP`.
fn publish_target(task: i64, step: &str) -> Result<(i64, String), CliError> {
    let mut id = task;
    if id < 0 {
        return Err(failed("--task must be a positive integer"));
    }
    if id == 0 {
        let env = std::env::var("SAKUSEN_TASK_ID").unwrap_or_default();
        if env.is_empty() {
            return Err(failed("--task is required (SAKUSEN_TASK_ID not set)"));
        }
        id = match env.parse::<i64>() {
            Ok(n) if n > 0 => n,
            _ => return Err(failed(format!("invalid SAKUSEN_TASK_ID={}", quote(&env)))),
        };
    }
    let mut step = step.trim().to_owned();
    if step.is_empty() {
        step = std::env::var("SAKUSEN_STEP").unwrap_or_default().trim().to_owned();
        if step.is_empty() {
            return Err(failed("--step is required (SAKUSEN_STEP not set)"));
        }
    }
    Ok((id, step))
}

/// Decodes the items array; their validity is left to the daemon.
fn parse_items(data: &str) -> Result<Vec<proto::PublishedItem>, CliError> {
    let trimmed = data.trim();
    if !trimmed.starts_with('[') {
        return Err(failed("items must be a JSON array of objects"));
    }
    serde_json::from_str(trimmed).map_err(|e| failed(format!("invalid items JSON: {e}")))
}

/// Publishes the items a running step offers its fanout.
pub fn publish_items(ctx: &Ctx, args: &PublishItemsArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let (id, step) = publish_target(args.task, &args.step)?;
    let data = if args.file.is_empty() || args.file == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
        text
    } else {
        std::fs::read_to_string(&args.file)
            .map_err(|e| failed(format!("open {}: {}", args.file, domain::text::os_error(&e))))?
    };
    let items = parse_items(&data)?;
    let stored = crate::block_on(async {
        let client = connect(ctx).await?;
        match client.request(Request::PublishItems { task_id: id, step_name: step.clone(), items }).await {
            Ok(Reply::PublishedItems { items, .. }) => Ok(items),
            Ok(_) => Err(failed(proto::messages::UNEXPECTED_REPLY)),
            Err(e) => Err(failed(e.to_string())),
        }
    })??;
    let slugs: Vec<&str> = stored.iter().map(|i| i.slug.as_str()).collect();
    writeln!(
        out,
        "published {} items for step {} of task #{id}: {}",
        stored.len(),
        quote(&step),
        slugs.join(", ")
    )?;
    Ok(())
}
