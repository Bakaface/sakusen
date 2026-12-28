//! Edits of a workflow's structure: a step's fields, and steps added, removed,
//! moved and renamed. [`place`] finds where an edit can be saved, a [`Dest`]
//! turns it into a [`Change`], and [`Change::save`] checks and writes it.

use super::change::New;
use super::refs::{self, Form, Reference};
use super::splice::Editor;
use super::store::{self, FileChange};
use super::tree::{self, Node, Seg, Value, key};
use super::{EMPTY_OVERLAY, EditError, Plan, Planner, Refusal, SaveError, Target, Undo, listing, read, trial};
use crate::fanout_check::step_refs;
use crate::messages;
use crate::origin::{Provenance, Site, StepOrigin, Tier};
use crate::workflow::{BRANCH_STRATEGY, ExitCondition, LoopSpec, Step, StepKind, Workflow};
use crate::{BUILTIN_NAME, Config, check, inputs, load, overlay};
use domain::instance::Env;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What a structural edit does to the selected row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Fields,
    /// Adds a step after the selected one, or before it.
    Add { after: bool },
    Remove,
    Move { down: bool },
}

/// A field of a step, or the workflow's `on_complete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Description,
    Agent,
    Timeout,
    Human,
    Strategy,
    LoopGoto,
    LoopMax,
    ExitEmpty,
    ExitContains,
    ExitMarker,
    ExitCommand,
    OnComplete,
}

use Field::{
    Agent, Description, ExitCommand, ExitContains, ExitEmpty, ExitMarker, Human, LoopGoto, LoopMax, Name, OnComplete,
    Strategy, Timeout,
};

const LOOP: [Field; 6] = [LoopGoto, LoopMax, ExitEmpty, ExitContains, ExitMarker, ExitCommand];
const STEP: [Field; 6] = [Name, Description, Agent, Timeout, Human, Strategy];

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Name => "name",
            Description => "description",
            Agent => "agent",
            Timeout => "timeout",
            Human => "human",
            Strategy => "summarization strategy",
            LoopGoto => "loop goto",
            LoopMax => "loop max iterations",
            ExitEmpty => "exit: step output empty",
            ExitContains => "exit: step output contains",
            ExitMarker => "exit: marker",
            ExitCommand => "exit: command",
            OnComplete => "on_complete",
        }
    }

    /// The path below the step, or below the definition for `on_complete`.
    fn path(self) -> Vec<Seg> {
        let exit = |name: &str| vec![key("loop"), key("exit_condition"), key(name)];
        match self {
            Name => vec![key("name")],
            Description => vec![key("description")],
            Agent => vec![key("agent")],
            Timeout => vec![key("timeout")],
            Human => vec![key("human")],
            Strategy => vec![key("summarization_strategy")],
            LoopGoto => vec![key("loop"), key("goto")],
            LoopMax => vec![key("loop"), key("max_iterations")],
            ExitEmpty => exit("step_output_empty"),
            ExitContains => exit("step_output_contains"),
            ExitMarker => exit("marker"),
            ExitCommand => exit("command"),
            OnComplete => vec![key("on_complete")],
        }
    }

    fn value(self, text: &str) -> New {
        match self {
            Human => New::Typed(if text == "yes" { "true" } else { "false" }.to_owned()),
            LoopMax => New::Typed(text.trim().to_owned()),
            _ => New::Word(text.to_owned()),
        }
    }

    /// This field of a compiled step; empty when unset.
    fn of(self, step: &Step) -> String {
        let spec = step.loop_spec.as_ref();
        let exit = |f: fn(&ExitCondition) -> &String| spec.and_then(|l| l.exit_condition.as_ref()).map(f).cloned();
        match self {
            Name => step.name.clone(),
            Description => step.description.clone(),
            Agent => step.agent.clone(),
            Timeout => step.timeout.clone(),
            Human => if step.human { "yes" } else { "" }.to_owned(),
            Strategy => step.summarization_strategy.clone(),
            LoopGoto => spec.map(|l| l.goto.clone()).unwrap_or_default(),
            LoopMax => spec.map(|l| l.max_iterations.to_string()).unwrap_or_default(),
            ExitEmpty => exit(|e| &e.step_output_empty).unwrap_or_default(),
            ExitContains => exit(|e| &e.step_output_contains).unwrap_or_default(),
            ExitMarker => exit(|e| &e.marker).unwrap_or_default(),
            ExitCommand => exit(|e| &e.command).unwrap_or_default(),
            OnComplete => String::new(),
        }
    }
}

/// Why a form cannot change a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    /// Its value is not plain text on one line of this file.
    NotOneLine,
    /// The name of a step that an overlay patches.
    Inherited,
}

/// One field as a form shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub field: Field,
    /// The value in the destination file; `None` when it does not set one.
    pub written: Option<String>,
    /// The value in effect while the field is unset; empty when there is none.
    pub fallback: String,
    /// Whether the fallback comes from another definition rather than a default.
    pub inherited: bool,
    /// Why the field cannot be changed here.
    pub locked: Option<Lock>,
    /// The values to pick from; empty for free text.
    pub choices: Vec<String>,
}

/// Which part of the file holds the step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The definition's own `steps:`, or the definition itself.
    Listed,
    /// The overlay's `insert:`.
    Inserted,
    /// The overlay's `patch:`, whether or not it has the step yet.
    Patched,
}

/// Where a structural edit goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dest {
    workflow: String,
    target: Target,
    action: Action,
    project_dir: PathBuf,
    site: Site,
    /// The file when placed; `None` when the edit creates it.
    content: Option<String>,
    part: Part,
    /// The step under a patch.
    base: Option<Box<Step>>,
    rows: Vec<Row>,
    /// The step names in use.
    names: Vec<String>,
    agents: Vec<String>,
}

fn refused(why: &str) -> SaveError {
    SaveError::Refused(why.to_owned())
}

