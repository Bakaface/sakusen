//! Workflow edits written back to the YAML files that own them.
//!
//! [`plan`] finds where an edit of a workflow's prompt can be saved and
//! [`Draft::save`] writes it; [`place`] and [`Dest`] do the same for a step's
//! fields and for adding, removing and moving steps, and [`Creation`] for new
//! workflows. Only the bytes of the edit change, the merged configuration is
//! checked first, and [`Undo`] takes the write back. File I/O here is blocking.

mod change;
mod create;
mod refs;
mod scalar;
mod splice;
mod store;
mod structure;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_create;
#[cfg(test)]
mod tests_structure;
mod tree;

pub use create::{Body, Creation, NewWorkflow, Planned};
pub use refs::Reference;
pub use store::Undo;
pub use structure::{Action, Change, Dest, Field, Lock, Row, check_step_name, place};

use crate::file::ProjectFile;
use crate::messages;
use crate::origin::{Site, StepOrigin, Tier};
use crate::validate::{Scope, diagnose};
use crate::workflow::{Step, Workflow};
use crate::{Config, Provenance, inputs, load, overlay, pool};
use change::New;
use domain::instance::{self, Env};
use std::path::{Path, PathBuf};
use store::FileChange;
use tree::{Node, Seg, key};

/// The text of an overlay that changes nothing.
const EMPTY_OVERLAY: &str = "overlay: {}\n";

/// The row of a workflow an edit is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A top-level step; its prompt is a fanout's `input` template.
    Step(String),
    /// A parallel branch or a fanout node; a node's prompt is its `input`.
    Child { step: String, child: String },
    /// The workflow's end: its `summarizer_prompt`, or `on_complete` itself.
    OnComplete,
}

/// Why there is nothing to edit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    /// The configuration does not load.
    #[error("{0}")]
    Load(String),
    /// The node, or its workflow, has no prompt a file holds.
    #[error("{0}")]
    NoPrompt(&'static str),
    /// The row does not take this structural edit.
    #[error("{0}")]
    Refused(Refusal),
    #[error("{0}")]
    Missing(String),
    /// The file holds the prompt in a form that cannot be changed safely.
    #[error("{0}")]
    Unsafe(String),
}

/// Why a row does not take a structural edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("{}", messages::EDIT_BUILTIN)]
    Builtin,
    /// The fields of a fanout node.
    #[error("{}", messages::EDIT_NODE_FIELDS)]
    NodeFields,
    /// Adding, removing or moving a parallel branch or a fanout node.
    #[error("{}", messages::EDIT_CHILD)]
    Child,
    /// A step after `on_complete`.
    #[error("{}", messages::EDIT_AFTER_END)]
    AfterEnd,
    #[error("{}", messages::EDIT_NOT_A_STEP)]
    NotAStep,
    #[error("{}", messages::EDIT_ONLY_STEP)]
    OnlyStep,
    #[error("{}", messages::EDIT_FIRST)]
    First,
    #[error("{}", messages::EDIT_LAST)]
    Last,
}

/// Why an edit was not saved. The file is untouched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SaveError {
    /// The file is not what it was when the edit was planned.
    #[error("{}", messages::EDIT_CHANGED)]
    Changed,
    #[error("{}", messages::EDIT_EMPTY)]
    Empty,
    /// The configuration would not load or validate.
    #[error("{0}")]
    Invalid(String),
    /// The file cannot hold the text without something else changing.
    #[error("{0}")]
    Unsafe(String),
    /// The edit itself is not possible.
    #[error("{0}")]
    Refused(String),
    /// The step to move is already at that end.
    #[error("{0}")]
    AtEnd(Refusal),
    #[error("{0}")]
    Io(String),
}

/// What a save did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    Unchanged,
    Written(Undo),
}

/// Where an edit can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan<D = Draft> {
    Direct(Box<D>),
    /// What is edited is inherited from the global tier. An `Err` says why that
    /// tier cannot take the edit.
    Choose { project: Result<Box<D>, String>, global: Result<Box<D>, String> },
}

