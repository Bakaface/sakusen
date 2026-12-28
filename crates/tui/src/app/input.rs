//! Key handling on task info, the list and help overlays: chords, confirmations, search and the command line.

use super::{App, Effect, QUIT_COMMANDS, Screen, copy, is_bool_option, run_command_arg, steps};
use crate::help;
use crate::keys::{delete_word_backward, printable};
use crate::radar::{self, RadarAction, RadarView};
use crate::task_info::TaskInfoView;
use crate::verbs;
use proto::task::TaskInfo;

impl App {
    /// The task the current screen acts on: task info's task, else the
    /// list's selection.
    pub(super) fn shown_task(&self) -> Option<&TaskInfo> {
        match self.screen {
            Screen::TaskInfo => self.task_info.as_ref().map(|v| &v.task),
            _ => self.list.selected(),
        }
    }

    /// `enter` on the list: shows the selected task with its
    /// workflow resolved by name and fetches fanout children, or, for a
    /// dynamic workflow, fetches its definition first.
    fn open_task_info(&mut self) -> Effect {
        let Some(task) = self.list.selected().cloned() else {
            return Effect::None;
        };
        self.radar = None;
        self.show_task_info(task)
    }

    /// Task info for `task`; `esc` returns to the radar while it is kept.
    fn show_task_info(&mut self, task: TaskInfo) -> Effect {
        let workflow = self.workflows.iter().find(|w| w.name == task.workflow).cloned();
        let fetch = workflow.is_none() && config::submitted::is_dynamic_name(&task.workflow) && self.connected;
        let id = task.id;
        self.task_info = Some(TaskInfoView::new(task, workflow));
        self.screen = Screen::TaskInfo;
        if fetch {
            return Effect::LoadTaskWorkflow(id);
        }
        self.fanout_poll().unwrap_or(Effect::None)
    }

