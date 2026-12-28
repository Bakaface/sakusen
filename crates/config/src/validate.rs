//! `sakusen validate`: diagnosis of one config file.
//!
//! Checks of later entries extend [`diagnose_file_only`] or the merged phase.

use crate::file::ProjectFile;
use crate::load::{self, LoadError};
use crate::messages;
use crate::yaml::{YamlError, decode_first};
use domain::text::quote;
use domain::instance::Env;
use std::io;
use std::path::{Path, PathBuf};

/// Which tiers a diagnosis covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The file merged with the global tier, as the daemon loads it.
    Merged,
    /// The single file (`--file-only`).
    FileOnly,
}

/// A non-fatal finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Always `warning` so far.
    pub severity: &'static str,
    pub message: String,
}

/// Why a file is invalid. `sakusen validate` prints `<abs path>: <this>`.
#[derive(Debug, thiserror::Error)]
pub enum ValidateError {
    #[error("read config: {0}")]
    Read(io::Error),
    #[error("parse yaml: {0}")]
    ParseYaml(String),
    #[error("{0}")]
    Invalid(String),
    /// The merged phase failed in a global file other than the one being
    /// validated.
    #[error("global config {}: {error}", path.display())]
    GlobalConfig { path: PathBuf, error: LoadError },
    #[error("{0}")]
    Load(LoadError),
}

impl From<YamlError> for ValidateError {
    fn from(e: YamlError) -> ValidateError {
        ValidateError::ParseYaml(e.to_string())
    }
}

/// Validates the file at `path` (absolute) and returns its warnings.
pub fn diagnose(env: &Env, path: &Path, scope: Scope) -> Result<Vec<Diagnostic>, ValidateError> {
    let diagnostics = diagnose_file_only(env, path)?;
    if scope == Scope::FileOnly {
        return Ok(diagnostics);
    }
    let validating_global = load::global_sakusen_yml(env).is_some_and(|g| same_path(&g, path));
    // The global `.sakusen.yml` is already merged as the global tier.
    let project_file = (!validating_global).then_some(path);
    let dir = path.parent().unwrap_or(Path::new("/"));
    match load::load_merged(env, dir, project_file) {
        Ok(cfg) => Ok(diagnostics
            .into_iter()
            .chain(finalize_diagnostics(&cfg, validating_global))
            .collect()),
        Err(LoadError::GlobalTier { path: gpath, error }) if !same_path(&gpath, path) => {
            Err(ValidateError::GlobalConfig {
                path: gpath,
                error: *error,
            })
        }
        Err(e) => Err(ValidateError::Load(e)),
    }
}