/// A prompt and the place its edit is saved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    workflow: String,
    target: Target,
    project_dir: PathBuf,
    text: String,
    appends: bool,
    site: Site,
    /// The file when planned; `None` when the edit creates it.
    content: Option<String>,
    path: Vec<Seg>,
    /// The base step's fingerprint, for an edit that adds a patch.
    based_on: Option<String>,
}

/// Plans an edit of `target` in `workflow`, over a fresh load for
/// `project_dir`.
pub fn plan(env: &Env, project_dir: &Path, workflow: &str, target: &Target) -> Result<Plan, EditError> {
    let cfg = load(env, project_dir).map_err(|e| EditError::Load(e.to_string()))?;
    let Some(wf) = cfg.workflows.iter().find(|w| w.name == workflow) else {
        return Err(if cfg.workflows.is_empty() && workflow == crate::BUILTIN_NAME {
            EditError::NoPrompt(messages::EDIT_BUILTIN)
        } else {
            EditError::Missing(messages::edit_no_workflow(workflow))
        });
    };
    Planner { env, project_dir, cfg: &cfg, wf, target }.plan()
}

struct Planner<'a> {
    env: &'a Env,
    project_dir: &'a Path,
    cfg: &'a Config,
    wf: &'a Workflow,
    target: &'a Target,
}

