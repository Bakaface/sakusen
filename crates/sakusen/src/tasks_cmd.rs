//! `sakusen create` and `sakusen tasks [id]`.

use crate::cli::{CreateArgs, TasksArgs};
use crate::{CliError, Ctx};
use client::{Client, ConnectError};
use domain::instance;
use domain::task::Priority;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use proto::{CreateTaskRequest, Reply, Request, TaskInfo};
use std::io::{BufRead, IsTerminal, Write};

/// A stdin line at least this long ends reading.
const MAX_STDIN_LINE: usize = 64 * 1024;

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

/// Connects for a command that needs the daemon: the client's error is
/// prefixed once more, as `failed to connect to daemon: <cause>`.
async fn connect(ctx: &Ctx) -> Result<Client, CliError> {
    Client::connect(&instance::socket_path(&ctx.env))
        .await
        .map_err(connect_failed)
}

fn connect_failed(e: ConnectError) -> CliError {
    failed(format!("failed to connect to daemon: {e}"))
}

/// Connects for a command that falls back to the local database when the
/// daemon is unreachable. A daemon on another protocol is still an error.
pub(crate) async fn try_connect(ctx: &Ctx) -> Result<Option<Client>, CliError> {
    match Client::connect(&instance::socket_path(&ctx.env)).await {
        Ok(client) => Ok(Some(client)),
        Err(e @ ConnectError::Mismatch(_)) => Err(connect_failed(e)),
        Err(_) => Ok(None),
    }
}

/// Whether the workflow examined (the named one, else the first) pins an
/// input or starts with a tmux step, so empty input is allowed.
fn workflow_allows_empty_input(cfg: &config::Config, name: &str) -> bool {
    let Some(w) = cfg.workflow(name) else { return false };
    if !w.pins.input.trim().is_empty() {
        return true;
    }
    w.steps.first().is_some_and(|step| {
        cfg.resolve_agent(&cfg.step_agent_ref(&w, step))
            .and_then(config::Agent::effective_mode)
            == Some(config::AgentMode::Tmux)
    })
}

/// The input argument, else stdin when it is not a terminal; trimmed.
fn read_input(arg: Option<&str>) -> String {
    if let Some(arg) = arg {
        return arg.trim().to_owned();
    }
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return String::new();
    }
    let mut lines = Vec::new();
    let mut reader = stdin.lock();
    loop {
        let mut line = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.len() >= MAX_STDIN_LINE {
            break;
        }
        lines.push(String::from_utf8_lossy(&line).into_owned());
    }
    lines.join("\n").trim().to_owned()
}

/// A `--not-before` value: RFC3339 with an offset, normalized to UTC.
fn parse_not_before(raw: &str) -> Result<Timestamp, CliError> {
    raw.trim().parse::<Timestamp>().map_err(|_| {
        failed(format!(
            "--not-before: invalid not-before time {}: expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00",
            domain::text::quote(raw)
        ))
    })
}

pub fn create(ctx: &Ctx, cfg: &config::Config, args: &CreateArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let Some(project_dir) = cfg.project_dir.clone() else {
        return Err(failed(crate::NO_PROJECT_CONFIG));
    };
    let input = read_input(args.input.as_deref());
    let not_before = args.not_before.as_deref().filter(|s| !s.is_empty()).map(parse_not_before).transpose()?;
    if !args.priority.is_empty() && Priority::parse(&args.priority).is_none() {
        return Err(failed(format!(
            "invalid priority {} (allowed: low, medium, high, urgent)",
            domain::text::quote(&args.priority)
        )));
    }
    if input.is_empty() && args.checkout.is_empty() && !workflow_allows_empty_input(cfg, &args.workflow) {
        return Err(failed("input is required (provide as argument or via stdin)"));
    }
    let follow_up_of = match args.follow_up_of.as_str() {
        "" => None,
        raw => Some(raw.parse::<i64>().map_err(|_| failed(format!("invalid follow-up-of ID: {raw}")))?),
    };
    let req = CreateTaskRequest {
        title: args.title.clone(),
        slug: args.slug.clone(),
        input,
        workflow: args.workflow.clone(),
        priority: args.priority.clone(),
        branch_name: args.branch.clone(),
        target_branch: args.target.clone(),
        checkout_branch: args.checkout.clone(),
        project_path: project_dir.to_string_lossy().into_owned(),
        // `--no-worktree` is sent only when given.
        worktree: args.no_worktree.map(|no| !no),
        workdir: args.workdir.clone(),
        track: args.track.clone(),
        follow_up_of,
        not_before: not_before.map(|t| t.to_string()),
        ..CreateTaskRequest::default()
    };
    let reply = crate::block_on(async {
        let client = connect(ctx).await?;
        if !args.checkout.is_empty() && !args.branch.is_empty() {
            return Err(failed("cannot specify both --checkout and --branch"));
        }
        client
            .request(Request::CreateTask(Box::new(req)))
            .await
            .map_err(|e| failed(format!("create task: {e}")))
    })??;
    match reply {
        Reply::Task { task } | Reply::TaskWarned { task, .. } => writeln!(out, "Task #{} created", task.id)?,
        _ => return Err(failed("create task: unexpected reply from daemon")),
    }
    Ok(())
}

