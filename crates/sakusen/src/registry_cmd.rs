//! `delete`, `start`, `cleanup`,
//! `depends-on` and `projects`.

use crate::cli::{AgentsArgs, CleanupArgs, DeleteArgs, DependencyArgs, DependsOnCommand, ProjectsArgs, ProjectsCommand, ProjectsRemoveArgs, TaskIdArg};
use crate::{CliError, Ctx};
use client::Client;
use domain::instance;
use proto::{ProjectInfo, Reply, Request};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};

fn failed(msg: impl Into<String>) -> CliError {
    CliError::Failed(msg.into())
}

fn parse_id(arg: &str) -> Result<i64, CliError> {
    arg.parse().map_err(|_| failed(format!("invalid task ID: {arg}")))
}

/// Connects to the daemon; a failure reads
/// `failed to connect to daemon: <cause>`.
async fn connect(ctx: &Ctx) -> Result<Client, CliError> {
    Client::connect(&instance::socket_path(&ctx.env))
        .await
        .map_err(|e| failed(format!("failed to connect to daemon: {e}")))
}

/// Asks `question` on stdout and reads one line from stdin; only `y` or
/// `yes`, any case, trimmed, accepts. End of input declines.
fn confirm(out: &mut dyn Write, question: &str) -> Result<bool, CliError> {
    write!(out, "{question} [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    // A read error counts as no answer.
    let _read = std::io::stdin().lock().read_line(&mut answer);
    let answer = answer.trim().to_lowercase();
    Ok(answer == "y" || answer == "yes")
}

/// `sakusen delete <id> [--yes]`.
pub fn delete(ctx: &Ctx, args: &DeleteArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    if !args.yes
        && !confirm(
            out,
            &format!(
                "Delete task #{id}? This will stop any running agent, remove the worktree, and delete the branch."
            ),
        )?
    {
        writeln!(out, "Cancelled")?;
        return Ok(());
    }
    crate::block_on(async {
        let client = connect(ctx).await?;
        if id <= 0 {
            return Err(failed("task id is required"));
        }
        client
            .request(Request::DeleteTask { task_id: id })
            .await
            .map_err(|e| failed(format!("delete task {id}: {e}")))
    })??;
    writeln!(out, "Task #{id} deleted")?;
    Ok(())
}

/// `sakusen start <id>`.
pub fn start(ctx: &Ctx, args: &TaskIdArg, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::StartAgent { task_id: id })
            .await
            .map_err(|e| failed(format!("failed to start agent: {e}")))
    })??;
    writeln!(out, "Agent started for task #{id}")?;
    Ok(())
}

/// `sakusen agents` / `sakusen list`: the running agents as a
/// table, or their records with `--json`.
pub fn agents(ctx: &Ctx, args: &AgentsArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let reply = crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::ListAgents)
            .await
            .map_err(|e| failed(format!("failed to list agents: {e}")))
    })??;
    let Reply::AgentList { agents } = reply else {
        return Err(failed(format!("failed to list agents: {}", proto::messages::UNEXPECTED_REPLY)));
    };
    if args.json {
        proto::json::cli_json(out, &agents)?;
        return Ok(());
    }
    if agents.is_empty() {
        writeln!(out, "No agents running")?;
        return Ok(());
    }
    let mut rows: Vec<[String; 5]> = vec![
        ["ID".into(), "TASK".into(), "DESCRIPTION".into(), "STATE".into(), "DURATION".into()],
        ["--".into(), "----".into(), "-----------".into(), "-----".into(), "--------".into()],
    ];
    let now = jiff::Timestamp::now();
    for a in &agents {
        // Elapsed time rounded to the nearest second; an agent that never
        // started has none.
        let duration = match a.started_at {
            Some(started) => {
                let millis = now.duration_since(started).as_millis();
                let secs = u64::try_from((millis + 500).div_euclid(1000)).unwrap_or(0);
                domain::duration::format(std::time::Duration::from_secs(secs))
            }
            None => "-".to_owned(),
        };
        rows.push([
            a.id.clone(),
            format!("#{}", a.task_id),
            crate::tasks_cmd::truncate(&a.input, 40),
            a.state.clone(),
            duration,
        ]);
    }
    tabwrite(out, &rows)?;
    Ok(())
}