/// Finds where `action` on `target` of `workflow` can be saved, over a fresh
/// load for `project_dir`.
pub fn place(
    env: &Env,
    project_dir: &Path,
    workflow: &str,
    target: &Target,
    action: Action,
) -> Result<Plan<Dest>, EditError> {
    let failed = |e: load::LoadError| EditError::Load(e.to_string());
    let cfg = load::load(env, project_dir).map_err(failed)?;
    let Some(wf) = cfg.workflows.iter().find(|w| w.name == workflow) else {
        return Err(if cfg.workflows.is_empty() && workflow == BUILTIN_NAME {
            EditError::Refused(Refusal::Builtin)
        } else {
            EditError::Missing(messages::edit_no_workflow(workflow))
        });
    };
    let mut action = action;
    let target = match (target, action) {
        (Target::Child { .. }, Action::Add { .. } | Action::Remove | Action::Move { .. }) => {
            return Err(EditError::Refused(Refusal::Child));
        }
        (Target::OnComplete, Action::Add { after: true }) => return Err(EditError::Refused(Refusal::AfterEnd)),
        (Target::OnComplete, Action::Remove | Action::Move { .. }) => {
            return Err(EditError::Refused(Refusal::NotAStep));
        }
        (Target::OnComplete, Action::Add { after: false }) => {
            action = Action::Add { after: true };
            let last = wf.steps.last().ok_or(EditError::Refused(Refusal::NotAStep))?;
            Target::Step(last.name.clone())
        }
        (target, _) => target.clone(),
    };
    let global = load::load_global(env).map_err(failed)?;
    let global = global.workflows.into_iter().find(|w| w.name == workflow);
    let files = Planner { env, project_dir, cfg: &cfg, wf, target: &target };
    Placer { files, action, global: global.as_ref() }.place()
}

struct Placer<'a> {
    files: Planner<'a>,
    action: Action,
    /// The global workflow of the same name.
    global: Option<&'a Workflow>,
}

type Side = Result<Box<Dest>, String>;

