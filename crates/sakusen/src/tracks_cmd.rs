//! `tracks create`, `tracks show`,
//! `tracks set-context` and `tracks set-description`.

use crate::cli::{TracksCommand, TracksCreateArgs, TracksListArgs, TracksSetContextArgs, TracksSetDescriptionArgs, TracksShowArgs};
use crate::{CliError, Ctx};
use client::Client;
use domain::instance;
use proto::{Reply, Request};
use std::io::{IsTerminal, Read, Write};

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

async fn connect(ctx: &Ctx) -> Result<Client, CliError> {
    Client::connect(&instance::socket_path(&ctx.env))
        .await
        .map_err(|e| failed(format!("failed to connect to daemon: {e}")))
}

/// Runs a `tracks` subcommand in the project at `project_dir`.
pub fn run(ctx: &Ctx, project_dir: &str, cmd: &TracksCommand, out: &mut dyn Write) -> Result<(), CliError> {
    match cmd {
        TracksCommand::Create(args) => create(ctx, project_dir, args, out),
        TracksCommand::List(args) => list(ctx, project_dir, args, out),
        TracksCommand::Show(args) => show(ctx, project_dir, args, out),
        TracksCommand::SetContext(args) => set_context(ctx, project_dir, args, out),
        TracksCommand::SetDescription(args) => set_description(ctx, project_dir, args, out),
    }
}

/// `tracks list`: the tracks visible from the project, as a
/// table or, with `--json`, their records.
fn list(ctx: &Ctx, project_dir: &str, args: &TracksListArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let reply = crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::ListTracks {
                project_path: project_dir.to_owned(),
            })
            .await
            .map_err(|e| failed(format!("failed to list tracks: {e}")))
    })??;
    let Reply::TrackList { tracks } = reply else {
        return Err(failed(format!("failed to list tracks: {}", proto::messages::UNEXPECTED_REPLY)));
    };
    if args.json {
        proto::json::cli_json(out, &tracks)?;
        return Ok(());
    }
    if tracks.is_empty() {
        writeln!(out, "No tracks found. Create one with 'sakusen tracks create <name>'.")?;
        return Ok(());
    }
    let mut rows: Vec<[String; 7]> = vec![
        ["ID", "SLUG", "SCOPE", "PARENT", "WORKFLOW", "DESCRIPTION", "SIZE"].map(String::from),
        ["--", "----", "-----", "------", "--------", "-----------", "----"].map(String::from),
    ];
    let or_dash = |s: String| if s.is_empty() { "-".to_owned() } else { s };
    for t in &tracks {
        let parent = match (t.parent_slug.is_empty(), t.parent_id) {
            (false, _) => t.parent_slug.clone(),
            (true, Some(p)) => format!("#{p}"),
            (true, None) => String::new(),
        };
        // Descriptions may span lines; collapse whitespace so a row stays one line.
        let description = t.description.split_whitespace().collect::<Vec<_>>().join(" ");
        rows.push([
            t.id.to_string(),
            t.slug.clone(),
            if t.global { "global" } else { "project" }.to_owned(),
            or_dash(parent),
            or_dash(t.workflow.clone()),
            or_dash(crate::tasks_cmd::truncate(&description, 40)),
            t.context_len.to_string(),
        ]);
    }
    crate::registry_cmd::tabwrite(out, &rows)?;
    Ok(())
}

fn show(ctx: &Ctx, project_dir: &str, args: &TracksShowArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let reply = crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::GetTrack {
                project_path: project_dir.to_owned(),
                track: args.track.clone(),
            })
            .await
            .map_err(|e| failed(format!("failed to get track: {e}")))
    })??;
    let Reply::TrackDetail(detail) = reply else {
        return Err(failed(format!("failed to get track: {}", proto::messages::UNEXPECTED_REPLY)));
    };
    if args.json {
        proto::json::cli_json(out, &detail)?;
        return Ok(());
    }
    let t = &detail.track;
    writeln!(out, "Track #{}", t.id)?;
    writeln!(out, "  Name:        {}", t.name)?;
    writeln!(out, "  Slug:        {}", t.slug)?;
    writeln!(out, "  Scope:       {}", if t.global { "global" } else { "project" })?;
    if !t.description.is_empty() {
        writeln!(out, "  Description: {}", t.description)?;
    }
    if !t.parent_slug.is_empty() {
        writeln!(out, "  Parent:      {}", t.parent_slug)?;
    } else if let Some(p) = t.parent_id {
        writeln!(out, "  Parent:      #{p}")?;
    }
    if !t.workflow.is_empty() {
        writeln!(out, "  Workflow:    {}", t.workflow)?;
    }
    writeln!(out, "  Size:        {} bytes", t.context_len)?;
    writeln!(out, "  Created:     {}", crate::tasks_cmd::local_rfc3339(t.created_at))?;
    writeln!(out, "  Updated:     {}", crate::tasks_cmd::local_rfc3339(t.updated_at))?;
    if !detail.rendered_context.is_empty() {
        writeln!(out, "\n{}", detail.rendered_context)?;
    }
    Ok(())
}

fn create(ctx: &Ctx, project_dir: &str, args: &TracksCreateArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let req = proto::CreateTrackRequest {
        name: args.name.clone(),
        parent_track: args.parent.clone(),
        global: args.global,
        workflow: args.workflow.clone(),
        context: args.context.clone(),
        description: args.description.clone(),
        project_path: project_dir.to_owned(),
    };
    let reply = crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::CreateTrack(Box::new(req)))
            .await
            .map_err(|e| failed(format!("failed to create track: {e}")))
    })??;
    let Reply::Track { track } = reply else {
        return Err(failed(format!("failed to create track: {}", proto::messages::UNEXPECTED_REPLY)));
    };
    writeln!(out, "Created track #{} ({})", track.id, track.slug)?;
    Ok(())
}

/// The whole of stdin when it is not a terminal, lines joined by a newline
/// without a trailing one; empty on a terminal.
fn read_stdin() -> Result<String, CliError> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Ok(String::new());
    }
    let mut text = String::new();
    stdin.lock().read_to_string(&mut text)?;
    Ok(text.lines().collect::<Vec<_>>().join("\n"))
}

fn set_context(ctx: &Ctx, project_dir: &str, args: &TracksSetContextArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let context = match &args.context {
        Some(c) => c.clone(),
        None => read_stdin()?,
    };
    let mode = if args.append { "append" } else { "replace" };
    if args.append && context.trim().is_empty() {
        return Err(failed("context is required (provide as argument or via stdin)"));
    }
    crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::SetTrackContext {
                project_path: project_dir.to_owned(),
                track: args.track.clone(),
                context,
                mode: mode.to_owned(),
            })
            .await
            .map_err(|e| failed(format!("failed to set track context: {e}")))
    })??;
    writeln!(out, "Track {} context updated ({mode})", args.track)?;
    Ok(())
}

fn set_description(
    ctx: &Ctx,
    project_dir: &str,
    args: &TracksSetDescriptionArgs,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let description = match &args.description {
        Some(d) => d.clone(),
        None => read_stdin()?,
    };
    crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::SetTrackDescription {
                project_path: project_dir.to_owned(),
                track: args.track.clone(),
                description,
            })
            .await
            .map_err(|e| failed(format!("failed to set track description: {e}")))
    })??;
    writeln!(out, "Track {} description updated", args.track)?;
    Ok(())
}