/// `sakusen cleanup [id]`.
pub fn cleanup(ctx: &Ctx, args: &CleanupArgs, out: &mut dyn Write) -> Result<(), CliError> {
    let id = match &args.task_id {
        Some(arg) => parse_id(arg)?,
        None => 0,
    };
    let reply = crate::block_on(async {
        let client = connect(ctx).await?;
        if id < 0 {
            return Err(failed("task id must be >= 0"));
        }
        client
            .request(Request::Cleanup { task_id: id })
            .await
            .map_err(|e| failed(format!("cleanup: {e}")))
    })??;
    let Reply::Cleanup { count, .. } = reply else {
        return Err(failed("cleanup: unexpected reply"));
    };
    let msg = match (id, count) {
        (0, 0) => "Nothing to clean up".to_owned(),
        (0, n) => format!("Cleaned up {n} task(s)"),
        (id, 0) => format!("Nothing to clean up for task #{id}"),
        (id, _) => format!("Cleaned up task #{id}"),
    };
    writeln!(out, "{msg}")?;
    Ok(())
}

/// The two IDs of `depends-on add|rm`, checked before connecting.
fn dependency_ids(args: &DependencyArgs) -> Result<(i64, i64), CliError> {
    let task = parse_id(&args.task_id)?;
    let blocker: i64 = args
        .blocked_by_id
        .parse()
        .map_err(|_| failed(format!("invalid blocked-by ID: {}", args.blocked_by_id)))?;
    if task == blocker {
        return Err(failed("a task cannot depend on itself"));
    }
    Ok((task, blocker))
}

/// `sakusen depends-on add|rm|list`.
pub fn depends_on(ctx: &Ctx, cmd: &DependsOnCommand, out: &mut dyn Write) -> Result<(), CliError> {
    let (args, action) = match cmd {
        DependsOnCommand::Add(args) => (args, "add"),
        DependsOnCommand::Rm(args) => (args, "remove"),
        DependsOnCommand::List(args) => return list_dependencies(ctx, args, out),
    };
    let (task, blocker) = dependency_ids(args)?;
    crate::block_on(async {
        let client = connect(ctx).await?;
        if task <= 0 {
            return Err(failed("task id is required"));
        }
        if blocker <= 0 {
            return Err(failed("blocked-by id is required"));
        }
        client
            .request(Request::UpdateDependency {
                task_id: task,
                blocked_by: blocker,
                action: action.to_owned(),
            })
            .await
            .map_err(|e| failed(format!("update dependency for task {task}: {e}")))
    })??;
    if action == "add" {
        writeln!(out, "Task #{task} now blocked by #{blocker}")?;
    } else {
        writeln!(out, "Task #{task} no longer blocked by #{blocker}")?;
    }
    Ok(())
}

fn list_dependencies(ctx: &Ctx, args: &TaskIdArg, out: &mut dyn Write) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    let reply = crate::block_on(async {
        let client = connect(ctx).await?;
        client
            .request(Request::GetTask { task_id: id })
            .await
            .map_err(|e| failed(format!("failed to get task: {e}")))
    })??;
    let Reply::Task { task } = reply else {
        return Err(failed("failed to get task: unexpected reply"));
    };
    if task.blocked_by.is_empty() {
        writeln!(out, "Task #{id} has no dependencies")?;
    }
    for dep in &task.blocked_by {
        writeln!(out, "{dep}")?;
    }
    Ok(())
}

/// The error for an argument to a command that takes none.
fn no_args(path: &str, extra: &[String]) -> Result<(), CliError> {
    match extra.first() {
        Some(arg) => Err(failed(format!(
            "unknown command {} for {}",
            domain::text::quote(arg),
            domain::text::quote(path)
        ))),
        None => Ok(()),
    }
}

/// Connects to the daemon; a failure reads `daemon not running: <cause>`.
async fn registry_client(ctx: &Ctx) -> Result<Client, CliError> {
    Client::connect(&instance::socket_path(&ctx.env))
        .await
        .map_err(|e| failed(format!("daemon not running: {e}")))
}

async fn list_projects(client: &Client) -> Result<Vec<ProjectInfo>, CliError> {
    match client.request(Request::ListProjects).await {
        Ok(Reply::Projects { projects }) => Ok(projects),
        Ok(_) => Err(failed("failed to list projects: unexpected reply")),
        Err(e) => Err(failed(format!("failed to list projects: {e}"))),
    }
}

/// `sakusen projects [list|remove]`.
pub fn projects(ctx: &Ctx, args: &ProjectsArgs, out: &mut dyn Write) -> Result<(), CliError> {
    match &args.command {
        None => {
            no_args("sakusen projects", &args.extra)?;
            print_projects(ctx, out)
        }
        Some(ProjectsCommand::List(list)) => {
            no_args("sakusen projects list", &list.ignored)?;
            print_projects(ctx, out)
        }
        Some(ProjectsCommand::Remove(remove)) => remove_projects(ctx, remove, out),
    }
}

