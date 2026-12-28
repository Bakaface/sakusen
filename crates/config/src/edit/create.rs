//! New workflows: a workflow file beside a tier's `.sakusen.yml`, and the lists
//! that name it. [`Creation`] says what can be created, [`Creation::plan`]
//! checks one, and [`Planned::save`] writes it.

use super::change::{self, New};
use super::splice::Editor;
use super::store::{self, FileChange, texts};
use super::structure::{check_step_name, plain, step_block, written};
use super::tree::{self, Node, Value, key};
use super::{EMPTY_OVERLAY, EditError, SaveError, Undo, read, trial};
use crate::file::ProjectFile;
use crate::origin::{Site, Tier};
use crate::workflow::{Step, Workflow};
use crate::{BUILTIN_NAME, Config, inputs, load, messages, pool};
use domain::instance::{self, Env};
use std::path::{Path, PathBuf};

/// What a new workflow starts as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// One step; without an agent it runs the default one.
    Blank { step: String, agent: Option<String>, prompt: String },
    /// A copy of the workflow the creation started from.
    Copy,
    /// The project's overlay of the global workflow of the same name.
    Overlay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkflow {
    pub tier: Tier,
    pub name: String,
    pub body: Body,
}

/// What can be created from a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Creation {
    project_dir: PathBuf,
    current: String,
    /// Why a tier cannot take a workflow.
    project: Result<(), String>,
    global: Result<(), String>,
    overlays: Vec<String>,
    agents: Vec<String>,
    /// The names in use, in either tier.
    names: Vec<String>,
    /// The tiers running the built-in workflow.
    builtin: Vec<Tier>,
}

/// A checked creation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    creation: Creation,
    new: NewWorkflow,
    files: Vec<FileChange>,
    notices: Vec<String>,
}

fn refused(why: impl Into<String>) -> SaveError {
    SaveError::Refused(why.into())
}

fn invalid(e: load::LoadError) -> SaveError {
    SaveError::Invalid(e.to_string())
}

fn visible(cfg: &Config) -> Vec<String> {
    cfg.workflows.iter().filter(|w| !w.hidden).map(|w| w.name.clone()).collect()
}

/// Whether the `.sakusen.yml` at `file` replaces the inherited workflow list.
fn lists_own(file: &Path) -> Result<bool, String> {
    let text = inputs::read_to_string(file).map_err(|e| messages::edit_read_failed(file, &e.to_string()))?;
    let decoded: ProjectFile = crate::yaml::decode_first(&text).map_err(|e| e.to_string())?.unwrap_or_default();
    let dir = file.parent().unwrap_or(Path::new("/"));
    Ok(!decoded.workflows.unwrap_or_default().is_empty() || !pool::load_files(dir)?.is_empty())
}

impl Creation {
    /// What can be created over a fresh load for `project_dir`, with the
    /// workflow `current` to copy.
    pub fn start(env: &Env, project_dir: &Path, current: &str) -> Result<Creation, EditError> {
        let failed = |e: load::LoadError| EditError::Load(e.to_string());
        let cfg = load::load(env, project_dir).map_err(failed)?;
        let global = load::load_global(env).map_err(failed)?;
        let by_project = |name: &str| {
            let own = cfg.workflows.iter().find(|w| w.name == name).and_then(|w| w.provenance.site.as_ref());
            own.is_some_and(|s| s.tier == Tier::Project)
        };
        let overlays = global.workflows.iter().map(|w| &w.name).filter(|n| pool::is_kebab(n) && !by_project(n));
        let need = |there: bool, why: &str| if there { Ok(()) } else { Err(why.to_owned()) };
        Ok(Creation {
            project_dir: project_dir.to_path_buf(),
            current: current.to_owned(),
            project: need(cfg.project_config_found, messages::EDIT_NO_PROJECT_FILE),
            global: need(load::global_sakusen_yml(env).is_some(), messages::NEW_NO_GLOBAL_FILE),
            overlays: overlays.cloned().collect(),
            agents: cfg.agents.keys().cloned().collect(),
            names: cfg.workflows.iter().chain(&global.workflows).map(|w| w.name.clone()).collect(),
            builtin: [(Tier::Project, &cfg), (Tier::Global, &global)]
                .into_iter()
                .filter(|(_, c)| c.workflows.is_empty())
                .map(|(tier, _)| tier)
                .collect(),
        })
    }