/// The single-file checks.
fn diagnose_file_only(env: &Env, path: &Path) -> Result<Vec<Diagnostic>, ValidateError> {
    let text = crate::inputs::read_to_string(path).map_err(ValidateError::Read)?;
    // Removed keys get their migration message before the strict decode turns
    // them into unknown-key errors.
    if let Some(message) = crate::strict::removed_key(&text) {
        return Err(ValidateError::Invalid(message.to_owned()));
    }
    let file: ProjectFile =
        decode_first(&text)?.ok_or_else(|| ValidateError::ParseYaml(messages::EOF.to_owned()))?;
    if let Some(unknown) = crate::strict::unknown_keys(&text) {
        return Err(ValidateError::ParseYaml(unknown));
    }
    check_enums(&file)?;
    // `options:`, `tmux:` and `merge:` fail wherever they are written.
    let mut scratch = crate::Config::default();
    scratch.options.apply(file.options.as_ref()).map_err(ValidateError::Invalid)?;
    scratch.apply_tmux(file.tmux.as_ref()).map_err(ValidateError::Invalid)?;
    scratch.apply_merge(file.merge.as_ref()).map_err(ValidateError::Invalid)?;
    if let Some(git) = &file.git {
        crate::GitSettings::default().apply(git).map_err(ValidateError::Invalid)?;
    }
    // Checked against the defaults alone, so a cross-tier conflict passes.
    crate::RetryPolicy::default()
        .apply(file.retry.as_ref())
        .map_err(ValidateError::Invalid)?;
    crate::Config::default()
        .apply_idle_timeout("project", file.idle_timeout.as_ref())
        .map_err(ValidateError::Invalid)?;
    // Record shapes and alias names are checkable from the file alone;
    // references may resolve in another tier, so the merged phase checks them.
    let records = file
        .agents
        .iter()
        .flatten()
        .map(|(slug, body)| (slug.clone(), crate::Agent::from_body(body)))
        .collect();
    crate::agents::validate_records(&records).map_err(ValidateError::Invalid)?;
    if let Some(aliases) = &file.agent_aliases {
        crate::agents::validate_alias_names(aliases).map_err(ValidateError::Invalid)?;
    }
    let timeout = file
        .merge_conflicts
        .as_ref()
        .and_then(|mc| mc.timeout.as_ref())
        .map(|t| t.0.as_str())
        .unwrap_or_default();
    crate::agents::validate_role_blocks(timeout).map_err(ValidateError::Invalid)?;
    let files = crate::pool::load_files(path.parent().unwrap_or(Path::new("/"))).map_err(ValidateError::Invalid)?;
    let had_files = !files.is_empty();
    let entries = file.workflows.clone().unwrap_or_default();
    // Includes resolve beside the file, then in the global tier.
    let mut includes = crate::Config::default();
    let mut warnings = Vec::new();
    if !entries.is_empty() || !files.is_empty() {
        let global_pool = load::global_pool_for_validation(env, path);
        let resolved = load::resolve_workflows(&entries, files, &global_pool, crate::Tier::Project, path).map_err(ValidateError::Invalid)?;
        includes.workflows = resolved.workflows;
        warnings = resolved.warnings;
    }
    if let Some(block) = &file.merge_conflicts {
        includes.merge_conflicts = crate::resolved::MergeConflicts::from_block(block);
    }
    includes.prompt_dirs = crate::prompts::prompt_dirs(env, path.parent());
    crate::prompts::validate(&includes).map_err(ValidateError::Invalid)?;
    // The scheduler ticks every ~30s, so a shorter `@every` is observed at tick
    // resolution.
    let sub_minute = file.routines.iter().flatten().filter(|r| {
        crate::cadence::parse(&r.cadence).is_ok_and(|c| c.is_sub_minute()) && r.cadence.starts_with("@every ")
    });
    let routines = file.routines.as_deref().unwrap_or_default();
    let hidden = if had_files && entries.is_empty() {
        vec![messages::HIDDEN_WITHOUT_LISTING.to_owned()]
    } else {
        hidden_warnings(&includes.workflows, routines)
    };
    let refs = includes
        .workflows
        .iter()
        .filter(|wf| !wf.from_global)
        .flat_map(|wf| workflow_ref_warnings(wf, &includes.prompt_dirs));
    Ok(sub_minute
        .map(|r| messages::sub_minute_cadence(&r.name, &r.cadence))
        .chain(warnings)
        .chain(hidden)
        .chain(refs)
        .map(warning)
        .collect())
}

/// One warning per hidden workflow nothing reaches: a routine's binding or a
/// fanout step's child is reachable by design.
fn hidden_warnings(workflows: &[crate::Workflow], routines: &[crate::file::RoutineBody]) -> Vec<String> {
    let mut reached: Vec<String> = routines.iter().map(|r| r.workflow.clone()).collect();
    for f in workflows.iter().flat_map(|w| &w.steps).filter_map(|s| s.fanout.as_ref()) {
        if f.is_nodes() {
            reached.extend(f.nodes.iter().map(|n| f.node_workflow(n)));
        } else {
            reached.push(f.workflow.clone());
        }
    }
    workflows
        .iter()
        .filter(|w| w.hidden && !reached.contains(&w.name))
        .map(|w| messages::hidden_workflow(&w.name, &w.source))
        .collect()
}