fn print_projects(ctx: &Ctx, out: &mut dyn Write) -> Result<(), CliError> {
    let projects = crate::block_on(async {
        let client = registry_client(ctx).await?;
        list_projects(&client).await
    })??;
    if projects.is_empty() {
        writeln!(out, "No registered projects.")?;
        return Ok(());
    }
    let mut rows: Vec<[String; 6]> = vec![
        ["ID", "NAME", "PATH", "EXISTS", "TASKS", "ACTIVE"].map(str::to_owned),
        ["--", "----", "----", "------", "-----", "------"].map(str::to_owned),
    ];
    for p in &projects {
        rows.push([
            p.id.to_string(),
            p.name.clone(),
            p.path.clone(),
            if p.path_exists { "yes" } else { "no" }.to_owned(),
            p.tasks.to_string(),
            p.active_tasks.to_string(),
        ]);
    }
    tabwrite(out, &rows)?;
    Ok(())
}

/// A table with padding 2: every column but the last is padded
/// to its widest cell plus two spaces.
pub(crate) fn tabwrite<const N: usize>(out: &mut dyn Write, rows: &[[String; N]]) -> std::io::Result<()> {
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
                let width = widths.get(i).copied().unwrap_or(0) + 2;
                line.push_str(&format!("{cell:<width$}"));
            }
        }
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// `<n> task(s)[, <m> active][, directory missing]`.
fn task_summary(p: &ProjectInfo) -> String {
    let mut s = format!("{} task(s)", p.tasks);
    if p.active_tasks > 0 {
        s.push_str(&format!(", {} active", p.active_tasks));
    }
    if !p.path_exists {
        s.push_str(", directory missing");
    }
    s
}

/// The absolute path: joined to the working directory and cleaned
/// lexically.
fn absolute(cwd: &Path, reference: &str) -> PathBuf {
    let joined = cwd.join(reference);
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Resolves symlinks in the longest existing prefix of `abs` and re-appends
/// the rest, so a deleted directory still maps to its registered path.
fn resolve_existing_prefix(abs: &Path) -> PathBuf {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut dir = abs.to_path_buf();
    loop {
        if let Ok(resolved) = std::fs::canonicalize(&dir) {
            let mut out = resolved;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        let Some(name) = dir.file_name().map(std::ffi::OsStr::to_os_string) else {
            return abs.to_path_buf();
        };
        rest.push(name);
        if !dir.pop() {
            return abs.to_path_buf();
        }
    }
}

/// The project a `<path|id>` argument names: an all-digit
/// argument is an ID, anything else a path.
fn resolve_ref<'a>(cwd: &Path, projects: &'a [ProjectInfo], reference: &str) -> Result<&'a ProjectInfo, CliError> {
    if !reference.is_empty() && reference.bytes().all(|b| b.is_ascii_digit())
        && let Ok(id) = reference.parse::<i64>()
    {
        return projects
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| failed(format!("no registered project with id {id}")));
    }
    let abs = absolute(cwd, reference);
    let canon = resolve_existing_prefix(&abs);
    for candidate in [&abs, &canon] {
        if let Some(p) = projects.iter().find(|p| Path::new(&p.path) == candidate.as_path()) {
            return Ok(p);
        }
    }
    Err(failed(format!("no registered project at {}", abs.display())))
}

async fn remove_one(client: &Client, p: &ProjectInfo, out: &mut dyn Write) -> Result<(), CliError> {
    match client.request(Request::RemoveProject { project_id: p.id }).await {
        Ok(Reply::ProjectRemoved { project, tasks_removed }) => {
            writeln!(
                out,
                "Removed project #{} {} ({}), {tasks_removed} task(s) deleted",
                project.id, project.name, project.path
            )?;
            Ok(())
        }
        Ok(_) => Err(failed("unexpected reply")),
        Err(e) => Err(failed(e.to_string())),
    }
}

fn remove_projects(ctx: &Ctx, args: &ProjectsRemoveArgs, out: &mut dyn Write) -> Result<(), CliError> {
    if args.missing {
        no_args("sakusen projects remove", &args.refs)?;
    } else if args.refs.len() != 1 {
        return Err(failed(format!("accepts 1 arg(s), received {}", args.refs.len())));
    }
    crate::block_on(async {
        let client = registry_client(ctx).await?;
        let projects = list_projects(&client).await?;
        if args.missing {
            return remove_missing(&client, &projects, args.yes, out).await;
        }
        let reference = args.refs.first().map(String::as_str).unwrap_or_default();
        let p = resolve_ref(&ctx.cwd, &projects, reference)?;
        if !args.yes
            && !confirm(
                out,
                &format!(
                    "Remove project #{} {} ({}, {})? This deletes its tasks and their history.",
                    p.id,
                    p.name,
                    p.path,
                    task_summary(p)
                ),
            )?
        {
            writeln!(out, "Cancelled")?;
            return Ok(());
        }
        remove_one(&client, p, out).await
    })?
}