    /// Keys on task info: the confirmation
    /// prompt, then help, then chords, then the screen's keys.
    pub(super) fn task_info_key(&mut self, key: &str) -> Effect {
        if self.confirm.is_some() {
            return self.confirm_key(key);
        }
        if self.selector.is_some() {
            return self.selector_key(key);
        }
        let (width, height) = (self.width, self.height);
        let Some(v) = self.task_info.as_mut() else {
            self.screen = Screen::List;
            return Effect::None;
        };
        if v.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                v.show_help = false;
            }
            return Effect::None;
        }
        if key == "ctrl+h" {
            v.show_help = true;
            return Effect::None;
        }
        if let Some(first) = self.chord.take() {
            return match (first.as_str(), key) {
                ("g", "g") => {
                    v.scroll("top", width, height);
                    Effect::None
                }
                ("g", "d") => self.request_diff(false),
                ("g", "c") => self.request_diff(true),
                ("o", "w") => self.open_workflow(),
                ("o", "a") => self.open_steps("view"),
                ("e", "a") => self.open_steps("edit"),
                ("e", "d") => self.edit_field("input"),
                ("e", "t") => self.edit_field("title"),
                ("e", "c") => self.edit_field("summary"),
                ("y", "d") => copy(&v.task.input, "input"),
                ("y", "c") => copy(&v.task.summary, "summary"),
                _ => Effect::None,
            };
        }
        match key {
            "g" | "o" | "e" | "y" => self.chord = Some(key.to_owned()),
            "esc" | "q" => self.screen = if self.radar.is_some() { Screen::Radar } else { Screen::List },
            "ctrl+c" => {
                if self.connected {
                    self.confirm = Some(("stop".to_owned(), v.task.id));
                }
            }
            "t" => return Effect::Attach(Box::new(v.task.clone())),
            "l" => return self.open_logs(),
            _ => v.scroll(key, width, height),
        }
        Effect::None
    }

    fn open_radar(&mut self) -> Effect {
        self.radar = Some(RadarView::new(&radar::contacts(&self.list)));
        self.screen = Screen::Radar;
        Effect::None
    }

    /// Keys on the radar; `q` goes back rather than quitting.
    pub(super) fn radar_key(&mut self, key: &str) -> Effect {
        let contacts = radar::contacts(&self.list);
        let Some(r) = self.radar.as_mut() else {
            self.screen = Screen::List;
            return Effect::None;
        };
        match r.key(key, &contacts) {
            RadarAction::None => Effect::None,
            RadarAction::Back => {
                self.radar = None;
                self.screen = Screen::List;
                Effect::None
            }
            RadarAction::Open(id) => match self.list.all_tasks.iter().find(|t| t.id == id).cloned() {
                Some(task) => self.show_task_info(task),
                None => Effect::None,
            },
        }
    }

    /// Key dispatch on the list.
    pub(super) fn list_key(&mut self, key: &str) -> Effect {
        if self.search.is_some() {
            return self.search_key(key);
        }
        if self.command.is_some() {
            return self.command_key(key);
        }
        if self.selector.is_some() {
            return self.selector_key(key);
        }
        if self.confirm.is_some() || self.bulk.is_some() {
            return self.confirm_key(key);
        }
        if self.pinned_confirm.is_some() {
            return self.pinned_confirm_key(key);
        }
        if self.list.show_help {
            if key == "ctrl+h" || key == "esc" {
                self.list.show_help = false;
            }
            return Effect::None;
        }
        // A search stays active only through the keys that work it; any
        // other key ends it, then acts as usual.
        if self.list.has_active_search() && !matches!(key, "n" | "N" | "/" | "?") {
            self.list.clear_matches();
            if key == "esc" {
                return Effect::None;
            }
        }
        if self.list.visual.is_some() {
            return self.visual_key(key);
        }
        if let Some(effect) = self.chord_key(key) {
            return effect;
        }
        match key {
            "V" => self.list.start_visual(),
            "q" | "ctrl+c" => {
                self.quitting = true;
                return Effect::Quit;
            }
            "up" | "k" => self.list.move_up(),
            "down" | "j" => self.list.move_down(),
            "G" => self.list.goto_bottom(),
            " " => self.list.toggle_fold(),
            "l" => return self.open_logs(),
            "enter" => return self.open_task_info(),
            "pgdown" | "ctrl+d" => self.list.page_down(),
            "pgup" | "ctrl+u" => self.list.page_up(),
            "M" => self.confirm_for(steps::retry_mergeable, "retry merge"),
            "R" => self.confirm_for(steps::revertable, "revert"),
            "s" => self.confirm_for(|_| true, "stop"),
            "n" | "N" if self.list.has_active_search() => self.list.next_match(key == "N"),
            "n" => self.open_new_task(None),
            "N" => {
                if let Some(t) = self.list.selected() {
                    let blocks = (t.id, t.title.clone());
                    self.open_new_task(Some(blocks));
                }
            }
            "c" => return self.continue_selected(),
            "t" => {
                if let Some(t) = self.list.selected() {
                    return Effect::Attach(Box::new(t.clone()));
                }
            }
            "r" => return self.retry_selected(),
            "p" => self.open_priority(),
            "P" => return self.open_routines(),
            "W" => return self.request_workflows(),
            "D" | "A" => {
                if let Some(t) = self.list.selected()
                    && self.connected
                    && t.worktree
                    && !t.worktree_path.is_empty()
                {
                    if key == "D" && !t.worktree_detached {
                        return Effect::DetachBranch(t.id);
                    }
                    if key == "A" && t.worktree_detached {
                        return Effect::AttachBranch(t.id);
                    }
                }
            }
            "alt+b" => {
                self.list.branch_view = !self.list.branch_view;
                if self.list.branch_view {
                    self.list.show_branch = true;
                }
                self.list.apply_filter();
            }
            "b" => {
                if self.connected && !self.project_path.is_empty() {
                    return Effect::LoadBranches;
                }
            }
            "ctrl+h" => self.list.show_help = !self.list.show_help,
            "ctrl+r" => {
                if self.connected {
                    return Effect::Refresh;
                }
            }
            "/" | "?" => {
                self.search = Some(String::new());
                self.search_forward = key == "/";
            }
            ":" => self.command = Some(String::new()),
            "esc" => self.clear_search(),
            _ => {}
        }
        Effect::None
    }

    fn confirm_for(&mut self, applies: impl Fn(&TaskInfo) -> bool, action: &str) {
        if let Some(t) = self.list.selected()
            && self.connected
            && applies(t)
        {
            self.confirm = Some((action.to_owned(), t.id));
        }
    }

    fn clear_search(&mut self) {
        self.list.clear_matches();
    }

    /// Two-key chords. `Some` when the chord took the key.
    fn chord_key(&mut self, key: &str) -> Option<Effect> {
        if let Some(first) = self.chord.take() {
            let effect = match (first.as_str(), key) {
                ("d", "d") => {
                    self.confirm_for(|_| true, "delete");
                    Effect::None
                }
                ("g", "g") => {
                    self.list.goto_top();
                    Effect::None
                }
                ("z", "M") => {
                    self.list.fold_all(true);
                    Effect::None
                }
                ("z", "R") => {
                    self.list.fold_all(false);
                    Effect::None
                }
                ("z", "a") => {
                    self.list.toggle_fold();
                    Effect::None
                }
                ("z", "o") => {
                    self.list.set_fold(false);
                    Effect::None
                }
                ("z", "c") => {
                    self.list.set_fold(true);
                    Effect::None
                }
                ("z", "O") => {
                    self.list.set_subtree_fold(false);
                    Effect::None
                }
                ("z", "C") => {
                    self.list.set_subtree_fold(true);
                    Effect::None
                }
                ("z", "A") => {
                    self.list.toggle_subtree_fold();
                    Effect::None
                }
                ("z", "x") => {
                    self.list.reset_folds();
                    Effect::None
                }
                ("z", "j") => {
                    self.list.next_parent(true);
                    Effect::None
                }
                ("z", "k") => {
                    self.list.next_parent(false);
                    Effect::None
                }
                ("[", "z") => {
                    self.list.goto_parent();
                    Effect::None
                }
                ("]", "z") => {
                    self.list.goto_subtree_end();
                    Effect::None
                }
                ("o", "w") => self.open_workflow(),
                ("o", "a") => self.open_steps("view"),
                ("e", "a") => self.open_steps("edit"),
                ("e", "d") => self.edit_field("input"),
                ("e", "t") => self.edit_field("title"),
                ("e", "c") => self.edit_field("summary"),
                _ => Effect::None,
            };
            return Some(effect);
        }
        if matches!(key, "d" | "g" | "o" | "e" | "z" | "[" | "]") {
            self.chord = Some(key.to_owned());
            return Some(Effect::None);
        }
        None
    }

    fn edit_field(&self, field: &'static str) -> Effect {
        let Some(t) = self.shown_task() else {
            return Effect::None;
        };
        let value = match field {
            "input" => t.input.clone(),
            "title" => t.title.clone(),
            _ => t.summary.clone(),
        };
        Effect::EditField { task_id: t.id, field, value }
    }

    /// `ow`: a task with a submitted definition loads it;
    /// any other shows a status message.
    fn open_workflow(&mut self) -> Effect {
        if !self.connected {
            return Effect::None;
        }
        let Some(task) = self.shown_task() else {
            return Effect::None;
        };
        if !config::submitted::is_dynamic_name(&task.workflow) {
            self.set_status("task has no dynamic workflow", 3);
            return Effect::None;
        }
        Effect::LoadWorkflow { task_id: task.id, name: task.workflow.clone() }
    }

    /// Confirmation prompts.
    pub(super) fn confirm_key(&mut self, key: &str) -> Effect {
        if let Some(bulk) = self.bulk.take() {
            match key {
                "y" => {
                    self.list.end_visual();
                    return Effect::Bulk { action: bulk.action, ids: bulk.ids, skipped: bulk.skipped };
                }
                "n" | "esc" => {}
                _ => self.bulk = Some(bulk),
            }
            return Effect::None;
        }
        match key {
            "y" => match self.confirm.take() {
                Some((action, task_id)) => Effect::Confirmed { action, task_id },
                None => Effect::None,
            },
            "n" | "esc" => {
                self.confirm = None;
                Effect::None
            }
            _ => Effect::None,
        }
    }

    /// Search input.
    fn search_key(&mut self, key: &str) -> Effect {
        let Some(query) = self.search.as_mut() else {
            return Effect::None;
        };
        match key {
            "esc" => {
                self.search = None;
                self.search_history.reset();
            }
            "enter" => {
                let query = std::mem::take(query);
                self.search = None;
                self.search_history.push(&query);
                if !query.is_empty() {
                    self.list.search_and_jump(&query, self.search_forward);
                }
            }
            "up" | "ctrl+p" => {
                if let Some(e) = self.search_history.up(query) {
                    *query = e;
                }
            }
            "down" | "ctrl+n" => {
                if let Some(e) = self.search_history.down() {
                    *query = e;
                }
            }
            "ctrl+w" | "backspace" => {
                if key == "ctrl+w" {
                    *query = delete_word_backward(query);
                } else {
                    query.pop();
                }
                if query.is_empty() {
                    self.search = None;
                }
            }
            _ => {
                if let Some(c) = printable(key) {
                    query.push(c);
                }
            }
        }
        Effect::None
    }

    /// Command input.
    fn command_key(&mut self, key: &str) -> Effect {
        let Some(input) = self.command.as_mut() else {
            return Effect::None;
        };
        match key {
            "esc" => {
                self.command = None;
                self.command_history.reset();
            }
            "enter" => {
                let input = std::mem::take(input);
                self.command = None;
                self.command_history.push(&input);
                return self.execute_command(&input);
            }
            "tab" => {
                let current = input.clone();
                if let Some(done) = self.complete_command(&current) {
                    self.command = Some(done);
                }
            }
            "up" | "ctrl+p" => {
                if let Some(e) = self.command_history.up(input) {
                    *input = e;
                }
            }
            "down" | "ctrl+n" => {
                if let Some(e) = self.command_history.down() {
                    *input = e;
                }
            }
            "ctrl+w" | "backspace" => {
                if key == "ctrl+w" {
                    *input = delete_word_backward(input);
                } else {
                    input.pop();
                }
                if input.is_empty() {
                    self.command = None;
                }
            }
            _ => {
                if let Some(c) = printable(key) {
                    input.push(c);
                }
            }
        }
        Effect::None
    }

    /// Runs an entered command line.
    fn execute_command(&mut self, input: &str) -> Effect {
        let input = input.trim();
        if input.is_empty() {
            return Effect::None;
        }
        if QUIT_COMMANDS.contains(&input) {
            self.quitting = true;
            return Effect::Quit;
        }
        if let Ok(n) = input.parse::<i64>()
            && n > 0
        {
            self.list.goto_index(usize::try_from(n - 1).unwrap_or(usize::MAX));
            return Effect::None;
        }
        if let Some(arg) = run_command_arg(input, "RunTask") {
            return self.run_task_command(arg);
        }
        if let Some(arg) = run_command_arg(input, "RunRoutine") {
            return self.run_routine_command(arg);
        }
        if input == "radar" {
            return self.open_radar();
        }
        if let Some((verb, args)) = verbs::split(input) {
            return self.verb_command(verb, args);
        }
        if let Some(arg) = input.strip_prefix("set ") {
            let arg = arg.trim();
            if self.set_option(arg) {
                return Effect::None;
            }
            if !arg.is_empty() {
                self.fail(format!("unknown option: {arg}"));
                return Effect::None;
            }
        }
        if input == "noh" || input == "nohlsearch" {
            self.clear_search();
            return Effect::None;
        }
        self.fail(format!("unknown command: {input}"));
        Effect::None
    }

    /// `:set`: `x` on, `nox` off, `x!` or `invx` toggles; false when the
    /// option is not known.
    pub(super) fn set_option(&mut self, arg: &str) -> bool {
        let (name, value): (&str, Option<bool>) = if let Some(n) = arg.strip_suffix('!') {
            (n, None)
        } else if let Some(n) = arg.strip_prefix("inv").filter(|n| is_bool_option(n)) {
            (n, None)
        } else if let Some(n) = arg.strip_prefix("no").filter(|n| is_bool_option(n)) {
            (n, Some(false))
        } else {
            (arg, Some(true))
        };
        if !is_bool_option(name) {
            return false;
        }
        if name == "animation" {
            self.anim.option = value.unwrap_or(!self.anim.option);
            self.sortie = None;
            return true;
        }
        let l = &mut self.list;
        let slot = match name {
            "number" => &mut l.show_line_numbers,
            "finished" => &mut l.show_finished,
            "branch" => &mut l.show_branch,
            "target" => &mut l.show_target,
            "activity" => &mut l.show_activity,
            "priority" => &mut l.show_priority,
            "project" => &mut l.show_project,
            "status" => &mut l.show_status,
            "step" => &mut l.show_step,
            "age" => &mut l.show_age,
            _ => &mut l.branch_view,
        };
        *slot = value.unwrap_or(!*slot);
        if name == "branchview" && l.branch_view {
            l.show_branch = true;
        }
        l.apply_filter();
        true
    }

    /// Search keys while a help overlay of `groups` shows; false for a key
    /// left to scrolling and the screen's close keys.
    pub(super) fn help_search_key(&mut self, key: &str, groups: &[help::Group]) -> bool {
        if key == "ctrl+h" {
            return false;
        }
        let search = &mut self.help_search;
        if let Some((input, forward)) = search.prompt.as_mut() {
            match key {
                "esc" => search.prompt = None,
                "enter" => {
                    let (query, forward) = (std::mem::take(input), *forward);
                    search.prompt = None;
                    if !query.is_empty() {
                        search.found = help::Found::new(groups, query, forward, self.help_top);
                        self.show_help_match(groups);
                    }
                }
                "backspace" | "ctrl+w" => {
                    if key == "ctrl+w" {
                        *input = delete_word_backward(input);
                    } else {
                        input.pop();
                    }
                    if input.is_empty() {
                        search.prompt = None;
                    }
                }
                _ => {
                    if let Some(c) = printable(key) {
                        input.push(c);
                    }
                }
            }
            return true;
        }
        match key {
            "/" | "?" => search.prompt = Some((String::new(), key == "/")),
            "n" | "N" => {
                if let Some(f) = search.found.as_mut() {
                    f.step(key == "n");
                    self.show_help_match(groups);
                }
            }
            "esc" if search.found.is_some() => search.found = None,
            _ => return false,
        }
        true
    }

    /// Scrolls the help overlay to its search's current match.
    fn show_help_match(&mut self, groups: &[help::Group]) {
        if let Some(f) = &self.help_search.found {
            self.help_top = f.top(help::body_len(groups), help::rows(self.height));
        }
    }
}
