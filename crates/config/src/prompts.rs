//! `{{prompt.<name>}}` includes.
//!
//! An include is replaced with `<name>.md` from the first prompt directory that
//! has it: the project's `.sakusen/prompts`, then the global one. The last
//! directory is the global tier. A project-tier `<name>.md` may inline the
//! global passage of the same name with `{{prompt.global:<name>}}`. File I/O
//! here is blocking; async callers use `spawn_blocking` so they never stall a
//! runtime worker.

use domain::text::quote;
use crate::origin::Tier;
use crate::resolved::Config;
use crate::workflow::{Step, Workflow};
use domain::instance::{self, Env};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const OPEN: &str = "{{prompt.";
const GLOBAL_PREFIX: &str = "global:";

/// The ordered search roots: the project tier, then the global tier, which
/// is listed once when both are the same directory.
pub(crate) fn prompt_dirs(env: &Env, project_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = project_dir {
        dirs.push(dir.join(instance::PROJECT_DIR).join("prompts"));
    }
    if let Some(global) = instance::global_prompts_dir(env)
        && dirs.first() != Some(&global)
    {
        dirs.push(global);
    }
    dirs
}

/// Whether `text` uses an include.
pub fn has_include(text: &str) -> bool {
    text.contains(OPEN)
}

/// One `{{prompt.<inner>}}` match: the text before it, the inner name and
/// the text after it. The name is anything without braces.
fn next_include(text: &str) -> Option<(&str, &str, &str)> {
    let mut from = 0;
    while let Some(rel) = text.get(from..)?.find(OPEN) {
        let start = from.checked_add(rel)?;
        let name_start = start.checked_add(OPEN.len())?;
        let rest = text.get(name_start..)?;
        let end = rest.find(['{', '}']);
        if let Some(end) = end
            && rest.get(end..)?.starts_with("}}")
        {
            let name = rest.get(..end)?;
            let after = rest.get(end.checked_add(2)?..)?;
            return Some((text.get(..start)?, name, after));
        }
        from = name_start;
    }
    None
}

/// A stretch of a prompt as written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    /// The name inside a `{{prompt.<name>}}` include.
    Include(&'a str),
}

/// `text` cut at its includes, in order, without empty texts; a malformed
/// include stays text.
pub fn split(text: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((before, name, after)) = next_include(rest) {
        if !before.is_empty() {
            out.push(Piece::Text(before));
        }
        out.push(Piece::Include(name));
        rest = after;
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest));
    }
    out
}

