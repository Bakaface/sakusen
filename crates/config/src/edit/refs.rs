//! Where a workflow refers to its steps by name.

use super::splice::refers;
use super::tree::{self, Node, Seg, Value, key};
use crate::file::ProjectFile;
use crate::origin::{Site, Tier};
use crate::prompts;
use crate::workflow::{Step, Workflow};
use crate::{Config, StepOrigin, load, messages};
use domain::instance::{self, Env};
use domain::text::quote;
use std::path::{Path, PathBuf};

/// A place that names a step and is not updated with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub place: String,
    /// The other file it is in; `None` in the edited definition.
    pub file: Option<PathBuf>,
}

/// How a reference is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    /// A `{{steps.<name>}}` placeholder in a string.
    Placeholder,
    /// The whole value.
    Name,
    /// The key of an overlay patch.
    Patch,
    /// A bare step reference.
    Bare,
}

#[derive(Debug, Clone)]
pub(super) struct Found {
    pub(super) path: Vec<Seg>,
    pub(super) form: Form,
    pub(super) place: String,
}

/// The keys, from the end of a path, whose value is a step's name.
const NAMED: [&[&str]; 7] = [
    &["loop", "goto"],
    &["exit_condition", "step_output_empty"],
    &["exit_condition", "step_output_contains"],
    &["exit_condition", "stdin_from"],
    &["fanout", "from"],
    &["notify_if", "step_output_nonempty"],
    &["notify_if", "step_output_contains"],
];

/// The references to `names` in the definition `body`.
pub(super) fn scan(body: &Node, names: &[String]) -> Vec<Found> {
    let mut out = Vec::new();
    walk(body, &mut Vec::new(), &Label::default(), names, &mut out);
    out
}

/// The nearest named thing around a node, and the keys below it.
#[derive(Default, Clone)]
struct Label {
    owner: String,
    keys: Vec<String>,
}

