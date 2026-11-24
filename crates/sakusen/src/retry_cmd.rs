//! `sakusen stop`, `sakusen retry`, `sakusen
//! revert` and `sakusen continue`.

use crate::cli::{ContinueArgs, RetryArgs, StopArgs};
use crate::{CliError, Ctx};
use client::Client;
use domain::text::quote;
use domain::instance;
use proto::Request;
use std::io::Write;

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

fn parse_id(arg: &str) -> Result<i64, CliError> {
    arg.parse().map_err(|_| failed(format!("invalid task ID: {arg}")))
}

/// Connects, then checks the ID: with the daemon down the connection error
/// wins.
async fn connect_for(ctx: &Ctx, id: i64) -> Result<Client, CliError> {
    let client = Client::connect(&instance::socket_path(&ctx.env))
        .await
        .map_err(|e| failed(format!("failed to connect to daemon: {e}")))?;
    if id <= 0 {
        return Err(failed("task id is required"));
    }
    Ok(client)
}

pub fn stop(ctx: &Ctx, args: &StopArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect_for(ctx, id).await?;
        client
            .request(Request::StopTask { task_id: id })
            .await
            .map_err(|e| failed(format!("stop task {id}: {e}")))
    })??;
    writeln!(out, "Stopped task {id}")?;
    Ok(())
}

/// `retry-merge`.
pub fn retry_merge(ctx: &Ctx, args: &StopArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect_for(ctx, id).await?;
        client
            .request(Request::RetryMerge { task_id: id })
            .await
            .map_err(|e| failed(format!("retry merge of task {id}: {e}")))
    })??;
    writeln!(out, "Task #{id} retrying merge")?;
    Ok(())
}

/// `revert`.
pub fn revert(ctx: &Ctx, args: &StopArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect_for(ctx, id).await?;
        client
            .request(Request::RevertTask { task_id: id })
            .await
            .map_err(|e| failed(format!("revert task {id}: {e}")))
    })??;
    writeln!(out, "Task #{id} reverted")?;
    Ok(())
}

/// `detach`.
pub fn detach(ctx: &Ctx, args: &StopArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect_for(ctx, id).await?;
        client
            .request(Request::DetachBranch { task_id: id })
            .await
            .map_err(|e| failed(format!("detach task {id}: {e}")))
    })??;
    writeln!(out, "Branch detached from task #{id} worktree")?;
    Ok(())
}

/// `attach-branch`.
pub fn attach_branch(ctx: &Ctx, args: &StopArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect_for(ctx, id).await?;
        client
            .request(Request::AttachBranch { task_id: id })
            .await
            .map_err(|e| failed(format!("attach branch on task {id}: {e}")))
    })??;
    writeln!(out, "Branch reattached to task #{id} worktree")?;
    Ok(())
}

pub fn retry(ctx: &Ctx, args: &RetryArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect_for(ctx, id).await?;
        client
            .request(Request::RetryTask {
                task_id: id,
                step_name: args.from_step.clone(),
                resume: args.resume,
            })
            .await
            .map_err(|e| failed(format!("retry task {id}: {e}")))
    })??;
    let mut msg = if args.from_step.is_empty() {
        format!("Task #{id} reset for retry")
    } else {
        format!("Task #{id} reset for retry from step {}", quote(&args.from_step))
    };
    if args.resume {
        msg.push_str(", resuming the stopped-at step's session");
    }
    writeln!(out, "{msg}")?;
    Ok(())
}

/// `continue`.
pub fn continue_task(ctx: &Ctx, args: &ContinueArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect_for(ctx, id).await?;
        client
            .request(Request::ContinueTask {
                task_id: id,
                workflow: args.workflow.clone(),
                prompt: args.prompt.clone(),
                terminal_only: false,
            })
            .await
            .map_err(|e| failed(format!("continue task {id}: {e}")))
    })??;
    if args.workflow.is_empty() {
        writeln!(out, "Continue session started for task #{id}")?;
    } else {
        writeln!(out, "Task #{id} continuing with workflow {}", quote(&args.workflow))?;
    }
    Ok(())
}
