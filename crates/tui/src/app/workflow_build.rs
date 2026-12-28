//! Changing a workflow's steps and fields, and creating workflows: the dialogs
//! in the order they open. What needs the files is asked for as a [`Job`].

use super::workflows::{Pending, USE_YAML, Unsaved};
use super::{App, Effect};
use crate::selector::{self, Kind, Selector};
use crate::style;
use crate::workflow_form::{FormAction, NameDialog, WorkflowForm, unset_text};
use crate::workflow_view::clean;
use config::edit::{self, Action, Body, Change, Creation, Dest, Field, NewWorkflow, Plan, Planned, Reference, Target};
use config::Tier;
use domain::text::quote;
use ratatui::style::Style;
use ratatui::text::Line;
use std::path::Path;

/// A step of a flow that reads or writes the workflow files.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Job {
    /// Find where the change of a node can be saved.
    Place { workflow: String, target: Target, action: Action },
    /// Save the form's changed fields.
    SetFields(Vec<(Field, Option<String>)>),
    /// Check that a step can be added before its prompt is written.
    TryStep { dest: Box<Dest>, name: String, agent: Option<String> },
    /// Find what removing the step breaks.
    TryRemove(Box<Dest>),
    Move(Box<Dest>),
    /// Save a confirmed change; the text says what it did.
    Save { change: Box<Change>, done: String },
    /// Find what can be created, from the shown workflow.
    StartCreation(String),
    /// Check the name typed for a new workflow.
    NameWorkflow { flow: NewFlow, name: String },
    /// Check a new workflow and find what else it changes.
    TryWorkflow { creation: Box<Creation>, new: NewWorkflow },
    /// Write a confirmed workflow that needs no prompt.
    CreateWorkflow(Box<Planned>),
}

/// A new workflow before it has a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewFlow {
    pub(crate) creation: Box<Creation>,
    pub(crate) tier: Tier,
    pub(crate) copy: bool,
}

/// What the text written in the editor becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NewText {
    /// The prompt of a step to add.
    Step { dest: Box<Dest>, name: String, agent: Option<String> },
    /// The prompt of a new workflow's step, and the notices confirmed.
    Workflow { creation: Box<Creation>, new: NewWorkflow, notices: Vec<String> },
}

/// Where the agent that is picked goes.
#[derive(Debug)]
pub(super) enum Adding {
    Beside { dest: Box<Dest>, name: String },
    First { creation: Box<Creation>, tier: Tier, name: String, step: String },
}

/// What the open name dialog names.
pub(super) enum Naming {
    Step(Box<Dest>),
    Workflow(NewFlow),
    /// The only step of the blank workflow `name`.
    FirstStep { creation: Box<Creation>, tier: Tier, name: String },
}

type Paragraph = (String, fn() -> Style);

fn row(label: &str, description: String, disabled: bool) -> selector::Row {
    let style = if disabled { style::muted } else { style::fg };
    selector::Row { label: label.to_owned(), description, style, disabled }
}

/// A row with the reason it cannot be chosen.
fn choice(label: &str, why: Option<&str>) -> selector::Row {
    row(label, why.map(clean).unwrap_or_default(), why.is_some())
}

/// A row that is disabled when `result` failed.
fn when<T>(label: &str, result: &Result<T, String>) -> selector::Row {
    choice(label, result.as_ref().err().map(String::as_str))
}

/// The agent rows, the default first.
fn agent_rows(agents: &[String]) -> Vec<selector::Row> {
    let unset = row("unset", "the workflow's or the default agent".to_owned(), false);
    std::iter::once(unset).chain(agents.iter().map(|a| row(&clean(a), String::new(), false))).collect()
}

fn job(job: Job) -> Effect {
    Effect::Build(Box::new(job))
}

impl App {
    fn ask(&mut self, title: &str, about: Vec<Paragraph>, rows: Vec<selector::Row>, pending: Pending) -> Effect {
        self.selector = Some(Selector::new(Kind::Build, title, rows, &[], 0, "").with_about(about));
        self.pending = Some(pending);
        Effect::None
    }

