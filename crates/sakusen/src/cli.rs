//! Command-line definitions.

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "sakusen",
    about = "Sakusen orchestrates coding agents",
    disable_version_flag = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a new task
    #[command(
        long_about = "Create a new task with the given input.\n\nThe input can be provided as a positional argument or via stdin.\nThe daemon must be running."
    )]
    Create(Box<CreateArgs>),
    /// List all tasks or show task detail
    Tasks(TasksArgs),
    /// Edit a task's fields
    Edit(EditArgs),
    /// Stop a running task
    Stop(StopArgs),
    /// Retry a failed task
    #[command(
        long_about = "Retry a task. By default the workflow restarts from the first step. Pass --from-step <name> to restart at a specific step while preserving completed work from earlier steps. Pass --resume to re-run the step the task stopped at by resuming its recorded headless agent session (--from-step must then be empty or that step; parallel groups, fanout steps and tmux steps are rejected)."
    )]
    Retry(RetryArgs),
    /// Retry only the merge of a merge-failed task
    #[command(
        long_about = "Re-run finalization (verify, merge, summarize, cleanup) for a merge-failed task without re-running any workflow step. A repeat failure leaves the task merge-failed with the new error."
    )]
    RetryMerge(StopArgs),
    /// Revert all commits made by a task
    Revert(StopArgs),
    /// Continue a task (awaiting-approval, completed, failed, or merge-failed)
    Continue(ContinueArgs),
    /// Show recent logs for a task
    Logs(LogsArgs),
    /// Delete a task
    Delete(DeleteArgs),
    /// Manually start an agent for a task
    Start(TaskIdArg),
    /// List all running agents
    #[command(alias = "list")]
    Agents(AgentsArgs),
    /// Attach to a task's tmux session
    Attach(TaskIdArg),
    /// Detach worktree branch so it can be checked out elsewhere
    Detach(StopArgs),
    /// Reattach branch to worktree after detach
    #[command(name = "attach-branch")]
    AttachBranch(StopArgs),
    /// Remove worktrees for completed/failed tasks
    Cleanup(CleanupArgs),
    /// Manage task dependencies (which tasks block which)
    #[command(name = "depends-on", subcommand)]
    DependsOn(DependsOnCommand),
    /// Manage tracks (hierarchical context containers tasks attach to)
    #[command(subcommand)]
    Tracks(TracksCommand),
    /// Manage routines (workflow invocation bindings)
    #[command(
        long_about = "List and manage the routines declared under the top-level routines: section\nof .sakusen.yml. A routine binds a workflow to a way of invoking it: pins, an\noptional cadence, and a name you can run on demand. Routines are read-only here\n(edit the yml to add or change them); this command surfaces their schedule,\npause state and run history, and can pause/resume or run one now.",
        args_conflicts_with_subcommands = true
    )]
    Routines(RoutinesArgs),
    /// Manage the daemon's project registry
    #[command(
        long_about = "List and remove the projects the daemon has registered. A project is\nregistered the first time sakusen is used in it and stays registered until\nremoved here, even after its directory is deleted."
    )]
    Projects(ProjectsArgs),
    /// Block until any of the given tasks reaches a target status
    #[command(
        long_about = "Block until any of the given tasks reaches one of the target statuses, then\nprint a JSON result {matched, tasks, timed_out} to stdout.\n\nDefault statuses: completed (the branch landed), failed, merge-failed and\nmerge-blocked (not terminal, but needs attention). Override with --status,\nrepeatable. When waiting on several tasks, re-run with the IDs not yet matched.\n\nMeant for scripts and background shell use; it does not need $SAKUSEN_TASK_ID.\n\nExit codes: 0 = a task matched, 2 = timed out, 1 = error."
    )]
    Wait(WaitArgs),
    /// Print a task's saved step output to stdout
    #[command(name = "step-output")]
    StepOutput(StepOutputArgs),
    /// Publish the items a later fanout step spawns child tasks from
    #[command(
        name = "publish-items",
        long_about = "Publish a JSON array of items for a later fanout step (whose from: names\nthis step) to spawn one child task per item. Each item is an object with\n\"input\" (required) and optional \"slug\", \"title\" and \"needs\".\n\nThe step must be running; each call replaces the list it published earlier.\n--task and --step default to $SAKUSEN_TASK_ID and $SAKUSEN_STEP, so inside a\nrunning step:\n\n  sakusen publish-items --file items.json"
    )]
    PublishItems(PublishItemsArgs),
    /// Manage the Sakusen daemon
    #[command(subcommand)]
    Daemon(DaemonCommand),
    /// Run an MCP server over stdio that talks to the sakusen daemon
    #[command(
        long_about = "Run a Model Context Protocol server that exposes a safe-by-default\nsubset of the sakusen daemon to MCP clients (e.g. Claude Code sessions).\n\nThe server speaks MCP over stdin/stdout, so it should be launched by the\nclient — typically by adding it to the client's MCP server configuration.\n\nThe server requires a running sakusen daemon — it does not start one. Run\n'sakusen daemon start' first."
    )]
    Mcp(IgnoredArgs),
    /// Initialize Sakusen in the current project
    Init(IgnoredArgs),
    /// Launch the TUI (connects to daemon)
    Tui(TuiArgs),
    /// Validate a .sakusen.yml configuration file
    Validate(ValidateArgs),
    /// Print the sakusen version
    Version(IgnoredArgs),
    /// Generate the autocompletion script for the specified shell
    #[command(subcommand)]
    Completion(CompletionShell),
}