impl Placer<'_> {
    fn place(&self) -> Result<Plan<Dest>, EditError> {
        let wf = self.files.wf;
        let p = &wf.provenance;
        let own = p.site.as_ref().ok_or(EditError::Refused(Refusal::Builtin))?;
        let overlays = p.base.is_some();
        let direct = |site: &Site, part| self.existing(site, part).map(Plan::Direct).map_err(EditError::Unsafe);
        let choose = |project, global| Ok(Plan::Choose { project, global });
        let name = match self.files.target {
            Target::Step(step) | Target::Child { step, .. } => step,
            Target::OnComplete => {
                return match &p.on_complete {
                    Some(site) if site.tier == Tier::Project => direct(site, Part::Listed),
                    None if !overlays && own.tier == Tier::Project => direct(own, Part::Listed),
                    site => {
                        let global = site.as_ref().or(p.base.as_ref()).unwrap_or(own);
                        choose(self.overlay(), self.existing(global, Part::Listed))
                    }
                };
            }
        };
        let at = wf.steps.iter().position(|s| s.name == *name);
        let step = at.and_then(|i| wf.steps.get(i)).ok_or_else(|| EditError::Missing(messages::edit_no_step(name)))?;
        let missing = || EditError::Missing(messages::edit_no_step(name));
        let origin = p.steps.get(name).ok_or_else(missing)?;
        if self.action == Action::Fields {
            self.has_form(step)?;
        }
        if self.action == Action::Remove && wf.steps.len() == 1 {
            return Err(EditError::Refused(Refusal::OnlyStep));
        }
        let inserted = matches!(origin, StepOrigin::Inserted(_));
        if let Action::Move { down } = self.action
            && (!overlays || inserted)
        {
            match (down, at) {
                (false, Some(0)) => return Err(EditError::Refused(Refusal::First)),
                (true, Some(i)) if i + 1 == wf.steps.len() => return Err(EditError::Refused(Refusal::Last)),
                _ => {}
            }
        }
        if inserted {
            return direct(own, Part::Inserted);
        }
        if own.tier == Tier::Project && !overlays && self.action != Action::Fields {
            return direct(own, Part::Listed);
        }
        let global = || self.existing(origin.definition(), Part::Listed);
        match origin {
            _ if matches!(self.action, Action::Move { .. }) => choose(Err(messages::EDIT_REORDER.to_owned()), global()),
            StepOrigin::Patched { overlay, .. } => {
                if matches!(self.files.target, Target::Child { .. }) && !self.patches_block(overlay, name) {
                    return choose(Err(messages::EDIT_WHOLE_BLOCK.to_owned()), global());
                }
                direct(overlay, Part::Patched)
            }
            StepOrigin::Defined(site) if site.tier == Tier::Project => direct(site, Part::Listed),
            StepOrigin::Defined(_) | StepOrigin::Inserted(_) => {
                let whole = matches!(self.files.target, Target::Child { .. });
                choose(if whole { self.whole_block() } else { self.overlay() }, global())
            }
        }
    }

    /// Refuses the rows without a form.
    fn has_form(&self, step: &Step) -> Result<(), EditError> {
        let Target::Child { child, .. } = self.files.target else { return Ok(()) };
        if step.branch_names().contains(child) {
            return Ok(());
        }
        Err(EditError::Refused(Refusal::NodeFields))
    }

    /// Whether the overlay's patch of `step` holds its `parallel:` block.
    fn patches_block(&self, overlay: &Site, step: &str) -> bool {
        let find = || {
            let root = tree::parse(&read(overlay).ok()?).ok()??;
            let mut path = tree::definition(&root, &self.files.wf.name, overlay.inline)?;
            path.extend([key("overlay"), key("patch"), key(step), key("parallel")]);
            root.follow(&path).map(|n| !n.is_null())
        };
        find().unwrap_or(false)
    }

    /// Why a branch cannot be patched: what keeps its step from it, else the
    /// block itself.
    fn whole_block(&self) -> Side {
        self.can_patch()?;
        Err(messages::EDIT_WHOLE_BLOCK.to_owned())
    }

    /// Whether the project's own file can say something about the step.
    fn can_patch(&self) -> Result<(), String> {
        let p = &self.files.wf.provenance;
        if p.base.is_some() {
            return Ok(());
        }
        if p.site.as_ref().is_some_and(|s| s.tier == Tier::Project) {
            return Err(messages::EDIT_BARE_REFERENCE.to_owned());
        }
        self.files.can_overlay()
    }

    /// The project's overlay, new when there is none.
    fn overlay(&self) -> Side {
        self.can_patch()?;
        let part = if *self.files.target == Target::OnComplete { Part::Listed } else { Part::Patched };
        let p = &self.files.wf.provenance;
        if p.base.is_some() {
            return self.existing(p.site.as_ref().ok_or(messages::EDIT_BUILTIN)?, part);
        }
        self.dest(Site { tier: Tier::Project, file: self.files.new_file()?, inline: false }, None, part)
    }

    fn existing(&self, site: &Site, part: Part) -> Side {
        self.dest(site.clone(), Some(read(site)?), part)
    }

    fn dest(&self, site: Site, content: Option<String>, part: Part) -> Side {
        let Planner { cfg, wf, target, .. } = self.files;
        let find = |w: &Workflow, name: &str| w.steps.iter().find(|s| s.name == name).cloned();
        let base = match target {
            Target::Step(step) | Target::Child { step, .. } if part == Part::Patched => {
                self.global.and_then(|w| find(w, step)).map(Box::new)
            }
            _ => None,
        };
        // An overlay cannot insert a step named like any of its base's.
        let mut names = wf.all_step_names();
        names.extend(self.global.iter().filter(|_| wf.provenance.base.is_some() || site.tier == Tier::Global).flat_map(|w| w.all_step_names()));
        let mut dest = Dest {
            workflow: wf.name.clone(),
            target: target.clone(),
            action: self.action,
            project_dir: self.files.project_dir.to_path_buf(),
            site,
            content,
            part,
            base,
            rows: Vec::new(),
            names,
            agents: cfg.agents.keys().cloned().collect(),
        };
        let edit = dest.editor();
        let root = edit.root()?;
        let path = dest.path(&root)?;
        if self.action == Action::Fields {
            dest.rows = self.rows(&dest, root.follow(&path));
        }
        if self.action == Action::Remove && part == Part::Listed && dest.count(&root)? == 1 {
            return Err(messages::EDIT_ONLY_STEP.to_owned());
        }
        Ok(Box::new(dest))
    }

    fn rows(&self, dest: &Dest, node: Option<&Node>) -> Vec<Row> {
        let Planner { cfg, target, .. } = self.files;
        let fields: Vec<Field> = match (target, self.files.step().map(|s| s.kind)) {
            (Target::OnComplete, _) => vec![OnComplete],
            (Target::Child { .. }, _) => vec![Name, Description, Agent, Timeout, Strategy],
            (Target::Step(_), Some(StepKind::Fanout)) => vec![Name, Description],
            (Target::Step(_), Some(StepKind::Parallel)) => vec![Name, Description, Agent, Timeout],
            (Target::Step(_), _) => STEP.into_iter().chain(LOOP).collect(),
        };
        let has_loop = node.and_then(|n| n.get("loop")).is_some_and(|n| !n.is_null());
        fields
            .into_iter()
            .map(|field| {
                let (written, mut locked) = node.map_or((None, None), |n| value_in(n, field));
                if field == Name && dest.part == Part::Patched && matches!(target, Target::Step(_)) {
                    locked = Some(Lock::Inherited);
                }
                let (fallback, inherited) = self.fallback(dest, field, has_loop);
                let choices = match field {
                    Agent => cfg.agents.keys().cloned().collect(),
                    Human => vec!["yes".to_owned(), "no".to_owned()],
                    Strategy => check::strategy_names(),
                    OnComplete => check::on_complete_values(),
                    _ => Vec::new(),
                };
                Row { field, written, fallback, inherited, locked, choices }
            })
            .collect()
    }

    /// What holds while `field` is unset at `dest`, and whether another
    /// definition sets it.
    fn fallback(&self, dest: &Dest, field: Field, has_loop: bool) -> (String, bool) {
        let Planner { cfg, wf, target, .. } = self.files;
        let owned = |s: &str| s.to_owned();
        // A patch's own loop replaces the base's whole.
        let base = dest.base.as_deref().filter(|_| matches!(target, Target::Step(_)) && !(has_loop && LOOP.contains(&field)));
        if let Some(value) = base.map(|b| field.of(b)).filter(|v| !v.is_empty()) {
            return (value, true);
        }
        let group = self.files.step().filter(|_| matches!(target, Target::Child { .. }));
        if let Some(value) = group.filter(|_| matches!(field, Agent | Timeout)).map(|g| field.of(g)).filter(|v| !v.is_empty()) {
            return (value, true);
        }
        match field {
            Agent if !wf.agent.is_empty() => (wf.agent.clone(), true),
            Agent => (cfg.step_agent_ref(wf, &Step::pseudo("")), false),
            Timeout => (format!("{}m", crate::DEFAULT_STEP_TIMEOUT.as_secs() / 60), false),
            Human => (owned("no"), false),
            Strategy if group.is_some() => (owned(BRANCH_STRATEGY), false),
            Strategy => (owned(Step::pseudo("").effective_strategy()), false),
            OnComplete => {
                let base = self.global.filter(|_| dest.site.tier == Tier::Project && dest.overlays());
                match base.map(|b| b.on_complete.as_str()).filter(|v| !v.is_empty()) {
                    Some(value) => (owned(value), true),
                    None => (cfg.on_complete.clone(), false),
                }
            }
            _ => (String::new(), false),
        }
    }
}

/// `field` as `node` writes it, and why it cannot be changed in one line.
fn value_in(node: &Node, field: Field) -> (Option<String>, Option<Lock>) {
    let locked = (None, Some(Lock::NotOneLine));
    let mut at = node;
    for seg in field.path() {
        let Seg::Key(name) = seg else { return locked };
        if at.is_null() {
            return (None, None);
        }
        let Value::Map(_) = at.value else { return locked };
        let Some((_, k, v)) = at.entry(&name) else { return (None, None) };
        if k.foreign || v.foreign {
            return (Some(v.text().to_owned()), Some(Lock::NotOneLine));
        }
        at = v;
    }
    match &at.value {
        Value::Null => (None, None),
        Value::Seq(_) | Value::Map(_) => locked,
        Value::Str(text) | Value::Typed(text) if field == Human => {
            let yes = ["true", "yes", "on", "y"].contains(&text.to_lowercase().as_str());
            (Some(if yes { "yes" } else { "no" }.to_owned()), None)
        }
        Value::Str(text) | Value::Typed(text) => {
            let locked = text.contains(['\n', '\r']).then_some(Lock::NotOneLine);
            (Some(text.clone()), locked)
        }
    }
}

/// The side of a base step an overlay entry is anchored to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Anchor {
    step: String,
    after: bool,
}