    /// Where a change of the selected node can go was found.
    pub(crate) fn placed(&mut self, plan: Plan<Dest>) -> Effect {
        match plan {
            Plan::Direct(dest) => self.begin(dest),
            Plan::Choose { project, global } => {
                let file = |d: &Dest| d.file().to_path_buf();
                if self.save_to(project.as_deref().map(file), global.as_deref().map(file)) {
                    self.pending = Some(Pending::Place([project.ok(), global.ok()]));
                }
                Effect::None
            }
        }
    }

    /// The first step of a change whose destination is known.
    fn begin(&mut self, dest: Box<Dest>) -> Effect {
        match dest.action() {
            Action::Fields => {
                let path = self.shown_path(dest.file());
                self.workflow_form = Some(WorkflowForm::new(dest, &path));
                Effect::None
            }
            Action::Add { after } => {
                let side = if after { "after" } else { "before" };
                let about = format!("{side} {}, in {}", clean(&quote(dest.name())), self.shown_place(dest.file(), dest.tier()));
                self.name_dialog = Some((NameDialog::new("New Step", about), Naming::Step(dest)));
                Effect::None
            }
            Action::Remove => job(Job::TryRemove(dest)),
            Action::Move { .. } => job(Job::Move(dest)),
        }
    }

    fn shown_place(&self, file: &Path, tier: Tier) -> String {
        format!("{} ({})", self.shown_path(file), tier.name())
    }

    // --- the form ---

    pub(super) fn form_dialog_key(&mut self, key: &str) -> Effect {
        let Some(form) = &mut self.workflow_form else { return Effect::None };
        match form.key(key) {
            FormAction::None => {}
            FormAction::Cancel => self.workflow_form = None,
            FormAction::Pick => return self.pick_value(),
            FormAction::Save(changes) if changes.is_empty() => {
                self.workflow_form = None;
                self.set_status("nothing changed", 3);
            }
            FormAction::Save(changes) => return job(Job::SetFields(changes)),
        }
        Effect::None
    }

    /// The values of the form's field, the unset one first.
    fn pick_value(&mut self) -> Effect {
        let Some(form) = &self.workflow_form else { return Effect::None };
        let Some(field) = form.current() else { return Effect::None };
        let mut rows = vec![row("unset", unset_text(field), false)];
        rows.extend(field.choices.iter().map(|c| row(&clean(c), String::new(), false)));
        let values: Vec<String> = std::iter::once(String::new()).chain(field.choices.iter().cloned()).collect();
        let at = values.iter().position(|v| *v == form.current_value()).unwrap_or(0);
        let title = crate::chrome::capitalize(field.field.label());
        self.ask(&title, Vec::new(), rows, Pending::Value(values));
        if let Some(s) = &mut self.selector {
            s.cursor = at;
        }
        Effect::None
    }

    /// A rename that other places refer to: `update` also changes those in the
    /// same definition, `alone` none.
    pub(crate) fn rename_found(
        &mut self,
        old: &str,
        references: &[Reference],
        update: Result<Box<Change>, String>,
        alone: Result<Box<Change>, String>,
        global: bool,
    ) -> Effect {
        let mut about: Vec<Paragraph> = Vec::new();
        let (here, elsewhere): (Vec<&Reference>, Vec<&Reference>) = references.iter().partition(|r| r.file.is_none());
        if !here.is_empty() {
            about.push((format!("In the same definition, {} is used by:", quote(old)), style::fg));
            about.extend(here.into_iter().map(|r| self.reference_line(r)));
        }
        if !elsewhere.is_empty() {
            about.push((format!("Not updated, because it is elsewhere, {} is used by:", quote(old)), style::fg));
            about.extend(elsewhere.into_iter().map(|r| self.reference_line(r)));
        }
        about.extend(global.then_some((OTHER_PROJECTS.to_owned(), style::muted as fn() -> Style)));
        let cancel = row("Cancel", String::new(), false);
        let (rows, changes) = if references.is_empty() {
            (vec![when("Rename", &alone), cancel], [alone.ok(), None])
        } else {
            let rows = vec![when("Rename and update references", &update), when("Rename only", &alone), cancel];
            (rows, [update.ok(), alone.ok()])
        };
        self.ask("Rename Step", about, rows, Pending::Changes(changes))
    }