async fn remove_missing(client: &Client, projects: &[ProjectInfo], yes: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let gone: Vec<&ProjectInfo> = projects.iter().filter(|p| !p.path_exists).collect();
    if gone.is_empty() {
        writeln!(out, "No registered project has a missing directory.")?;
        return Ok(());
    }
    writeln!(out, "Projects whose directory no longer exists:")?;
    for p in &gone {
        writeln!(out, "  #{} {} ({}, {})", p.id, p.name, p.path, task_summary(p))?;
    }
    if !yes
        && !confirm(
            out,
            &format!(
                "Remove these {} project(s)? This deletes their tasks and their history.",
                gone.len()
            ),
        )?
    {
        writeln!(out, "Cancelled")?;
        return Ok(());
    }
    let mut failures = 0;
    for p in &gone {
        if let Err(CliError::Failed(msg)) = remove_one(client, p, out).await {
            let mut stderr = std::io::stderr();
            writeln!(stderr, "Error: {msg}")?;
            failures += 1;
        }
    }
    if failures > 0 {
        return Err(failed(format!("{failures} of {} project(s) not removed", gone.len())));
    }
    Ok(())
}

/// `sakusen attach <id>`: wakes a `tmux` task whose
/// session is missing, then attaches, or switches the client from inside
/// tmux.
pub fn attach(ctx: &Ctx, args: &TaskIdArg) -> Result<(), CliError> {
    let id = parse_id(&args.task_id)?;
    crate::block_on(async {
        if !exec::tmux::available().await {
            return Err(failed("tmux is not installed or not in PATH"));
        }
        let client = Client::connect(&instance::socket_path(&ctx.env)).await.ok();
        let mut project_name = ctx
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (mut status, mut slug) = (String::new(), String::new());
        if let Some(client) = &client
            && let Ok(Reply::Task { task }) = client.request(Request::GetTask { task_id: id }).await
        {
            if !task.project_name.is_empty() {
                project_name.clone_from(&task.project_name);
            }
            status = task.status;
            slug = task.slug;
        }
        let names = domain::task::tmux_session_names(&project_name, id, &slug);
        let session = match exec::tmux::find_session(&names).await {
            Some(session) => session,
            None => {
                if status != "tmux" {
                    return Err(failed(format!("no tmux session found for task #{id}")));
                }
                let woken = match &client {
                    Some(client) => client
                        .request(Request::WakeTask { task_id: id })
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string()),
                    None => Err("daemon connection closed".to_owned()),
                };
                woken.map_err(|e| failed(format!("failed to wake tmux session for task #{id}: {e}")))?;
                names.first().cloned().unwrap_or_default()
            }
        };
        let inside = std::env::var_os("TMUX").is_some_and(|v| !v.is_empty());
        let target = format!("={session}");
        let tmux_args: [&str; 3] = if inside {
            ["switch-client", "-t", &target]
        } else {
            ["attach-session", "-t", &target]
        };
        let status = tokio::process::Command::new("tmux")
            .args(tmux_args)
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .status()
            .await;
        let error = match status {
            Ok(s) if s.success() => return Ok(()),
            Ok(s) => match s.code() {
                Some(code) => format!("exit status {code}"),
                None => "signal: killed".to_owned(),
            },
            Err(e) => e.to_string(),
        };
        if inside {
            Err(failed(format!("failed to switch to tmux session for task #{id}: {error}")))
        } else {
            Err(failed(error))
        }
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: i64, path: &str) -> ProjectInfo {
        ProjectInfo {
            id,
            name: "p".into(),
            path: path.into(),
            path_exists: false,
            tasks: 2,
            active_tasks: 1,
        }
    }

    #[test]
    fn references_and_summaries() {
        let projects = [project(3, "/no/such/a"), project(4, "/no/such/b")];
        let cwd = Path::new("/no/such");
        assert_eq!(resolve_ref(cwd, &projects, "3").map(|p| p.id).ok(), Some(3));
        assert_eq!(resolve_ref(cwd, &projects, "./b/../b").map(|p| p.id).ok(), Some(4));
        assert!(resolve_ref(cwd, &projects, "9").is_err());
        assert!(resolve_ref(cwd, &projects, "+3").is_err());
        assert_eq!(task_summary(&projects[0]), "2 task(s), 1 active, directory missing");
        let mut buf = Vec::new();
        tabwrite(&mut buf, &[["a".to_owned(), "bb".to_owned()], ["ccc".to_owned(), "d".to_owned()]]).unwrap();
        assert_eq!(String::from_utf8(buf).unwrap(), "a    bb\nccc  d\n");
    }
}
