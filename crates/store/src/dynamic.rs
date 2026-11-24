//! Workflow definitions submitted with a task. The text is
//! kept as submitted, beside the compiled version the task runs.

use crate::tasks::{NewTask, Task, create_task_in, get_task};
use crate::{Store, StoreError};
use rusqlite::{OptionalExtension, params};

/// The state a replacement was checked against; the replacement applies
/// only while the task is still in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplaceGuard {
    /// The task has not started: `pending` at step 0 with no step records.
    NotStarted,
    /// The task started: its status, step index and current step are
    /// unchanged.
    Started {
        status: String,
        step_index: i64,
        current_step: String,
    },
}

/// The workflow name of a task running its own definition.
pub fn dynamic_name(task_id: i64) -> String {
    format!("dynamic:{task_id}")
}

impl Store {
    /// Inserts a task with its own definition `yaml`, compiled as
    /// `workflow_version`, in one transaction. The task's workflow is
    /// `dynamic:<id>`.
    pub async fn create_dynamic_task(&self, new: NewTask, yaml: String) -> Result<Task, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let id = create_task_in(&tx, &new)?;
            tx.execute("UPDATE tasks SET workflow = ?1 WHERE id = ?2", params![dynamic_name(id), id])?;
            tx.execute("INSERT INTO dynamic_workflows (task_id, yaml) VALUES (?1, ?2)", params![id, yaml])?;
            let task = get_task(&tx, id)?;
            tx.commit()?;
            Ok(task)
        })
        .await
    }

    /// The definition `task_id` was created or last edited with, if any.
    pub async fn dynamic_workflow(&self, task_id: i64) -> Result<Option<String>, StoreError> {
        self.call(move |conn| {
            Ok(conn
                .query_row("SELECT yaml FROM dynamic_workflows WHERE task_id = ?1", [task_id], |r| r.get(0))
                .optional()?)
        })
        .await
    }

    /// Replaces the definition of a task still running its own, while the
    /// task is in the state `guard` describes. `false` when it is not.
    pub async fn replace_dynamic_workflow(
        &self,
        task_id: i64,
        yaml: String,
        version: i64,
        guard: ReplaceGuard,
    ) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let task = get_task(&tx, task_id)?;
            let own = task.workflow == dynamic_name(task_id);
            let holds = match &guard {
                ReplaceGuard::NotStarted => {
                    let steps: i64 =
                        tx.query_row("SELECT COUNT(*) FROM task_steps WHERE task_id = ?1", [task_id], |r| r.get(0))?;
                    task.status.as_str() == "pending" && task.step_index == 0 && steps == 0
                }
                ReplaceGuard::Started {
                    status,
                    step_index,
                    current_step,
                } => task.status.as_str() == status && task.step_index == *step_index && &task.current_step == current_step,
            };
            if !own || !holds {
                return Ok(false);
            }
            tx.execute("UPDATE dynamic_workflows SET yaml = ?1 WHERE task_id = ?2", params![yaml, task_id])?;
            tx.execute("UPDATE tasks SET workflow_version = ?1 WHERE id = ?2", params![version, task_id])?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Moves the cursor of a task to `index` and `step` only while it still
    /// runs definition `version`, so an edit racing the move is either seen
    /// by the engine or rejected for resubmission. `false` when the definition changed.
    pub async fn enter_dynamic_step(&self, id: i64, index: i64, step: String, version: i64) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "UPDATE tasks SET step_index = ?1, current_step = ?2 WHERE id = ?3 AND workflow_version = ?4",
                params![index, step, id, version],
            )?;
            Ok(n > 0)
        })
        .await
    }
}
