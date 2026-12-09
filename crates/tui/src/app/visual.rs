//! Visual mode on the list: a range of tasks and one bulk action on them.

use super::{App, Effect, steps};
use proto::task::TaskInfo;
use proto::wire::Request;

/// An action visual mode runs on every eligible selected task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BulkAction {
    Delete,
    Stop,
    Retry,
    RetryMerge,
    Revert,
    Priority(String),
}

impl BulkAction {
    /// Whether the action applies to `t`. Stop and revert also check what
    /// the daemon requires, so a range's idle or commitless tasks are
    /// skipped rather than reported as failures.
    pub(crate) fn applies(&self, t: &TaskInfo) -> bool {
        match self {
            BulkAction::Delete | BulkAction::Priority(_) => true,
            BulkAction::Stop => t.status != "pending" && !crate::list::is_terminal(&t.status),
            BulkAction::Retry => steps::retryable(t),
            BulkAction::RetryMerge => steps::retry_mergeable(t),
            BulkAction::Revert => steps::revertable(t) && !t.commits.is_empty(),
        }
    }

    /// The action as the prompt and `nothing to <name>` name it.
    pub(crate) fn name(&self) -> String {
        match self {
            BulkAction::Delete => "delete".to_owned(),
            BulkAction::Stop => "stop".to_owned(),
            BulkAction::Retry => "retry".to_owned(),
            BulkAction::RetryMerge => "retry merge".to_owned(),
            BulkAction::Revert => "revert".to_owned(),
            BulkAction::Priority(p) => format!("set priority {p} on"),
        }
    }

    /// The daemon request for task `id`; a retry starts from the first step.
    pub(crate) fn request(&self, id: i64) -> Request {
        match self {
            BulkAction::Delete => Request::DeleteTask { task_id: id },
            BulkAction::Stop => Request::StopTask { task_id: id },
            BulkAction::Retry => Request::RetryTask { task_id: id, step_name: String::new(), resume: false },
            BulkAction::RetryMerge => Request::RetryMerge { task_id: id },
            BulkAction::Revert => Request::RevertTask { task_id: id },
            BulkAction::Priority(p) => Request::UpdatePriority { task_id: id, priority: p.clone() },
        }
    }

    /// The summary's lead.
    fn done(&self) -> String {
        match self {
            BulkAction::Delete => "Deleted".to_owned(),
            BulkAction::Stop => "Stopped".to_owned(),
            BulkAction::Retry => "Retried".to_owned(),
            BulkAction::RetryMerge => "Retried merge of".to_owned(),
            BulkAction::Revert => "Reverted".to_owned(),
            BulkAction::Priority(p) => format!("Set priority {p} on"),
        }
    }
}

/// A batch waiting for its confirmation.
pub(crate) struct Bulk {
    pub(crate) action: BulkAction,
    pub(crate) ids: Vec<i64>,
    pub(crate) skipped: usize,
}

impl App {
    /// Keys in visual mode: motions, the bulk actions, and `V`/`esc` to
    /// leave. Every other key is ignored.
    pub(super) fn visual_key(&mut self, key: &str) -> Effect {
        if let Some(first) = self.chord.take() {
            if first == "g" && key == "g" {
                self.list.goto_top();
            }
            return Effect::None;
        }
        match key {
            "V" | "esc" => self.list.end_visual(),
            "up" | "k" => self.list.move_up(),
            "down" | "j" => self.list.move_down(),
            "G" => self.list.goto_bottom(),
            "g" => self.chord = Some(key.to_owned()),
            "pgdown" | "ctrl+d" => self.list.page_down(),
            "pgup" | "ctrl+u" => self.list.page_up(),
            // The second `d` of `dd` lands on the prompt, which swallows it.
            "d" => self.start_bulk(BulkAction::Delete),
            "s" => self.start_bulk(BulkAction::Stop),
            "r" => self.start_bulk(BulkAction::Retry),
            "M" => self.start_bulk(BulkAction::RetryMerge),
            "R" => self.start_bulk(BulkAction::Revert),
            "p" => self.open_priority(),
            _ => {}
        }
        Effect::None
    }

    /// Asks to run `action` on the eligible selected tasks, or says there
    /// is nothing to run it on.
    pub(super) fn start_bulk(&mut self, action: BulkAction) {
        if !self.connected {
            return;
        }
        let selected = self.list.visual_tasks();
        let total = selected.len();
        let ids: Vec<i64> = selected.into_iter().filter(|t| action.applies(t)).map(|t| t.id).collect();
        if ids.is_empty() {
            self.set_status(&format!("nothing to {}", action.name()), 4);
            return;
        }
        let skipped = total - ids.len();
        self.bulk = Some(Bulk { action, ids, skipped });
    }

    /// A batch ran: applies each result and shows the summary,
    /// as an error when any request failed.
    pub(crate) fn bulk_done(
        &mut self,
        action: &BulkAction,
        skipped: usize,
        results: Vec<(i64, Result<Option<TaskInfo>, String>)>,
    ) {
        let mut ok = 0;
        let mut failed = Vec::new();
        for (id, result) in results {
            match result {
                Ok(t) => {
                    ok += 1;
                    if *action == BulkAction::Delete {
                        self.task_deleted(id);
                    } else if let Some(t) = t {
                        self.task_updated(t);
                    }
                }
                Err(e) => failed.push(format!("#{id}: {e}")),
            }
        }
        let mut message = format!("{} {ok}", action.done());
        if skipped > 0 {
            message.push_str(&format!(", skipped {skipped}"));
        }
        if failed.is_empty() {
            self.set_status(&message, 4);
        } else {
            message.push_str(&format!(", {} failed: {}", failed.len(), failed.join("; ")));
            self.fail(message);
        }
    }
}