impl Anchor {
    fn key(&self) -> &'static str {
        if self.after { "after" } else { "before" }
    }
}

/// The overlay's entries: each anchor and the step it inserts.
fn inserts(body: &Node) -> Vec<(Anchor, String)> {
    let Some(list) = body.follow(&[key("overlay"), key("insert")]) else { return Vec::new() };
    let entry = |n: &Node| {
        let set = |name: &str| n.get(name).filter(|v| !v.is_null()).map(|v| v.text().to_owned());
        let after = set("after");
        let step = after.clone().or_else(|| set("before")).unwrap_or_default();
        let name = n.follow(&[key("step"), key("name")]).map(|v| v.text().to_owned()).unwrap_or_default();
        (Anchor { step, after: after.is_some() }, name)
    };
    list.items().iter().map(entry).collect()
}

/// Where among `entries` a step goes to land directly beside `step`.
fn beside(entries: &[(Anchor, String)], step: &str, after: bool) -> (Anchor, usize) {
    if let Some((i, (anchor, _))) = entries.iter().enumerate().find(|(_, (_, name))| name == step) {
        return (anchor.clone(), if after { i + 1 } else { i });
    }
    let anchor = Anchor { step: step.to_owned(), after };
    let same = |(a, _): &(Anchor, String)| *a == anchor;
    let at = if after { entries.iter().position(same) } else { entries.iter().rposition(same).map(|i| i + 1) };
    let at = at.unwrap_or(entries.len());
    (anchor, at)
}

impl Dest {
    pub fn file(&self) -> &Path {
        &self.site.file
    }