impl Planner<'_> {
    fn plan(&self) -> Result<Plan, EditError> {
        let own = self.wf.provenance.site.as_ref().ok_or(EditError::NoPrompt(messages::EDIT_BUILTIN))?;
        let text = prompt(self.wf, self.target)?.to_owned();
        let direct = |site: &Site| self.draft(site, &text, Place::default()).map(Plan::Direct).map_err(EditError::Unsafe);
        let step = match self.target {
            Target::Step(step) | Target::Child { step, .. } => step,
            Target::OnComplete => {
                return match self.wf.provenance.summarizer_prompt.as_ref().unwrap_or(own) {
                    site if site.tier == Tier::Project => direct(site),
                    site => Ok(self.choose(&text, None, site)),
                };
            }
        };
        let base = match self.wf.provenance.steps.get(step) {
            None => return Err(EditError::Missing(messages::edit_no_step(step))),
            Some(StepOrigin::Defined(site) | StepOrigin::Inserted(site)) if site.tier == Tier::Project => return direct(site),
            Some(StepOrigin::Defined(site) | StepOrigin::Inserted(site)) => site,
            Some(StepOrigin::Patched { base, overlay, .. }) => {
                if let Some(draft) = self.patched(step, overlay, &text).map_err(EditError::Unsafe)? {
                    return Ok(Plan::Direct(draft));
                }
                base
            }
        };
        Ok(self.choose(&text, Some(step), base))
    }

    fn choose(&self, text: &str, step: Option<&str>, global: &Site) -> Plan {
        Plan::Choose { project: self.project(text, step), global: self.draft(global, text, Place::default()) }
    }

    /// The path to the target's own definition.
    fn target_path(&self, root: &Node, inline: bool) -> Option<Vec<Seg>> {
        let mut path = tree::definition(root, &self.wf.name, inline)?;
        let step = match self.target {
            Target::OnComplete => {
                path.push(key("summarizer_prompt"));
                return Some(path);
            }
            Target::Step(step) | Target::Child { step, .. } => step,
        };
        path.extend(tree::step(root.follow(&path)?, step)?);
        path.extend(self.in_step(root.follow(&path)?)?);
        Some(path)
    }

    /// The path from the mapping of the target's step to its prompt.
    fn in_step(&self, node: &Node) -> Option<Vec<Seg>> {
        let Target::Child { child, .. } = self.target else {
            let fanout = self.step().is_some_and(|s| s.fanout.is_some());
            return Some(if fanout { vec![key("fanout"), key("input")] } else { vec![key("prompt")] });
        };
        let mut path = tree::child(node, child)?;
        path.push(key(if path.first() == Some(&key("fanout")) { "input" } else { "prompt" }));
        Some(path)
    }

    fn step(&self) -> Option<&Step> {
        match self.target {
            Target::Step(step) | Target::Child { step, .. } => self.wf.steps.iter().find(|s| s.name == *step),
            Target::OnComplete => None,
        }
    }

    /// The edit of a step the project's overlay patches, in that patch; `None`
    /// when the patch leaves the target's block to the base.
    fn patched(&self, step: &str, site: &Site, text: &str) -> Result<Option<Box<Draft>>, String> {
        let content = read(site)?;
        let root = tree::parse(&content)?.ok_or(messages::EDIT_NOT_FOUND)?;
        let mut path = tree::definition(&root, &self.wf.name, site.inline).ok_or(messages::EDIT_NOT_FOUND)?;
        let mut tail = vec![key("overlay"), key("patch"), key(step)];
        path.extend(tail.clone());
        let patch = root.follow(&path).ok_or(messages::EDIT_NOT_FOUND)?;
        let set = |name: &str| patch.get(name).filter(|n| !n.is_null());
        let plain = matches!(self.target, Target::Step(_)) && self.step().is_some_and(|s| s.fanout.is_none());
        let appended = set("prompt_append").filter(|_| plain).map(Node::text);
        if !plain && set("parallel").is_none() && set("fanout").is_none() {
            return Ok(None);
        }
        tail.extend(match appended {
            Some(_) => vec![key("prompt_append")],
            None => self.in_step(patch).ok_or(messages::EDIT_NOT_FOUND)?,
        });
        let place = Place { tail: Some(tail), based_on: None, appends: appended.is_some() };
        self.draft(site, appended.unwrap_or(text), place).map(Some)
    }

    /// The edit of an inherited prompt for this project only, or why there is
    /// no clean way to write it. `step` is `None` for the summarizer prompt.
    fn project(&self, text: &str, step: Option<&str>) -> Result<Box<Draft>, String> {
        let p = &self.wf.provenance;
        let own = p.site.as_ref().ok_or(messages::EDIT_BUILTIN)?;
        let overlays = p.base.is_some();
        if own.tier == Tier::Project && !overlays {
            return Err(messages::EDIT_BARE_REFERENCE.to_owned());
        }
        if !overlays {
            self.can_overlay()?;
        }
        let whole_block = self.step().is_some_and(|s| s.fanout.is_some() || s.parallel.is_some());
        if whole_block {
            return Err(messages::EDIT_WHOLE_BLOCK.to_owned());
        }
        let based_on = self.step().map(overlay::fingerprint);
        let tail = match step {
            Some(step) => vec![key("overlay"), key("patch"), key(step)],
            None => vec![key("summarizer_prompt")],
        };
        let place = Place { tail: Some(tail), based_on, appends: false };
        if overlays {
            return self.draft(own, text, place);
        }
        let file = self.new_file()?;
        self.build(Site { tier: Tier::Project, file, inline: false }, None, text, place)
    }

    /// Whether the project can overlay the global workflow it adopts.
    fn can_overlay(&self) -> Result<(), String> {
        if self.wf.name.contains(':') {
            return Err(messages::EDIT_TRACK.to_owned());
        }
        if !self.cfg.project_config_found {
            return Err(messages::EDIT_NO_PROJECT_FILE.to_owned());
        }
        let text = read(&Site {
            tier: Tier::Project,
            file: self.project_dir.join(instance::PROJECT_CONFIG_FILE),
            inline: true,
        })?;
        let file: ProjectFile = crate::yaml::decode_first(&text).map_err(|e| e.to_string())?.unwrap_or_default();
        if file.workflows.unwrap_or_default().is_empty() && pool::load_files(self.project_dir)?.is_empty() {
            return Err(messages::EDIT_NOTHING_LISTED.to_owned());
        }
        if !pool::is_kebab(&self.wf.name) {
            return Err(messages::EDIT_NOT_KEBAB.to_owned());
        }
        Ok(())
    }

    /// The path of an overlay file that would leave the workflow list alone.
    fn new_file(&self) -> Result<PathBuf, String> {
        let file = instance::workflows_dir(self.project_dir).join(format!("{}.yml", self.wf.name));
        let trial = inputs::with_file(&file, EMPTY_OVERLAY, || load(self.env, self.project_dir));
        if listing(&trial.map_err(|e| e.to_string())?) != listing(self.cfg) {
            return Err(messages::EDIT_LISTING.to_owned());
        }
        Ok(file)
    }

    fn draft(&self, site: &Site, text: &str, place: Place) -> Result<Box<Draft>, String> {
        self.build(site.clone(), Some(read(site)?), text, place)
    }

    fn build(&self, site: Site, content: Option<String>, text: &str, place: Place) -> Result<Box<Draft>, String> {
        let root = tree::parse(content.as_deref().unwrap_or(EMPTY_OVERLAY))?.ok_or(messages::EDIT_NOT_FOUND)?;
        let path = match place.tail {
            Some(tail) => tree::definition(&root, &self.wf.name, site.inline).map(|path| [path, tail].concat()),
            None => self.target_path(&root, site.inline),
        };
        let draft = Draft {
            workflow: self.wf.name.clone(),
            target: self.target.clone(),
            project_dir: self.project_dir.to_path_buf(),
            text: text.to_owned(),
            appends: place.appends,
            site,
            content,
            path: path.ok_or(messages::EDIT_NOT_FOUND)?,
            based_on: place.based_on,
        };
        // Refuses now what no text could be written to.
        draft.edited(&format!("{text}x"))?;
        Ok(Box::new(draft))
    }
}