    /// The workflow a copy is made of.
    pub fn current(&self) -> &str {
        &self.current
    }

    pub fn agents(&self) -> &[String] {
        &self.agents
    }

    /// Why `tier` cannot take a workflow.
    pub fn tier(&self, tier: Tier) -> Result<(), &str> {
        let side = if tier == Tier::Project { &self.project } else { &self.global };
        side.as_ref().copied().map_err(String::as_str)
    }

    /// The global workflows the project can overlay, or why there is none.
    pub fn overlays(&self) -> Result<&[String], &str> {
        self.tier(Tier::Project)?;
        if self.overlays.is_empty() { Err(messages::NEW_NO_OVERLAY) } else { Ok(&self.overlays) }
    }

    /// Why a workflow of `tier` cannot have `name`.
    pub fn check_name(&self, env: &Env, tier: Tier, name: &str) -> Result<(), String> {
        if name.is_empty() {
            return Err(messages::EDIT_NAME_EMPTY.to_owned());
        }
        if !pool::is_kebab(name) {
            return Err(messages::NEW_NOT_KEBAB.to_owned());
        }
        if name == BUILTIN_NAME && (self.builtin.contains(&tier) || self.builtin.contains(&Tier::Project)) {
            return Err(messages::NEW_BUILTIN_NAME.to_owned());
        }
        let taken = || {
            let dir = instance::workflows_dir(self.config_file(env, tier)?.parent()?);
            Some(["yml", "yaml"].iter().any(|ext| dir.join(format!("{name}.{ext}")).symlink_metadata().is_ok()))
        };
        if self.names.iter().any(|n| n == name) || taken() == Some(true) {
            return Err(messages::new_name_taken(name));
        }
        Ok(())
    }

    /// The `.sakusen.yml` of `tier`.
    fn config_file(&self, env: &Env, tier: Tier) -> Option<PathBuf> {
        match tier {
            Tier::Project => Some(self.project_dir.join(instance::PROJECT_CONFIG_FILE)),
            Tier::Global => load::global_sakusen_yml(env),
        }
    }

    /// Checks `new` over a fresh load, and finds what it writes and changes.
    pub fn plan(&self, env: &Env, new: &NewWorkflow) -> Result<Planned, SaveError> {
        let fresh = Creation::start(env, &self.project_dir, &self.current).map_err(|e| SaveError::Invalid(e.to_string()))?;
        fresh.tier(new.tier).map_err(refused)?;
        let config = self.config_file(env, new.tier).ok_or_else(|| refused(messages::NEW_NO_GLOBAL_FILE))?;
        let old = load::load(env, &self.project_dir).map_err(invalid)?;
        let global = load::load_global(env).map_err(invalid)?;
        let source = |cfg: &Config, name: &str| cfg.workflows.iter().find(|w| w.name == name).cloned();
        let (text, want) = match &new.body {
            Body::Overlay => {
                if !fresh.overlays().map_err(refused)?.contains(&new.name) {
                    return Err(refused(messages::new_name_taken(&new.name)));
                }
                (EMPTY_OVERLAY.to_owned(), source(&global, &new.name))
            }
            body => {
                fresh.check_name(env, new.tier, &new.name).map_err(refused)?;
                match body {
                    Body::Blank { step, agent, prompt } => blank(step, agent.as_deref(), prompt)?,
                    _ => {
                        let wf = source(&old, &self.current).or_else(|| {
                            let builtin = old.workflows.is_empty() && self.current == BUILTIN_NAME;
                            builtin.then(Workflow::builtin)
                        });
                        let wf = wf.ok_or_else(|| refused(messages::edit_no_workflow(&self.current)))?;
                        (copy(&wf).map_err(SaveError::Unsafe)?, Some(wf))
                    }
                }
            }
        };
        let dir = config.parent().unwrap_or(Path::new("/"));
        let mut files = vec![FileChange {
            file: instance::workflows_dir(dir).join(format!("{}.yml", new.name)),
            tier: new.tier,
            workflow_file: true,
            before: None,
            after: text,
        }];
        store::check_fresh(&files)?;
        let mut notices = Vec::new();
        if new.tier == Tier::Global {
            let load = || load::load_global(env);
            list(&mut files, &config, Tier::Global, &new.name, &global, load)?;
            let after = inputs::with_files(texts(&files), load).map_err(invalid)?;
            compare(&global, &after, &new.name)?;
            notices.extend(default_notice(messages::NEW_SCOPE_GLOBAL, &global, &after));
        }
        let project = self.project_dir.join(instance::PROJECT_CONFIG_FILE);
        let own = old.project_config_found && lists_own(&project).map_err(SaveError::Invalid)?;
        if old.project_config_found {
            let names = list(&mut files, &project, Tier::Project, &new.name, &old, || load::load(env, &self.project_dir))?;
            notices.extend(names.map(|n| messages::new_lists_global(&n)));
        }
        let (old, now) = trial(env, &self.project_dir, &files)?;
        compare(&old, &now, &new.name)?;
        if new.tier == Tier::Project || own {
            notices.extend(default_notice(messages::NEW_SCOPE_PROJECT, &old, &now));
        }
        let left = |w: &&Workflow| !now.workflows.iter().any(|n| n.name == w.name);
        let dropped: Vec<String> = old.workflows.iter().filter(left).map(|w| w.name.clone()).collect();
        if !dropped.is_empty() {
            notices.push(messages::new_drops_hidden(&dropped));
        }
        arrives(&now, &new.name, want.as_ref())?;
        Ok(Planned { creation: self.clone(), new: new.clone(), files, notices })
    }
}

