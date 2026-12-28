//! The workflow screen: its picker, its keys and configuration reloads.

use super::workflow_build::{Adding, Job, NewText};
use super::{App, Effect, LastEdit, Screen};
use crate::chrome;
use crate::config_watch::Loaded;
use crate::overlay;
use crate::selector::{self, Kind, Selector};
use crate::style;
use crate::workflow_view::{self, Action, Source, WorkflowView};
use config::Tier;
use config::edit::{Change, Creation, Dest, Draft, EditError, Location, NewWorkflow, Plan, Planned, Refusal, Undo};
use ratatui::text::{Line, Span};
use std::path::{Path, PathBuf};

/// What an open dialog's rows stand for, in order.
pub(super) enum Pending {
    /// `Save To`; a disabled row has no draft.
    SaveTo([Option<Box<Draft>>; 2]),
    /// `Save To` for a change of a step.
    Place([Option<Box<Dest>>; 2]),
    /// The values of the form's field.
    Value(Vec<String>),
    /// A rename with and without the references.
    Changes([Option<Box<Change>>; 2]),
    /// A removal; `None` when it is refused.
    Remove(Option<Box<Change>>),
    Agent { adding: Adding, values: Vec<Option<String>> },
    NewKind(Box<Creation>),
    NewTier { creation: Box<Creation>, copy: bool },
    NewOverlay(Box<Creation>),
    /// What a new workflow changes besides.
    Notices { creation: Box<Creation>, new: NewWorkflow, planned: Box<Planned> },
    /// `Open Include`.
    Include(Vec<(PathBuf, Tier)>),
    /// `Open File`.
    File(Vec<Location>),
}

/// What an unsaved text is for.
pub(crate) enum Unwritten {
    Prompt(Box<Draft>),
    New(NewText),
}

/// An edited text that was not saved, and why.
pub(crate) struct Unsaved {
    pub(crate) what: Unwritten,
    pub(crate) text: String,
    error: String,
}

impl Unsaved {
    pub(super) fn new_text(what: NewText, text: String, error: String) -> Unsaved {
        Unsaved { what: Unwritten::New(what), text, error }
    }

    /// The error and the keys, at most half the screen.
    pub(super) fn render(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let error = workflow_view::wrapped(&format!("Not saved: {}", self.error), style::danger(), width.saturating_sub(2));
        let room = (height / 2).saturating_sub(1).max(1);
        let mut out: Vec<Line<'static>> = error
            .into_iter()
            .take(room)
            .map(|l| Line::from([vec![Span::raw("  ")], l.spans].concat()))
            .collect();
        let mut keys = vec![Span::raw("  ")];
        keys.extend(chrome::key_hints(&[("e", "reopen"), ("n", "discard")]));
        out.push(Line::from(keys));
        out.into_iter().map(|l| overlay::pad(l, width)).collect()
    }
}

/// A path's last part, safe to draw.
pub(super) fn file_name(path: &Path) -> String {
    workflow_view::clean(&path.file_name().unwrap_or_default().to_string_lossy())
}

/// Follows a refusal, for what only the file itself can change.
pub(crate) const USE_YAML: &str = "press E to edit the YAML";

/// Why a row does not take a change, and the key that helps.
fn refusal(why: Refusal) -> String {
    match why {
        Refusal::Builtin => format!("{why}; press a to copy it"),
        Refusal::NodeFields => format!("{why}; {USE_YAML}"),
        Refusal::Child => format!("{why}, or press E to edit its list"),
        Refusal::AfterEnd => format!("{why}; press O to add a step before it"),
        Refusal::NotAStep | Refusal::OnlyStep | Refusal::First | Refusal::Last => why.to_string(),
    }
}

impl App {
    /// `W` on the list: needs a project, not a connection.
    pub(super) fn request_workflows(&mut self) -> Effect {
        if self.project_path.is_empty() {
            self.set_status("workflows need a project", 3);
            return Effect::None;
        }
        Effect::OpenWorkflows
    }