/// `completion` subcommands.
#[derive(Debug, Subcommand)]
pub enum CompletionShell {
    /// Generate the autocompletion script for bash
    Bash,
    /// Generate the autocompletion script for zsh
    Zsh,
    /// Generate the autocompletion script for fish
    Fish,
    /// Generate the autocompletion script for powershell
    Powershell,
}

/// `tui` flags.
#[derive(Debug, Args)]
pub struct TuiArgs {
    /// Show tasks from all projects
    #[arg(short = 'g', long)]
    pub global: bool,
    /// Extra positional arguments are ignored.
    #[arg(hide = true)]
    pub ignored: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Config file to validate; default ./.sakusen.yml
    pub path: Option<String>,
    /// Validate the single file without merging the global tier or resolving agent references
    #[arg(long = "file-only")]
    pub file_only: bool,
    /// Dry-run a dynamic workflow file against the current project's merged config
    #[arg(long, default_value = "")]
    pub workflow: String,
}

/// `daemon` subcommands. Extra positional arguments
/// are ignored.
#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    /// Start the daemon
    #[command(
        long_about = "Start the Sakusen daemon. The process runs in the foreground; run 'sakusen daemon install' to have launchd/systemd supervise and restart it."
    )]
    Start(IgnoredArgs),
    /// Stop the daemon gracefully
    Stop(IgnoredArgs),
    /// Check if daemon is running
    Status(IgnoredArgs),
    /// Show the daemon's worker slots in use and its max_workers
    Workers(IgnoredArgs),
    /// Install and start the daemon as a user service (launchd/systemd)
    #[command(
        long_about = "Install the daemon as a user service that starts at login and restarts when it dies:\na LaunchAgent on macOS, a systemd --user unit on Linux. PATH, HOME and XDG_CONFIG_HOME\nare captured from this shell; re-run install after changing PATH. Secrets are not\ncaptured; see \"Running supervised\" in the README."
    )]
    Install(IgnoredArgs),
    /// Stop the daemon service and remove it
    Uninstall(IgnoredArgs),
}

/// Positional arguments a command accepts and ignores.
#[derive(Debug, Args)]
pub struct IgnoredArgs {
    #[arg(hide = true)]
    pub ignored: Vec<String>,
}