/// Adds to `files` the change to the workflow list of `config` that makes
/// `name` visible, unless it is so without one. A first list of a tier also
/// names what it would replace; those names are returned.
fn list(
    files: &mut Vec<FileChange>,
    config: &Path,
    tier: Tier,
    name: &str,
    old: &Config,
    load: impl Fn() -> Result<Config, load::LoadError>,
) -> Result<Option<Vec<String>>, SaveError> {
    let was = visible(old);
    if let Ok(now) = inputs::with_files(texts(files), load) {
        let now = visible(&now);
        if now.iter().any(|n| n == name) && was.iter().all(|n| now.contains(n)) {
            return Ok(None);
        }
    }
    let first = !lists_own(config).map_err(SaveError::Invalid)?;
    let inherited = if first { was } else { Vec::new() };
    let mut names = inherited.clone();
    if !names.iter().any(|n| n == name) {
        names.push(name.to_owned());
    }
    let site = Site { tier, file: config.to_path_buf(), inline: true };
    let before = read(&site).map_err(SaveError::Io)?;
    let after = with_names(&before, &names).map_err(SaveError::Unsafe)?;
    files.push(FileChange { file: site.file, tier, workflow_file: false, before: Some(before), after });
    Ok(Some(inherited).filter(|n| !n.is_empty()))
}

/// `text`, a `.sakusen.yml`, with `names` at the end of its `workflows:`.
fn with_names(text: &str, names: &[String]) -> Result<String, String> {
    let words: Vec<New> = names.iter().map(|n| New::Word(n.clone())).collect();
    if tree::parse(text)?.is_none_or(|root| root.is_null()) {
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let gap = if text.is_empty() || text.ends_with('\n') { "" } else { eol };
        let block = change::document(&New::Map(vec![("workflows".to_owned(), New::Seq(words.clone()))]))?;
        let after = format!("{text}{gap}{}", block.replace('\n', eol));
        let root = tree::parse(&after).ok().flatten();
        let held = root.and_then(|r| r.get("workflows").map(|n| change::holds(n, &New::Seq(words))));
        return if held == Some(true) { Ok(after) } else { Err(messages::EDIT_UNSAFE.to_owned()) };
    }
    let mut edit = Editor::new(text);
    let path = [key("workflows")];
    let count = edit.root()?.follow(&path).map_or(0, |n| n.items().len());
    if count == 0 {
        edit.set(&path, &New::Seq(words))?;
    } else {
        for (i, word) in words.iter().enumerate() {
            edit.insert(&path, count + i, word, true)?;
        }
    }
    Ok(edit.text)
}

