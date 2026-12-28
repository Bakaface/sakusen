//! Ordinary loading: built-in defaults, then the global daemon file, the
//! global `.sakusen.yml`, and the project `.sakusen.yml`, each overriding the
//! one before.
//!
//! File I/O here is blocking. Callers inside the async runtime run these
//! functions through `spawn_blocking` so they never stall a runtime worker.

use crate::file::{GlobalFile, ProjectFile, WorkflowBody, WorkflowEntry};
use crate::messages;
use crate::origin::{Site, StepOrigin, Tier};
use crate::agents;
use crate::pool::{self, FileWorkflow, Files, Pool};
use crate::resolved::Config;
use crate::workflow::{StepKind, Workflow};
use crate::yaml::{YamlError, decode_first};
use domain::instance::{self, Env};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// Why loading failed. The text is what `failed to load config: ` wraps.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// A config file exists but cannot be read.
    #[error("open {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    /// A config file is not valid YAML for its shape.
    #[error("{0}")]
    Yaml(#[from] YamlError),
    /// A rule over the decoded or merged values failed.
    #[error("{0}")]
    Invalid(String),
    /// A failure inside a global-tier file. The text is the inner error's;
    /// `sakusen validate` uses the path to attribute it.
    #[error("{error}")]
    GlobalTier { path: PathBuf, error: Box<LoadError> },
}

/// Loads the configuration for a command run in `cwd`.
///
/// The project root is `cwd` when it holds a `.sakusen.yml`; otherwise no
/// project tier is loaded. Callers starting from a working directory find the
/// root first with [`crate::find_project_root`].
pub fn load(env: &Env, cwd: &Path) -> Result<Config, LoadError> {
    load_at(env, cwd, Includes::Check)
}

/// Loads the configuration a task run uses. Its workflow is the stored
/// definition, whose includes were expanded at creation and are checked again
/// at step launch, so the configuration's own includes are not checked here.
pub fn load_for_run(env: &Env, cwd: &Path) -> Result<Config, LoadError> {
    load_at(env, cwd, Includes::Skip)
}

/// Whether loading checks prompt includes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Includes {
    Check,
    Skip,
}

fn load_at(env: &Env, cwd: &Path, includes: Includes) -> Result<Config, LoadError> {
    let mut cfg = Config::default();
    let global_pool = load_common(env, &mut cfg)?;
    let marker = cwd.join(instance::PROJECT_CONFIG_FILE);
    if crate::inputs::exists(&marker) {
        load_project_file(&marker, &mut cfg, Tier::Project, &global_pool)?;
        cfg.project_dir = Some(cwd.to_path_buf());
        cfg.project_config_found = true;
    }
    finish(env, &mut cfg, includes)?;
    Ok(cfg)
}

/// Loads the global tiers plus `project_file` as the project tier, the
/// pipeline `sakusen validate` shares with the daemon.
pub(crate) fn load_merged(
    env: &Env,
    project_dir: &Path,
    project_file: Option<&Path>,
) -> Result<Config, LoadError> {
    let mut cfg = Config::default();
    let global_pool = load_common(env, &mut cfg)?;
    if let Some(path) = project_file.filter(|p| crate::inputs::exists(p)) {
        load_project_file(path, &mut cfg, Tier::Project, &global_pool)?;
        cfg.project_config_found = true;
    }
    cfg.project_dir = Some(project_dir.to_path_buf());
    finish(env, &mut cfg, Includes::Check)?;
    Ok(cfg)
}

/// The global tiers alone, as `sakusen validate` loads them for the global
/// file: no project's tracks or prompts take part.
pub(crate) fn load_global(env: &Env) -> Result<Config, LoadError> {
    let file = global_sakusen_yml(env);
    let dir = file.as_deref().and_then(Path::parent).or(env.home()).unwrap_or(Path::new("/"));
    load_merged(env, dir, None)
}

