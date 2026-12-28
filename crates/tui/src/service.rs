//! Daemon requests and helper processes for the synchronous render loop.
//! Everything runs on one current-thread runtime owned here, so the loop
//! itself stays outside the async boundary.

use client::Client;
use proto::task::TaskInfo;
use proto::wire::{Reply, Request};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

/// How long a git or tmux helper may run.
const HELPER_TIMEOUT: Duration = Duration::from_secs(10);

/// Which tasks the list shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// `--global`, or no project found: every project, with the global
    /// title.
    Global,
    /// One project, matched by its sanitized name.
    Project(String),
}

pub(crate) struct Service {
    runtime: tokio::runtime::Runtime,
    client: Option<Client>,
}

impl Service {
    pub(crate) fn new() -> Result<Service, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Service { runtime, client: None })
    }

    pub(crate) fn connected(&self) -> bool {
        self.client.is_some()
    }

    pub(crate) fn connect(&mut self, socket: &Path) -> Result<(), String> {
        let client = self
            .runtime
            .block_on(Client::connect(socket))
            .map_err(|e| format!("failed to connect to daemon: {e}"))?;
        self.client = Some(client);
        Ok(())
    }

    fn request(&self, req: Request) -> Result<Reply, String> {
        let Some(client) = &self.client else {
            return Err("not connected to daemon".to_owned());
        };
        self.runtime.block_on(client.request(req)).map_err(|e| e.to_string())
    }

    pub(crate) fn list_tasks(&self, scope: &Scope) -> Result<Vec<TaskInfo>, String> {
        let project_name = match scope {
            Scope::Global => String::new(),
            Scope::Project(name) => name.clone(),
        };
        match self.request(Request::ListTasks { project_id: 0, project_name })? {
            Reply::TaskList { tasks } => Ok(tasks),
            _ => Err(unexpected()),
        }
    }

    /// The daemon's worker slots in use and its worker limit.
    pub(crate) fn worker_usage(&self) -> Result<proto::wire::WorkerUsage, String> {
        match self.request(Request::WorkerUsage)? {
            Reply::WorkerUsage(usage) => Ok(usage),
            _ => Err(unexpected()),
        }
    }

    /// The activity samples of every task with a live run, by task ID.
    pub(crate) fn task_activity(&self) -> Result<BTreeMap<i64, Vec<u32>>, String> {
        match self.request(Request::TaskActivity)? {
            Reply::TaskActivity { tasks } => Ok(tasks.into_iter().collect()),
            _ => Err(unexpected()),
        }
    }

    /// How a task's branch relates to its target; `None` when there is
    /// nothing to draw.
    pub(crate) fn branch_graph(&self, task_id: i64) -> Result<Option<proto::task::BranchGraph>, String> {
        match self.request(Request::GetBranchGraph { task_id })? {
            Reply::BranchGraph { graph } => Ok(graph),
            _ => Err(unexpected()),
        }
    }

    /// A task's diff: its branch against the target, or one of its commits.
    pub(crate) fn task_diff(&self, task_id: i64, commit: Option<String>) -> Result<proto::task::TaskDiff, String> {
        match self.request(Request::GetTaskDiff { task_id, commit })? {
            Reply::TaskDiff(diff) => Ok(diff),
            _ => Err(unexpected()),
        }
    }

    /// The commits a task's diff covers, newest first.
    pub(crate) fn task_commits(&self, task_id: i64) -> Result<proto::task::TaskCommits, String> {
        match self.request(Request::GetTaskCommits { task_id })? {
            Reply::TaskCommits(commits) => Ok(commits),
            _ => Err(unexpected()),
        }
    }

    /// A request answered with one task record, or a bare acknowledgement.
    pub(crate) fn task_request(&self, req: Request) -> Result<Option<TaskInfo>, String> {
        match self.request(req)? {
            Reply::Task { task } => Ok(Some(*task)),
            Reply::Ok { .. } => Ok(None),
            _ => Err(unexpected()),
        }
    }

    /// A request answered with a task list.
    pub(crate) fn task_list_request(&self, req: Request) -> Result<Vec<TaskInfo>, String> {
        match self.request(req)? {
            Reply::TaskList { tasks } => Ok(tasks),
            _ => Err(unexpected()),
        }
    }

    /// A request whose answer is only checked for an error.
    pub(crate) fn request_ok(&self, req: Request) -> Result<(), String> {
        self.request(req).map(|_| ())
    }

    /// A project's routines.
    pub(crate) fn routines(&self, req: Request) -> Result<Vec<proto::routine::RoutineInfo>, String> {
        match self.request(req)? {
            Reply::Periodics { periodics } => Ok(periodics),
            _ => Err(unexpected()),
        }
    }

    /// The tracks visible from a project, global ones included.
    pub(crate) fn tracks(&self, project_path: &str) -> Result<Vec<proto::track::TrackInfo>, String> {
        match self.request(Request::ListTracks { project_path: project_path.to_owned() })? {
            Reply::TrackList { tracks } => Ok(tracks),
            _ => Err(unexpected()),
        }
    }

    /// Log lines from `offset` and the total line count.
    pub(crate) fn logs(&self, task_id: i64, offset: i64) -> Result<(Vec<String>, i64), String> {
        match self.request(Request::GetLogs { task_id, tail: 0, offset })? {
            Reply::Logs { lines, total_lines } => Ok((lines, total_lines)),
            _ => Err(unexpected()),
        }
    }

    /// The last `tail` log lines, all when 0.
    pub(crate) fn tail_logs(&self, task_id: i64, tail: i64) -> Result<Vec<String>, String> {
        match self.request(Request::GetLogs { task_id, tail, offset: 0 })? {
            Reply::Logs { lines, .. } => Ok(lines),
            _ => Err(unexpected()),
        }
    }

    /// Cleans one finished task, or all when `task_id` is 0: the count and
    /// the tasks removed.
    pub(crate) fn cleanup(&self, task_id: i64) -> Result<(i64, Vec<TaskInfo>), String> {
        match self.request(Request::Cleanup { task_id })? {
            Reply::Cleanup { count, tasks } => Ok((count, tasks)),
            _ => Err(unexpected()),
        }
    }

    /// A task's stored submitted definition.
    pub(crate) fn dynamic_workflow(&self, task_id: i64) -> Result<String, String> {
        match self.request(Request::GetDynamicWorkflow { task_id })? {
            Reply::DynamicWorkflow { yaml } => Ok(yaml),
            _ => Err(unexpected()),
        }
    }

    /// A task's steps in workflow order.
    pub(crate) fn task_steps(&self, task_id: i64) -> Result<Vec<proto::StepInfo>, String> {
        match self.request(Request::GetTaskSteps { task_id })? {
            Reply::Steps { steps } => Ok(steps),
            _ => Err(unexpected()),
        }
    }

    /// Replaces a completed step's output.
    pub(crate) fn update_step_output(&self, task_id: i64, step_name: &str, output: &str) -> Result<(), String> {
        let req = Request::UpdateStepOutput {
            task_id,
            step_name: step_name.to_owned(),
            output: output.to_owned(),
        };
        match self.request(req)? {
            Reply::Ok { .. } => Ok(()),
            _ => Err(unexpected()),
        }
    }

    /// Runs a helper and returns its stdout, or `<cmd> failed: ...`.
    fn helper(&self, program: &str, args: &[&str], dir: Option<&Path>) -> Result<String, String> {
        let mut cmd = tokio::process::Command::new(program);
        // A helper that outlives its timeout is killed with the dropped future.
        cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
        if let Some(d) = dir {
            cmd.current_dir(d);
        }
        let out = self
            .runtime
            .block_on(async { tokio::time::timeout(HELPER_TIMEOUT, cmd.output()).await })
            .map_err(|_| format!("{program} timed out"))?
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "{program} {} failed: {} (stderr: {})",
                args.first().copied().unwrap_or_default(),
                out.status,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Task IDs with a live tmux session in any of `projects`; `None` when
    /// tmux could not be asked.
    pub(crate) fn tmux_sessions(&self, projects: &[String]) -> Option<BTreeSet<i64>> {
        if projects.is_empty() {
            return Some(BTreeSet::new());
        }
        let out = match self.helper("tmux", &["list-sessions", "-F", "#{session_name}"], None) {
            Ok(out) => out,
            // A tmux server exits with its last session: no server is no
            // live session, not a failed check.
            Err(e) if e.contains("no server running") || e.contains("no sessions") || e.contains("error connecting to") => {
                String::new()
            }
            Err(_) => return None,
        };
        let prefixes: Vec<String> = projects
            .iter()
            .map(|p| domain::instance::tmux_session_prefix(&domain::task::sanitize_name(p)))
            .collect();
        let ids = out
            .lines()
            .filter_map(|name| {
                prefixes.iter().find_map(|prefix| {
                    let rest = name.strip_prefix(prefix.as_str())?;
                    let id = rest.split_once('-').map_or(rest, |(id, _)| id);
                    id.parse::<i64>().ok()
                })
            })
            .collect();
        Some(ids)
    }

    /// Local branches other than the checked-out one, sorted.
    pub(crate) fn local_branches(&self, project: &Path) -> Result<Vec<String>, String> {
        let current = self.helper("git", &["rev-parse", "--abbrev-ref", "HEAD"], Some(project))?;
        let current = current.trim();
        let out = self.helper("git", &["branch", "--list", "--format=%(refname:short)"], Some(project))?;
        let mut branches: Vec<String> =
            out.lines().map(str::trim).filter(|l| !l.is_empty() && *l != current).map(str::to_owned).collect();
        branches.sort();
        Ok(branches)
    }

    /// Whether a tmux session of exactly this name exists.
    pub(crate) fn has_session(&self, name: &str) -> bool {
        self.tmux_run(&["has-session", "-t", &format!("={name}")]).is_ok()
    }

    /// Runs tmux; a failure reads `exit status <n>`.
    pub(crate) fn tmux_run(&self, args: &[&str]) -> Result<(), String> {
        let mut cmd = tokio::process::Command::new("tmux");
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let status = self
            .runtime
            .block_on(async { tokio::time::timeout(HELPER_TIMEOUT, cmd.status()).await })
            .map_err(|_| "tmux timed out".to_owned())?
            .map_err(|e| e.to_string())?;
        if status.success() { Ok(()) } else { Err(exit_text(status)) }
    }

    /// Runs a program with the terminal handed over; `drop_tmux` removes
    /// `TMUX` from its environment for a nested attach.
    pub(crate) fn run_interactive(&self, program: &str, args: &[&str], drop_tmux: bool) -> Result<(), String> {
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args);
        if drop_tmux {
            cmd.env_remove("TMUX");
        }
        let status = self.runtime.block_on(async { cmd.status().await }).map_err(|e| e.to_string())?;
        if status.success() { Ok(()) } else { Err(exit_text(status)) }
    }

    /// Copies `text` to the system clipboard through the platform's helper:
    /// `pbcopy` on macOS; elsewhere `wl-copy` under Wayland, then `xclip`,
    /// then `xsel`.
    pub(crate) fn copy(&self, text: &str) -> Result<(), String> {
        let candidates: Vec<(&str, &[&str])> = if cfg!(target_os = "macos") {
            vec![("pbcopy", &[])]
        } else {
            let mut c: Vec<(&str, &[&str])> = Vec::new();
            if std::env::var("WAYLAND_DISPLAY").is_ok_and(|v| !v.is_empty()) {
                c.push(("wl-copy", &[]));
            }
            c.push(("xclip", &["-in", "-selection", "clipboard"]));
            c.push(("xsel", &["--input", "--clipboard"]));
            c
        };
        let mut last = "No clipboard utilities available. Please install xsel, xclip, wl-clipboard or Termux:API add-on for termux-clipboard-get/set.".to_owned();
        for (program, args) in candidates {
            match self.pipe_to(program, args, text) {
                Ok(()) => return Ok(()),
                Err(None) => {}
                Err(Some(e)) => {
                    last = e;
                    break;
                }
            }
        }
        Err(last)
    }

    /// Runs `program` with `text` on stdin. `Err(None)` when it could not
    /// be started, so the next helper is tried.
    fn pipe_to(&self, program: &str, args: &[&str], text: &str) -> Result<(), Option<String>> {
        use tokio::io::AsyncWriteExt;
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        self.runtime.block_on(async {
            let mut child = cmd.spawn().map_err(|_| None)?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(text.as_bytes()).await.map_err(|e| Some(e.to_string()))?;
            }
            let status = tokio::time::timeout(HELPER_TIMEOUT, child.wait())
                .await
                .map_err(|_| Some(format!("{program} timed out")))?
                .map_err(|e| Some(e.to_string()))?;
            if status.success() { Ok(()) } else { Err(Some(exit_text(status))) }
        })
    }

    /// Runs `$EDITOR` on `path`, at `line` when the editor takes one, with the
    /// terminal handed over.
    pub(crate) fn run_editor(&self, editor: &str, path: &Path, line: Option<usize>) -> Result<(), String> {
        // Spawned inside the runtime: tokio needs its reactor to spawn.
        let status = self
            .runtime
            .block_on(async { tokio::process::Command::new(editor).args(line_arg(editor, line)).arg(path).status().await })
            .map_err(|e| e.to_string())?;
        if status.success() { Ok(()) } else { Err(exit_text(status)) }
    }
}

