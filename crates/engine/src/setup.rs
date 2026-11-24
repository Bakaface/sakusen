//! Worktree setup commands.

use crate::DaemonLog;
use exec::shell::{self, Gate, GateEnd};
use std::collections::BTreeMap;
use std::path::Path;
use tokio_util::sync::CancellationToken;

/// Runs the single command, then the list, each through `sh -c` in the
/// project root. `None` means the run was cancelled.
pub(crate) async fn run(
    log: &DaemonLog,
    root: &Path,
    worktree: &Path,
    single: &str,
    list: &[String],
    cancel: &CancellationToken,
) -> Result<Option<()>, String> {
    let worktree = worktree.to_string_lossy();
    if !single.is_empty() {
        match one(log, root, &worktree, single, cancel).await {
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(format!("worktree setup failed: {e}")),
            None => return Ok(None),
        }
    }
    let n = list.len();
    for (i, command) in list.iter().enumerate() {
        if command.is_empty() {
            continue;
        }
        let i = i.saturating_add(1);
        log(&format!("Running worktree setup command [{i}/{n}]: {command}"));
        match one(log, root, &worktree, command, cancel).await {
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(format!("worktree setup failed: worktree setup command [{i}/{n}] failed: {e}")),
            None => return Ok(None),
        }
    }
    Ok(Some(()))
}

/// One command: its failure text, or `None` for a cancellation.
async fn one(
    log: &DaemonLog,
    root: &Path,
    worktree: &str,
    command: &str,
    cancel: &CancellationToken,
) -> Option<Result<(), String>> {
    let resolved = command.replace("{{worktree_path}}", worktree);
    log(&format!("Running worktree setup command: {resolved}"));
    let gate = Gate {
        shell: "sh",
        command: resolved,
        cwd: root.to_path_buf(),
        env: BTreeMap::new(),
        stdin: String::new(),
        timeout: None,
        strip_claudecode: false,
    };
    let (cause, output) = match shell::run(gate, cancel).await {
        Ok(GateEnd::Cancelled) => return None,
        Ok(GateEnd::Exited { code, output }) => {
            if !output.is_empty() {
                log(&format!("Worktree setup output:\n{output}"));
            }
            if code == 0 {
                return Some(Ok(()));
            }
            let cause = if code < 0 { "signal: killed".to_owned() } else { format!("exit status {code}") };
            (cause, output)
        }
        // No timeout is set, so this cannot happen.
        Ok(GateEnd::TimedOut { output }) => ("signal: killed".to_owned(), output),
        Err(e) => (e, String::new()),
    };
    Some(Err(format!("worktree setup command failed: {cause}\nOutput: {output}")))
}