/// Refuses a creation that is not listed, or does not do what `want` does.
pub(super) fn arrives(now: &Config, name: &str, want: Option<&Workflow>) -> Result<(), SaveError> {
    let made = now.workflows.iter().find(|w| w.name == name && !w.hidden);
    let made = made.ok_or_else(|| refused(messages::NEW_NOT_LISTED))?;
    if want.map(content) == Some(content(made)) { Ok(()) } else { Err(refused(messages::NEW_COPY_DIFFERS)) }
}

/// Refuses a creation that hides, reorders or changes another workflow.
pub(super) fn compare(old: &Config, new: &Config, name: &str) -> Result<(), SaveError> {
    let (was, now) = (visible(old), visible(new));
    let gone: Vec<String> = was.iter().filter(|n| !now.contains(n)).cloned().collect();
    if !gone.is_empty() {
        return Err(refused(messages::new_hides(&gone)));
    }
    let kept: Vec<&String> = now.iter().filter(|n| was.contains(n)).collect();
    let same = new.workflows.iter().filter(|w| w.name != name).all(|w| old.workflows.contains(w));
    if kept.into_iter().ne(&was) || !same {
        return Err(refused(messages::NEW_CHANGES_OTHERS));
    }
    Ok(())
}

/// What to say when the workflow tasks run by default is another one.
fn default_notice(scope: &str, old: &Config, new: &Config) -> Option<String> {
    let (was, now) = (old.workflow(""), new.workflow("")?);
    if old.workflows.is_empty() {
        return Some(messages::new_replaces_builtin(scope, &now.name));
    }
    let was = was.map(|w| w.name);
    (was.as_ref() != Some(&now.name)).then(|| messages::new_default_changes(scope, was.as_deref(), &now.name))
}

/// What a workflow does, whatever it is called.
fn content(wf: &Workflow) -> Workflow {
    let mut wf = plain(wf);
    wf.name.clear();
    wf.steps.iter_mut().for_each(|s| s.mode.clear());
    wf
}

fn blank(step: &str, agent: Option<&str>, prompt: &str) -> Result<(String, Option<Workflow>), SaveError> {
    check_step_name(step).map_err(SaveError::Refused)?;
    let prompt = written(prompt)?;
    let made = Step { agent: agent.unwrap_or_default().to_owned(), prompt: prompt.clone(), ..Step::pseudo(step) };
    let text = one_step(step, agent, &prompt).map_err(SaveError::Unsafe)?;
    Ok((text, Some(Workflow { steps: vec![made], ..Workflow::builtin() })))
}

fn one_step(name: &str, agent: Option<&str>, prompt: &str) -> Result<String, String> {
    let steps = New::Seq(vec![step_block(name, agent, prompt)]);
    change::document(&New::Map(vec![("steps".to_owned(), steps)]))
}

/// The text of a workflow file that defines the same as `wf`: its own file, or
/// what its definition resolves to when that is not a whole file.
fn copy(wf: &Workflow) -> Result<String, String> {
    let p = &wf.provenance;
    let Some(site) = &p.site else {
        let step = wf.steps.first().ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
        return one_step(&step.name, None, &step.prompt);
    };
    if !site.inline && p.base.is_none() && p.steps.values().all(|s| s.definition() == site) {
        return read(site);
    }
    let own = body(site, &wf.name)?;
    let base = p.base.as_ref().or_else(|| p.steps.values().map(|s| s.definition()).find(|s| *s != site));
    let base = base.map(|site| body(site, &wf.name)).transpose()?;
    let entries = match (&base, own.get("overlay").filter(|n| !n.is_null())) {
        (Some(base), Some(overlay)) => {
            let mut entries = settings(base, &["name", "steps"]);
            put_all(&mut entries, settings(&own, &["name", "overlay"]));
            entries.push(("steps".to_owned(), New::Seq(overlaid(base, overlay))));
            entries
        }
        (base, _) => {
            let mut entries = settings(&own, &["name", "steps"]);
            let steps = own.get("steps").map_or(&[][..], Node::items);
            let resolve = |n: &Node| match (&n.value, base) {
                (Value::Str(_) | Value::Typed(_), Some(base)) => {
                    let steps = base.get("steps").ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
                    let at = steps.named(n.text()).and_then(|i| steps.items().get(i));
                    at.map(new_of).ok_or(messages::EDIT_PLACE_NOT_FOUND)
                }
                _ => Ok(new_of(n)),
            };
            entries.push(("steps".to_owned(), New::Seq(steps.iter().map(resolve).collect::<Result<_, _>>()?)));
            entries
        }
    };
    change::document(&New::Map(entries))
}