/// `create` flags; every string defaults to empty and, as
/// with pflag, takes the next argument as its value even when it starts
/// with a dash.
#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Task input; read from stdin when omitted
    pub input: Option<String>,
    /// Task priority (low, medium, high, urgent)
    #[arg(short = 'p', long, default_value = "", allow_hyphen_values = true)]
    pub priority: String,
    /// Branch name template
    #[arg(short = 'b', long, default_value = "", allow_hyphen_values = true)]
    pub branch: String,
    /// Workflow to use
    #[arg(short = 'w', long, default_value = "", allow_hyphen_values = true)]
    pub workflow: String,
    /// Task title (skips generated title)
    #[arg(short = 't', long, default_value = "", allow_hyphen_values = true)]
    pub title: String,
    /// Task slug (skips generated slug)
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub slug: String,
    /// Agent start directory within the checkout
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub workdir: String,
    /// Branch to branch from and merge into
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub target: String,
    /// Use an existing branch
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub checkout: String,
    /// Track slug or ID
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub track: String,
    /// Create as a follow-up of this task ID (waits for it; lands on its branch while unmerged, locally or on origin; prompts read it via {{follow_up.*}})
    #[arg(long = "follow-up-of", default_value = "", allow_hyphen_values = true)]
    pub follow_up_of: String,
    /// RFC3339 time before which the task stays pending
    #[arg(long = "not-before", allow_hyphen_values = true)]
    pub not_before: Option<String>,
    /// Run in the project directory instead of a worktree
    #[arg(long = "no-worktree", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub no_worktree: Option<bool>,
}

/// `edit` flags; an empty value counts as not given.
#[derive(Debug, Args)]
pub struct EditArgs {
    pub task_id: String,
    /// New title
    #[arg(short = 't', long, default_value = "")]
    pub title: String,
    /// New input
    #[arg(short = 'i', long, default_value = "")]
    pub input: String,
    /// New summary
    #[arg(short = 's', long, default_value = "")]
    pub summary: String,
    /// New priority (low, medium, high, urgent)
    #[arg(short = 'p', long, default_value = "")]
    pub priority: String,
    /// Text appended to a step's prompt at launch, as STEP=TEXT (repeatable; STEP= clears it)
    #[arg(long = "step-context", value_name = "STEP=TEXT", action = clap::ArgAction::Append)]
    pub step_context: Vec<String>,
}

/// `logs` flags.
#[derive(Debug, Args)]
pub struct LogsArgs {
    pub task_id: String,
    /// Show only the last N lines (0 = all)
    #[arg(short = 'n', long, default_value_t = 0, allow_negative_numbers = true)]
    pub tail: i64,
}

/// `step-output` flags.
#[derive(Debug, Args)]
pub struct StepOutputArgs {
    pub task_id: String,
    /// Step whose output to print
    #[arg(long, default_value = "")]
    pub step: String,
    /// Print every saved step output as JSON
    #[arg(long)]
    pub all: bool,
}

/// `publish-items` flags.
#[derive(Debug, Args)]
pub struct PublishItemsArgs {
    /// Task publishing the items (default $SAKUSEN_TASK_ID)
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    pub task: i64,
    /// Step publishing the items (default $SAKUSEN_STEP)
    #[arg(long, default_value = "")]
    pub step: String,
    /// JSON file holding the items array ('-' reads stdin)
    #[arg(long, short = 'f', default_value = "-")]
    pub file: String,
}

/// `tasks` flags.
#[derive(Debug, Args)]
pub struct TasksArgs {
    pub task_id: Option<String>,
    /// Output as JSON
    #[arg(short = 'j', long)]
    pub json: bool,
    /// Only tasks created by this routine
    #[arg(long = "routine-id", default_value_t = 0)]
    pub routine_id: i64,
}

/// `stop` arguments.
#[derive(Debug, Args)]
pub struct StopArgs {
    pub task_id: String,
}

/// `retry` flags.
#[derive(Debug, Args)]
pub struct RetryArgs {
    pub task_id: String,
    /// Restart from this workflow step (preserves earlier steps' captured output)
    #[arg(long = "from-step", default_value = "")]
    pub from_step: String,
    /// Resume the stopped-at step's recorded headless agent session instead of starting fresh
    #[arg(long)]
    pub resume: bool,
}

/// `continue` flags.
#[derive(Debug, Args)]
pub struct ContinueArgs {
    pub task_id: String,
    /// Workflow to continue with (resets a terminal task)
    #[arg(short = 'w', long, default_value = "")]
    pub workflow: String,
    /// Optional follow-up prompt passed when continuing with a workflow
    #[arg(long, default_value = "")]
    pub prompt: String,
}