/// The global `.sakusen.yml` in use: the first candidate that exists.
pub(crate) fn global_sakusen_yml(env: &Env) -> Option<PathBuf> {
    instance::global_sakusen_yml_candidates(env)
        .into_iter()
        .find(|p| crate::inputs::exists(p))
}

/// Loads the global tiers and returns the global workflow pool: what the global
/// `.sakusen.yml` resolved, for project string refs.
fn load_common(env: &Env, cfg: &mut Config) -> Result<Pool, LoadError> {
    if let Some(path) = instance::global_config_yaml_path(env) {
        load_global_file(&path, cfg).map_err(|error| LoadError::GlobalTier {
            path: path.clone(),
            error: Box::new(error),
        })?;
    }
    if let Some(path) = global_sakusen_yml(env) {
        // Global workflows do not see themselves while the global file
        // loads.
        load_project_file(&path, cfg, Tier::Global, &Pool::new()).map_err(|error| LoadError::GlobalTier {
            path: path.clone(),
            error: Box::new(error),
        })?;
    }
    // Everything the global tier resolved is global-scope: the entries kept
    // when the project lists no workflows, and the pool copies project refs
    // take.
    for wf in &mut cfg.workflows {
        wf.from_global = true;
    }
    Ok(snapshot(&cfg.workflows))
}

/// The pool of a resolved workflow list, hidden ones included.
fn snapshot(workflows: &[Workflow]) -> Pool {
    workflows.iter().map(|w| (w.name.clone(), w.clone())).collect()
}

/// The global pool `sakusen validate --file-only` resolves refs against:
/// the global `.sakusen.yml` alone, or none when it is the file under
/// validation or fails to load.
pub(crate) fn global_pool_for_validation(env: &Env, skip: &Path) -> Pool {
    let Some(path) = global_sakusen_yml(env) else {
        return Pool::new();
    };
    if std::fs::canonicalize(&path).ok() == std::fs::canonicalize(skip).ok() {
        return Pool::new();
    }
    let mut tmp = Config::default();
    match load_project_file(&path, &mut tmp, Tier::Global, &Pool::new()) {
        Ok(()) => {
            // Adopted copies are global-scope, so validation never blames the
            // project for them.
            for wf in &mut tmp.workflows {
                wf.from_global = true;
            }
            snapshot(&tmp.workflows)
        }
        Err(_) => Pool::new(),
    }
}