    pub fn tier(&self) -> Tier {
        self.site.tier
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn action(&self) -> Action {
        self.action
    }

    /// The selected row's name.
    pub fn name(&self) -> &str {
        match &self.target {
            Target::Step(name) | Target::Child { child: name, .. } => name,
            Target::OnComplete => "on_complete",
        }
    }

    /// The fields of the form.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The configured agents, for a new step.
    pub fn agents(&self) -> &[String] {
        &self.agents
    }

    /// Why a step cannot have `name`.
    pub fn check_name(&self, name: &str) -> Result<(), String> {
        check_step_name(name)?;
        if self.names.iter().any(|n| n == name) {
            return Err(messages::edit_name_taken(name));
        }
        Ok(())
    }

    /// The same edit planned again over the files as they are now.
    pub fn replan(&self, env: &Env) -> Result<Box<Dest>, EditError> {
        let dest = match place(env, &self.project_dir, &self.workflow, &self.target, self.action)? {
            Plan::Direct(dest) => dest,
            Plan::Choose { project, global } => {
                if self.tier() == Tier::Project { project } else { global }.map_err(EditError::Unsafe)?
            }
        };
        if dest.site != self.site {
            return Err(EditError::Unsafe(messages::EDIT_PLACE_MOVED.to_owned()));
        }
        Ok(dest)
    }

    fn overlays(&self) -> bool {
        self.part == Part::Patched || self.editor().root().is_ok_and(|r| {
            let def = tree::definition(&r, &self.workflow, self.site.inline);
            def.and_then(|p| r.follow(&p)?.get("overlay").map(|_| ())).is_some()
        })
    }

    fn editor(&self) -> Editor {
        Editor::new(self.content.as_deref().unwrap_or(EMPTY_OVERLAY))
    }

    /// The path to the workflow's definition.
    fn definition(&self, root: &Node) -> Result<Vec<Seg>, String> {
        tree::definition(root, &self.workflow, self.site.inline).ok_or_else(|| messages::EDIT_PLACE_NOT_FOUND.to_owned())
    }

    /// `tail` below the workflow's definition.
    fn below(&self, root: &Node, tail: &[Seg]) -> Result<Vec<Seg>, String> {
        let mut path = self.definition(root)?;
        path.extend_from_slice(tail);
        Ok(path)
    }

    fn body<'a>(&self, root: &'a Node) -> Result<&'a Node, String> {
        root.follow(&self.definition(root)?).ok_or_else(|| messages::EDIT_PLACE_NOT_FOUND.to_owned())
    }

    fn step_name(&self) -> &str {
        match &self.target {
            Target::Step(step) | Target::Child { step, .. } => step,
            Target::OnComplete => "",
        }
    }

    /// The path to what is edited: the row's mapping, its list item, or for
    /// `on_complete` the definition.
    fn path(&self, root: &Node) -> Result<Vec<Seg>, String> {
        let body = self.body(root)?;
        let lost = || messages::EDIT_PLACE_NOT_FOUND.to_owned();
        let mut path = self.definition(root)?;
        let name = self.step_name();
        match (self.part, &self.target) {
            (_, Target::OnComplete) => return Ok(path),
            (Part::Patched, _) => path.extend([key("overlay"), key("patch"), key(name)]),
            (Part::Listed, _) => path.extend([key("steps"), Seg::At(tree::listed(body, name).ok_or_else(lost)?)]),
            (Part::Inserted, _) => {
                let at = tree::inserted(body, name).ok_or_else(lost)?;
                path.extend([key("overlay"), key("insert"), Seg::At(at), key("step")]);
            }
        }
        if let Target::Child { child, .. } = &self.target {
            let step = root.follow(&path).ok_or_else(lost)?;
            path.extend(tree::child(step, child).ok_or_else(lost)?);
        }
        Ok(path)
    }

    /// The steps in the definition's own list.
    fn count(&self, root: &Node) -> Result<usize, String> {
        Ok(self.body(root)?.get("steps").map_or(0, |s| s.items().len()))
    }

    // --- fields ---

    fn row(&self, field: Field) -> Option<&Row> {
        self.rows.iter().find(|r| r.field == field)
    }

    /// The loop fields as they are before a change: the destination's own, or
    /// those a patch without a loop inherits.
    fn loop_now(&self, field: Field, has_loop: bool) -> Option<String> {
        let written = self.row(field).and_then(|r| r.written.clone());
        let base = self.base.as_deref().filter(|_| !has_loop).map(|b| field.of(b));
        written.or(base).filter(|v| !v.is_empty())
    }

    /// Sets the fields in `changes`; `None` removes one. A rename also updates
    /// the references in this definition when `update`.
    pub fn set(&self, env: &Env, changes: &[(Field, Option<String>)], update: bool) -> Result<Change, SaveError> {
        let mut edit = self.editor();
        let unsafe_ = SaveError::Unsafe;
        let root = edit.root().map_err(unsafe_)?;
        let mut path = self.path(&root).map_err(unsafe_)?;
        let value = |field: Field| changes.iter().find(|(f, _)| *f == field).map(|(_, v)| v.as_deref());
        let rename = match value(Name) {
            Some(None) => return Err(refused(messages::EDIT_NAME_EMPTY)),
            Some(Some(name)) if name != self.name() => {
                self.check_name(name).map_err(SaveError::Refused)?;
                Some((self.name().to_owned(), name.to_owned()))
            }
            _ => None,
        };
        if let Some(Some(max)) = value(LoopMax)
            && max.trim().parse::<i64>().is_err()
        {
            return Err(refused(messages::EDIT_LOOP_MAX));
        }
        let patch = self.part == Part::Patched && matches!(self.target, Target::Step(_));
        if patch
            && changes.iter().any(|(_, v)| v.is_some())
            && let Some(base) = &self.base
        {
            let at = [path.clone(), vec![key("based_on")]].concat();
            if !edit.has(&at).map_err(unsafe_)? {
                edit.set(&at, &New::Word(overlay::fingerprint(base))).map_err(unsafe_)?;
            }
        }
        for (field, value) in changes.iter().filter(|(f, _)| *f != Name && !LOOP.contains(f)) {
            assign(&mut edit, &path, *field, value.as_deref()).map_err(unsafe_)?;
        }
        if changes.iter().any(|(f, _)| LOOP.contains(f)) {
            self.set_loop(&mut edit, &path, changes)?;
        }
        if patch {
            self.prune_patch(&mut edit, &path).map_err(unsafe_)?;
        }
        let references = match &rename {
            Some((old, _)) => self.references(env, &edit, std::slice::from_ref(old), None, update),
            None => Vec::new(),
        };
        if let Some((old, new)) = &rename {
            if update {
                self.update_refs(&mut edit, old, new)?;
                let root = edit.root().map_err(unsafe_)?;
                path = self.path(&root).map_err(unsafe_)?;
            }
            assign(&mut edit, &path, Name, Some(new)).map_err(unsafe_)?;
        }
        let select = rename.as_ref().map(|(_, new)| match &self.target {
            Target::Child { step, .. } => Target::Child { step: step.clone(), child: new.clone() },
            Target::Step(_) | Target::OnComplete => Target::Step(new.clone()),
        });
        let kind = Kind::Fields { target: self.target.clone(), changes: changes.to_vec(), base: self.base.clone().filter(|_| patch), rename };
        Ok(self.change(edit.text, kind, references, select))
    }

    fn set_loop(&self, edit: &mut Editor, path: &[Seg], changes: &[(Field, Option<String>)]) -> Result<(), SaveError> {
        let unsafe_ = SaveError::Unsafe;
        let block = [path.to_vec(), vec![key("loop")]].concat();
        let exit = [block.clone(), vec![key("exit_condition")]].concat();
        let has_loop = edit.has(&block).map_err(unsafe_)?;
        let now = |field: Field| match changes.iter().find(|(f, _)| *f == field) {
            Some((_, value)) => value.clone(),
            None => self.loop_now(field, has_loop),
        };
        if now(LoopGoto).is_none() {
            if LOOP.iter().any(|f| now(*f).is_some()) {
                return Err(refused(messages::EDIT_LOOP_GOTO));
            }
            return if has_loop { edit.remove(&block).map_err(unsafe_) } else { Ok(()) };
        }
        if has_loop {
            for (field, value) in changes.iter().filter(|(f, _)| LOOP.contains(f)) {
                assign(edit, path, *field, value.as_deref()).map_err(unsafe_)?;
            }
            let root = edit.root().map_err(unsafe_)?;
            if root.follow(&exit).is_some_and(|n| matches!(&n.value, Value::Map(e) if e.is_empty())) {
                edit.remove(&exit).map_err(unsafe_)?;
            }
            return Ok(());
        }
        // The block replaces an inherited one whole, so it starts as its copy.
        let mut spec = self.base.as_ref().and_then(|b| b.loop_spec.clone()).unwrap_or_else(empty_loop);
        LOOP.iter().for_each(|f| put_loop(&mut spec, *f, now(*f).as_deref().unwrap_or_default()));
        edit.set(&block, &loop_block(&spec)).map_err(unsafe_)
    }

    /// Removes a patch that no longer changes anything, and what it leaves empty.
    fn prune_patch(&self, edit: &mut Editor, path: &[Seg]) -> Result<(), String> {
        let root = edit.root()?;
        let Some(Value::Map(entries)) = root.follow(path).map(|n| &n.value) else { return Ok(()) };
        if entries.iter().all(|(k, _)| k.text() == "based_on") {
            self.drop_entry(edit, path)?;
        }
        Ok(())
    }

    /// Removes the entry at `path` below `overlay:`, with the block that holds
    /// it when it is the only one.
    fn drop_entry(&self, edit: &mut Editor, path: &[Seg]) -> Result<(), String> {
        let root = edit.root()?;
        let above = path.split_last().map_or(path, |(_, above)| above);
        let alone = match root.follow(above).map(|n| &n.value) {
            Some(Value::Map(entries)) => entries.len() == 1,
            Some(Value::Seq(items)) => items.len() == 1,
            _ => false,
        };
        edit.remove(if alone { above } else { path })
    }

    // --- references ---

    fn update_refs(&self, edit: &mut Editor, old: &str, new: &str) -> Result<(), SaveError> {
        let unsafe_ = SaveError::Unsafe;
        let root = edit.root().map_err(unsafe_)?;
        let def = self.definition(&root).map_err(unsafe_)?;
        let body = root.follow(&def).ok_or_else(|| unsafe_(messages::EDIT_PLACE_NOT_FOUND.to_owned()))?;
        let found = refs::scan(body, &[old.to_owned()]);
        if found.iter().any(|f| f.form == Form::Placeholder) {
            if step_refs(&format!("{{{{steps.{new}}}}}")) != [new] {
                return Err(SaveError::Refused(messages::edit_name_not_referable(new)));
            }
            edit.rename_refs(&def, old, new).map_err(unsafe_)?;
        }
        // Keys last: a renamed one moves the paths below it.
        for f in found.iter().filter(|f| f.form == Form::Name) {
            edit.set(&[def.clone(), f.path.clone()].concat(), &New::Word(new.to_owned())).map_err(unsafe_)?;
        }
        for f in found.iter().filter(|f| f.form == Form::Patch) {
            edit.rename_key(&[def.clone(), f.path.clone()].concat(), new).map_err(unsafe_)?;
        }
        Ok(())
    }

    /// The references to `names` that stay: elsewhere, and in this definition as
    /// `edit` has it, unless they are `updated`. Those inside the step `gone` go
    /// with it.
    fn references(&self, env: &Env, edit: &Editor, names: &[String], gone: Option<&str>, updated: bool) -> Vec<Reference> {
        let mut out = Vec::new();
        let root = edit.root();
        if !updated
            && let Ok(root) = &root
            && let Ok(body) = self.body(root)
        {
            let own = gone.and_then(|_| {
                let def = self.definition(root).ok()?.len();
                let mut path = self.path(root).ok()?.split_off(def);
                if self.part == Part::Inserted {
                    path.pop();
                }
                Some(path)
            });
            let found = refs::scan(body, names).into_iter().filter(|f| f.form != Form::Bare);
            let left = found.filter(|f| own.as_ref().is_none_or(|own| !f.path.starts_with(own)));
            out.extend(left.map(|f| Reference { place: f.place, file: None }));
        }
        if let Ok(cfg) = load::load(env, &self.project_dir)
            && let Some(wf) = cfg.workflows.iter().find(|w| w.name == self.workflow)
        {
            out.extend(refs::elsewhere(env, &self.project_dir, &cfg, wf, &self.site, names, gone));
        }
        out
    }

    // --- steps ---

    /// Adds the step `name` beside the selected one.
    pub fn add(&self, name: &str, agent: Option<&str>, prompt: &str) -> Result<Change, SaveError> {
        self.check_name(name).map_err(SaveError::Refused)?;
        let Action::Add { after } = self.action else { return Err(refused(messages::EDIT_PLACE_NOT_FOUND)) };
        let prompt = written(prompt)?;
        let step = step_block(name, agent, &prompt);
        let text = self.with_step(&step, after).map_err(SaveError::Unsafe)?;
        let mut new = Step::pseudo(name);
        new.agent = agent.unwrap_or_default().to_owned();
        new.prompt = prompt;
        let kind = Kind::Add { step: Box::new(new), beside: self.step_name().to_owned(), after };
        Ok(self.change(text, kind, Vec::new(), Some(Target::Step(name.to_owned()))))
    }

    fn with_step(&self, step: &New, after: bool) -> Result<String, String> {
        let mut edit = self.editor();
        let root = edit.root()?;
        let body = self.body(&root)?;
        if self.part == Part::Listed {
            let at = tree::listed(body, self.step_name()).ok_or(messages::EDIT_PLACE_NOT_FOUND)?;
            edit.insert(&self.below(&root, &[key("steps")])?, if after { at + 1 } else { at }, step, after)?;
            return Ok(edit.text);
        }
        let (anchor, at) = beside(&inserts(body), self.step_name(), after);
        let entry = New::Map(vec![
            (anchor.key().to_owned(), New::Word(anchor.step.clone())),
            ("step".to_owned(), step.clone()),
        ]);
        edit.insert(&self.below(&root, &[key("overlay"), key("insert")])?, at, &entry, after)?;
        Ok(edit.text)
    }

    /// Removes the selected step.
    pub fn remove(&self, env: &Env) -> Result<Change, SaveError> {
        let text = self.without_step().map_err(SaveError::Unsafe)?;
        let name = self.step_name();
        let cfg = load::load(env, &self.project_dir).map_err(|e| SaveError::Invalid(e.to_string()))?;
        let wf = cfg.workflows.iter().find(|w| w.name == self.workflow);
        let names = wf.and_then(|w| w.steps.iter().find(|s| s.name == name)).map(Step::slot_names);
        let references = self.references(env, &self.editor(), &names.unwrap_or_else(|| vec![name.to_owned()]), Some(name), false);
        Ok(self.change(text, Kind::Remove(name.to_owned()), references, None))
    }

    fn without_step(&self) -> Result<String, String> {
        let mut edit = self.editor();
        let root = edit.root()?;
        let path = self.path(&root)?;
        match self.part {
            Part::Listed => edit.remove(&path)?,
            // The path leads to the entry's `step:`.
            Part::Inserted => self.drop_entry(&mut edit, path.split_last().map_or(&path, |(_, entry)| entry))?,
            Part::Patched => {
                let list = self.below(&root, &[key("overlay"), key("remove")])?;
                let at = root.follow(&list).map_or(0, |n| n.items().len());
                edit.insert(&list, at, &New::Word(self.step_name().to_owned()), true)?;
                if edit.root()?.follow(&path).is_some() {
                    self.drop_entry(&mut edit, &path)?;
                }
            }
        }
        Ok(edit.text)
    }

    /// Moves the selected step one position.
    pub fn shift(&self, env: &Env) -> Result<Change, SaveError> {
        let Action::Move { down } = self.action else { return Err(refused(messages::EDIT_PLACE_NOT_FOUND)) };
        let end = || SaveError::AtEnd(if down { Refusal::Last } else { Refusal::First });
        let next = |i: usize, count: usize| if down { Some(i + 1).filter(|j| *j < count) } else { i.checked_sub(1) };
        let mut edit = self.editor();
        let unsafe_ = SaveError::Unsafe;
        let root = edit.root().map_err(unsafe_)?;
        let body = self.body(&root).map_err(unsafe_)?;
        let name = self.step_name();
        let lost = || SaveError::Unsafe(messages::EDIT_PLACE_NOT_FOUND.to_owned());
        if self.part == Part::Listed {
            let from = tree::listed(body, name).ok_or_else(lost)?;
            let to = next(from, self.count(&root).map_err(unsafe_)?).ok_or_else(end)?;
            edit.shift(&self.below(&root, &[key("steps")]).map_err(unsafe_)?, from, to).map_err(unsafe_)?;
        } else {
            let cfg = load::load(env, &self.project_dir).map_err(|e| SaveError::Invalid(e.to_string()))?;
            let wf = cfg.workflows.iter().find(|w| w.name == self.workflow).ok_or_else(lost)?;
            let at = wf.steps.iter().position(|s| s.name == name).ok_or_else(lost)?;
            let passed = next(at, wf.steps.len()).and_then(|i| wf.steps.get(i)).ok_or_else(end)?;
            let mut entries = inserts(body);
            let from = entries.iter().position(|(_, n)| n == name).ok_or_else(lost)?;
            let (old, _) = entries.remove(from);
            let (anchor, to) = beside(&entries, &passed.name, down);
            let list = self.below(&root, &[key("overlay"), key("insert")]).map_err(unsafe_)?;
            let anchored = |a: &Anchor| [list.clone(), vec![Seg::At(from), key(a.key())]].concat();
            if old.after != anchor.after {
                edit.rename_key(&anchored(&old), anchor.key()).map_err(unsafe_)?;
            }
            if old.step != anchor.step {
                edit.set(&anchored(&anchor), &New::Word(anchor.step.clone())).map_err(unsafe_)?;
            }
            edit.shift(&list, from, to).map_err(unsafe_)?;
        }
        let kind = Kind::Move { name: name.to_owned(), down };
        Ok(self.change(edit.text, kind, Vec::new(), Some(Target::Step(name.to_owned()))))
    }

    fn change(&self, after: String, kind: Kind, references: Vec<Reference>, select: Option<Target>) -> Change {
        let file = FileChange {
            file: self.site.file.clone(),
            tier: self.site.tier,
            workflow_file: !self.site.inline,
            before: self.content.clone(),
            after,
        };
        Change {
            workflow: self.workflow.clone(),
            project_dir: self.project_dir.clone(),
            files: vec![file],
            kind,
            references,
            select,
        }
    }
}

