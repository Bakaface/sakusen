//! Desktop notifications. The switches come from the task's own project configuration.
//!
//! The merge-blocked event is sent from the merge-blocked wait.

use crate::DaemonLog;
use crate::run::RunContext;
use config::file::NotificationsBlock;
use config::notify::Effective;
use std::path::PathBuf;
use std::time::Duration;
use store::Task;

/// Bounds one delivery command, so a hung helper cannot stall delivery.
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(30);

/// How urgent a notification is; only `notify-send` uses it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Urgency {
    Normal,
    Critical,
}

impl Urgency {
    fn as_str(self) -> &'static str {
        match self {
            Urgency::Normal => "normal",
            Urgency::Critical => "critical",
        }
    }
}

/// One task's switches and where its events are logged.
struct Switches {
    /// The task's switches after the override cascade.
    n: Effective,
    /// The project's global block, which alone gates the all-tasks-completed event.
    global: NotificationsBlock,
    /// The project name, for the log prefix.
    project: String,
}

/// The switches for one task's events, read when the event fires: the global block under the
/// overrides of the task's workflow, under those of the routine that fired the task. A workflow or
/// routine that can no longer be found in the configuration is skipped; when the project's
/// configuration cannot be loaded, `fallback`'s global block applies, and with no fallback nothing
/// is sent.
async fn switches(ctx: &RunContext, task: &Task, fallback: Option<&config::Config>) -> Switches {
    let (root, project) = match ctx.store.get_project(task.project_id).await {
        Ok(p) => (Some(PathBuf::from(p.path)), p.name),
        Err(_) => (None, String::new()),
    };
    let loaded = match root {
        Some(root) => crate::run::load_config(&ctx.env, &root).await.ok(),
        None => None,
    };
    let Some(cfg) = loaded.as_ref().or(fallback) else {
        return Switches { n: Effective::default(), global: NotificationsBlock::default(), project };
    };
    if loaded.is_none() {
        return Switches { n: Effective::resolve(&cfg.notifications, None, None), global: cfg.notifications, project };
    }
    let workflow = cfg.workflow(&task.workflow).and_then(|w| w.notifications);
    let mut routine = None;
    if let Some(id) = task.periodic_id
        && let Ok(r) = ctx.store.routine_by_id(id).await
    {
        routine = cfg.routines.iter().find(|b| b.name == r.name).and_then(|b| b.notifications.clone());
    }
    Switches {
        n: Effective::resolve(&cfg.notifications, workflow.as_ref(), routine.as_ref()),
        global: cfg.notifications,
        project,
    }
}

/// The title an event names a task by: its input when it has none.
fn task_title(task: &Task) -> &str {
    if task.title.is_empty() { &task.input } else { &task.title }
}

/// The `Agent Needs Input` event, sent when a run pauses at a human gate or a tmux step.
pub(crate) async fn waiting_for_input(ctx: &RunContext, cfg: &config::Config, task: &Task) {
    let s = switches(ctx, task, Some(cfg)).await;
    if !s.n.on_waiting_input {
        return;
    }
    let body = format!("{}: {}", task.id, task_title(task));
    send(s.n.enabled, &ctx.log, &s.project, "Agent Needs Input", &body, Urgency::Critical).await;
}

/// The `Agent Completed` event, sent once a run has reached the end of its workflow and
/// finalization is over, gated by `notify_if`, then the all-tasks-completed check unless an
/// override silenced the event.
pub(crate) async fn completed(ctx: &RunContext, cfg: &config::Config, task: &Task) {
    let s = switches(ctx, task, Some(cfg)).await;
    let mut on = s.n.on_complete;
    let mut silenced = s.n.on_complete_set && !s.n.on_complete;
    if on && let Some(cond) = &s.n.notify_if {
        let step = cond.step().to_owned();
        let context = match ctx.store.step_context_in(task.id, step.clone(), "completed").await {
            Ok(c) => c.unwrap_or_default(),
            Err(e) => {
                (ctx.log)(&format!(
                    "Warning: failed to read step {} context for notify_if on task #{}: {e}",
                    domain::text::quote(&step),
                    task.id
                ));
                String::new()
            }
        };
        if !cond.matches(&context) {
            on = false;
            silenced = true;
        }
    }
    if on {
        let body = format!("{}: {}", task.id, task_title(task));
        send(s.n.enabled, &ctx.log, &s.project, "Agent Completed", &body, Urgency::Normal).await;
    }
    if !silenced {
        all_done(ctx, task.project_id, &s).await;
    }
}

/// The `Agent Failed` event for a task whose failure is final, carrying its stored error, then the
/// all-tasks-completed check unless an override silenced the event. A finalization that ends
/// `merge-failed` or `failed` reports here too. Dependents failed by cascade must already be
/// written.
pub(crate) async fn failed(ctx: &RunContext, cfg: Option<&config::Config>, task: &Task) {
    let s = switches(ctx, task, cfg).await;
    if s.n.on_failed {
        let mut body = format!("{}: {}", task.id, task_title(task));
        if !task.error_message.is_empty() {
            body.push_str("\nError: ");
            body.push_str(&task.error_message);
        }
        send(s.n.enabled, &ctx.log, &s.project, "Agent Failed", &body, Urgency::Critical).await;
    }
    if !(s.n.on_failed_set && !s.n.on_failed) {
        all_done(ctx, task.project_id, &s).await;
    }
}