/// Reads a file; `None` when it does not exist, which every tier ignores.
fn read(path: &Path) -> Result<Option<String>, LoadError> {
    match crate::inputs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(LoadError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn load_global_file(path: &Path, cfg: &mut Config) -> Result<(), LoadError> {
    let Some(text) = read(path)? else {
        return Ok(());
    };
    reject_removed_keys(path, &text)?;
    let file: GlobalFile = decode_first(&text)?.unwrap_or_default();
    cfg.apply_global(&file).map_err(LoadError::Invalid)?;
    Ok(())
}

fn load_project_file(path: &Path, cfg: &mut Config, tier: Tier, global_pool: &Pool) -> Result<(), LoadError> {
    let Some(text) = read(path)? else {
        return Ok(());
    };
    reject_removed_keys(path, &text)?;
    let file: ProjectFile = decode_first(&text)?.unwrap_or_default();
    let files = pool::load_files(path.parent().unwrap_or(Path::new("/"))).map_err(LoadError::Invalid)?;
    cfg.apply_project(&file, tier.name()).map_err(LoadError::Invalid)?;
    // A non-empty list or any workflow file replaces the inherited list.
    let entries = file.workflows.unwrap_or_default();
    if !entries.is_empty() || !files.is_empty() {
        let resolved =
            resolve_workflows(&entries, files, global_pool, tier, path).map_err(LoadError::Invalid)?.workflows;
        cfg.workflows = append_global_fanout_children(resolved, global_pool);
    }
    Ok(())
}

/// Appends, hidden, every fanout child (transitively) missing from the list but
/// defined in the global pool; a same-named project definition is already
/// listed and wins. A child defined nowhere is left for the target check to
/// report.
fn append_global_fanout_children(mut workflows: Vec<Workflow>, global_pool: &Pool) -> Vec<Workflow> {
    let mut seen: BTreeSet<String> = workflows.iter().map(|w| w.name.clone()).collect();
    // Indexing also scans the children appended along the way.
    let mut i = 0;
    while let Some(wf) = workflows.get(i) {
        let mut added = Vec::new();
        for name in wf.fanout_targets() {
            if seen.contains(&name) {
                continue;
            }
            if let Some(child) = global_pool.get(&name) {
                let mut child = child.clone();
                child.hidden = true;
                child.from_global = true;
                seen.insert(name);
                added.push(child);
            }
        }
        workflows.extend(added);
        i = i.saturating_add(1);
    }
    workflows
}

/// Fails on a removed top-level key, before decoding.
fn reject_removed_keys(path: &Path, text: &str) -> Result<(), LoadError> {
    match crate::strict::removed_key(text) {
        Some(message) => Err(LoadError::Invalid(messages::removed_key_in(path, message))),
        None => Ok(()),
    }
}

/// A resolved `workflows:` list.
pub(crate) struct Resolved {
    pub(crate) workflows: Vec<Workflow>,
    /// Overlay findings only `sakusen validate` reports.
    pub(crate) warnings: Vec<String>,
}

/// Resolves the flat `workflows:` list against the file's own workflow files,
/// then the global pool; unreferenced files follow as hidden, in alphabetical
/// order. An entry or file that sets `overlay:` compiles over its global base.
/// `tier` and `config_file` are where `entries` are written.
pub(crate) fn resolve_workflows(
    entries: &[WorkflowEntry],
    mut files: Files,
    global_pool: &Pool,
    tier: Tier,
    config_file: &Path,
) -> Result<Resolved, String> {
    let inline = Site { tier, file: config_file.to_path_buf(), inline: true };
    let mut seen = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut out = Vec::with_capacity(entries.len().saturating_add(files.len()));
    let compile_file = |name: &str, file: FileWorkflow, warnings: &mut Vec<String>| {
        let site = Site { tier, file: PathBuf::from(&file.path), inline: false };
        let mut wf = compile(name, &file.body, &site, global_pool, warnings)?;
        wf.source = file.path;
        Ok::<_, String>(wf)
    };
    for entry in entries {
        let wf = match entry {
            WorkflowEntry::Ref(name) if name.is_empty() => {
                return Err(messages::WORKFLOW_EMPTY_ENTRY.to_owned());
            }
            WorkflowEntry::Ref(name) => {
                if seen.contains(name) {
                    return Err(messages::duplicate_workflow(name));
                }
                // A local file wins over the global pool.
                let mut wf = match files.remove(name) {
                    Some(file) => compile_file(name, file, &mut warnings)?,
                    None => global_pool
                        .get(name)
                        .cloned()
                        .ok_or_else(|| messages::unresolved_workflow_ref(name))?,
                };
                wf.hidden = false;
                wf
            }
            WorkflowEntry::Inline(body) => {
                let name = match body.name.as_deref() {
                    None | Some("") => return Err(messages::WORKFLOW_MISSING_NAME.to_owned()),
                    Some(name) => name.to_owned(),
                };
                if seen.contains(&name) {
                    return Err(messages::duplicate_workflow(&name));
                }
                if files.contains_key(&name) {
                    return Err(messages::inline_file_collision(&name));
                }
                compile(&name, body, &inline, global_pool, &mut warnings)?
            }
        };
        seen.insert(wf.name.clone());
        out.push(wf);
    }
    for (name, file) in std::mem::take(&mut files) {
        let mut wf = compile_file(&name, file, &mut warnings)?;
        wf.hidden = true;
        out.push(wf);
    }
    for w in &out {
        crate::check::check_workflow(w)?;
    }
    Ok(Resolved { workflows: out, warnings })
}

/// Compiles one definition written at `site`, over its global base when it is an overlay,
/// with its step references resolved otherwise.
fn compile(
    name: &str,
    body: &WorkflowBody,
    site: &Site,
    global_pool: &Pool,
    warnings: &mut Vec<String>,
) -> Result<Workflow, String> {
    if let Some(wf) = crate::overlay::resolve(name, body, site, global_pool, warnings)? {
        return Ok(wf);
    }
    let mut wf = Workflow::compile(name.to_owned(), body);
    wf.defined_at(site, body);
    resolve_step_refs(&mut wf, global_pool)?;
    Ok(wf)
}

/// Replaces each top-level bare-string step with a copy of the same-named step
/// of the same-named global workflow. In a workflow that uses references, step
/// and branch names must be unique.
fn resolve_step_refs(wf: &mut Workflow, global_pool: &Pool) -> Result<(), String> {
    if !wf.steps.iter().any(|s| s.kind == StepKind::Reference) {
        return Ok(());
    }
    let base = global_pool.get(&wf.name);
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(wf.steps.len());
    for step in &wf.steps {
        let step = if step.kind == StepKind::Reference {
            let found = base
                .and_then(|b| b.steps.iter().find(|s| s.name == step.name))
                .ok_or_else(|| messages::unresolved_step_ref(&wf.name, &step.name))?;
            if let Some(origin) = base.and_then(|b| b.provenance.steps.get(&step.name)) {
                let site = origin.definition().clone();
                wf.provenance.steps.insert(step.name.clone(), StepOrigin::Defined(site));
            }
            found
        } else {
            step
        };
        let branches = step.parallel.iter().flat_map(|p| p.branches.iter().map(|b| &b.name));
        for name in std::iter::once(&step.name).chain(branches) {
            if !name.is_empty() && !seen.insert(name.clone()) {
                return Err(messages::duplicate_step_after_refs(&wf.name, name));
            }
        }
        out.push(step.clone());
    }
    wf.steps = out;
    if let Some(base) = base {
        let claimed = wf.all_step_names();
        wf.dropped_base_steps =
            base.steps.iter().filter(|s| !claimed.contains(&s.name)).map(|s| s.name.clone()).collect();
    }
    Ok(())
}

/// Checks that need every tier merged.
fn finish(env: &Env, cfg: &mut Config, includes: Includes) -> Result<(), LoadError> {
    crate::tracks::append(env, cfg).map_err(LoadError::Invalid)?;
    crate::routines::validate(cfg).map_err(LoadError::Invalid)?;
    agents::resolve_and_validate(cfg).map_err(LoadError::Invalid)?;
    cfg.prompt_dirs = crate::prompts::prompt_dirs(env, cfg.project_dir.as_deref());
    if includes == Includes::Check {
        crate::prompts::validate(cfg).map_err(LoadError::Invalid)?;
    }
    crate::fanout_check::check_targets(cfg).map_err(LoadError::Invalid)?;
    let fix = &cfg.git.verify_fix_workflow;
    if !fix.is_empty() && cfg.workflow(fix).is_none() {
        return Err(LoadError::Invalid(messages::undefined_verify_fix_workflow(fix)));
    }
    cfg.check_step_retries().map_err(LoadError::Invalid)?;
    if cfg.tmux_setup_command.contains("{{claude_command}}") {
        return Err(LoadError::Invalid(
            messages::TMUX_SETUP_CLAUDE_COMMAND.to_owned(),
        ));
    }
    if let Some(w) = cfg.workflows.iter().find(|w| w.tmux_setup_command.contains("{{claude_command}}")) {
        return Err(LoadError::Invalid(messages::workflow_tmux_setup_claude_command(&w.name)));
    }
    Ok(())
}