/// Where in its file a draft writes.
#[derive(Default)]
struct Place {
    /// The path below the workflow's definition; `None` for the target's own.
    tail: Option<Vec<Seg>>,
    based_on: Option<String>,
    appends: bool,
}

fn read(site: &Site) -> Result<String, String> {
    std::fs::read_to_string(&site.file).map_err(|e| messages::edit_read_failed(&site.file, &e.to_string()))
}

/// The names in the workflow list, and which are hidden.
fn listing(cfg: &Config) -> Vec<(&str, bool)> {
    cfg.workflows.iter().map(|w| (w.name.as_str(), w.hidden)).collect()
}

/// The target's text in effect.
fn prompt<'a>(wf: &'a Workflow, target: &Target) -> Result<&'a str, EditError> {
    let missing = |name: &str| EditError::Missing(messages::edit_no_step(name));
    let find = |name: &str| wf.steps.iter().find(|s| s.name == name).ok_or_else(|| missing(name));
    match target {
        Target::OnComplete => Ok(&wf.summarizer_prompt),
        Target::Step(name) => match find(name)? {
            Step { fanout: Some(f), .. } if f.is_nodes() => Err(EditError::NoPrompt(messages::EDIT_FANOUT)),
            Step { fanout: Some(f), .. } => Ok(f.effective_input()),
            Step { parallel: Some(_), .. } => Err(EditError::NoPrompt(messages::EDIT_GROUP)),
            step => Ok(&step.prompt),
        },
        Target::Child { step, child } => {
            let step = find(step)?;
            let branch = step.parallel.iter().flat_map(|p| &p.branches).find(|b| b.name == *child).map(|b| &b.prompt);
            let node = step.fanout.iter().flat_map(|f| &f.nodes).find(|n| n.name == *child).map(|n| &n.input);
            branch.or(node).map(String::as_str).ok_or_else(|| missing(child))
        }
    }
}