    fn reference_line(&self, r: &Reference) -> Paragraph {
        let file = r.file.as_deref().map(|f| format!(" in {}", self.shown_path(f))).unwrap_or_default();
        (format!("- {}{file}", clean(&r.place)), style::muted)
    }

    // --- removing ---

    /// `change` removes the step; `valid` says why it cannot.
    pub(crate) fn remove_found(&mut self, name: &str, change: Box<Change>, valid: Result<(), String>) -> Effect {
        let files: Vec<String> = change.files().map(|f| self.shown_path(f)).collect();
        let mut about: Vec<Paragraph> =
            vec![(format!("from {} ({})", files.join(" and "), change.tier().name()), style::muted)];
        if !change.references().is_empty() {
            about.push(("These still use it:".to_owned(), style::fg));
            about.extend(change.references().iter().map(|r| self.reference_line(r)));
        }
        if change.tier() == Tier::Global {
            about.push((OTHER_PROJECTS.to_owned(), style::muted));
        }
        let mut rows = Vec::new();
        match &valid {
            Ok(()) => {
                let label = if change.references().is_empty() { "Remove" } else { "Remove anyway" };
                rows.push(row(label, String::new(), false));
            }
            Err(e) => about.push((format!("It cannot be removed: {e}"), style::danger)),
        }
        rows.push(row("Cancel", String::new(), false));
        let title = format!("Remove {}", clean(&quote(name)));
        self.ask(&title, about, rows, Pending::Remove(valid.ok().map(|()| change)))
    }

    // --- creating ---

    pub(crate) fn creation_started(&mut self, creation: Box<Creation>) -> Effect {
        let no_tier = creation.tier(Tier::Project).err().filter(|_| creation.tier(Tier::Global).is_err());
        let copy = format!("Copy of {}", clean(&quote(creation.current())));
        let rows = vec![
            choice("Blank", no_tier),
            choice(&copy, no_tier),
            choice("Project overlay on a global workflow", creation.overlays().err()),
        ];
        self.ask("New Workflow", Vec::new(), rows, Pending::NewKind(creation))
    }

    fn new_kind_chosen(&mut self, creation: Box<Creation>, at: usize) -> Effect {
        if at < 2 {
            let rows = vec![
                choice("This project", creation.tier(Tier::Project).err()),
                choice("Global, affects every project", creation.tier(Tier::Global).err()),
            ];
            return self.ask("Create In", Vec::new(), rows, Pending::NewTier { creation, copy: at == 1 });
        }
        let names = creation.overlays().map(<[String]>::to_vec).unwrap_or_default();
        let rows = names.iter().map(|n| row(&clean(n), String::new(), false)).collect();
        let picker = Selector::filterable(Kind::Build, "Overlay Workflow", rows).select_label(creation.current());
        self.selector = Some(picker);
        self.pending = Some(Pending::NewOverlay(creation));
        Effect::None
    }

    /// The typed name can be used.
    pub(crate) fn workflow_named(&mut self, flow: NewFlow, name: String) -> Effect {
        self.name_dialog = None;
        let NewFlow { creation, tier, copy } = flow;
        if copy {
            return job(Job::TryWorkflow { creation, new: NewWorkflow { tier, name, body: Body::Copy } });
        }
        let about = format!("the first step of {}", quote(&name));
        self.name_dialog = Some((NameDialog::new("New Step", about), Naming::FirstStep { creation, tier, name }));
        Effect::None
    }