/// Replaces every include match with `f(name)`, left to right; text that
/// is not a well-formed match stays as is.
fn replace_includes(text: &str, mut f: impl FnMut(&str) -> Result<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, name, after)) = next_include(rest) {
        out.push_str(before);
        out.push_str(&f(name)?);
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

fn nested_error(name: &str) -> String {
    format!("prompt include {}: included files must not contain {{{{prompt.*}}}} placeholders (includes are one level deep)", quote(name))
}

fn check_name(name: &str, placeholder: &str, place: &str) -> Result<(), String> {
    let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if valid {
        return Ok(());
    }
    Err(format!(
        "invalid prompt include name {} in {{{{prompt.{placeholder}}}}}{place} (letters, digits, dashes and underscores only)",
        quote(name)
    ))
}

/// Reads a passage without one trailing newline; `None` when missing.
fn read_passage(path: &Path) -> Result<Option<String>, String> {
    match crate::inputs::read_to_string(path) {
        Ok(text) => Ok(Some(text.strip_suffix('\n').unwrap_or(&text).to_owned())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// Expands every include in `text` against `dirs`. Any failure is an error; an
/// include is never left in place.
pub fn expand_includes(text: &str, dirs: &[PathBuf]) -> Result<String, String> {
    if !has_include(text) {
        return Ok(text.to_owned());
    }
    let out = replace_includes(text, |name| {
        if let Some(global_name) = name.strip_prefix(GLOBAL_PREFIX) {
            return Err(format!(
                "{{{{prompt.{name}}}}} is only valid inside a project-tier prompt file (<project>/.sakusen/prompts/{global_name}.md)"
            ));
        }
        let (body, path, from_global) = load_include(name, dirs)?;
        if !has_include(&body) {
            return Ok(body);
        }
        if from_global {
            if body.contains(&format!("{OPEN}{GLOBAL_PREFIX}")) {
                return Err(format!(
                    "prompt include {}: {{{{prompt.{GLOBAL_PREFIX}...}}}} is only valid in project-tier prompt files, not in the global-tier {}",
                    quote(name),
                    path.display()
                ));
            }
            return Err(nested_error(name));
        }
        let global_dir = dirs.last().cloned().unwrap_or_default();
        expand_global(name, &path, &body, &global_dir)
    })?;
    if has_include(&out) {
        return Err(format!("malformed prompt include near {}", quote(OPEN)));
    }
    Ok(out)
}

/// Inlines `{{prompt.global:<name>}}` in the project-tier file `path`.
fn expand_global(name: &str, path: &Path, body: &str, global_dir: &Path) -> Result<String, String> {
    let shown = path.display();
    let out = replace_includes(body, |inner| {
        let Some(global_name) = inner.strip_prefix(GLOBAL_PREFIX) else {
            return Ok(format!("{OPEN}{inner}}}}}"));
        };
        check_name(global_name, inner, &format!(" in {shown}"))?;
        if global_name != name {
            return Err(format!(
                "{{{{prompt.{inner}}}}} in {shown} must name its own file ({{{{prompt.{GLOBAL_PREFIX}{name}}}}})"
            ));
        }
        let global_path = global_dir.join(format!("{global_name}.md"));
        let Some(global_body) = read_passage(&global_path)? else {
            return Err(format!(
                "prompt include {{{{prompt.{inner}}}}} (in {shown}) not found (searched: {})",
                global_path.display()
            ));
        };
        if has_include(&global_body) {
            return Err(format!(
                "prompt include {{{{prompt.{inner}}}}} (in {shown}): {} must not contain {{{{prompt.*}}}} placeholders (includes are one level deep)",
                global_path.display()
            ));
        }
        Ok(global_body)
    })?;
    if has_include(&out) {
        return Err(nested_error(name));
    }
    Ok(out)
}

/// The passage, its path and whether it came from the global tier.
fn load_include(name: &str, dirs: &[PathBuf]) -> Result<(String, PathBuf, bool), String> {
    check_name(name, name, "")?;
    let mut searched = Vec::with_capacity(dirs.len());
    for (i, dir) in dirs.iter().enumerate() {
        let path = dir.join(format!("{name}.md"));
        searched.push(path.display().to_string());
        if let Some(body) = read_passage(&path)? {
            return Ok((body, path, i.saturating_add(1) == dirs.len()));
        }
    }
    Err(format!(
        "prompt include {{{{prompt.{name}}}}} not found (searched: {})",
        searched.join(", ")
    ))
}

/// An included passage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    pub path: PathBuf,
    pub tier: Tier,
    /// The text the include expands to.
    pub body: String,
}

/// Every passage the workflows of `cfg` include, by include name. Fanout inputs
/// are left out: their includes are never expanded.
pub fn passages(cfg: &Config) -> Result<BTreeMap<String, Passage>, String> {
    let mut out = BTreeMap::new();
    let texts = cfg.workflows.iter().flat_map(|w| {
        let steps = w.steps.iter().flat_map(|s| std::iter::once(s).chain(s.parallel.iter().flat_map(|p| &p.branches)));
        std::iter::once(&w.summarizer_prompt).chain(steps.flat_map(|s| [&s.prompt, &s.summarization_prompt]))
    });
    for piece in texts.flat_map(|t| split(t)) {
        let Piece::Include(name) = piece else { continue };
        if out.contains_key(name) {
            continue;
        }
        let body = expand_includes(&format!("{OPEN}{name}}}}}"), &cfg.prompt_dirs)?;
        let (_, path, from_global) = load_include(name, &cfg.prompt_dirs)?;
        let tier = if from_global { Tier::Global } else { Tier::Project };
        out.insert(name.to_owned(), Passage { path, tier, body });
    }
    Ok(out)
}

/// Checks every include reachable from the merged configuration; the first
/// failure names where it is. Nothing is expanded in place.
pub(crate) fn validate(cfg: &Config) -> Result<(), String> {
    let dirs = &cfg.prompt_dirs;
    let check = |text: &str, place: &dyn Fn() -> String| -> Result<(), String> {
        if !has_include(text) {
            return Ok(());
        }
        expand_includes(text, dirs).map(|_| ()).map_err(|e| format!("{}: {e}", place()))
    };
    check(&cfg.merge_conflicts.prompt, &|| "merge_conflicts.prompt".to_owned())?;
    cfg.workflows.iter().try_for_each(|w| validate_workflow(dirs, w))
}

/// Each include of `text` checked on its own, then whatever text is left once
/// the well-formed ones are removed: every failure, with the include's name
/// when it was not found.
pub(crate) fn include_issues(text: &str, dirs: &[PathBuf]) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    if !has_include(text) {
        return out;
    }
    let mut rest = text;
    let mut left = String::new();
    while let Some((before, name, after)) = next_include(rest) {
        left.push_str(before);
        if let Err(e) = expand_includes(&format!("{OPEN}{name}}}}}"), dirs) {
            let missing = e.contains("not found").then(|| name.to_owned());
            out.push((e, missing));
        }
        rest = after;
    }
    left.push_str(rest);
    if has_include(&left)
        && let Err(e) = expand_includes(&left, dirs)
    {
        out.push((e, None));
    }
    out
}

/// The names of the `.md` passages in `dirs`, sorted.
pub(crate) fn passage_names(dirs: &[PathBuf]) -> Vec<String> {
    let mut names: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".md").map(str::to_owned))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The include check of [`validate`] for one workflow.
pub(crate) fn validate_workflow(dirs: &[PathBuf], w: &crate::Workflow) -> Result<(), String> {
    let check = |text: &str, place: &dyn Fn() -> String| -> Result<(), String> {
        if !has_include(text) {
            return Ok(());
        }
        expand_includes(text, dirs).map(|_| ()).map_err(|e| format!("{}: {e}", place()))
    };
    {
        let wf = quote(&w.name);
        check(&w.summarizer_prompt, &|| format!("workflow {wf}: summarizer_prompt"))?;
        for s in &w.steps {
            let step = quote(&s.name);
            check(&s.prompt, &|| format!("workflow {wf}: step {step}: prompt"))?;
            check(&s.summarization_prompt, &|| format!("workflow {wf}: step {step}: summarization_prompt"))?;
            for b in s.parallel.iter().flat_map(|p| &p.branches) {
                let branch = quote(&b.name);
                check(&b.prompt, &|| format!("workflow {wf}: step {step}: branch {branch}: prompt"))?;
                check(&b.summarization_prompt, &|| {
                    format!("workflow {wf}: step {step}: branch {branch}: summarization_prompt")
                })?;
            }
        }
    }
    Ok(())
}

fn expand_step(step: &mut Step, dirs: &[PathBuf]) -> Result<(), String> {
    let name = quote(&step.name);
    if has_include(&step.prompt) {
        let expanded = expand_includes(&step.prompt, dirs).map_err(|e| format!("step {name}: prompt: {e}"))?;
        step.prompt_source = std::mem::replace(&mut step.prompt, expanded);
    }
    step.summarization_prompt = expand_includes(&step.summarization_prompt, dirs)
        .map_err(|e| format!("step {name}: summarization_prompt: {e}"))?;
    if let Some(p) = step.parallel.as_mut() {
        for b in &mut p.branches {
            expand_step(b, dirs)?;
        }
    }
    Ok(())
}

impl Workflow {
    /// The definition with every include expanded, as a task stores it at
    /// creation.
    pub fn with_includes_expanded(mut self, dirs: &[PathBuf]) -> Result<Workflow, String> {
        if has_include(&self.summarizer_prompt) {
            let expanded =
                expand_includes(&self.summarizer_prompt, dirs).map_err(|e| format!("summarizer_prompt: {e}"))?;
            self.summarizer_prompt_source = std::mem::replace(&mut self.summarizer_prompt, expanded);
        }
        for step in &mut self.steps {
            expand_step(step, dirs)?;
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(root: &Path) -> Vec<PathBuf> {
        vec![root.join("p"), root.join("g")]
    }

    #[test]
    fn expands_with_precedence_and_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("p")).unwrap();
        std::fs::create_dir_all(root.join("g")).unwrap();
        std::fs::write(root.join("p/a.md"), "project {{task.id}}\n").unwrap();
        std::fs::write(root.join("g/a.md"), "global").unwrap();
        std::fs::write(root.join("g/b.md"), "  b\n\n").unwrap();
        std::fs::write(root.join("p/n.md"), "{{prompt.b}}").unwrap();
        std::fs::write(root.join("p/x.md"), "pre {{prompt.global:x}}").unwrap();
        std::fs::write(root.join("g/x.md"), "gx\n").unwrap();
        let d = dirs(root);
        assert_eq!(expand_includes("[{{prompt.a}}][{{prompt.b}}]", &d).unwrap(), "[project {{task.id}}][  b\n]");
        assert_eq!(expand_includes("{{prompt.x}}", &d).unwrap(), "pre gx");
        assert!(expand_includes("{{prompt.a.b}}", &d).unwrap_err().starts_with("invalid prompt include name \"a.b\""));
        assert!(expand_includes("{{prompt.gone}}", &d).unwrap_err().starts_with("prompt include {{prompt.gone}} not found (searched: "));
        assert_eq!(expand_includes("{{prompt.n}}", &d).unwrap_err(), nested_error("n"));
        assert_eq!(expand_includes("{{prompt.bad", &d).unwrap_err(), "malformed prompt include near \"{{prompt.\"");
        assert_eq!(expand_includes("no includes", &d).unwrap(), "no includes");
    }

    #[test]
    fn splits_at_includes() {
        use Piece::{Include, Text};
        assert_eq!(split("a {{prompt.x}}{{prompt.y}}\nb"), [Text("a "), Include("x"), Include("y"), Text("\nb")]);
        assert_eq!(split("{{task.input}} only"), [Text("{{task.input}} only")]);
        assert_eq!(split("{{prompt.bad {{prompt.ok}}"), [Text("{{prompt.bad "), Include("ok")]);
        assert_eq!(split("{{prompt.bad"), [Text("{{prompt.bad")]);
        assert!(split("").is_empty());
    }

    #[test]
    fn passages_cover_every_expanded_text() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for (file, text) in [
            ("p/a.md", "project a\n"),
            ("g/a.md", "global a"),
            ("g/b.md", "global b"),
            ("p/x.md", "pre {{prompt.global:x}}"),
            ("g/x.md", "gx\n"),
            ("g/s.md", "sum"),
            ("g/w.md", "wsum"),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let branch = Step { prompt: "{{prompt.x}}".into(), ..Step::pseudo("b") };
        let group = Step {
            parallel: Some(crate::Parallel { branches: vec![branch], ..Default::default() }),
            ..Step::pseudo("g")
        };
        let step = Step {
            prompt: "{{prompt.a}} {{prompt.b}} {{prompt.a}}".into(),
            summarization_prompt: "{{prompt.s}}".into(),
            fanout: Some(crate::Fanout { input: "{{prompt.never}}".into(), ..Default::default() }),
            ..Step::pseudo("s")
        };
        let wf = Workflow { steps: vec![step, group], summarizer_prompt: "{{prompt.w}}".into(), ..Workflow::builtin() };
        let mut cfg = Config { workflows: vec![wf], prompt_dirs: dirs(root), ..Config::default() };
        let got = passages(&cfg).unwrap();
        let shown: Vec<(&str, Tier, &str)> = got.iter().map(|(n, p)| (n.as_str(), p.tier, p.body.as_str())).collect();
        assert_eq!(
            shown,
            [
                ("a", Tier::Project, "project a"),
                ("b", Tier::Global, "global b"),
                ("s", Tier::Global, "sum"),
                ("w", Tier::Global, "wsum"),
                ("x", Tier::Project, "pre gx"),
            ]
        );
        assert_eq!(got["a"].path, root.join("p/a.md"));
        cfg.workflows[0].steps[0].prompt = "{{prompt.gone}}".into();
        assert!(passages(&cfg).unwrap_err().contains("{{prompt.gone}} not found"));
    }
}