pub fn tasks(ctx: &Ctx, args: &TasksArgs, out: &mut dyn Write) -> Result<(), CliError> {
    match &args.task_id {
        Some(id) => {
            let id: i64 = id.parse().map_err(|_| failed(format!("invalid task ID: {id}")))?;
            let task = crate::block_on(get_task(ctx, id))??;
            if args.json {
                proto::json::cli_json(out, &task)?;
            } else {
                print_detail(out, &task)?;
            }
        }
        None => {
            let mut tasks = crate::block_on(list_tasks(ctx))??;
            if args.routine_id != 0 {
                tasks.retain(|t| t.periodic_id == Some(args.routine_id));
            }
            if args.json {
                proto::json::cli_json(out, &tasks)?;
            } else if tasks.is_empty() {
                writeln!(out, "No tasks found. Create tasks with 'sakusen create' or via the TUI.")?;
            } else {
                print_table(out, &tasks)?;
            }
        }
    }
    Ok(())
}

/// Opens the local database when the daemon is unreachable.
async fn open_store(ctx: &Ctx) -> Result<(store::Store, store::StoreThread), CliError> {
    store::open(&instance::db_path(&ctx.env))
        .await
        .map_err(|e| failed(format!("failed to open database: {e}")))
}

async fn get_task(ctx: &Ctx, id: i64) -> Result<TaskInfo, CliError> {
    let get_failed = |e: &dyn std::fmt::Display| failed(format!("failed to get task: {e}"));
    if let Some(client) = try_connect(ctx).await? {
        return match client.request(Request::GetTask { task_id: id }).await {
            Ok(Reply::Task { task }) => Ok(*task),
            Ok(_) => Err(get_failed(&"unexpected reply from daemon")),
            Err(e) => Err(get_failed(&e)),
        };
    }
    let (store, thread) = open_store(ctx).await?;
    let result = match store.get_task(id).await {
        Ok(task) => {
            let mut info = daemon::task_info_with_project(&store, &task).await;
            daemon::fill_inherited_target(&ctx.env, std::slice::from_mut(&mut info)).await;
            // The local read knows only the track's ID, so the detail
            // shows `#<id>`.
            info.track.clear();
            Ok(info)
        }
        Err(e) => Err(get_failed(&e)),
    };
    drop(store);
    thread.join().await;
    result
}

async fn list_tasks(ctx: &Ctx) -> Result<Vec<TaskInfo>, CliError> {
    if let Some(client) = try_connect(ctx).await? {
        let req = Request::ListTasks {
            project_id: 0,
            project_name: String::new(),
        };
        return match client.request(req).await {
            Ok(Reply::TaskList { tasks }) => Ok(tasks),
            Ok(_) => Err(failed("failed to list tasks: unexpected reply from daemon")),
            Err(e) => Err(failed(format!("failed to list tasks: {e}"))),
        };
    }
    // Without a daemon, the local store gives the same snake_case records.
    let (store, thread) = open_store(ctx).await?;
    let result = match store.list_tasks(store::TaskFilter::All).await {
        Ok(tasks) => {
            let mut infos = Vec::with_capacity(tasks.len());
            for t in &tasks {
                infos.push(daemon::task_info_with_project(&store, t).await);
            }
            daemon::fill_inherited_target(&ctx.env, &mut infos).await;
            Ok(infos)
        }
        Err(e) => Err(failed(format!("failed to get tasks: {e}"))),
    };
    drop(store);
    thread.join().await;
    result
}

/// Cuts text over `max` bytes to `max - 3` bytes plus `...`.
pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let bytes = s.as_bytes().get(..max.saturating_sub(3)).unwrap_or_default();
    format!("{}...", String::from_utf8_lossy(bytes))
}

/// A table with padding 2: every column but the last is padded to its
/// widest cell plus two spaces.
pub(crate) fn print_table(out: &mut dyn Write, tasks: &[TaskInfo]) -> std::io::Result<()> {
    let mut rows: Vec<[String; 4]> = vec![
        ["ID".into(), "STATUS".into(), "STEP".into(), "TITLE".into()],
        ["--".into(), "------".into(), "----".into(), "-----".into()],
    ];
    for t in tasks {
        let title = if t.title.is_empty() { truncate(&t.input, 50) } else { t.title.clone() };
        let step = if t.current_step.is_empty() { "-".to_owned() } else { t.current_step.clone() };
        rows.push([format!("#{}", t.id), t.status.clone(), step, title]);
    }
    let mut widths = [0usize; 3];
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row.iter()) {
            *w = (*w).max(cell.chars().count());
        }
    }
    for [a, b, c, d] in &rows {
        writeln!(
            out,
            "{a:<wa$}{b:<wb$}{c:<wc$}{d}",
            wa = widths[0] + 2,
            wb = widths[1] + 2,
            wc = widths[2] + 2
        )?;
    }
    Ok(())
}

