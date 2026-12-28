//! Sakusen command-line binary and composition root.
#![forbid(unsafe_code)]

mod cli;
mod complete;
mod daemon_cmd;
mod edit_cmd;
mod init_cmd;
mod logs_cmd;
mod registry_cmd;
mod retry_cmd;
mod tasks_cmd;
mod routines_cmd;
mod sigpipe;
mod tracks_cmd;
mod usage_error;
mod validate;
mod wait_cmd;

use clap::{CommandFactory, FromArgMatches};
use clap::error::ErrorKind;
use cli::{Cli, Command};
use domain::instance::Env;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

/// A command failure, rendered once by [`main`].
#[derive(Debug)]
pub enum CliError {
    /// The command failed; printed as `Error: <msg>`.
    Failed(String),
    /// The command already wrote its output and ends with this status
    /// (`wait` timing out).
    Exit(u8),
}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> CliError {
        CliError::Failed(e.to_string())
    }
}

/// A command that needs a project ran outside one.
pub const NO_PROJECT_CONFIG: &str = "no .sakusen.yml found — run 'sakusen init' first";

/// Process context the commands read, captured once.
pub struct Ctx {
    pub env: Env,
    pub cwd: PathBuf,
}

fn main() -> ExitCode {
    // Not locked up front: `mcp` writes stdout from the runtime's blocking
    // threads, and a lock held here would block them.
    let mut stdout = sigpipe::Guarded(std::io::stdout());
    // Not locked up front: the daemon logs to stderr from its worker
    // threads, and a lock held here would block them.
    let mut stderr = sigpipe::Guarded(std::io::stderr());
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(complete::ENTRY) {
        let result = std::env::current_dir().map_err(CliError::from).and_then(|cwd| {
            let ctx = Ctx { env: Env::from_process(), cwd };
            complete::complete(&ctx, args.get(1..).unwrap_or_default(), &mut stdout)
        });
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(CliError::Failed(msg)) => {
                let _ = writeln!(stderr, "Error: {msg}");
                ExitCode::from(1)
            }
            Err(CliError::Exit(code)) => ExitCode::from(code),
        };
    }
    let cli = match parse() {
        Ok(cli) => cli,
        Err(e) => {
            // Help and version requests are successful output. Other parse
            // errors are usage errors. The root and the grouping commands
            // print their help instead.
            if let Some(help) = group_help(&e) {
                let _ = write!(stdout, "{help}");
                return ExitCode::SUCCESS;
            }
            let (w, code): (&mut dyn Write, _) = match e.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => (&mut stdout, 0),
                _ => (&mut stderr, 1),
            };
            let _ = match unknown_command(&e).or_else(|| usage_error::render(&e, &args)) {
                Some(text) => write!(w, "{text}"),
                None => write!(w, "{}", e.render()),
            };
            return ExitCode::from(code);
        }
    };
    match run(cli, &mut stdout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Failed(msg)) => {
            let _ = writeln!(stderr, "Error: {msg}");
            ExitCode::from(1)
        }
        Err(CliError::Exit(code)) => ExitCode::from(code),
    }
}