impl Label {
    fn text(&self) -> String {
        [self.owner.clone(), self.keys.join(".")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
    }

    fn owned(kind: &str, name: &str) -> Label {
        Label { owner: format!("{kind} {}", quote(name)), keys: Vec::new() }
    }
}

fn walk(node: &Node, path: &mut Vec<Seg>, label: &Label, names: &[String], out: &mut Vec<Found>) {
    let is = |node: &Node| names.iter().any(|n| n == node.text());
    let mut push = |path: &[Seg], form, label: &Label| out.push(Found { path: path.to_vec(), form, place: label.text() });
    let ends = |keys: &[&str]| {
        path.len() >= keys.len() && path.iter().rev().zip(keys.iter().rev()).all(|(seg, want)| *seg == key(want))
    };
    match &node.value {
        Value::Str(_) | Value::Typed(_) => {
            let anchor = path.first() == Some(&key("overlay")) && path.len() == 4 && (ends(&["after"]) || ends(&["before"]));
            let removed = path.len() == 3 && path.starts_with(&[key("overlay"), key("remove")]);
            if is(node) && (anchor || removed || NAMED.iter().any(|keys| ends(keys))) {
                push(path, Form::Name, label);
            } else if is(node) && path.len() == 2 && path.first() == Some(&key("steps")) {
                push(path, Form::Bare, label);
            } else if refers(node.text(), names) {
                push(path, Form::Placeholder, label);
            }
        }
        Value::Seq(items) => {
            for (i, item) in items.iter().enumerate() {
                let inner = match (item.get("name"), item.follow(&[key("step"), key("name")])) {
                    (Some(name), _) => Label::owned("step", name.text()),
                    (None, Some(name)) => Label::owned("insert", name.text()),
                    (None, None) => label.clone(),
                };
                path.push(Seg::At(i));
                walk(item, path, &inner, names, out);
                path.pop();
            }
        }
        Value::Map(entries) => {
            let patches = *path == [key("overlay"), key("patch")];
            for (k, v) in entries {
                let inner = if patches {
                    Label::owned("patch", k.text())
                } else {
                    let mut inner = label.clone();
                    inner.keys.push(k.text().to_owned());
                    inner
                };
                path.push(key(k.text()));
                if patches && is(k) {
                    out.push(Found { path: path.clone(), form: Form::Patch, place: inner.text() });
                }
                walk(v, path, &inner, names, out);
                path.pop();
            }
        }
        Value::Null => {}
    }
}

/// The references to `names` in `wf` outside the definition at `site`; the
/// step `gone` no longer counts.
pub(super) fn elsewhere(
    env: &Env,
    project_dir: &Path,
    cfg: &Config,
    wf: &Workflow,
    site: &Site,
    names: &[String],
    gone: Option<&str>,
) -> Vec<Reference> {
    let mut out: Vec<Reference> = Vec::new();
    let own = wf.provenance.site.as_ref();
    let other = if own == Some(site) { base_site(wf) } else { own };
    if let Some(other) = other.filter(|o| *o != site)
        && let Some(body) = definition(other, &wf.name)
    {
        let from_base = own != Some(other);
        let overlay = own.filter(|_| from_base).and_then(|own| definition(own, &wf.name));
        for found in scan(&body, names) {
            if from_base && (found.form == Form::Bare || !inherited(wf, &body, overlay.as_ref(), &found, gone)) {
                continue;
            }
            out.push(Reference { place: found.place, file: Some(other.file.clone()) });
        }
    }
    let mut kept = wf.clone();
    kept.steps.retain(|s| Some(s.name.as_str()) != gone);
    out.extend(includes(cfg, kept, names));
    out.extend(routines(env, project_dir, cfg, wf, names));
    out.dedup();
    out
}

/// The global definition a project's workflow takes steps from.
fn base_site(wf: &Workflow) -> Option<&Site> {
    let inherited = wf.provenance.steps.values().map(StepOrigin::definition).find(|s| s.tier == Tier::Global);
    wf.provenance.base.as_ref().or(inherited)
}

/// Whether the reference `found` in the global definition `body` still holds in
/// `wf`, whose own definition may patch it away.
fn inherited(wf: &Workflow, body: &Node, own: Option<&Node>, found: &Found, gone: Option<&str>) -> bool {
    let set = |path: &[Seg]| own.and_then(|o| o.follow(path)).is_some_and(|n| !n.is_null());
    match found.path.as_slice() {
        [Seg::Key(steps), Seg::At(i), field, ..] if steps == "steps" => {
            let Some(name) = body.follow(&[key("steps"), Seg::At(*i), key("name")]).map(Node::text) else { return false };
            let kept = wf.provenance.steps.get(name).is_some_and(|o| o.definition().tier == Tier::Global);
            kept && gone != Some(name) && !set(&[key("overlay"), key("patch"), key(name), field.clone()])
        }
        [field, ..] => wf.provenance.base.is_some() && !set(std::slice::from_ref(field)),
        [] => false,
    }
}

fn definition(site: &Site, workflow: &str) -> Option<Node> {
    let root = tree::parse(&super::read(site).ok()?).ok()??;
    root.follow(&tree::definition(&root, workflow, site.inline)?).cloned()
}

/// The prompt files `wf` includes that refer to `names`.
fn includes(cfg: &Config, wf: Workflow, names: &[String]) -> Vec<Reference> {
    let only = Config { workflows: vec![wf], prompt_dirs: cfg.prompt_dirs.clone(), ..Config::default() };
    let Ok(passages) = prompts::passages(&only) else { return Vec::new() };
    passages
        .into_iter()
        .filter(|(_, p)| refers(&p.body, names))
        .map(|(name, p)| Reference { place: messages::edit_include_place(&name), file: Some(p.path) })
        .collect()
}

/// The routines running `wf` whose `notify_if` names one of `names`.
fn routines(env: &Env, project_dir: &Path, cfg: &Config, wf: &Workflow, names: &[String]) -> Vec<Reference> {
    let project = project_dir.join(instance::PROJECT_CONFIG_FILE);
    let sets = |file: &Path| {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        matches!(crate::yaml::decode_first::<ProjectFile>(&text), Ok(Some(f)) if f.routines.is_some())
    };
    let file = if sets(&project) { Some(project) } else { load::global_sakusen_yml(env) };
    cfg.routines
        .iter()
        .filter(|r| r.workflow == wf.name)
        .filter(|r| {
            let cond = r.notifications.as_ref().and_then(|n| n.notify_if.as_ref());
            cond.is_some_and(|c| names.contains(&c.step_output_nonempty) || names.contains(&c.step_output_contains))
        })
        .map(|r| Reference { place: messages::edit_routine_place(&r.name), file: file.clone() })
        .collect()
}

/// `wf` with every use of step `old` naming `new`.
pub(super) fn rename(wf: &mut Workflow, old: &str, new: &str) {
    let whole = |s: &mut String| {
        if s == old {
            new.clone_into(s);
        }
    };
    let text = |s: &mut String| *s = super::splice::renamed(s, old, new);
    let step = |s: &mut Step| {
        whole(&mut s.name);
        [&mut s.prompt, &mut s.summarization_prompt, &mut s.description].into_iter().for_each(text);
        [&mut s.agent, &mut s.timeout, &mut s.idle_timeout].into_iter().for_each(text);
        if let Some(l) = &mut s.loop_spec {
            whole(&mut l.goto);
            if let Some(e) = &mut l.exit_condition {
                [&mut e.step_output_empty, &mut e.step_output_contains, &mut e.stdin_from].into_iter().for_each(whole);
                [&mut e.marker, &mut e.command].into_iter().for_each(text);
            }
        }
        if let Some(f) = &mut s.fanout {
            whole(&mut f.from);
            text(&mut f.input);
            f.nodes.iter_mut().for_each(|n| text(&mut n.input));
        }
    };
    for s in &mut wf.steps {
        step(s);
        s.parallel.iter_mut().flat_map(|p| &mut p.branches).for_each(step);
    }
    let w = [&mut wf.summarizer_prompt, &mut wf.description, &mut wf.worktree_setup_command, &mut wf.tmux_setup_command];
    w.into_iter().for_each(text);
    wf.worktree_setup_commands.iter_mut().for_each(text);
    text(&mut wf.pins.input);
    if let Some(c) = wf.notifications.as_mut().and_then(|n| n.notify_if.as_mut()) {
        whole(&mut c.step_output_nonempty);
        whole(&mut c.step_output_contains);
        text(&mut c.marker);
    }
}