/// A new prompt without the newline an editor ends it with.
pub(super) fn written(prompt: &str) -> Result<String, SaveError> {
    let text = prompt.strip_suffix('\n').map_or(prompt, |t| t.strip_suffix('\r').unwrap_or(t));
    if text.trim().is_empty() { Err(SaveError::Empty) } else { Ok(text.to_owned()) }
}

/// Why no step can have `name`.
pub fn check_step_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err(messages::EDIT_NAME_EMPTY.to_owned());
    }
    if name.contains('/') {
        return Err(messages::step_name_slash(name));
    }
    Ok(())
}

/// A new agent step's mapping.
pub(super) fn step_block(name: &str, agent: Option<&str>, prompt: &str) -> New {
    let mut entries = vec![("name".to_owned(), New::Word(name.to_owned()))];
    entries.extend(agent.map(|a| ("agent".to_owned(), New::Word(a.to_owned()))));
    entries.push(("prompt".to_owned(), New::Text(prompt.to_owned())));
    New::Map(entries)
}

/// Sets or removes one field below `path`.
fn assign(edit: &mut Editor, path: &[Seg], field: Field, value: Option<&str>) -> Result<(), String> {
    let at = [path.to_vec(), field.path()].concat();
    match value {
        Some(text) => edit.set(&at, &field.value(text.trim_end_matches(['\n', '\r']))),
        None if edit.root()?.follow(&at).is_some() => edit.remove(&at),
        None => Ok(()),
    }
}

