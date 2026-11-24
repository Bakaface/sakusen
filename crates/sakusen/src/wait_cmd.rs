//! `sakusen wait`.

use crate::cli::WaitArgs;
use crate::{CliError, Ctx};
use client::Client;
use client::wait::{parse_statuses, wait_for_status};
use domain::instance;
use std::io::Write;

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

/// The exit status of a wait that ended without a match.
const TIMED_OUT: u8 = 2;

pub fn wait(ctx: &Ctx, args: &WaitArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let timeout = domain::duration::parse(&args.timeout).map_err(|e| {
        failed(format!(
            "invalid argument {} for {} flag: {e}",
            domain::text::quote(&args.timeout),
            domain::text::quote("--timeout")
        ))
    })?;
    let mut ids = Vec::with_capacity(args.task_ids.len());
    for arg in &args.task_ids {
        match arg.parse::<i64>() {
            Ok(id) if id > 0 => ids.push(id),
            _ => return Err(failed(format!("invalid task ID: {arg}"))),
        }
    }
    let statuses = parse_statuses(&args.status).map_err(failed)?;
    if timeout.0 < 0 {
        return Err(failed("--timeout must not be negative"));
    }
    let result = crate::block_on(async {
        let client = Client::connect(&instance::socket_path(&ctx.env))
            .await
            .map_err(|e| failed(format!("failed to connect to daemon: {e}")))?;
        wait_for_status(&client, &ids, &statuses, timeout.positive())
            .await
            .map_err(|e| failed(format!("wait: {e}")))
    })??;
    proto::json::cli_json(out, &result)?;
    if result.timed_out {
        return Err(CliError::Exit(TIMED_OUT));
    }
    Ok(())
}