/// One task ID argument.
#[derive(Debug, Args)]
pub struct TaskIdArg {
    pub task_id: String,
}

/// `delete` flags.
#[derive(Debug, Args)]
pub struct DeleteArgs {
    pub task_id: String,
    /// Skip confirmation prompt
    #[arg(short = 'y', long)]
    pub yes: bool,
}

/// `cleanup` arguments.
#[derive(Debug, Args)]
pub struct CleanupArgs {
    pub task_id: Option<String>,
}

/// `depends-on` subcommands.
#[derive(Debug, Subcommand)]
pub enum DependsOnCommand {
    /// Mark <task_id> as blocked by <blocked_by_id>
    Add(DependencyArgs),
    /// Remove the dependency that <blocked_by_id> blocks <task_id>
    Rm(DependencyArgs),
    /// List the tasks that block <task_id>
    List(TaskIdArg),
}

/// Two task IDs: the blocked task, then its blocker.
#[derive(Debug, Args)]
pub struct DependencyArgs {
    pub task_id: String,
    pub blocked_by_id: String,
}

/// `projects`: bare, it lists. Positional arguments are only
/// captured to be rejected.
#[derive(Debug, Args)]
pub struct ProjectsArgs {
    #[command(subcommand)]
    pub command: Option<ProjectsCommand>,
    #[arg(hide = true)]
    pub extra: Vec<String>,
}

/// `projects` subcommands.
#[derive(Debug, Subcommand)]
pub enum ProjectsCommand {
    /// List registered projects
    List(IgnoredArgs),
    /// Remove a project from the registry
    #[command(
        long_about = "Remove a project from the registry, deleting its tasks and everything\nrecorded for them (steps, step outputs, dependency edges, routines, tracks). When\nthe project directory still exists, the tasks' worktrees, branches and logs are\nremoved too. A project whose directory is gone can still be removed.\n\nRemoval is refused while the project has any task that is not completed,\nfailed or merge-failed. An all-digit argument is a project id; write a path\nlike ./123 to mean a directory."
    )]
    Remove(ProjectsRemoveArgs),
}

/// `projects remove` flags.
#[derive(Debug, Args)]
pub struct ProjectsRemoveArgs {
    /// <path|id>
    pub refs: Vec<String>,
    /// Skip confirmation prompt
    #[arg(short = 'y', long)]
    pub yes: bool,
    /// Remove every registered project whose directory no longer exists
    #[arg(long)]
    pub missing: bool,
}

/// `wait` flags.
#[derive(Debug, Args)]
pub struct WaitArgs {
    #[arg(required = true)]
    pub task_ids: Vec<String>,
    /// Target status (repeatable); default completed, failed, merge-failed, merge-blocked
    #[arg(long = "status", action = clap::ArgAction::Append)]
    pub status: Vec<String>,
    /// Give up after this long (e.g. 30m); 0 waits indefinitely
    #[arg(long, default_value = "0s", allow_hyphen_values = true)]
    pub timeout: String,
}

/// `tracks` subcommands.
#[derive(Debug, Subcommand)]
pub enum TracksCommand {
    /// Create a new track
    Create(TracksCreateArgs),
    /// List tracks visible from this project (project + global)
    List(TracksListArgs),
    /// Show a track's metadata and its rendered {{track.context}}
    Show(TracksShowArgs),
    /// Replace (or --append to) a track's own context
    #[command(
        name = "set-context",
        long_about = "Set a track's own context. The context can be provided as a positional\nargument or via stdin. By default the existing context is replaced; pass\n--append to concatenate with a blank-line separator instead."
    )]
    SetContext(TracksSetContextArgs),
    /// Replace a track's description
    #[command(
        name = "set-description",
        long_about = "Set a track's description — the stable one-liner stating what the track is\nfor, which routing agents read when picking a track. The description can be\nprovided as a positional argument or via stdin, and always replaces the\nexisting one (an empty value clears it). Use set-context for the accumulating\nworking context instead."
    )]
    SetDescription(TracksSetDescriptionArgs),
}