fn empty_loop() -> LoopSpec {
    LoopSpec { goto: String::new(), max_iterations: 0, on_max_iterations: String::new(), exit_condition: None }
}

fn put_loop(spec: &mut LoopSpec, field: Field, value: &str) {
    let part: fn(&mut ExitCondition) -> &mut String = match field {
        LoopGoto => {
            value.clone_into(&mut spec.goto);
            return;
        }
        LoopMax => {
            spec.max_iterations = value.trim().parse().unwrap_or(0);
            return;
        }
        ExitEmpty => |e| &mut e.step_output_empty,
        ExitContains => |e| &mut e.step_output_contains,
        ExitMarker => |e| &mut e.marker,
        ExitCommand => |e| &mut e.command,
        _ => return,
    };
    if value.is_empty() && spec.exit_condition.is_none() {
        return;
    }
    let exit = spec.exit_condition.get_or_insert_default();
    value.clone_into(part(exit));
    if *exit == ExitCondition::default() {
        spec.exit_condition = None;
    }
}

fn loop_block(spec: &LoopSpec) -> New {
    let word = |name: &str, value: &str| (!value.is_empty()).then(|| (name.to_owned(), New::Word(value.to_owned())));
    let mut entries: Vec<(String, New)> = word("goto", &spec.goto).into_iter().collect();
    if spec.max_iterations != 0 {
        entries.push(("max_iterations".to_owned(), New::Typed(spec.max_iterations.to_string())));
    }
    entries.extend(word("on_max_iterations", &spec.on_max_iterations));
    if let Some(e) = &spec.exit_condition {
        let exit = [
            ("step_output_empty", &e.step_output_empty),
            ("step_output_contains", &e.step_output_contains),
            ("marker", &e.marker),
            ("command", &e.command),
            ("stdin_from", &e.stdin_from),
            ("timeout", &e.timeout),
        ];
        let text = |(name, value): (&str, &String)| {
            // A command may hold several lines.
            let new = if value.contains('\n') { New::Text(value.clone()) } else { New::Word(value.clone()) };
            (!value.is_empty()).then(|| (name.to_owned(), new))
        };
        entries.push(("exit_condition".to_owned(), New::Map(exit.into_iter().filter_map(text).collect())));
    }
    New::Map(entries)
}

/// What a change does to its workflow, checked against the configuration it
/// loads as.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Fields {
        target: Target,
        changes: Vec<(Field, Option<String>)>,
        base: Option<Box<Step>>,
        rename: Option<(String, String)>,
    },
    Add { step: Box<Step>, beside: String, after: bool },
    Remove(String),
    Move { name: String, down: bool },
}

/// `wf` without what records where it is written.
pub(super) fn plain(wf: &Workflow) -> Workflow {
    Workflow {
        provenance: Provenance::default(),
        source: String::new(),
        from_global: false,
        hidden: false,
        dropped_base_steps: Vec::new(),
        ..wf.clone()
    }
}