    /// A configuration load finished. A failure keeps the last good
    /// configuration beside the error. A pinned prompt closes when its workflow
    /// can no longer be created from.
    pub(crate) fn config_loaded(&mut self, result: Result<Loaded, String>) {
        match result {
            Ok(Loaded { config, passages }) => {
                self.set_workflows(&config.workflows);
                let askable = |name: &str| config.workflows.iter().any(|w| w.name == name && w.is_fully_spec());
                if self.pinned_confirm.as_ref().is_some_and(|(name, _)| !askable(name)) {
                    self.pinned_confirm = None;
                }
                if let Some(v) = &mut self.workflow_view {
                    v.reselect(&config);
                }
                self.config = Some(config);
                self.passages = passages;
                self.config_error = None;
            }
            Err(e) => {
                self.config_error = Some(e);
                self.pinned_confirm = None;
            }
        }
    }

    /// The configured workflows and the step totals the list and radar show.
    pub(crate) fn set_workflows(&mut self, workflows: &[config::Workflow]) {
        self.list.step_counts = workflows.iter().map(|w| (w.name.clone(), w.steps.len())).collect();
        self.workflows = workflows.to_vec();
    }

    /// The `Workflows` picker over every workflow, hidden ones marked, its
    /// cursor on the shown one.
    pub(crate) fn open_workflow_picker(&mut self) {
        let workflows = workflow_view::listed(self.config.as_ref());
        let rows = workflows
            .iter()
            .map(|w| {
                let words: Vec<&str> = w.description.split_whitespace().collect();
                let description = workflow_view::clean(&words.join(" "));
                selector::Row {
                    label: w.name.clone(),
                    description: match (w.hidden, description.is_empty()) {
                        (false, _) => description,
                        (true, true) => "hidden".to_owned(),
                        (true, false) => format!("hidden · {description}"),
                    },
                    style: if w.hidden { style::muted } else { style::fg },
                    disabled: false,
                }
            })
            .collect();
        let shown = self.workflow_view.as_ref().map_or("", |v| v.name.as_str());
        self.selector = Some(Selector::filterable(Kind::WorkflowView, "Workflows", rows).select_label(shown));
    }

    /// Shows `name` on the workflow screen; the one already shown stays as is.
    pub(super) fn show_workflow(&mut self, name: &str) {
        match &mut self.workflow_view {
            Some(v) => v.switch(name),
            None => self.workflow_view = Some(WorkflowView::new(name)),
        }
        self.screen = Screen::Workflow;
    }

    /// Keys on the workflow screen: an unsaved edit, a dialog, a prompt, then
    /// the screen's own.
    pub(super) fn workflow_key(&mut self, key: &str) -> Effect {
        if self.unsaved.is_some() {
            return self.unsaved_key(key);
        }
        if self.selector.is_some() {
            return self.selector_key(key);
        }
        if self.name_dialog.is_some() {
            return self.name_dialog_key(key);
        }
        if self.workflow_form.is_some() {
            return self.form_dialog_key(key);
        }
        if self.global_file.is_some() {
            return self.global_file_key(key);
        }
        if self.pinned_confirm.is_some() {
            return self.pinned_confirm_key(key);
        }
        let (width, height) = (self.width, self.height);
        let source =
            Source { config: self.config.as_ref(), passages: &self.passages, error: self.config_error.as_deref() };
        let Some(v) = self.workflow_view.as_mut() else {
            self.screen = Screen::List;
            return Effect::None;
        };
        match v.key(key, &source, width, height) {
            Action::None => {}
            Action::Back => self.screen = Screen::List,
            Action::Pick => self.open_workflow_picker(),
            Action::NewTask => {
                let name = v.name.clone();
                self.new_task_on(name);
            }
            Action::Edit(target) => return Effect::PlanEdit { workflow: v.name.clone(), target },
            Action::OpenYaml(target) => return Effect::LocateYaml { workflow: v.name.clone(), target },
            Action::OpenInclude(names) => return self.open_include(&names),
            Action::Change(action, target) => {
                return Effect::Build(Box::new(Job::Place { workflow: v.name.clone(), target, action }));
            }
            Action::Create => return Effect::Build(Box::new(Job::StartCreation(v.name.clone()))),
            Action::Undo if self.undo.is_some() => return Effect::UndoEdit,
            Action::Undo => self.set_status("no edit to undo", 3),
        }
        Effect::None
    }

    /// `n` on the workflow screen; a fully pinned workflow asks first.
    fn new_task_on(&mut self, name: String) {
        if !self.connected {
            self.fail("not connected to daemon".to_owned());
        } else if self.config_workflow(&name).is_some_and(|w| w.is_fully_spec()) {
            self.pinned_confirm = Some((name, None));
        } else {
            self.open_new_task_form(None, Some(&name));
        }
    }