/// [`failed`] for the task as it is stored now, for callers outside a run.
pub async fn task_failed(ctx: &RunContext, id: i64) {
    match ctx.store.get_task(id).await {
        Ok(task) => failed(ctx, None, &task).await,
        Err(e) => (ctx.log)(&format!("Warning: failed to read task #{id} for its failure notification: {e}")),
    }
}

/// The `All Tasks Completed` event, sent each time it is checked and every task of the project is
/// terminal; only the global `enabled` and `on_complete` gate it.
async fn all_done(ctx: &RunContext, project_id: i64, s: &Switches) {
    let Ok(tasks) = ctx.store.project_tasks(project_id).await else {
        return;
    };
    if tasks.is_empty() || tasks.iter().any(|t| !t.status.is_terminal()) {
        return;
    }
    let prefix = if s.project.is_empty() { String::new() } else { format!("[{}] ", s.project) };
    (ctx.log)(&format!("{prefix}All tasks completed for project {project_id}"));
    if !s.global.on_complete {
        return;
    }
    send(
        s.global.enabled,
        &ctx.log,
        &s.project,
        "All Tasks Completed",
        "All tasks have finished processing.",
        Urgency::Normal,
    )
    .await;
}

/// How many blocking entries a `Merge Blocked` notification lists.
const MAX_NOTIFIED_PATHS: usize = 3;

/// The `Merge Blocked` event, sent each time a task enters `merge-blocked` when
/// `notifications.on_merge_blocked` is on. Uncommitted changes list their first entries; any other
/// blocker is named as it is.
pub(crate) async fn merge_blocked(
    cfg: &config::Config,
    log: &DaemonLog,
    project: &str,
    task: &Task,
    blocker: &str,
    paths: &[String],
) {
    if !cfg.notifications.on_merge_blocked {
        return;
    }
    let mut body = format!("#{}: {}\n", task.id, task.title);
    if paths.is_empty() {
        body.push_str(blocker);
    } else {
        body.push_str("Target checkout has uncommitted changes:");
        for p in paths.iter().take(MAX_NOTIFIED_PATHS) {
            body.push('\n');
            body.push_str(p);
        }
        if paths.len() > MAX_NOTIFIED_PATHS {
            body.push_str(&format!("\n…and {} more", paths.len() - MAX_NOTIFIED_PATHS));
        }
    }
    send(cfg.notifications.enabled, log, project, "Merge Blocked", &body, Urgency::Normal).await;
}

/// Delivers one notification when `enabled`; a failure is only logged.
async fn send(enabled: bool, log: &DaemonLog, project: &str, title: &str, body: &str, urgency: Urgency) {
    if !enabled {
        return;
    }
    if let Err(e) = deliver(title, body, urgency).await {
        let prefix = if project.is_empty() { String::new() } else { format!("[{project}] ") };
        log(&format!("{prefix}Warning: notification failed: {e}"));
    }
}

/// Runs the operating system's delivery command.
async fn deliver(title: &str, body: &str, urgency: Urgency) -> Result<(), String> {
    let (program, args) = delivery_command(cfg!(target_os = "macos"), title, body, urgency);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = exec::process::run(program, &args, DELIVERY_TIMEOUT).await.map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    Err(match out.status.code() {
        Some(code) => format!("exit status {code}"),
        None => "signal: killed".to_owned(),
    })
}

/// The delivery program and its arguments: `osascript` on macOS, where urgency has no effect,
/// `notify-send` everywhere else.
fn delivery_command(macos: bool, title: &str, body: &str, urgency: Urgency) -> (&'static str, Vec<String>) {
    if macos {
        let script = format!(
            "display notification {} with title {}",
            apple_script_string(body),
            apple_script_string(title)
        );
        ("osascript", vec!["-e".to_owned(), script])
    } else {
        let args = vec![
            "--app-name=Sakusen".to_owned(),
            format!("--urgency={}", urgency.as_str()),
            title.to_owned(),
            body.to_owned(),
        ];
        ("notify-send", args)
    }
}

/// Quotes `s` as an AppleScript string literal.
fn apple_script_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_script_quoting() {
        assert_eq!(apple_script_string(r#"a "b" \c"#), r#""a \"b\" \\c""#);
    }

    #[test]
    fn notify_send_carries_urgency() {
        let (program, args) = delivery_command(false, "Agent Completed", "1: do thing", Urgency::Normal);
        assert_eq!(program, "notify-send");
        assert_eq!(args, ["--app-name=Sakusen", "--urgency=normal", "Agent Completed", "1: do thing"]);
        let (_, args) = delivery_command(false, "Agent Failed", "2: x", Urgency::Critical);
        assert_eq!(args[1], "--urgency=critical");
    }

    #[test]
    fn osascript_ignores_urgency() {
        let normal = delivery_command(true, "T", r#"say "hi""#, Urgency::Normal);
        let critical = delivery_command(true, "T", r#"say "hi""#, Urgency::Critical);
        assert_eq!(normal, critical);
        assert_eq!(normal.0, "osascript");
        assert_eq!(normal.1, ["-e", r#"display notification "say \"hi\"" with title "T""#]);
    }
}