/// `wf` without the target's text and what records where it is written.
fn without_prompt(wf: &Workflow, target: &Target) -> Workflow {
    let mut wf = Workflow { provenance: Provenance::default(), source: String::new(), from_global: false, ..wf.clone() };
    match target {
        Target::OnComplete => wf.summarizer_prompt.clear(),
        Target::Step(name) => {
            for step in wf.steps.iter_mut().filter(|s| s.name == *name) {
                match &mut step.fanout {
                    Some(f) => f.input.clear(),
                    None => step.prompt.clear(),
                }
            }
        }
        Target::Child { step, child } => {
            for step in wf.steps.iter_mut().filter(|s| s.name == *step) {
                let branches = step.parallel.iter_mut().flat_map(|p| &mut p.branches);
                branches.filter(|b| b.name == *child).for_each(|b| b.prompt.clear());
                let nodes = step.fanout.iter_mut().flat_map(|f| &mut f.nodes);
                nodes.filter(|n| n.name == *child).for_each(|n| n.input.clear());
            }
        }
    }
    wf
}

/// The configuration as it is and as if `files` were written, which must be
/// valid. An error that was there before does not count.
fn trial(env: &Env, project_dir: &Path, files: &[FileChange]) -> Result<(Config, Config), SaveError> {
    let old = load(env, project_dir).map_err(|e| SaveError::Invalid(e.to_string()))?;
    let project = project_dir.join(instance::PROJECT_CONFIG_FILE);
    let global = load::global_sakusen_yml(env).filter(|_| files.iter().any(|c| c.tier == Tier::Global));
    for path in Some(project).filter(|p| p.exists()).into_iter().chain(global) {
        let issue = || diagnose(env, &path, Scope::Merged).err().map(|e| e.to_string());
        if let Some(e) = inputs::with_files(store::texts(files), issue)
            && issue().as_ref() != Some(&e)
        {
            return Err(SaveError::Invalid(e));
        }
    }
    let new = inputs::with_files(store::texts(files), || load(env, project_dir)).map_err(|e| SaveError::Invalid(e.to_string()))?;
    Ok((old, new))
}

impl Draft {
    /// The text to edit: the prompt as written, or only what a patch appends
    /// to it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the text is a patch's `prompt_append`.
    pub fn appends(&self) -> bool {
        self.appends
    }

    pub fn file(&self) -> &Path {
        &self.site.file
    }

    pub fn tier(&self) -> Tier {
        self.site.tier
    }

    /// The same edit planned again over the files as they are now.
    pub fn replan(&self, env: &Env) -> Result<Box<Draft>, EditError> {
        let draft = match plan(env, &self.project_dir, &self.workflow, &self.target)? {
            Plan::Direct(draft) => draft,
            Plan::Choose { project, global } => {
                if self.tier() == Tier::Project { project } else { global }.map_err(EditError::Unsafe)?
            }
        };
        // Text that was appended must not replace the prompt, nor the reverse.
        if draft.site != self.site || draft.appends != self.appends {
            return Err(EditError::Unsafe(messages::EDIT_MOVED.to_owned()));
        }
        Ok(draft)
    }

    /// The file's text with the prompt set to `text`.
    fn edited(&self, text: &str) -> Result<String, String> {
        let text = New::Text(text.to_owned());
        let new = match &self.based_on {
            Some(hash) => New::Map(vec![("based_on".to_owned(), New::Word(hash.clone())), ("prompt".to_owned(), text)]),
            None => text,
        };
        change::apply(self.content.as_deref().unwrap_or(EMPTY_OVERLAY), &self.path, &new).map_err(|e| e.to_string())
    }

    /// Writes `text` as the prompt. One newline an editor adds or drops at the
    /// end is not a change.
    pub fn save(&self, env: &Env, text: &str) -> Result<Saved, SaveError> {
        let text = self.normalised(text);
        if text == self.text {
            return Ok(Saved::Unchanged);
        }
        if text.trim().is_empty() {
            return Err(SaveError::Empty);
        }
        let mut change = FileChange {
            file: self.site.file.clone(),
            tier: self.tier(),
            workflow_file: !self.site.inline,
            before: self.content.clone(),
            after: String::new(),
        };
        store::check_fresh(std::slice::from_ref(&change))?;
        change.after = self.edited(&text).map_err(SaveError::Unsafe)?;
        let files = vec![change];
        let (old, new) = trial(env, &self.project_dir, &files)?;
        if !self.changes_only_the_prompt(&old, &new, &text) {
            return Err(SaveError::Unsafe(messages::EDIT_NOT_EFFECTIVE.to_owned()));
        }
        store::commit(files).map(Saved::Written)
    }