    pub(super) fn render_workflow(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        let source =
            Source { config: self.config.as_ref(), passages: &self.passages, error: self.config_error.as_deref() };
        let Some(v) = &self.workflow_view else {
            return Vec::new();
        };
        let header = self.header_with(&["Workflows", &workflow_view::clean(&v.name)], v.status(&source));
        match self.workflow_view.as_mut() {
            Some(v) => v.render(header, &source, width, height),
            None => Vec::new(),
        }
    }

    /// Only the screen itself and a composer opened from it keep its state, so
    /// a composer opened from the list cancels to the list.
    pub(super) fn end_workflow_flow(&mut self) {
        if !matches!(self.screen, Screen::Workflow | Screen::Form) {
            self.workflow_view = None;
            self.pending = None;
            self.global_file = None;
            self.unsaved = None;
            self.name_dialog = None;
            self.workflow_form = None;
        }
    }

    // --- editing prompts ---

    /// `path` for a message: from the project, or from `~`.
    pub(super) fn shown_path(&self, path: &Path) -> String {
        if !self.project_path.is_empty()
            && let Ok(rest) = path.strip_prefix(&self.project_path)
        {
            return workflow_view::clean(&rest.display().to_string());
        }
        let home = self.home.as_ref().and_then(|h| path.strip_prefix(h).ok());
        workflow_view::clean(&home.map_or_else(|| path.display().to_string(), |rest| format!("~/{}", rest.display())))
    }

    /// `e` found where the edit can go: straight to the editor, or the
    /// `Save To` dialog for an inherited prompt.
    pub(crate) fn edit_planned(&mut self, plan: Plan) -> Effect {
        let (project, global) = match plan {
            Plan::Direct(draft) => return edit(draft),
            Plan::Choose { project, global } => (project, global),
        };
        let file = |d: &Draft| d.file().to_path_buf();
        if self.save_to(project.as_deref().map(file), global.as_deref().map(file)) {
            self.pending = Some(Pending::SaveTo([project.ok(), global.ok()]));
        }
        Effect::None
    }

    /// Opens `Save To` over the project's and the global file, or says why
    /// neither can take the edit.
    pub(super) fn save_to(&mut self, project: Result<PathBuf, &String>, global: Result<PathBuf, &String>) -> bool {
        if let (Err(_), Err(e)) = (&project, &global) {
            self.fail(format!("{e}; {USE_YAML}"));
            return false;
        }
        let row = |label: &str, side: &Result<PathBuf, &String>| selector::Row {
            label: label.to_owned(),
            description: match side {
                Ok(file) => self.shown_path(file),
                Err(why) => format!("{}; {USE_YAML}", workflow_view::clean(why)),
            },
            style: if side.is_ok() { style::fg } else { style::muted },
            disabled: side.is_err(),
        };
        let rows = vec![row("This project only", &project), row("Global, affects every project", &global)];
        self.selector = Some(Selector::new(Kind::SaveTo, "Save To", rows, &[], 0, ""));
        true
    }

    pub(crate) fn edit_refused(&mut self, error: &EditError) {
        match error {
            EditError::Refused(why) => self.set_status(&refusal(*why), 3),
            EditError::NoPrompt(_) | EditError::Missing(_) => self.set_status(&error.to_string(), 3),
            EditError::Unsafe(_) => self.fail(format!("{error}; {USE_YAML}")),
            EditError::Load(_) => self.fail(error.to_string()),
        }
    }

    pub(crate) fn edit_unchanged(&mut self) {
        self.unsaved = None;
        self.set_status("prompt unchanged", 3);
    }

    pub(crate) fn edit_saved(&mut self, draft: &Draft, undo: Undo) {
        self.unsaved = None;
        self.undo = Some(LastEdit { undo, created: None });
        let what = if draft.appends() { "prompt_append" } else { "prompt" };
        let text = format!("saved {what} to {} ({}) · u undo", self.shown_path(draft.file()), draft.tier().name());
        self.set_status(&text, 5);
    }

    /// An edit was not saved: its text stays until it is reopened or discarded.
    pub(crate) fn edit_failed(&mut self, draft: Box<Draft>, text: String, error: String) {
        self.unsaved = Some(Unsaved { what: Unwritten::Prompt(draft), text, error });
    }

