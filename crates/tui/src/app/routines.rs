//! The routine screens: the routine list, a routine's runs, and launching one.

use super::{App, Effect, Screen};
use crate::form::Mode;
use crate::selector::{self, Kind, Selector};
use domain::text::quote;

impl App {
    /// `P`: the routine list, loading, when connected in a
    /// project.
    pub(super) fn open_routines(&mut self) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        self.screen = Screen::Routines;
        self.routines.loading = true;
        Effect::LoadRoutines
    }

    /// Keys on the routine list.
    pub(super) fn routine_list_key(&mut self, key: &str) -> Effect {
        if self.routines.move_list(key) {
            return Effect::None;
        }
        match key {
            "q" | "ctrl+c" => {
                self.quitting = true;
                Effect::Quit
            }
            "esc" => {
                self.screen = Screen::List;
                Effect::None
            }
            "enter" => {
                let Some(name) = self.routines.selected().map(|r| r.name.clone()) else {
                    return Effect::None;
                };
                self.routines.selected_name.clone_from(&name);
                self.routines.runs_cursor = 0;
                self.routines.runs_loading = true;
                self.screen = Screen::RoutineRuns;
                Effect::LoadRoutineRuns(name)
            }
            " " => {
                let Some(r) = self.routines.selected() else {
                    return Effect::None;
                };
                // An on-demand routine has no trigger to stop.
                if r.cadence.is_empty() && r.after.is_empty() {
                    let text = format!("routine {} is on-demand — nothing to pause", quote(&r.name));
                    self.set_status(&text, 1);
                    return Effect::None;
                }
                Effect::SetRoutinePaused { name: r.name.clone(), paused: !r.paused }
            }
            "r" => match self.routines.selected().map(|r| r.name.clone()) {
                Some(name) => self.launch_routine(&name),
                None => Effect::None,
            },
            _ => Effect::None,
        }
    }

    /// Keys on a routine's runs; runs cannot be opened.
    pub(super) fn routine_runs_key(&mut self, key: &str) -> Effect {
        if self.routines.move_runs(key) {
            return Effect::None;
        }
        match key {
            "q" | "ctrl+c" => {
                self.quitting = true;
                Effect::Quit
            }
            "esc" => {
                self.screen = Screen::Routines;
                Effect::LoadRoutines
            }
            _ => Effect::None,
        }
    }

    /// Runs a routine by name: one needing an input opens the
    /// routine input mode, any other fires at once.
    pub(super) fn launch_routine(&mut self, name: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            return Effect::None;
        }
        let Some(config) = &self.config else {
            return Effect::None;
        };
        let Some(r) = config.routines.iter().find(|r| r.name == name) else {
            self.fail(format!("unknown routine: {name}"));
            return Effect::None;
        };
        if config.workflow(&r.workflow).is_some_and(|w| config::routines::requires_input(r, &w)) {
            self.form.open(Mode::Routine(name.to_owned()), Vec::new(), Vec::new(), None);
            self.screen = Screen::Form;
            return Effect::None;
        }
        self.set_status(&format!("ran routine {}", quote(name)), 1);
        Effect::FireRoutine { name: name.to_owned(), input: String::new() }
    }

    /// `:RunRoutine [name]`: the `Run Routine` picker, or the
    /// named routine launched at once.
    pub(super) fn run_routine_command(&mut self, arg: &str) -> Effect {
        if !self.connected || self.project_path.is_empty() {
            self.fail("not connected to daemon".to_owned());
            return Effect::None;
        }
        let Some(config) = &self.config else {
            self.fail("no config loaded".to_owned());
            return Effect::None;
        };
        if !arg.is_empty() {
            if !config.routines.iter().any(|r| r.name == arg) {
                self.fail(format!("unknown routine: {arg}"));
                return Effect::None;
            }
            return self.launch_routine(arg);
        }
        if config.routines.is_empty() {
            self.fail("no routines configured".to_owned());
            return Effect::None;
        }
        let rows = config
            .routines
            .iter()
            .map(|r| selector::Row {
                label: r.name.clone(),
                description: r.description.clone(),
                style: ratatui::style::Style::default(),
                disabled: false,
            })
            .collect();
        self.selector = Some(Selector::filterable(Kind::Routine, "Run Routine", rows));
        Effect::None
    }
}