impl Kind {
    /// `wf` with the change made.
    fn applied(&self, wf: &Workflow, base_on_complete: &str) -> Option<Workflow> {
        let mut wf = plain(wf);
        let at = |wf: &Workflow, name: &str| wf.steps.iter().position(|s| s.name == name);
        match self {
            Kind::Fields { target, changes, base, .. } => {
                let step = match target {
                    Target::OnComplete => {
                        for (_, value) in changes {
                            wf.on_complete = value.clone().unwrap_or_else(|| base_on_complete.to_owned());
                        }
                        return Some(wf);
                    }
                    Target::Step(name) => wf.steps.iter_mut().find(|s| s.name == *name)?,
                    Target::Child { step, child } => {
                        let step = wf.steps.iter_mut().find(|s| s.name == *step)?;
                        step.parallel.as_mut()?.branches.iter_mut().find(|b| b.name == *child)?
                    }
                };
                changes.iter().for_each(|(field, value)| put_field(step, *field, value.as_deref(), base.as_deref()));
                let looped = changes.iter().any(|(f, _)| LOOP.contains(f));
                if looped && step.loop_spec.as_ref().is_some_and(|l| l.goto.is_empty()) {
                    step.loop_spec = base.as_ref().and_then(|b| b.loop_spec.clone());
                }
            }
            Kind::Add { step, beside, after } => {
                let i = at(&wf, beside)?;
                wf.steps.insert(if *after { i + 1 } else { i }, Step::clone(step));
            }
            Kind::Remove(name) => {
                wf.steps.remove(at(&wf, name)?);
            }
            Kind::Move { name, down } => {
                let i = at(&wf, name)?;
                let j = if *down { i + 1 } else { i.checked_sub(1)? };
                if j >= wf.steps.len() {
                    return None;
                }
                wf.steps.swap(i, j);
            }
        }
        Some(wf)
    }
}

/// Sets `field` as the loader would read it; an unset one is the base's.
fn put_field(step: &mut Step, field: Field, value: Option<&str>, base: Option<&Step>) {
    let text = value.map_or_else(|| base.map(|b| field.of(b)).unwrap_or_default(), str::to_owned);
    match field {
        // Compared under one name for both.
        Name | OnComplete => {}
        Description => step.description = text,
        Agent => step.agent = text,
        Timeout => step.timeout = text,
        Human => step.human = text == "yes",
        Strategy => step.summarization_strategy = text,
        _ => put_loop(step.loop_spec.get_or_insert_with(empty_loop), field, value.unwrap_or_default()),
    }
}

/// A structural edit ready to be checked and written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    workflow: String,
    project_dir: PathBuf,
    files: Vec<FileChange>,
    kind: Kind,
    references: Vec<Reference>,
    select: Option<Target>,
}

impl Change {
    /// The files it writes.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|c| c.file.as_path())
    }

    pub fn tier(&self) -> Tier {
        if self.files.iter().any(|c| c.tier == Tier::Global) { Tier::Global } else { Tier::Project }
    }

    /// What still names a step this change renames or removes.
    pub fn references(&self) -> &[Reference] {
        &self.references
    }

    /// The row to select afterwards.
    pub fn select(&self) -> Option<&Target> {
        self.select.as_ref()
    }

    /// Whether [`Change::save`] would write it, without writing.
    pub fn check(&self, env: &Env) -> Result<(), SaveError> {
        store::check_fresh(&self.files)?;
        let (old, new) = trial(env, &self.project_dir, &self.files)?;
        let global_edit = self.tier() == Tier::Global;
        self.keeps_the_rest(&old, &new)?;
        let failed = |e: load::LoadError| SaveError::Invalid(e.to_string());
        let global = load::load_global(env).map_err(failed)?;
        if !global_edit {
            return self.is_effective(&old, &new, &global);
        }
        let after = inputs::with_files(store::texts(&self.files), || load::load_global(env)).map_err(failed)?;
        self.keeps_the_rest(&global, &after)?;
        self.is_effective(&global, &after, &Config::default())
    }

    /// Checks and writes it.
    pub fn save(self, env: &Env) -> Result<Undo, SaveError> {
        self.check(env)?;
        store::commit(self.files)
    }

    /// Whether every other workflow stays, and this one keeps a step.
    fn keeps_the_rest(&self, old: &Config, new: &Config) -> Result<(), SaveError> {
        let wide = || SaveError::Unsafe(messages::EDIT_TOO_WIDE.to_owned());
        // Without the fanout that brought it in, an unlisted global child goes.
        let left: BTreeSet<&str> = new.workflows.iter().map(|w| w.name.as_str()).collect();
        let gone = |name: &str| !left.contains(name) && old.workflows.iter().any(|w| w.name == name && w.hidden && w.from_global);
        let kept = |cfg: &Config| -> Vec<(String, bool)> {
            listing(cfg).into_iter().filter(|(n, _)| !gone(n)).map(|(n, h)| (n.to_owned(), h)).collect()
        };
        if kept(old) != kept(new) {
            return Err(wide());
        }
        for new in &new.workflows {
            let Some(old) = old.workflows.iter().find(|w| w.name == new.name) else { return Err(wide()) };
            if new.name != self.workflow {
                if old != new {
                    return Err(wide());
                }
            } else if new.steps.is_empty() {
                return Err(refused(messages::EDIT_ONLY_STEP));
            }
        }
        Ok(())
    }

    /// Whether the workflow differs exactly as intended. `global` is what the
    /// workflow's own definition may leave unset to.
    fn is_effective(&self, old: &Config, new: &Config, global: &Config) -> Result<(), SaveError> {
        let find = |cfg: &Config| cfg.workflows.iter().find(|w| w.name == self.workflow).cloned();
        let base = find(global).map(|w| w.on_complete).unwrap_or_default();
        let overlays = find(old).is_some_and(|w| w.provenance.base.is_some() || w.from_global);
        let want = find(old).and_then(|w| self.kind.applied(&w, if overlays { &base } else { "" }));
        let (Some(mut want), Some(now)) = (want, find(new)) else {
            return Err(SaveError::Unsafe(messages::EDIT_TOO_WIDE.to_owned()));
        };
        let mut now = plain(&now);
        if let Kind::Fields { rename: Some((old, new)), .. } = &self.kind {
            let names = now.all_step_names();
            if names.contains(old) || !names.contains(new) {
                return Err(SaveError::Unsafe(messages::EDIT_TOO_WIDE.to_owned()));
            }
            refs::rename(&mut want, old, new);
            refs::rename(&mut now, old, new);
        }
        if want == now { Ok(()) } else { Err(SaveError::Unsafe(messages::EDIT_TOO_WIDE.to_owned())) }
    }
}