    pub(crate) fn edit_undone(&mut self) {
        let Some(LastEdit { undo, created }) = self.undo.take() else { return };
        let files: Vec<String> = undo.files().map(|f| self.shown_path(f)).collect();
        self.set_status(&format!("undid the edit of {}", files.join(" and ")), 4);
        if let Some((name, back)) = created
            && let Some(v) = self.workflow_view.as_mut().filter(|v| v.name == name)
        {
            v.switch(&back);
        }
    }

    /// Keys while an edit is unsaved; no other key can lose it.
    fn unsaved_key(&mut self, key: &str) -> Effect {
        match key {
            "e" => return Effect::ReopenEdit,
            "n" | "esc" => self.unsaved = None,
            _ => {}
        }
        Effect::None
    }

    /// `gf`: the only included file, or the `Open Include` dialog.
    fn open_include(&mut self, names: &[String]) -> Effect {
        let found: Vec<_> = names.iter().filter_map(|n| self.passages.get(n).map(|p| (n, p.path.clone(), p.tier))).collect();
        if let [(_, path, tier)] = found.as_slice() {
            return self.open_file(path.clone(), None, *tier);
        }
        if found.is_empty() {
            self.set_status("no included prompt file here", 3);
            return Effect::None;
        }
        let rows = found
            .iter()
            .map(|(name, path, tier)| self.file_row(format!("{{{{prompt.{}}}}}", workflow_view::clean(name)), path, *tier))
            .collect();
        self.selector = Some(Selector::new(Kind::OpenInclude, "Open Include", rows, &[], 0, ""));
        self.pending = Some(Pending::Include(found.into_iter().map(|(_, path, tier)| (path, tier)).collect()));
        Effect::None
    }

    fn file_row(&self, label: String, path: &Path, tier: Tier) -> selector::Row {
        let description = format!("{} · {}", tier.name(), self.shown_path(path));
        selector::Row { label, description, style: style::fg, disabled: false }
    }

    /// `E` found the files: the only one, or the `Open File` dialog.
    pub(crate) fn yaml_located(&mut self, files: Vec<Location>) -> Effect {
        if let [file] = files.as_slice() {
            return self.open_file(file.file.clone(), file.line, file.tier);
        }
        if files.is_empty() {
            self.set_status(config::messages::EDIT_BUILTIN, 3);
            return Effect::None;
        }
        let label = |tier| match tier {
            Tier::Project => "This project".to_owned(),
            Tier::Global => "Global, affects every project".to_owned(),
        };
        let rows = files.iter().map(|f| self.file_row(label(f.tier), &f.file, f.tier)).collect();
        self.selector = Some(Selector::new(Kind::OpenFile, "Open File", rows, &[], 0, ""));
        self.pending = Some(Pending::File(files));
        Effect::None
    }

    /// Opens a file; a global one asks first.
    fn open_file(&mut self, path: PathBuf, line: Option<usize>, tier: Tier) -> Effect {
        if tier == Tier::Global {
            self.global_file = Some((path, line));
            return Effect::None;
        }
        Effect::OpenFile { path, line }
    }

    fn global_file_key(&mut self, key: &str) -> Effect {
        match key {
            "y" => {
                if let Some((path, line)) = self.global_file.take() {
                    return Effect::OpenFile { path, line };
                }
            }
            "n" | "esc" => self.global_file = None,
            _ => {}
        }
        Effect::None
    }

    /// Row `at` of the screen's open dialog was chosen.
    pub(super) fn pending_chosen(&mut self, at: usize, label: String) -> Effect {
        match self.pending.take() {
            Some(Pending::SaveTo(drafts)) => drafts.into_iter().nth(at).flatten().map_or(Effect::None, edit),
            Some(Pending::Include(files)) => match files.into_iter().nth(at) {
                Some((path, tier)) => self.open_file(path, None, tier),
                None => Effect::None,
            },
            // The row already says that a global file affects every project.
            Some(Pending::File(files)) => files
                .into_iter()
                .nth(at)
                .map_or(Effect::None, |f| Effect::OpenFile { path: f.file, line: f.line }),
            Some(pending) => self.build_chosen(pending, at, label),
            None => Effect::None,
        }
    }
}

/// The editor on a draft's own text.
fn edit(draft: Box<Draft>) -> Effect {
    let text = draft.text().to_owned();
    Effect::EditDraft { draft, text }
}
