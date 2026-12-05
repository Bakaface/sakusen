//! `sakusen daemon start|stop|status|workers|install|uninstall`.

use crate::cli::DaemonCommand;
use crate::{CliError, Ctx};
use domain::instance;
use std::io::Write;

pub fn run(ctx: &Ctx, cmd: &DaemonCommand, out: &mut dyn Write) -> Result<(), CliError> {
    match cmd {
        DaemonCommand::Start(_) => daemon::start(&ctx.env, daemon::Log::stderr())
            .map_err(|e| CliError::Failed(e.to_string())),
        DaemonCommand::Stop(_) => {
            let socket = instance::socket_path(&ctx.env);
            crate::block_on(client::send_shutdown(&socket))?
                .map_err(|e| CliError::Failed(e.to_string()))
        }
        DaemonCommand::Install(_) => {
            // The path the CLI was invoked through, symlinks not resolved.
            let exe = std::env::current_exe()
                .map_err(|e| CliError::Failed(format!("locate sakusen executable: {e}")))?;
            let var = |name| std::env::var(name).unwrap_or_default();
            let spec = daemon::service::Spec::new(&exe, &ctx.env, &var("PATH"), &var("XDG_CONFIG_HOME"))
                .map_err(|e| CliError::Failed(e.to_string()))?;
            crate::block_on(daemon::service::install(&ctx.env, &spec, out))?
                .map_err(|e| CliError::Failed(e.to_string()))
        }
        DaemonCommand::Uninstall(_) => crate::block_on(daemon::service::uninstall(&ctx.env, out))?
            .map_err(|e| CliError::Failed(e.to_string())),
        DaemonCommand::Status(_) => {
            let pid = daemon::status(&instance::pid_path(&ctx.env))
                .map_err(|e| CliError::Failed(e.to_string()))?;
            match pid {
                Some(pid) => writeln!(out, "Daemon is running (PID: {pid})")?,
                None => writeln!(out, "Daemon is not running")?,
            }
            // The service line never changes the exit status.
            let service = crate::block_on(daemon::service::status(&ctx.env))?;
            if let Some(line) = service.line() {
                writeln!(out, "{line}")?;
            }
            Ok(())
        }
        DaemonCommand::Workers(_) => workers(ctx, out),
    }
}

/// `sakusen daemon workers`: the running daemon's worker slots in use and its limit.
fn workers(ctx: &Ctx, out: &mut dyn Write) -> Result<(), CliError> {
    let reply = crate::block_on(async {
        let client = crate::registry_cmd::connect(ctx).await?;
        client
            .request(proto::Request::WorkerUsage)
            .await
            .map_err(|e| CliError::Failed(format!("failed to get worker usage: {e}")))
    })??;
    let proto::Reply::WorkerUsage(usage) = reply else {
        return Err(CliError::Failed(format!(
            "failed to get worker usage: {}",
            proto::messages::UNEXPECTED_REPLY
        )));
    };
    writeln!(out, "{}", usage.label())?;
    Ok(())
}