/// `agents` flags.
#[derive(Debug, Args)]
pub struct AgentsArgs {
    /// Output as JSON
    #[arg(short = 'j', long)]
    pub json: bool,
    /// Extra positional arguments are ignored.
    #[arg(hide = true)]
    pub ignored: Vec<String>,
}

/// `tracks list` flags.
#[derive(Debug, Args)]
pub struct TracksListArgs {
    /// Output as JSON
    #[arg(short = 'j', long)]
    pub json: bool,
}

/// `tracks create` flags.
#[derive(Debug, Args)]
pub struct TracksCreateArgs {
    pub name: String,
    /// Parent track (slug or numeric ID)
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub parent: String,
    /// Create a global track (attachable from any project)
    #[arg(long)]
    pub global: bool,
    /// Workflow to run for tasks attached to this track
    #[arg(short = 'w', long, default_value = "", allow_hyphen_values = true)]
    pub workflow: String,
    /// Initial context seed
    #[arg(short = 'c', long, default_value = "", allow_hyphen_values = true)]
    pub context: String,
    /// Stable one-liner describing the track's purpose (primes track selection)
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub description: String,
}

/// `tracks show` arguments.
#[derive(Debug, Args)]
pub struct TracksShowArgs {
    /// <slug-or-id>
    pub track: String,
    /// Output as JSON
    #[arg(short = 'j', long)]
    pub json: bool,
}

/// `tracks set-description` arguments.
#[derive(Debug, Args)]
pub struct TracksSetDescriptionArgs {
    /// <slug-or-id>
    pub track: String,
    /// The description; read from stdin when omitted
    pub description: Option<String>,
}

/// `tracks set-context` arguments.
#[derive(Debug, Args)]
pub struct TracksSetContextArgs {
    /// <slug-or-id>
    pub track: String,
    /// The context; read from stdin when omitted
    pub context: Option<String>,
    /// Append to the existing context instead of replacing it
    #[arg(long)]
    pub append: bool,
}

/// `routines`: bare, it lists and ignores extra arguments.
#[derive(Debug, Args)]
pub struct RoutinesArgs {
    #[command(subcommand)]
    pub command: Option<RoutinesCommand>,
    #[arg(hide = true)]
    pub ignored: Vec<String>,
}

/// `routines` subcommands.
#[derive(Debug, Subcommand)]
pub enum RoutinesCommand {
    /// List routines for this project
    List,
    /// Show a routine
    Show(RoutineName),
    /// Pause a scheduled routine
    Pause(RoutineName),
    /// Resume a paused routine
    Resume(RoutineName),
    /// List tasks a routine has created
    Runs(RoutineName),
    /// Run a routine now (does not advance its schedule)
    #[command(
        long_about = "Run a routine now. The optional input argument becomes {{task.input}} for\nthis run, overriding the routine's own input:. Routines whose workflow needs an\ninput they do not supply themselves require the argument."
    )]
    Run(RoutineRunArgs),
}

/// One routine name.
#[derive(Debug, Args)]
pub struct RoutineName {
    pub name: String,
}

/// `routines run <name> [input]`.
#[derive(Debug, Args)]
pub struct RoutineRunArgs {
    pub name: String,
    pub input: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::{Cli, Command};
    use clap::Parser;

    #[test]
    fn edit_summary_and_step_context_flags() {
        let cli = Cli::try_parse_from(["sakusen", "edit", "1", "-s", "S", "--step-context", "a=x"]).unwrap();
        let Command::Edit(args) = cli.command else { panic!("not edit") };
        assert_eq!((args.summary.as_str(), args.step_context.as_slice()), ("S", ["a=x".to_owned()].as_slice()));
        assert!(Cli::try_parse_from(["sakusen", "edit", "1", "--context", "S"]).is_err());
    }

    #[test]
    fn step_output_replaces_step_context_command() {
        let cli = Cli::try_parse_from(["sakusen", "step-output", "1", "--all"]).unwrap();
        assert!(matches!(cli.command, Command::StepOutput(ref a) if a.all));
        assert!(Cli::try_parse_from(["sakusen", "step-context", "1", "--all"]).is_err());
    }
}