/// RFC3339 to the second in the local zone, `Z` for a zero offset.
pub(crate) fn local_rfc3339(t: Timestamp) -> String {
    let zoned = t.to_zoned(TimeZone::system());
    if zoned.offset().seconds() == 0 {
        zoned.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
    } else {
        zoned.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
    }
}

/// A list in brackets, space-separated: `[a b c]`.
fn bracket_list<T: std::fmt::Display>(items: &[T]) -> String {
    let parts: Vec<String> = items.iter().map(ToString::to_string).collect();
    format!("[{}]", parts.join(" "))
}

/// The text form of one task.
fn print_detail(out: &mut dyn Write, t: &TaskInfo) -> std::io::Result<()> {
    writeln!(out, "Task #{}", t.id)?;
    writeln!(out, "  Title:       {}", t.title)?;
    writeln!(out, "  Status:      {}", t.status)?;
    writeln!(out, "  Slug:        {}", t.slug)?;
    if !t.project_name.is_empty() {
        writeln!(out, "  Project:     {}", t.project_name)?;
    }
    if !t.branch.is_empty() {
        writeln!(out, "  Branch:      {}", t.branch)?;
    }
    if !t.branch_name.is_empty() {
        writeln!(out, "  Branch tmpl: {}", t.branch_name)?;
    }
    if !t.target_branch.is_empty() {
        writeln!(out, "  Target:      {}", t.target_branch)?;
    }
    if !t.current_step.is_empty() {
        writeln!(out, "  Step:        {} (index {})", t.current_step, t.step_index)?;
    }
    if !t.track.is_empty() {
        writeln!(out, "  Track:       {}", t.track)?;
    } else if let Some(id) = t.track_id {
        writeln!(out, "  Track:       #{id}")?;
    }
    if !t.worktree {
        writeln!(out, "  Worktree:    off (runs in current directory)")?;
    } else if !t.worktree_path.is_empty() {
        writeln!(out, "  Worktree:    {}", t.worktree_path)?;
    }
    if !t.workdir.is_empty() {
        writeln!(out, "  Workdir:     {}", t.workdir)?;
    }
    if !t.blocked_by.is_empty() {
        writeln!(out, "  Blocked by:  {}", bracket_list(&t.blocked_by))?;
    }
    if !t.stranded_reason.is_empty() {
        writeln!(out, "  Stranded:    {}", t.stranded_reason)?;
    }
    if let Some(nb) = t.not_before {
        writeln!(out, "  Not before:  {}", local_rfc3339(nb))?;
    }
    if !t.commits.is_empty() {
        writeln!(out, "  Commits:     {}", bracket_list(&t.commits))?;
    }
    if !t.error_message.is_empty() {
        writeln!(out, "  Error:       {}", t.error_message)?;
    }
    if !t.verify_note.is_empty() {
        let mut lines = t.verify_note.split('\n');
        writeln!(out, "  Verify:      {}", lines.next().unwrap_or_default())?;
        for l in lines {
            writeln!(out, "               {l}")?;
        }
    }
    for (step, text) in &t.step_context {
        writeln!(out, "  Step context ({step}):")?;
        for l in text.split('\n') {
            writeln!(out, "    {l}")?;
        }
    }
    writeln!(out, "  Created:     {}", local_rfc3339(t.created_at))?;
    if let Some(s) = t.started_at {
        writeln!(out, "  Started:     {}", local_rfc3339(s))?;
    }
    if let Some(c) = t.completed_at {
        writeln!(out, "  Completed:   {}", local_rfc3339(c))?;
    }
    writeln!(out, "\n  Input:\n    {}", t.input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation() {
        assert_eq!(truncate("short", 50), "short");
        assert_eq!(truncate(&"x".repeat(51), 50), format!("{}...", "x".repeat(47)));
    }

    #[test]
    fn lists() {
        assert_eq!(bracket_list(&[1, 2]), "[1 2]");
    }

    #[test]
    fn detail_shows_target_only_when_set() {
        let detail = |t: &TaskInfo| {
            let mut out = Vec::new();
            print_detail(&mut out, t).unwrap();
            String::from_utf8(out).unwrap()
        };
        let set = TaskInfo { branch_name: "b/x".into(), target_branch: "pr".into(), ..TaskInfo::default() };
        assert!(detail(&set).contains("  Branch tmpl: b/x\n  Target:      pr\n"), "{}", detail(&set));
        assert!(!detail(&TaskInfo::default()).contains("Target:"));
    }

    #[test]
    fn detail_lists_step_contexts_before_created() {
        let t = TaskInfo {
            step_context: std::collections::BTreeMap::from([("two".to_owned(), "a\nb".to_owned())]),
            ..TaskInfo::default()
        };
        let mut out = Vec::new();
        print_detail(&mut out, &t).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("  Step context (two):\n    a\n    b\n  Created:"), "{text}");
    }
}