    fn normalised(&self, text: &str) -> String {
        match (self.text.ends_with('\n'), text.strip_suffix('\n')) {
            (true, None) if !text.is_empty() => format!("{text}\n"),
            (false, Some(cut)) => cut.strip_suffix('\r').unwrap_or(cut).to_owned(),
            _ => text.to_owned(),
        }
    }

    fn changes_only_the_prompt(&self, old: &Config, new: &Config, text: &str) -> bool {
        listing(old) == listing(new)
            && old.workflows.iter().zip(&new.workflows).all(|(old, new)| {
                if old.name != self.workflow {
                    return old == new;
                }
                let (Ok(was), Ok(now)) = (prompt(old, &self.target), prompt(new, &self.target)) else { return false };
                let kept = if self.appends { was.strip_suffix(self.text.as_str()) } else { Some("") };
                kept.and_then(|kept| now.strip_prefix(kept)) == Some(text)
                    && without_prompt(old, &self.target) == without_prompt(new, &self.target)
            })
    }
}

/// A place in a YAML file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub file: PathBuf,
    pub tier: Tier,
    /// 1-based; `None` when the file no longer shows it.
    pub line: Option<usize>,
}

/// The files that define `target` in `workflow` of `cfg`, a project's own
/// first: one, or two when a project's workflow inherits the node. Empty for
/// the built-in workflow.
pub fn locations(cfg: &Config, workflow: &str, target: &Target) -> Vec<Location> {
    let Some(wf) = cfg.workflows.iter().find(|w| w.name == workflow) else { return Vec::new() };
    let Some(own) = &wf.provenance.site else { return Vec::new() };
    let owner = match target {
        Target::Step(step) | Target::Child { step, .. } => match wf.provenance.steps.get(step) {
            Some(StepOrigin::Defined(site) | StepOrigin::Inserted(site)) => site,
            Some(StepOrigin::Patched { overlay, .. }) => overlay,
            None => own,
        },
        Target::OnComplete => wf.provenance.summarizer_prompt.as_ref().or(wf.provenance.on_complete.as_ref()).unwrap_or(own),
    };
    let sites = if own.tier == Tier::Project && owner.tier == Tier::Global { vec![own, owner] } else { vec![owner] };
    sites
        .into_iter()
        .map(|site| Location { file: site.file.clone(), tier: site.tier, line: line_of(site, workflow, target) })
        .collect()
}

/// The line of `target` in the definition at `site`: its own, else where its
/// step is referenced, the overlay, or the definition's start.
fn line_of(site: &Site, workflow: &str, target: &Target) -> Option<usize> {
    let root = tree::parse(&read(site).ok()?).ok()??;
    let body = root.follow(&tree::definition(&root, workflow, site.inline)?)?;
    let key_line = |node: &Node, name: &str| node.entry(name).map(|(_, k, _)| k.line);
    let own = match target {
        Target::OnComplete => key_line(body, "summarizer_prompt").or_else(|| key_line(body, "on_complete")),
        Target::Step(step) | Target::Child { step, .. } => {
            let patch = body.follow(&[key("overlay"), key("patch")]);
            let node = tree::step(body, step).and_then(|p| body.follow(&p)).or_else(|| patch?.get(step));
            let child = match (target, node) {
                (Target::Child { child, .. }, Some(node)) => tree::child(node, child).and_then(|p| node.follow(&p)),
                _ => None,
            };
            child
                .map(|n| n.line)
                .or_else(|| patch.and_then(|p| key_line(p, step)))
                .or_else(|| node.map(|n| n.line))
                .or_else(|| tree::reference_line(body, step))
        }
    };
    own.or_else(|| key_line(body, "overlay")).or(Some(body.line))
}
