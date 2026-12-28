//! The workflow screen: its picker, its keys and configuration reloads.

use super::{App, Effect, Screen};
use crate::config_watch::Loaded;
use crate::selector::{self, Kind, Selector};
use crate::style;
use crate::workflow_view::{self, Action, Source, WorkflowView};
use ratatui::text::Line;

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

    /// Keys on the workflow screen: the picker, the pinned prompt, then the
    /// screen's own.
    pub(super) fn workflow_key(&mut self, key: &str) -> Effect {
        if self.selector.is_some() {
            return self.selector_key(key);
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
        }
    }
}