    /// A new workflow passed its checks; what else it changes is confirmed.
    pub(crate) fn workflow_planned(&mut self, creation: Box<Creation>, new: NewWorkflow, planned: Planned) -> Effect {
        if planned.notices().is_empty() {
            return create(creation, new, planned);
        }
        let about = planned.notices().iter().map(|n| (n.clone(), style::fg as fn() -> Style)).collect();
        let rows = vec![row("Continue", String::new(), false), row("Cancel", String::new(), false)];
        let title = format!("Create {}", quote(planned.name()));
        self.ask(&title, about, rows, Pending::Notices { creation, new, planned: Box::new(planned) })
    }

    // --- the name dialog ---

    pub(super) fn name_dialog_key(&mut self, key: &str) -> Effect {
        let Some((dialog, _)) = &mut self.name_dialog else { return Effect::None };
        match key {
            "esc" => self.name_dialog = None,
            "enter" => {
                let name = dialog.value();
                return self.name_entered(name);
            }
            _ => dialog.key(key),
        }
        Effect::None
    }

    /// The typed workflow name cannot be used.
    pub(crate) fn name_refused(&mut self, error: String) {
        if let Some((dialog, _)) = &mut self.name_dialog {
            dialog.fail(error);
        }
    }

    fn name_entered(&mut self, name: String) -> Effect {
        let Some((mut dialog, naming)) = self.name_dialog.take() else { return Effect::None };
        let checked = match &naming {
            Naming::Step(dest) => dest.check_name(&name),
            Naming::FirstStep { .. } => edit::check_step_name(&name),
            Naming::Workflow(flow) => {
                let flow = flow.clone();
                self.name_dialog = Some((dialog, naming));
                return job(Job::NameWorkflow { flow, name });
            }
        };
        if let Err(e) = checked {
            dialog.fail(e);
            self.name_dialog = Some((dialog, naming));
            return Effect::None;
        }
        let adding = match naming {
            Naming::Step(dest) => Adding::Beside { dest, name },
            Naming::FirstStep { creation, tier, name: workflow } => {
                Adding::First { creation, tier, name: workflow, step: name }
            }
            Naming::Workflow(_) => return Effect::None,
        };
        let agents = match &adding {
            Adding::Beside { dest, .. } => dest.agents(),
            Adding::First { creation, .. } => creation.agents(),
        };
        let values = std::iter::once(None).chain(agents.iter().cloned().map(Some)).collect();
        let rows = agent_rows(agents);
        self.ask("Agent", Vec::new(), rows, Pending::Agent { adding, values })
    }

    // --- choices ---

    /// Row `at`, labelled `label`, of a building dialog was chosen.
    pub(super) fn build_chosen(&mut self, pending: Pending, at: usize, label: String) -> Effect {
        match pending {
            Pending::Place(dests) => match dests.into_iter().nth(at).flatten() {
                Some(dest) => return self.begin(dest),
                None => return Effect::None,
            },
            Pending::Value(values) => {
                if let (Some(form), Some(value)) = (&mut self.workflow_form, values.get(at)) {
                    form.choose(value);
                }
            }
            Pending::Changes(changes) => {
                if let Some(change) = changes.into_iter().nth(at).flatten() {
                    return job(Job::Save { change, done: "renamed the step in".to_owned() });
                }
            }
            Pending::Remove(Some(change)) if at == 0 => {
                return job(Job::Save { change, done: "removed the step from".to_owned() });
            }
            Pending::Agent { adding, values } => {
                let agent = values.into_iter().nth(at).flatten();
                return job(match adding {
                    Adding::Beside { dest, name } => Job::TryStep { dest, name, agent },
                    Adding::First { creation, tier, name, step } => {
                        // Checked with a stand-in until the prompt is written.
                        let body = Body::Blank { step, agent, prompt: STAND_IN.to_owned() };
                        Job::TryWorkflow { creation, new: NewWorkflow { tier, name, body } }
                    }
                });
            }
            Pending::NewKind(creation) => return self.new_kind_chosen(creation, at),
            Pending::NewTier { creation, copy } => {
                let tier = if at == 0 { Tier::Project } else { Tier::Global };
                let what = if copy { format!("a copy of {}", clean(&quote(creation.current()))) } else { "blank".to_owned() };
                let about = format!("{what}, {}", tier.name());
                let naming = Naming::Workflow(NewFlow { creation, tier, copy });
                self.name_dialog = Some((NameDialog::new("New Workflow", about), naming));
            }
            Pending::NewOverlay(creation) => {
                let new = NewWorkflow { tier: Tier::Project, name: label, body: Body::Overlay };
                return job(Job::TryWorkflow { creation, new });
            }
            Pending::Notices { creation, new, planned } if at == 0 => return create(creation, new, *planned),
            _ => {}
        }
        Effect::None
    }