/// `+<line>` for the editors known to take it before the path.
fn line_arg(editor: &str, line: Option<usize>) -> Option<String> {
    const EDITORS: [&str; 10] =
        ["vi", "vim", "nvim", "gvim", "mvim", "nano", "emacs", "emacsclient", "kak", "micro"];
    let name = Path::new(editor).file_name()?.to_str()?;
    line.filter(|_| EDITORS.contains(&name)).map(|n| format!("+{n}"))
}

/// The text for a failed process: `exit status <n>`.
fn exit_text(status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit status {code}"),
        None => status.to_string(),
    }
}

fn unexpected() -> String {
    "unexpected reply from daemon".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_editors_get_a_line() {
        for editor in ["vi", "/usr/bin/vim", "nvim", "gvim", "mvim", "nano", "emacs", "emacsclient", "kak", "/opt/x/micro"] {
            assert_eq!(line_arg(editor, Some(12)).as_deref(), Some("+12"), "{editor}");
            assert_eq!(line_arg(editor, None), None);
        }
        for editor in ["code", "hx", "/opt/vim/ed", "nvim-qt", "true"] {
            assert_eq!(line_arg(editor, Some(12)), None, "{editor}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_editor_gets_the_line_before_the_path_and_its_failure_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let editor = tmp.path().join("vim");
        std::fs::write(&editor, "#!/bin/sh\nfor last; do :; done\necho \"$@\" > \"$last\"\n[ $# -eq 1 ]\n").unwrap();
        std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (service, editor) = (Service::new().unwrap(), editor.to_str().unwrap());
        let file = tmp.path().join("f");
        // The script fails when it gets two arguments.
        assert_eq!(service.run_editor(editor, &file, None), Ok(()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{}\n", file.display()));
        assert!(service.run_editor(editor, &file, Some(7)).unwrap_err().starts_with("exit status 1"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("+7 {}\n", file.display()));
    }
}