/// The command path an error's usage line names, such as `sakusen daemon`.
fn error_path(e: &clap::Error) -> String {
    use clap::error::{ContextKind, ContextValue};
    let usage = match e.get(ContextKind::Usage) {
        Some(ContextValue::StyledStr(u)) => u.to_string(),
        _ => String::new(),
    };
    usage
        .lines()
        .next()
        .unwrap_or_default()
        .trim_start_matches("Usage:")
        .split_whitespace()
        .take_while(|w| !w.starts_with('[') && !w.starts_with('<'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Commands with no action of their own: run bare they print their help
/// and exit 0, and the groups do so even before an unknown subcommand name.
const GROUPS: [&str; 4] = ["completion", "daemon", "depends-on", "tracks"];

/// The help to print for a missing or, under a group, unknown subcommand.
/// The command is read from the arguments: clap's usage context names the
/// root for these errors.
fn group_help(e: &clap::Error) -> Option<String> {
    if !matches!(
        e.kind(),
        ErrorKind::MissingSubcommand
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            | ErrorKind::InvalidSubcommand
    ) {
        return None;
    }
    let words: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    match words.first() {
        None if e.kind() != ErrorKind::InvalidSubcommand => Some(Cli::command().render_help().to_string()),
        Some(name) if GROUPS.contains(&name.as_str()) && words.len() <= 2 => {
            let mut root = Cli::command();
            // Building sets each subcommand's full display name.
            root.build();
            root.find_subcommand_mut(name).map(|c| c.render_help().to_string())
        }
        _ => None,
    }
}

/// The unknown-command text for a clap `InvalidSubcommand` error:
/// `Error: unknown command "<arg>" for "<command path>"`, the "did you mean"
/// suggestions when clap has any, then the usage, once.
fn unknown_command(e: &clap::Error) -> Option<String> {
    use clap::error::{ContextKind, ContextValue};
    if e.kind() != ErrorKind::InvalidSubcommand {
        return None;
    }
    let ContextValue::String(arg) = e.get(ContextKind::InvalidSubcommand)? else {
        return None;
    };
    let usage = match e.get(ContextKind::Usage) {
        Some(ContextValue::StyledStr(u)) => u.to_string(),
        _ => String::new(),
    };
    let path = error_path(e);
    let path = if path.is_empty() { "sakusen".to_owned() } else { path };
    let mut text = format!(
        "Error: unknown command {} for {}\n",
        domain::text::quote(arg),
        domain::text::quote(&path)
    );
    let suggestions: Vec<String> = match e.get(ContextKind::SuggestedSubcommand) {
        Some(ContextValue::String(s)) => vec![s.clone()],
        Some(ContextValue::Strings(s)) => s.clone(),
        _ => Vec::new(),
    };
    if !suggestions.is_empty() {
        text.push_str("\nDid you mean this?\n");
        for s in &suggestions {
            text.push_str(&format!("\t{s}\n"));
        }
    }
    if !usage.is_empty() {
        text.push('\n');
        text.push_str(usage.trim_end());
        text.push('\n');
    }
    Some(text)
}

/// Applies `setting` to `cmd` and every subcommand below it.
fn for_all(cmd: clap::Command, setting: fn(clap::Command) -> clap::Command) -> clap::Command {
    setting(cmd).mut_subcommands(|sub| for_all(sub, setting))
}

/// Parses the process arguments. A repeated flag is not an error: the
/// last value wins.
fn parse() -> Result<Cli, clap::Error> {
    let cmd = for_all(Cli::command(), |c| c.args_override_self(true));
    let matches = cmd.try_get_matches()?;
    Cli::from_arg_matches(&matches)
}

fn run(cli: Cli, out: &mut dyn Write) -> Result<(), CliError> {
    let ctx = Ctx {
        env: Env::from_process(),
        cwd: std::env::current_dir()?,
    };
    // Every command loads the configuration first. `validate` reports
    // config errors itself, so it skips this.
    let Command::Validate(args) = &cli.command else {
        let cfg = load_config(&ctx)
            .map_err(|e| CliError::Failed(format!("failed to load config: {e}")))?;
        // `create`, `agents`, `tracks` and `routines` need a project file;
        // the other commands here are exempt.
        if matches!(cli.command, Command::Create(_) | Command::Agents(_) | Command::Tracks(_) | Command::Routines(_))
            && !cfg.project_config_found
        {
            return Err(CliError::Failed(NO_PROJECT_CONFIG.to_owned()));
        }
        return match &cli.command {
            Command::Create(args) => tasks_cmd::create(&ctx, &cfg, args, out),
            Command::Tasks(args) => tasks_cmd::tasks(&ctx, args, out),
            Command::Edit(args) => edit_cmd::edit(&ctx, args, out),
            Command::Stop(args) => retry_cmd::stop(&ctx, args, out),
            Command::Retry(args) => retry_cmd::retry(&ctx, args, out),
            Command::RetryMerge(args) => retry_cmd::retry_merge(&ctx, args, out),
            Command::Revert(args) => retry_cmd::revert(&ctx, args, out),
            Command::Detach(args) => retry_cmd::detach(&ctx, args, out),
            Command::AttachBranch(args) => retry_cmd::attach_branch(&ctx, args, out),
            Command::Continue(args) => retry_cmd::continue_task(&ctx, args, out),
            Command::Logs(args) => logs_cmd::logs(&ctx, args, out),
            Command::StepOutput(args) => logs_cmd::step_output(&ctx, args, out),
            Command::PublishItems(args) => logs_cmd::publish_items(&ctx, args, out),
            Command::Delete(args) => registry_cmd::delete(&ctx, args, out),
            Command::Start(args) => registry_cmd::start(&ctx, args, out),
            Command::Agents(args) => registry_cmd::agents(&ctx, args, out),
            Command::Attach(args) => registry_cmd::attach(&ctx, args),
            Command::Cleanup(args) => registry_cmd::cleanup(&ctx, args, out),
            Command::DependsOn(cmd) => registry_cmd::depends_on(&ctx, cmd, out),
            Command::Projects(args) => registry_cmd::projects(&ctx, args, out),
            Command::Tracks(cmd) => {
                let project_dir = cfg.project_dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                tracks_cmd::run(&ctx, &project_dir, cmd, out)
            }
            Command::Routines(args) => {
                let project_dir = cfg.project_dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                routines_cmd::run(&ctx, &project_dir, args, out)
            }
            Command::Wait(args) => wait_cmd::wait(&ctx, args, out),
            Command::Daemon(cmd) => daemon_cmd::run(&ctx, cmd, out),
            Command::Mcp(_) => mcp(&ctx),
            Command::Init(_) => init_cmd::init(&ctx, out),
            Command::Version(_) => version(out),
            Command::Completion(shell) => complete::script(shell, out),
            Command::Tui(args) => tui(&ctx, args.global, out),
            Command::Validate(_) => Ok(()),
        };
    };
    validate::run(&ctx, args, out)
}

/// The merged configuration of the project containing the working
/// directory: the project tier is the nearest `.sakusen.yml` up to the git
/// toplevel.
fn load_config(ctx: &Ctx) -> Result<config::Config, config::LoadError> {
    let root = match config::find_project_root(&ctx.cwd) {
        Ok(Some((dir, config::ProjectRootKind::Marker))) => dir,
        _ => ctx.cwd.clone(),
    };
    config::load(&ctx.env, &root)
}

/// Runs one future on a current-thread runtime, for commands that talk to
/// the daemon or run helpers. The daemon builds its own runtime.
pub fn block_on<F: std::future::Future>(future: F) -> Result<F::Output, CliError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Ok(runtime.block_on(future))
}

/// `sakusen mcp`: serves until stdin closes.
fn mcp(ctx: &Ctx) -> Result<(), CliError> {
    block_on(mcp::serve(ctx.env.clone()))?.map_err(CliError::Failed)
}

/// `sakusen tui`: scoped to the project found from the working
/// directory, else global.
fn tui(ctx: &Ctx, global: bool, out: &mut dyn Write) -> Result<(), CliError> {
    let (project, kind) = match config::find_project_root(&ctx.cwd) {
        Ok(Some((dir, kind))) if !global => (Some(dir), Some(kind)),
        _ => (None, None),
    };
    let scope = match &project {
        Some(dir) => tui::Scope::Project(domain::task::project_name_from_path(dir)),
        None => tui::Scope::Global,
    };
    // The list's starting columns come from the configuration.
    // Task info resolves workflows by name from the same configuration,
    // and attach reads the nested-attach setting.
    let cfg = config::load(&ctx.env, project.as_deref().unwrap_or(&ctx.cwd)).ok();
    let form_defaults = match (&project, kind) {
        (Some(dir), Some(config::ProjectRootKind::Marker)) => project_form_defaults(ctx, dir),
        _ => tui::FormDefaults::default(),
    };
    let opts = tui::Options {
        socket: domain::instance::socket_path(&ctx.env),
        scope,
        project_path: project,
        display: cfg.as_ref().map(|c| c.options.clone()).unwrap_or_default(),
        workflows: cfg.as_ref().map(|c| c.workflows.clone()).unwrap_or_default(),
        nested_attach: cfg.as_ref().map(|c| c.tmux_nested_attach_behavior.clone()).unwrap_or_default(),
        form_defaults,
        config: cfg,
        env: ctx.env.clone(),
    };
    tui::run(opts, out).map_err(CliError::Failed)
}

/// The New Task form's saved project defaults, read from the database and
/// registering the project on first use. Any failure leaves
/// the built-in defaults.
fn project_form_defaults(ctx: &Ctx, dir: &std::path::Path) -> tui::FormDefaults {
    let db = domain::instance::db_path(&ctx.env);
    let dir = dir.to_path_buf();
    let read = async move {
        let (store, thread) = store::open(&db).await.ok()?;
        let project = store.get_or_create_project(dir).await.ok();
        drop(store);
        thread.join().await;
        project
    };
    match block_on(read) {
        Ok(Some(p)) => tui::FormDefaults {
            worktree: p.default_worktree,
            branch_mode: p.default_branch_mode,
            workflow: p.default_workflow,
        },
        _ => tui::FormDefaults::default(),
    }
}

/// `sakusen version`: the version stamped at build time through
/// `SAKUSEN_VERSION`, else `dev`.
fn version(out: &mut dyn Write) -> Result<(), CliError> {
    writeln!(out, "{}", option_env!("SAKUSEN_VERSION").unwrap_or("dev"))?;
    Ok(())
}