    // --- results ---

    /// A change was refused: said in the form when it is open.
    pub(crate) fn build_failed(&mut self, error: &edit::SaveError) {
        use edit::SaveError;
        if let Some(form) = &mut self.workflow_form {
            form.fail(match error {
                SaveError::Changed => format!("{error}; close and reopen the form"),
                SaveError::Unsafe(_) => format!("{error}; cancel and {USE_YAML}"),
                _ => error.to_string(),
            });
            return;
        }
        match error {
            SaveError::AtEnd(why) => self.set_status(&why.to_string(), 3),
            SaveError::Unsafe(_) => self.fail(format!("{error}; {USE_YAML}")),
            _ => self.fail(error.to_string()),
        }
    }

    pub(crate) fn text_failed(&mut self, what: NewText, text: String, error: String) {
        self.unsaved = Some(Unsaved::new_text(what, text, error));
    }

    pub(crate) fn nothing_written(&mut self) {
        self.unsaved = None;
        self.set_status("nothing added: the prompt is empty", 3);
    }

    /// `done` names what was written, before the files.
    pub(crate) fn build_saved(&mut self, done: &str, undo: edit::Undo, tier: Tier) {
        self.unsaved = None;
        self.workflow_form = None;
        let files: Vec<String> = undo.files().map(|f| self.shown_path(f)).collect();
        self.set_status(&format!("{} {} ({}) · u undo", clean(done), files.join(" and "), tier.name()), 5);
        self.undo = Some(super::LastEdit { undo, created: None });
    }

    /// The new workflow shows on this screen once it is loaded.
    pub(crate) fn workflow_created(&mut self, name: &str, undo: edit::Undo, tier: Tier) {
        let back = self.workflow_view.as_ref().map(|v| v.name.clone()).unwrap_or_default();
        self.build_saved(&format!("created {} in", quote(name)), undo, tier);
        if let Some(last) = &mut self.undo {
            last.created = Some((name.to_owned(), back));
        }
        self.show_workflow(name);
    }

    /// The dialogs of this module that are drawn under a selector.
    pub(super) fn build_popover(&self, width: usize, height: usize) -> Option<Vec<Line<'static>>> {
        if let Some((dialog, _)) = &self.name_dialog {
            return Some(dialog.popover(width, height));
        }
        self.workflow_form.as_ref().map(|f| f.popover(width, height))
    }
}

/// The prompt of a step while only the rest of it is checked.
pub(crate) const STAND_IN: &str = "x";

const OTHER_PROJECTS: &str = "Overlays in other projects are not checked.";

/// The editor for a blank workflow's prompt, or the write of any other.
fn create(creation: Box<Creation>, new: NewWorkflow, planned: Planned) -> Effect {
    if matches!(new.body, Body::Blank { .. }) {
        let notices = planned.notices().to_vec();
        return Effect::WriteText { what: NewText::Workflow { creation, new, notices }, text: String::new() };
    }
    job(Job::CreateWorkflow(Box::new(planned)))
}
