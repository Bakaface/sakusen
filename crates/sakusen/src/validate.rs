//! `sakusen validate [path] [--file-only]` and
//! `sakusen validate --workflow <file>`.

use crate::cli::ValidateArgs;
use crate::{CliError, Ctx};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

pub fn run(ctx: &Ctx, args: &ValidateArgs, out: &mut dyn Write) -> Result<(), CliError> {
    if !args.workflow.is_empty() {
        if args.path.as_deref().is_some_and(|p| !p.is_empty()) || args.file_only {
            return Err(CliError::Failed(
                "--workflow cannot be combined with a config path or --file-only".to_owned(),
            ));
        }
        return run_workflow(ctx, &args.workflow, out);
    }
    let path = resolve_path(ctx, args.path.as_deref())?;
    let scope = if args.file_only {
        config::Scope::FileOnly
    } else {
        config::Scope::Merged
    };
    let shown = path.display();
    let diagnostics = config::diagnose(&ctx.env, &path, scope)
        .map_err(|e| CliError::Failed(format!("{shown}: {e}")))?;
    for d in &diagnostics {
        writeln!(out, "{shown}: {}: {}", d.severity, d.message)?;
    }
    writeln!(out, "{shown} is valid")?;
    Ok(())
}

/// Dry-runs the dynamic workflow `file` against the merged configuration of
/// the project containing the working directory; `file` is named as given.
fn run_workflow(ctx: &Ctx, file: &str, out: &mut dyn Write) -> Result<(), CliError> {
    let text = std::fs::read_to_string(ctx.cwd.join(file)).map_err(|e| {
        CliError::Failed(format!(
            "read workflow file: open {file}: {}",
            domain::text::os_error(&e)
        ))
    })?;
    let cfg = crate::load_config(ctx).map_err(|e| CliError::Failed(format!("load config: {e}")))?;
    let checked = config::submitted::check_submitted(&cfg, &text, "dynamic");
    let mut report = String::new();
    for w in &checked.warnings {
        report.push_str(&format!("{file}: warning: {}\n", w.render()));
    }
    if !checked.errors.is_empty() {
        for e in &checked.errors {
            report.push_str(&format!("{file}: error: {}\n", e.render()));
        }
        report.push_str(&format!("{file}: {} error(s)", checked.errors.len()));
        return Err(CliError::Failed(report));
    }
    write!(out, "{report}")?;
    writeln!(out, "{file} is valid")?;
    Ok(())
}

/// The file to validate.
fn resolve_path(ctx: &Ctx, arg: Option<&str>) -> Result<PathBuf, CliError> {
    match arg.filter(|p| !p.is_empty()) {
        Some(p) => {
            let abs = clean(&ctx.cwd.join(p));
            if !abs.exists() {
                return Err(CliError::Failed(format!(
                    "config file not found: {}",
                    abs.display()
                )));
            }
            Ok(abs)
        }
        None => {
            let candidate = ctx.cwd.join(domain::instance::PROJECT_CONFIG_FILE);
            if !candidate.exists() {
                return Err(CliError::Failed(format!(
                    "no .sakusen.yml found in {} — pass a path explicitly",
                    ctx.cwd.display()
                )));
            }
            Ok(candidate)
        }
    }
}

/// Lexical cleaning: drops `.`, resolves `..`
/// against the preceding component, never touches the file system.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            // `..` above the root stays at the root.
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::clean;
    use std::path::Path;

    #[test]
    fn cleans_lexically() {
        assert_eq!(clean(Path::new("/a/./b/../c.yml")), Path::new("/a/c.yml"));
        assert_eq!(clean(Path::new("/../x")), Path::new("/x"));
    }
}
