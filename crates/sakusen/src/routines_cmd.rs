//! `routines` and its subcommands.

use crate::cli::{RoutinesArgs, RoutinesCommand};
use crate::{CliError, Ctx};
use client::Client;
use domain::instance;
use jiff::Timestamp;
use proto::{Reply, Request, RoutineInfo};
use std::io::Write;

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

/// Sends one request; daemon errors are reported as given.
fn request(ctx: &Ctx, req: Request) -> Result<Result<Reply, String>, CliError> {
    crate::block_on(async {
        let client = Client::connect(&instance::socket_path(&ctx.env))
            .await
            .map_err(|e| failed(format!("daemon not running: failed to connect to daemon: {e}")))?;
        Ok(client.request(req).await.map_err(|e| e.to_string()))
    })?
}

fn unexpected() -> CliError {
    failed(proto::messages::UNEXPECTED_REPLY)
}

/// Runs `routines` in the project at `project_dir`.
pub fn run(ctx: &Ctx, project_dir: &str, args: &RoutinesArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let path = project_dir.to_owned();
    let named = |name: &str| (path.clone(), name.to_owned());
    match &args.command {
        None | Some(RoutinesCommand::List) => list(ctx, project_dir, out),
        Some(RoutinesCommand::Show(a)) => {
            let (project_path, name) = named(&a.name);
            match request(ctx, Request::GetPeriodic { project_path, name })?.map_err(failed)? {
                Reply::Periodic { periodic } => show(out, &periodic),
                _ => Err(unexpected()),
            }
        }
        Some(RoutinesCommand::Pause(a)) => set_paused(ctx, named(&a.name), true, out),
        Some(RoutinesCommand::Resume(a)) => set_paused(ctx, named(&a.name), false, out),
        Some(RoutinesCommand::Runs(a)) => {
            let (project_path, name) = named(&a.name);
            match request(ctx, Request::ListPeriodicRuns { project_path, name })?.map_err(failed)? {
                Reply::TaskList { tasks } if tasks.is_empty() => {
                    writeln!(out, "No runs yet for this routine.")?;
                    Ok(())
                }
                Reply::TaskList { tasks } => Ok(crate::tasks_cmd::print_table(out, &tasks)?),
                _ => Err(unexpected()),
            }
        }
        Some(RoutinesCommand::Run(a)) => {
            let (project_path, name) = named(&a.name);
            let input = a.input.clone().unwrap_or_default();
            match request(ctx, Request::FirePeriodicNow { project_path, name, input })?.map_err(failed)? {
                Reply::Task { task } => {
                    writeln!(out, "Ran routine {} → task #{} ({})", a.name, task.id, task.title)?;
                    Ok(())
                }
                _ => Err(unexpected()),
            }
        }
    }
}

fn set_paused(ctx: &Ctx, (project_path, name): (String, String), paused: bool, out: &mut dyn Write) -> Result<(), CliError> {
    match request(ctx, Request::SetPeriodicPaused { project_path, name, paused })?.map_err(failed)? {
        Reply::Periodic { periodic } => {
            writeln!(out, "Routine {} is now {}", periodic.name, periodic.status())?;
            Ok(())
        }
        _ => Err(unexpected()),
    }
}

fn list(ctx: &Ctx, project_dir: &str, out: &mut dyn Write) -> Result<(), CliError> {
    let req = Request::ListPeriodics { project_id: 0, project_path: project_dir.to_owned() };
    let routines = match request(ctx, req)?.map_err(|e| failed(format!("failed to list routines: {e}")))? {
        Reply::Periodics { periodics } => periodics,
        _ => return Err(unexpected()),
    };
    if routines.is_empty() {
        writeln!(out, "No routines. Add them under the top-level routines: section of .sakusen.yml.")?;
        return Ok(());
    }
    let mut rows = vec![
        ["NAME", "CADENCE", "WORKFLOW", "NEXT FIRE", "LAST FIRE", "STATUS"].map(String::from),
        ["----", "-------", "--------", "---------", "---------", "------"].map(String::from),
    ];
    for r in &routines {
        rows.push([
            r.name.clone(),
            dash_if_empty(&r.cadence),
            r.workflow.clone(),
            next_fire(r),
            fmt_time(r.last_fired_at),
            r.status().to_owned(),
        ]);
    }
    write_tabbed(out, &rows)
}

/// A table with padding 2: every column but the last is padded to its
/// widest cell plus two spaces.
fn write_tabbed<const N: usize>(out: &mut dyn Write, rows: &[[String; N]]) -> Result<(), CliError> {
    let mut widths = [0usize; N];
    for row in rows {
        for (w, cell) in widths.iter_mut().zip(row.iter()) {
            *w = (*w).max(cell.chars().count());
        }
    }
    for row in rows {
        let mut line = String::new();
        for (i, cell) in row.iter().enumerate() {
            if i + 1 == N {
                line.push_str(cell);
            } else {
                let pad = widths.get(i).copied().unwrap_or(0) + 2 - cell.chars().count();
                line.push_str(cell);
                line.push_str(&" ".repeat(pad));
            }
        }
        writeln!(out, "{line}")?;
    }
    Ok(())
}

fn show(out: &mut dyn Write, r: &RoutineInfo) -> Result<(), CliError> {
    let mut rows: Vec<[String; 2]> = vec![["Name:".into(), r.name.clone()]];
    if !r.description.is_empty() {
        rows.push(["Description:".into(), r.description.clone()]);
    }
    rows.push(["Workflow:".into(), r.workflow.clone()]);
    if r.after.is_empty() {
        rows.push(["Cadence:".into(), dash_if_empty(&r.cadence)]);
    } else {
        rows.push(["After:".into(), r.after.clone()]);
    }
    if !r.input.is_empty() {
        rows.push(["Input:".into(), crate::tasks_cmd::truncate(&r.input, 60)]);
    }
    rows.push(["Requires input:".into(), if r.requires_input { "yes" } else { "no" }.into()]);
    let priority = if r.priority.is_empty() { "(project default)".to_owned() } else { r.priority.clone() };
    rows.push(["Priority:".into(), priority]);
    rows.push(["Status:".into(), r.status().into()]);
    rows.push(["Next fire:".into(), next_fire(r)]);
    rows.push(["Last fire:".into(), fmt_time(r.last_fired_at)]);
    if let Some(id) = r.last_task_id {
        rows.push(["Last task:".into(), format!("#{id}")]);
    }
    write_tabbed(out, &rows)
}

fn dash_if_empty(s: &str) -> String {
    if s.is_empty() { "-".to_owned() } else { s.to_owned() }
}

/// `after <name>`, `-` for on-demand, else the local time.
fn next_fire(r: &RoutineInfo) -> String {
    if !r.after.is_empty() {
        return format!("after {}", r.after);
    }
    if r.cadence.is_empty() {
        return "-".to_owned();
    }
    fmt_time(r.next_fire_at)
}

/// Local `YYYY-MM-DD HH:MM`, or `-`.
fn fmt_time(t: Option<Timestamp>) -> String {
    match t {
        Some(t) => t.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string(),
        None => "-".to_owned(),
    }
}
