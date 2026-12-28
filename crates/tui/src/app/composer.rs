//! The composer: workflows, fully pinned prompts, action verbs and form submission.

use super::{App, Effect, Screen, complete_run};
use crate::form::{Mode, Request, Submit};
use crate::selector::{self, Kind, Selector};
use crate::verbs;
use domain::text::quote;

impl App {
    /// Non-hidden workflow names, or `default` when none is configured.
    fn workflow_names(&self) -> Vec<String> {
        self.workflow_rows().into_iter().map(|(n, _)| n).collect()
    }

    /// Non-hidden workflows with their descriptions, or `default` when none
    /// is configured.
    fn workflow_rows(&self) -> Vec<(String, String)> {
        match &self.config {
            Some(c) if !c.workflows.is_empty() => {
                c.workflows.iter().filter(|w| !w.hidden).map(|w| (w.name.clone(), w.description.clone())).collect()
            }
            _ => vec![("default".to_owned(), String::new())],
        }
    }

    /// Opens the composer in `mode`, on `workflow` or the default one.
    pub(super) fn open_composer(&mut self, mode: Mode, workflow: Option<&str>) {
        let defs = self.config.as_ref().map(|c| c.workflows.clone()).unwrap_or_default();
        self.form.open(mode, self.workflow_rows(), defs, workflow);
        self.screen = Screen::Form;
    }

    pub(super) fn config_workflow(&self, name: &str) -> Option<config::Workflow> {
        self.config.as_ref().and_then(|c| c.workflows.iter().find(|w| w.name == name).cloned())
    }

    /// `n` and `N`: needs a connection and a
    /// project. A fully pinned workflow asks before creating the task.
    pub(super) fn open_new_task(&mut self, blocks: Option<(i64, String)>) {
        if !self.connected || self.project_path.is_empty() {
            return;
        }
        let names = self.workflow_names();
        let selected = names
            .iter()
            .find(|n| **n == self.form.default_workflow)
            .or_else(|| names.first())
            .cloned()
            .unwrap_or_default();
        if self.config_workflow(&selected).is_some_and(|w| w.is_fully_spec()) {
            self.pinned_confirm = Some((selected, blocks));
            return;
        }
        self.open_new_task_form(blocks, None);
    }

    /// The composer for a new task, blocking `blocks` when set.
    pub(super) fn open_new_task_form(&mut self, blocks: Option<(i64, String)>, workflow: Option<&str>) {
        let mode = match blocks {
            Some((id, title)) => Mode::Blocking { id, title },
            None => Mode::New,
        };
        self.open_composer(mode, workflow);
    }

    /// The fully pinned workflow prompt: `y` creates the task, `e` opens
    /// the composer with the pins locked.
    pub(super) fn pinned_confirm_key(&mut self, key: &str) -> Effect {
        match key {
            "y" => {
                let Some((name, blocks)) = self.pinned_confirm.take() else {
                    return Effect::None;
                };
                let Some(w) = self.config_workflow(&name) else {
                    return Effect::None;
                };
                let req = self.pinned_request(&w);
                Effect::CreateTask { req: Box::new(req), blocks: blocks.map(|(id, _)| id) }
            }
            "e" => {
                if let Some((name, blocks)) = self.pinned_confirm.take() {
                    self.open_new_task_form(blocks, Some(&name));
                }
                Effect::None
            }
            "n" | "esc" => {
                self.pinned_confirm = None;
                Effect::None
            }
            _ => Effect::None,
        }
    }

    /// The request creating a task from a fully pinned workflow. The pin's
    /// worktree is the workflow's, so it is left to the daemon and never
    /// saved as the project default.
    fn pinned_request(&self, w: &config::Workflow) -> proto::task::CreateTaskRequest {
        let p = &w.pins;
        proto::task::CreateTaskRequest {
            input: p.input.clone(),
            workflow: w.name.clone(),
            branch_name: p.branch.clone(),
            target_branch: p.target.clone(),
            checkout_branch: p.checkout.clone(),
            workdir: p.workdir.clone(),
            project_path: self.project_path.clone(),
            branch_mode: Some(self.form.chosen_branch_mode()),
            persist_defaults: true,
            ..Default::default()
        }
    }

    /// Every workflow name, hidden ones included, or `default` when none
    /// is configured.
    fn all_workflow_names(&self) -> Vec<String> {
        match &self.config {
            Some(c) if !c.workflows.is_empty() => c.workflows.iter().map(|w| w.name.clone()).collect(),
            _ => vec!["default".to_owned()],
        }
    }

    fn routine_names(&self) -> Vec<String> {
        self.config.as_ref().map(|c| c.routines.iter().map(|r| r.name.clone()).collect()).unwrap_or_default()
    }

    /// `:RunTask [name]`: the `Run Task` picker, or the named
    /// workflow launched at once.
    pub(super) fn run_task_command(&mut self, arg: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        let Some(config) = &self.config else {
            self.fail("no config loaded".to_owned());
            return Effect::None;
        };
        let names = self.all_workflow_names();
        if !arg.is_empty() {
            if !names.iter().any(|n| n == arg) {
                self.fail(format!("unknown workflow: {arg}"));
                return Effect::None;
            }
            return self.launch_workflow(arg);
        }
        if names.is_empty() {
            self.fail("no workflows configured".to_owned());
            return Effect::None;
        }
        let rows = names
            .iter()
            .map(|n| selector::Row {
                label: n.clone(),
                description: config.workflows.iter().find(|w| &w.name == n).map(|w| w.description.clone()).unwrap_or_default(),
                style: crate::style::fg,
                disabled: false,
            })
            .collect();
        self.selector = Some(Selector::filterable(Kind::Workflow, "Run Task", rows));
        Effect::None
    }