fn body(site: &Site, workflow: &str) -> Result<Node, String> {
    let root = tree::parse(&read(site)?)?.ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
    let path = tree::definition(&root, workflow, site.inline).ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
    root.follow(&path).cloned().ok_or_else(|| messages::EDIT_PLACE_NOT_FOUND.to_owned())
}

type Entries = Vec<(String, New)>;

/// The keys `node` sets, without those in `skip`.
fn settings(node: &Node, skip: &[&str]) -> Entries {
    let Value::Map(entries) = &node.value else { return Vec::new() };
    let set = entries.iter().filter(|(k, v)| !v.is_null() && !skip.contains(&k.text()));
    set.map(|(k, v)| (k.text().to_owned(), new_of(v))).collect()
}

/// Sets each of `new` in `entries`, in place when it is there.
fn put_all(entries: &mut Entries, new: Entries) {
    for (name, value) in new {
        match entries.iter_mut().find(|(k, _)| *k == name) {
            Some((_, old)) => *old = value,
            None => entries.push((name, value)),
        }
    }
}

/// The steps of `base` with `overlay` applied, as the loader does it.
fn overlaid(base: &Node, overlay: &Node) -> Vec<New> {
    let items = |name: &str| overlay.get(name).map_or(&[][..], Node::items);
    let beside = |side: &'static str, step: &str| {
        let here = items("insert").iter().filter(|n| n.get(side).is_some_and(|a| !a.is_null() && a.text() == step));
        here.filter_map(|n| n.get("step")).map(new_of).collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    for step in base.get("steps").map_or(&[][..], Node::items) {
        let name = step.get("name").map(Node::text).unwrap_or_default();
        if items("remove").iter().any(|r| r.text() == name) {
            continue;
        }
        out.extend(beside("before", name));
        out.push(match overlay.get("patch").and_then(|p| p.get(name)) {
            Some(patch) => patched(step, patch),
            None => new_of(step),
        });
        out.extend(beside("after", name));
    }
    out
}

fn patched(step: &Node, patch: &Node) -> New {
    let mut entries = settings(step, &[]);
    put_all(&mut entries, settings(patch, &["based_on", "prompt_append"]));
    if let Some(extra) = patch.get("prompt_append").filter(|n| !n.is_null()).map(Node::text) {
        let prompt = step.get("prompt").map(Node::text).filter(|p| !p.is_empty());
        let text = prompt.map_or_else(|| extra.to_owned(), |p| format!("{p}\n\n{extra}"));
        put_all(&mut entries, vec![("prompt".to_owned(), New::Text(text))]);
    }
    New::Map(entries)
}

fn new_of(node: &Node) -> New {
    match &node.value {
        Value::Null => New::Null,
        Value::Str(text) if text.contains('\n') => New::Text(text.clone()),
        Value::Str(text) => New::Word(text.clone()),
        Value::Typed(text) => New::Typed(text.clone()),
        Value::Seq(items) => New::Seq(items.iter().map(new_of).collect()),
        Value::Map(entries) => New::Map(entries.iter().map(|(k, v)| (k.text().to_owned(), new_of(v))).collect()),
    }
}

impl Planned {
    /// What to confirm before writing.
    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    /// The new workflow's name.
    pub fn name(&self) -> &str {
        &self.new.name
    }

    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|c| c.file.as_path())
    }

    pub fn tier(&self) -> Tier {
        self.new.tier
    }

    /// Checks it again and writes it; [`SaveError::Changed`] when it would no
    /// longer write or change the same.
    pub fn save(self, env: &Env) -> Result<Undo, SaveError> {
        let now = self.creation.plan(env, &self.new)?;
        if now.files != self.files || now.notices != self.notices {
            return Err(SaveError::Changed);
        }
        store::commit(self.files)
    }
}
