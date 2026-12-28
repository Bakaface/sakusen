//! The step output viewer and frame rendering.

use super::workflows::file_name;
use super::{App, Effect, Screen, VIEWER_CHROME, Viewer, viewer_help};
use crate::chrome::{self, Hint, hint};
use crate::help;
use crate::overlay;
use crate::style;
use domain::text::quote;
use ratatui::text::{Line, Span};

impl App {
    pub(crate) fn viewer_rows(&self) -> usize {
        self.height.saturating_sub(VIEWER_CHROME).max(1)
    }

    /// Viewer body width: the terminal less four columns.
    pub(crate) fn viewer_width(&self) -> usize {
        self.width.saturating_sub(4).max(1)
    }

    /// Lines of the wrapped viewer body.
    pub(crate) fn viewer_lines(&self) -> Vec<String> {
        match &self.screen {
            Screen::Viewer(v) => crate::wrap::wrap(&v.body, self.viewer_width()),
            Screen::List
            | Screen::Logs
            | Screen::TaskInfo
            | Screen::Form
            | Screen::Routines
            | Screen::RoutineRuns
            | Screen::Radar
            | Screen::Diff
            | Screen::Workflow => Vec::new(),
        }
    }

    /// Keys on the step output screen.
    pub(super) fn viewer_key(&mut self, key: &str) -> Effect {
        let rows = self.viewer_rows();
        let max_offset = self.viewer_lines().len().saturating_sub(rows);
        let Screen::Viewer(v) = &mut self.screen else {
            return Effect::None;
        };
        if v.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                v.show_help = false;
            }
            return Effect::None;
        }
        // These keys are handled before the pending `g` and leave it set.
        match key {
            "ctrl+h" => {
                v.show_help = true;
                return Effect::None;
            }
            "esc" | "q" => {
                self.screen = Screen::List;
                return Effect::None;
            }
            "e" => {
                if !v.editable {
                    self.set_status("step output not editable", 2);
                    return Effect::None;
                }
                let (task_id, name) = (v.task_id, v.name.clone());
                return match self.task_steps.iter().find(|s| s.name == name) {
                    Some(step) => Effect::EditStepOutput { task_id, step: name, value: step.output.clone() },
                    None => {
                        self.fail(format!("step {} not found", quote(&name)));
                        Effect::None
                    }
                };
            }
            _ => {}
        }
        let pending_g = std::mem::take(&mut v.pending_g);
        let half = (rows / 2).max(1);
        match key {
            "g" if pending_g => v.offset = 0,
            "g" => v.pending_g = true,
            "G" => v.offset = max_offset,
            "j" | "down" => v.offset = (v.offset + 1).min(max_offset),
            "k" | "up" => v.offset = v.offset.saturating_sub(1),
            "ctrl+d" | "pgdown" => v.offset = (v.offset + half).min(max_offset),
            "ctrl+u" | "pgup" => v.offset = v.offset.saturating_sub(half),
            _ => {}
        }
        Effect::None
    }

    // --- rendering ---

    /// The open help overlay's title and groups.
    pub(super) fn help(&self) -> Option<(&'static str, Vec<help::Group>)> {
        match &self.screen {
            Screen::List if self.list.show_help => Some(("Help", help::LIST_GROUPS.to_vec())),
            Screen::TaskInfo if self.task_info.as_ref().is_some_and(|v| v.show_help) => {
                Some(("Task Info Help", crate::task_info::HELP_GROUPS.to_vec()))
            }
            Screen::Logs if self.logs.as_ref().is_some_and(|v| v.show_help) => {
                Some(("Logs Help", crate::logs::HELP_GROUPS.to_vec()))
            }
            Screen::Viewer(v) if v.show_help => Some(("Step Output Help", viewer_help(v.editable))),
            Screen::Form if self.form.show_help => Some(("New Task Help", crate::form::HELP_GROUPS.to_vec())),
            Screen::Diff if self.diff.as_ref().is_some_and(|v| v.show_help) => {
                Some(("Diff Help", crate::diff::view::HELP_GROUPS.to_vec()))
            }
            Screen::Workflow if self.workflow_view.as_ref().is_some_and(|v| v.show_help) => {
                Some(("Workflow Help", crate::workflow_view::HELP_GROUPS.to_vec()))
            }
            _ => None,
        }
    }

    /// The header line with `crumbs` after the scope.
    fn header(&self, crumbs: &[&str]) -> Line<'static> {
        self.header_with(crumbs, Vec::new())
    }

    pub(super) fn header_with(&self, crumbs: &[&str], right: Vec<Span<'static>>) -> Line<'static> {
        let scope = if self.list.global { "Global" } else { self.list.project_name.as_str() };
        chrome::header(scope, crumbs, right, self.width)
    }

    /// The title of task `id` for the confirmation prompt.
    fn task_title(&self, id: i64) -> String {
        let shown = [self.task_info.as_ref().map(|v| &v.task), self.logs.as_ref().map(|v| &v.task)];
        self.list
            .all_tasks
            .iter()
            .find(|t| t.id == id)
            .or_else(|| shown.into_iter().flatten().find(|t| t.id == id))
            .map(|t| if t.title.is_empty() { t.input.clone() } else { t.title.clone() })
            .unwrap_or_default()
    }

    /// The frame's lines, never taller than the terminal. The bottom lines
    /// (confirmation, status) are pinned to the last rows.
    pub(crate) fn render(&mut self) -> Vec<Line<'static>> {
        let (width, height) = (self.width, self.height);
        if let Some(e) = &self.modal {
            let body = vec![
                self.header(&[]),
                Line::raw(""),
                chrome::fit(Line::styled(format!("  Error: {e}"), style::danger()), width),
                Line::raw(""),
                Line::styled("  Press any key to continue.", style::subtle()),
            ];
            return chrome::pin_bottom(body, Vec::new(), height);
        }
        if let Some((title, groups)) = self.help() {
            return help::overlay(self.header(&[title]), &groups, self.help_top, &self.help_search, width, height);
        }
        let mut bottom = Vec::new();
        if let Some((action, id)) = &self.confirm {
            bottom.push(chrome::confirm(action, *id, &self.task_title(*id), width));
        }
        if let Some(bulk) = &self.bulk {
            bottom.push(chrome::confirm_bulk(&bulk.action.name(), bulk.ids.len(), width));
        }
        if let Some((workflow, _)) = &self.pinned_confirm {
            bottom.push(chrome::confirm_pinned(workflow, width));
        }
        if let Some((path, _)) = &self.global_file {
            bottom.push(overlay::pad(chrome::confirm_global_file(&file_name(path), width), width));
        }
        if let Some(u) = &self.unsaved {
            bottom.extend(u.render(width, height));
        }
        if let Some(s) = &self.status {
            let line = if s.error {
                Line::styled(format!("  Error: {}", s.text), style::danger())
            } else {
                Line::styled(format!("  {}", s.text), style::fg())
            };
            bottom.push(chrome::fit(line, width));
        }
        let body = self.render_body(bottom.len());
        chrome::pin_bottom(body, bottom, height)
    }

    /// The current screen's lines above the bottom lines.
    fn render_body(&mut self, bottom: usize) -> Vec<Line<'static>> {
        let (width, height) = (self.width, self.height);
        // The height left above the bottom lines; 0 stays unbounded.
        let room = if height == 0 { 0 } else { height.saturating_sub(bottom).max(1) };
        if let Some(s) = self.sortie.as_ref().filter(|_| self.anim.enabled()) {
            match s.render(width, room.saturating_sub(1)) {
                Some(sky) => return std::iter::once(self.header(&[])).chain(sky).collect(),
                // A screen too small for a plane ends the sortie, so no
                // invisible sortie eats the next key.
                None => self.sortie = None,
            }
        }
        if matches!(self.screen, Screen::Form) {
            let crumbs = self.form.crumbs();
            let crumbs: Vec<&str> = crumbs.iter().map(String::as_str).collect();
            return self.form.render(self.header(&crumbs), width, room);
        }
        if matches!(self.screen, Screen::Routines) {
            return self.routines.render_list(self.header(&["Routines"]), width, room);
        }
        if matches!(self.screen, Screen::RoutineRuns) {
            let crumb = format!("Runs: {}", self.routines.selected_name);
            return self.routines.render_runs(self.header(&[&crumb]), width, room);
        }
        if let (Screen::Diff, Some(v)) = (&self.screen, &self.diff) {
            let header = self.header(&[&v.title()]);
            return v.render(header, width, if room == 0 { height } else { room });
        }
        if let (Screen::Radar, Some(r)) = (&self.screen, &self.radar) {
            return r.render(&crate::radar::contacts(&self.list), self.anim.frame(), width, room);
        }
        let mut base = self.render_screen(bottom);
        if matches!(self.screen, Screen::Workflow) {
            let screen_h = if room == 0 { base.len() } else { room };
            if let Some(boxed) = self.build_popover(width, screen_h.saturating_sub(2).max(3)) {
                base = overlay::splice(overlay::dim(base), &boxed, overlay::Anchor::Centre, width, screen_h);
                base.truncate(screen_h);
            }
        }
        match &self.selector {
            Some(sel) if matches!(self.screen, Screen::List | Screen::TaskInfo | Screen::Workflow) => {
                let screen_h = if room == 0 { base.len() } else { room };
                let boxed = sel.popover(width, screen_h.saturating_sub(2).max(3));
                let mut lines = overlay::splice(overlay::dim(base), &boxed, overlay::Anchor::Centre, width, screen_h);
                if room > 0 {
                    lines.truncate(room);
                }
                lines
            }
            _ => base,
        }
    }

    /// The list, viewer, log or task info screen.
    fn render_screen(&mut self, bottom: usize) -> Vec<Line<'static>> {
        let (width, height) = (self.width, self.height);
        match &self.screen {
            Screen::List => {
                let footer = if let Some(input) = &self.command {
                    Some(Line::raw(format!("  :{input}█")))
                } else if let Some(query) = &self.search {
                    let c = if self.search_forward { '/' } else { '?' };
                    let info = if self.list.matched.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}/{}]", self.list.current_match + 1, self.list.matched.len())
                    };
                    Some(Line::raw(format!("  {c}{query}█{info}")))
                } else {
                    None
                };
                let mut right = if self.list.refreshing && !self.list.loading {
                    vec![Span::styled("⟳", style::subtle())]
                } else {
                    Vec::new()
                };
                if let Some(u) = &self.list.workers {
                    if !right.is_empty() {
                        right.push(Span::raw(" "));
                    }
                    right.push(Span::styled(u.label(), style::subtle()));
                }
                let header = self.header_with(&[], right);
                self.list.extra_lines = bottom;
                self.list.frame = self.anim.frame();
                self.list.clock = self.list.frame.map(|_| self.ticked_at);
                self.list.render(header, footer)
            }
            Screen::Viewer(v) => self.render_viewer(v),
            Screen::Logs => match &self.logs {
                Some(v) => v.render(self.header(&["Logs"]), width, height),
                None => vec![self.header(&["Logs"]), Line::raw("No task selected")],
            },
            Screen::TaskInfo => match &self.task_info {
                // Task info keeps its last row free; only further bottom
                // lines shorten it.
                Some(v) => {
                    let height = height.saturating_sub(bottom.saturating_sub(1));
                    v.render(self.header(&["Task Info"]), None, width, height)
                }
                None => vec![self.header(&["Task Info"]), Line::raw("No task selected")],
            },
            Screen::Workflow => self.render_workflow(width, height.saturating_sub(bottom)),
            Screen::Form | Screen::Routines | Screen::RoutineRuns | Screen::Radar | Screen::Diff => Vec::new(),
        }
    }

    /// The step output screen, with the workflow heading when
    /// it shows a submitted definition.
    fn render_viewer(&self, v: &Viewer) -> Vec<Line<'static>> {
        const HINTS: &[Hint] = &[
            hint("gg", "top", 3),
            hint("G", "bottom", 3),
            hint("j", "down", 2),
            hint("k", "up", 2),
            hint("ctrl+d", "half down", 4),
            hint("ctrl+u", "half up", 4),
        ];
        let mut lines = vec![self.header(&[&v.heading]), Line::raw("")];
        lines.push(chrome::fit(Line::styled(format!("  {}: {}", v.heading, v.name), style::heading()), self.width));
        let rows = self.viewer_rows();
        let body: Vec<String> = self.viewer_lines().into_iter().skip(v.offset).take(rows).collect();
        let shown = body.len();
        lines.extend(body.into_iter().map(|l| Line::raw(format!("  {l}"))));
        lines.extend(std::iter::repeat_n(Line::raw(""), rows.saturating_sub(shown)));
        lines.push(Line::raw(""));
        let mut hints = HINTS.to_vec();
        if v.editable {
            hints.push(hint("e", "edit output", 0));
        }
        hints.extend([hint("esc/q", "back", 0), hint("ctrl+h", "help", 0)]);
        lines.push(chrome::footer(&hints, self.width));
        lines
    }
}