/// The global steps an overlay drops, then each `{{steps.<name>}}` placeholder
/// naming nothing in the workflow, once per field, after includes are expanded.
fn workflow_ref_warnings(wf: &crate::Workflow, dirs: &[std::path::PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    if !wf.dropped_base_steps.is_empty() {
        out.push(messages::overlay_drops_steps(&wf.name, &wf.dropped_base_steps));
    }
    let known = wf.all_step_names();
    let w = quote(&wf.name);
    let mut fields = vec![(format!("workflow {w}: summarizer_prompt"), wf.summarizer_prompt.as_str())];
    for s in &wf.steps {
        let at = format!("workflow {w}: step {}", quote(&s.name));
        fields.push((format!("{at}: prompt"), s.written_prompt()));
        fields.push((format!("{at}: summarization_prompt"), s.summarization_prompt.as_str()));
        for b in s.parallel.iter().flat_map(|p| &p.branches) {
            let at = format!("{at}: branch {}", quote(&b.name));
            fields.push((format!("{at}: prompt"), b.written_prompt()));
            fields.push((format!("{at}: summarization_prompt"), b.summarization_prompt.as_str()));
        }
    }
    for (place, text) in fields {
        let text = if crate::prompts::has_include(text) {
            match crate::prompts::expand_includes(text, dirs) {
                Ok(t) => t,
                Err(_) => continue,
            }
        } else {
            text.to_owned()
        };
        let mut reported: Vec<&str> = Vec::new();
        for name in crate::fanout_check::step_refs(&text) {
            let step = name.strip_suffix(".output").unwrap_or(name);
            if known.iter().any(|k| k == step) || reported.contains(&name) {
                continue;
            }
            reported.push(name);
            out.push(messages::unknown_step_ref(&place, &format!("{{{{steps.{name}}}}}"), &wf.name));
        }
    }
    out
}

/// Warnings for every `worktree: false` pin, workflow or routine, that meets an
/// effective `on_complete: merge`. A global-tier workflow is reported only when
/// the global file itself is validated.
fn finalize_diagnostics(cfg: &crate::Config, validating_global: bool) -> Vec<Diagnostic> {
    let reported = |wf: &crate::Workflow| wf.pins.worktree == Some(false) && (validating_global || !wf.from_global);
    let mut out: Vec<Diagnostic> = cfg
        .workflows
        .iter()
        .filter(|wf| reported(wf) && cfg.effective_on_complete(&wf.name) == "merge")
        .map(|wf| warning(messages::no_worktree_merge_workflow(&wf.name)))
        .collect();
    for r in &cfg.routines {
        let Some(wf) = cfg.workflows.iter().find(|w| w.name == r.workflow) else {
            continue;
        };
        // A workflow pinning false itself was reported above.
        if r.worktree != Some(false) || reported(wf) {
            continue;
        }
        if cfg.effective_on_complete(&r.workflow) == "merge" {
            out.push(warning(messages::no_worktree_merge_routine(&r.name, &r.workflow)));
        }
    }
    out
}

fn warning(message: String) -> Diagnostic {
    Diagnostic {
        severity: "warning",
        message,
    }
}

/// Enumerated values, checked only here: `on_complete`,
/// `tmux_nested_attach_behavior`, then `default_priority`, in this order.
fn check_enums(file: &ProjectFile) -> Result<(), ValidateError> {
    let value = |v: &Option<String>| v.clone().unwrap_or_default();
    let on_complete = value(&file.on_complete);
    if !["", "commit", "merge", "none"].contains(&on_complete.as_str()) {
        return Err(ValidateError::Invalid(messages::invalid_on_complete(
            &on_complete,
        )));
    }
    let nested = value(&file.tmux_nested_attach_behavior);
    if !["", "switch", "nest"].contains(&nested.as_str()) {
        return Err(ValidateError::Invalid(
            messages::invalid_tmux_nested_attach_behavior(&nested),
        ));
    }
    let priority = value(&file.default_priority);
    if !["", "low", "medium", "high", "urgent"].contains(&priority.as_str()) {
        return Err(ValidateError::Invalid(messages::invalid_default_priority(
            &priority,
        )));
    }
    Ok(())
}

/// Whether two paths name the same file: their canonical paths
/// when both resolve, else their text.
fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_theme_fails_load_and_validate() {
        let tmp = tempfile::tempdir().unwrap();
        let env = Env::from_vars(Some(tmp.path().join("home").into_os_string()), None, tmp.path().to_path_buf());
        let path = tmp.path().join(".sakusen.yml");
        let want = r#"options.theme: invalid value "blue" (must be "auto", "dark", or "light")"#;

        std::fs::write(&path, "options:\n  theme: blue\n").unwrap();
        for scope in [Scope::FileOnly, Scope::Merged] {
            assert_eq!(diagnose(&env, &path, scope).unwrap_err().to_string(), want, "{scope:?}");
        }
        let loaded = load::load_merged(&env, tmp.path(), Some(&path)).unwrap_err().to_string();
        assert!(loaded.contains(want), "{loaded}");

        std::fs::write(&path, "options:\n  theme: light\n").unwrap();
        diagnose(&env, &path, Scope::FileOnly).unwrap();
        let cfg = load::load_merged(&env, tmp.path(), Some(&path)).unwrap();
        assert_eq!(cfg.options.theme, crate::ThemeMode::Light);
    }
}