    /// Starts a workflow chosen by name: a fully pinned one
    /// creates its task at once, any other opens the composer on it.
    pub(super) fn launch_workflow(&mut self, name: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        let Some(w) = self.config_workflow(name) else {
            self.fail(format!("unknown workflow: {name}"));
            return Effect::None;
        };
        if w.is_fully_spec() {
            let req = self.pinned_request(&w);
            return Effect::CreateTask { req: Box::new(req), blocks: None };
        }
        self.open_new_task_form(None, Some(name));
        Effect::None
    }

    /// An action verb's result: the returned task updates its
    /// row, removed tasks leave the list, and the message shows for 4
    /// ticks.
    pub(crate) fn verb_done(&mut self, done: verbs::Done) {
        if let Some(t) = done.task {
            self.list.update_task(t);
        }
        for id in done.removed {
            self.list.remove_task(id);
        }
        if !done.message.is_empty() {
            self.set_status(&done.message, 4);
        }
    }

    /// `:<verb> [args]`: the entered text reaches
    /// the verb.
    pub(super) fn verb_command(&mut self, verb: &str, args: &str) -> Effect {
        if !self.connected && verbs::needs_daemon(verb) {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        match verbs::parse(verb, args) {
            Ok(v) => Effect::Verb(v),
            Err(e) => {
                self.fail(e);
                Effect::None
            }
        }
    }

    /// `tab` at the command line: completes the arguments of
    /// `RunTask` and `RunRoutine`.
    pub(super) fn complete_command(&self, input: &str) -> Option<String> {
        self.config.as_ref()?;
        complete_run(input, "RunTask", &self.all_workflow_names())
            .or_else(|| complete_run(input, "RunRoutine", &self.routine_names()))
    }

    /// `c`: asks to continue a task awaiting approval, opens
    /// the continue composer for a finished one, and asks to advance or
    /// finalize a paused tmux task.
    pub(super) fn continue_selected(&mut self) -> Effect {
        let Some(t) = self.list.selected().cloned() else {
            return Effect::None;
        };
        if !self.connected {
            return Effect::None;
        }
        match t.status.as_str() {
            "awaiting-approval" => self.confirm = Some(("continue".to_owned(), t.id)),
            "completed" | "failed" | "merge-failed" => {
                self.open_composer(Mode::Continue { id: t.id, title: t.title.clone() }, Some(&t.workflow));
            }
            "tmux" => {
                let more = self
                    .config_workflow(&t.workflow)
                    .is_some_and(|w| usize::try_from(t.step_index).is_ok_and(|i| i < w.steps.len()));
                let action = if more { "advance" } else { "finalize" };
                self.confirm = Some((action.to_owned(), t.id));
            }
            _ => {}
        }
        Effect::None
    }

    /// Keys on the composer: its help overlay first, then the composer's
    /// own keys.
    pub(super) fn form_key(&mut self, key: &str) -> Effect {
        let f = &mut self.form;
        if f.show_help {
            if matches!(key, "ctrl+h" | "esc") {
                f.show_help = false;
            }
            return Effect::None;
        }
        // The routine input has no help; there ctrl+h is the terminal's
        // backspace.
        let key = match (key, &f.mode) {
            ("ctrl+h", Mode::Routine(_)) => "backspace",
            ("ctrl+h", _) => {
                f.show_help = true;
                return Effect::None;
            }
            _ => key,
        };
        match f.key(key) {
            Request::None => Effect::None,
            Request::Submit => self.form_submit(),
            Request::Cancel => {
                self.screen = if self.workflow_view.is_some() { Screen::Workflow } else { Screen::List };
                Effect::None
            }
            Request::Editor => Effect::EditPrompt(self.form.input.value()),
            Request::LoadBranches => Effect::LoadComposerBranches,
            Request::LoadTracks => Effect::LoadTracks,
        }
    }

    /// Whether the workflow lets the composer submit an empty input: it pins
    /// one, or its first step runs in tmux.
    fn allows_empty_input(&self, name: &str) -> bool {
        let (Some(c), Some(w)) = (self.config.as_ref(), self.config_workflow(name)) else {
            return false;
        };
        !w.pins.input.is_empty() || w.steps.first().is_some_and(|s| c.step_is_tmux(&w, s))
    }

    /// `enter` in the composer.
    fn form_submit(&mut self) -> Effect {
        let empty_ok = self.allows_empty_input(self.form.workflow());
        let Some(submit) = self.form.submit(empty_ok, &self.project_path) else {
            return Effect::None;
        };
        // A create keeps the composer until it succeeds, so a failure
        // shows inline with the prompt intact.
        if let Submit::Create { req, blocks } = submit {
            return Effect::CreateTask { req, blocks };
        }
        self.screen = Screen::List;
        match submit {
            Submit::Create { req, blocks } => Effect::CreateTask { req, blocks },
            Submit::Continue { task_id, workflow, prompt } => Effect::ContinueTask { task_id, workflow, prompt },
            Submit::Routine { name, input } => {
                self.set_status(&format!("ran routine {}", quote(&name)), 1);
                Effect::FireRoutine { name, input }
            }
        }
    }
}
