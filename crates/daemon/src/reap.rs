//! Startup reaping of headless agents a crashed daemon left running.

use crate::log::Log;
use exec::process;
use store::{AgentProcess, Store};

/// Stops every recorded agent group that is verified as the recorded one,
/// all in one TERM, grace, KILL pass, then deletes every record. Runs
/// before any task is reset or resumed.
pub(crate) async fn reap_orphaned_agents(store: &Store, log: &Log) {
    let rows = match store.agent_processes().await {
        Ok(rows) => rows,
        Err(e) => {
            log.line(&format!("Warning: failed to list recorded agent processes: {e}"));
            return;
        }
    };
    let mut prefixes = Vec::with_capacity(rows.len());
    let mut verified = Vec::with_capacity(rows.len());
    let mut groups = Vec::new();
    for p in &rows {
        let prefix = project_prefix(store, p.task_id).await;
        match mismatch(p).await {
            Some(reason) => {
                log.line(&format!(
                    "{prefix}Task #{}: not killing agent process group {} (step {}): {reason}",
                    p.task_id, p.pgid, p.step_name
                ));
                verified.push(false);
            }
            None => {
                if let Some(group) = u32::try_from(p.pgid).ok().and_then(process::signal_group) {
                    groups.push(group);
                }
                verified.push(true);
            }
        }
        prefixes.push(prefix);
    }
    process::terminate_groups(&groups).await;
    for ((p, killed), prefix) in rows.iter().zip(verified).zip(prefixes) {
        if killed {
            log.line(&format!(
                "{prefix}Task #{}: killed orphaned agent process group {} (step {})",
                p.task_id, p.pgid, p.step_name
            ));
        }
        if let Err(e) = store.delete_agent_process(p.task_id, p.step_name.clone()).await {
            log.line(&format!(
                "{prefix}Warning: task #{}: failed to delete agent process record for step {}: {e}",
                p.task_id,
                domain::text::quote(&p.step_name)
            ));
        }
    }
}

/// Why the recorded group must not be signalled; `None` when it is
/// verified as the one the record describes.
async fn mismatch(p: &AgentProcess) -> Option<&'static str> {
    let Ok(pid) = u32::try_from(p.pid) else {
        return Some("cannot verify");
    };
    if !process::pid_alive(pid) {
        return Some("not running");
    }
    let Some(start) = process::start_time(pid).await else {
        return Some("cannot verify");
    };
    let Some(pgid) = process::group_of(pid) else {
        return Some("cannot verify");
    };
    if start != p.start_time || i64::from(pgid) != p.pgid {
        return Some("pid reused");
    }
    if u32::try_from(p.pgid).ok().and_then(process::signal_group).is_none() {
        return Some("cannot verify");
    }
    None
}

/// `[<project>] ` for the task's project, or nothing.
async fn project_prefix(store: &Store, task_id: i64) -> String {
    let Ok(task) = store.get_task(task_id).await else {
        return String::new();
    };
    match store.get_project(task.project_id).await {
        Ok(project) if !project.name.is_empty() => format!("[{}] ", project.name),
        _ => String::new(),
    }
}
