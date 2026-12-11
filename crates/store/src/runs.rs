//! What the engine writes while it runs a task: workflow snapshots, claims,
//! status writes, the step cursor, step records and the slug and branch
//! claim.

use crate::tasks::{TASK_COLUMNS, Task, fill_lists, get_task, scan_task, time_text};
use crate::{Store, StoreError};
use domain::task::{Priority, Status, render_branch, suffixed_slug, worktree_dir_name};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

/// How many suffixed candidates a slug claim tries before giving up.
const MAX_SLUG_CANDIDATES: u32 = 10_000;

/// Scheduling rank of a stored priority; unknown values sort as `medium`.
fn priority_rank(p: &str) -> u8 {
    match Priority::parse(p) {
        Some(Priority::Urgent) => 0,
        Some(Priority::High) => 1,
        Some(Priority::Low) => 3,
        Some(Priority::Medium) | None => 2,
    }
}

fn claimable(conn: &Connection, now: Timestamp) -> Result<Vec<Task>, StoreError> {
    let sql = format!(
        "SELECT {TASK_COLUMNS} FROM tasks t WHERE status = 'pending' AND NOT EXISTS (\
         SELECT 1 FROM task_dependencies d JOIN tasks b ON b.id = d.blocked_by \
         WHERE d.task_id = t.id AND b.status != 'completed')"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut tasks: Vec<Task> = stmt
        .query_map([], scan_task)?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|t| t.not_before.is_none_or(|nb| nb <= now))
        .collect();
    for task in &mut tasks {
        fill_lists(conn, task)?;
    }
    tasks.sort_by(|a, b| {
        (priority_rank(&a.priority), a.created_at, a.id).cmp(&(priority_rank(&b.priority), b.created_at, b.id))
    });
    Ok(tasks)
}

/// An ordinary guarded status write. Returns
/// whether the write was allowed.
fn write_status(conn: &mut Connection, id: i64, to: Status, error: Option<&str>) -> Result<bool, StoreError> {
    let tx = conn.transaction()?;
    let current: String = tx.query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))?;
    let allowed = Status::parse(&current).is_some_and(|from| from.can_move_to(to));
    if allowed {
        let completed_at = to.is_terminal().then(|| time_text(Timestamp::now()));
        tx.execute(
            "UPDATE tasks SET status = ?1, hibernated_at = NULL, \
             completed_at = COALESCE(?2, completed_at), \
             error_message = COALESCE(?3, error_message) WHERE id = ?4",
            params![to.as_str(), completed_at, error, id],
        )?;
    }
    tx.commit()?;
    Ok(allowed)
}

/// Whether another task in the project holds `slug` or the worktree
/// directory `dir`. `dir` is `None` when the branch does not
/// vary with the slug.
fn held(conn: &Connection, task: &Task, slug: &str, dir: Option<&str>) -> Result<bool, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT slug, branch FROM tasks WHERE project_id = ?1 AND id != ?2 AND \
         (status NOT IN ('completed', 'failed') OR (worktree = 1 AND worktree_path != ''))",
    )?;
    let rows = stmt
        .query_map(params![task.project_id, task.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().any(|(other_slug, other_branch)| {
        let slug_taken = !slug.is_empty() && other_slug.eq_ignore_ascii_case(slug);
        let dir_taken = dir.is_some_and(|d| {
            !other_branch.is_empty() && worktree_dir_name(other_branch).eq_ignore_ascii_case(d)
        });
        slug_taken || dir_taken
    }))
}

fn claim_identity(conn: &mut Connection, id: i64, project_template: &str, refined: Option<(String, String)>) -> Result<Task, StoreError> {
    let tx = conn.transaction()?;
    if let Some((title, slug)) = refined {
        tx.execute("UPDATE tasks SET title = ?1, slug = ?2 WHERE id = ?3", params![title, slug, id])?;
    }
    let task = get_task(&tx, id)?;
    let branch_for = |slug: &str| -> String {
        if !task.worktree {
            String::new()
        } else if !task.checkout_branch.is_empty() {
            task.checkout_branch.clone()
        } else {
            render_branch(&task.branch_name, project_template, task.id, slug, &task.title)
        }
    };
    // A branch that comes out the same for every slug is written as given.
    let varies = branch_for("a") != branch_for("b");
    let mut chosen = (task.slug.clone(), branch_for(&task.slug));
    if !task.slug.is_empty() {
        for n in 1..=MAX_SLUG_CANDIDATES {
            let slug = if n == 1 { task.slug.clone() } else { suffixed_slug(&task.slug, n) };
            let branch = branch_for(&slug);
            let dir = varies.then(|| worktree_dir_name(&branch));
            if !held(&tx, &task, &slug, dir.as_deref())? {
                chosen = (slug, branch);
                break;
            }
        }
    }
    tx.execute(
        "UPDATE tasks SET slug = ?1, branch = ?2 WHERE id = ?3",
        params![chosen.0, chosen.1, id],
    )?;
    let task = get_task(&tx, id)?;
    tx.commit()?;
    Ok(task)
}

/// The counter a scheduled retry raises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryCount {
    /// A quota wait counts nothing.
    None,
    /// `step_attempts`, for any other failure.
    Attempt,
}

/// One step record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRow {
    pub status: String,
    pub output: String,
    pub completed_at: Option<Timestamp>,
}

impl Store {
    /// Adds blocked-by edges; an existing edge is a no-op.
    pub async fn add_dependencies(&self, task_id: i64, blockers: Vec<i64>) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            for b in blockers {
                tx.execute(
                    "INSERT OR IGNORE INTO task_dependencies (task_id, blocked_by) VALUES (?1, ?2)",
                    params![task_id, b],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// A task's step records by name.
    pub async fn step_rows(&self, task_id: i64) -> Result<BTreeMap<String, StepRow>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT step_name, status, output, completed_at FROM task_steps WHERE task_id = ?1",
            )?;
            let rows = stmt
                .query_map([task_id], |r| {
                    let completed: Option<String> = r.get(3)?;
                    Ok((
                        r.get::<_, String>(0)?,
                        StepRow {
                            status: r.get(1)?,
                            output: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                            completed_at: crate::tasks::opt_time(completed)?,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Stores a workflow definition once and returns its ID.
    pub async fn save_workflow_version(&self, definition: String) -> Result<i64, StoreError> {
        self.call(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO workflow_versions (definition) VALUES (?1)",
                [&definition],
            )?;
            Ok(conn.query_row(
                "SELECT id FROM workflow_versions WHERE definition = ?1",
                [&definition],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// The stored definition with `id`.
    pub async fn workflow_version(&self, id: i64) -> Result<String, StoreError> {
        self.call(move |conn| {
            Ok(conn.query_row("SELECT definition FROM workflow_versions WHERE id = ?1", [id], |r| r.get(0))?)
        })
        .await
    }

    /// `pending` tasks whose not-before time has passed and whose blockers
    /// are all `completed`, in start order.
    pub async fn claimable(&self, now: Timestamp) -> Result<Vec<Task>, StoreError> {
        self.call(move |conn| claimable(conn, now)).await
    }

    /// The active no-worktree tasks of `project_id` other than `except`,
    /// oldest first, as `(id, status)`: the tasks holding the project root.
    /// `pending`, `init` and terminal tasks hold nothing.
    pub async fn root_holders(&self, project_id: i64, except: i64) -> Result<Vec<(i64, String)>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, status FROM tasks WHERE project_id = ?1 AND id != ?2 AND worktree = 0 \
                 AND status NOT IN ('pending', 'init', 'completed', 'failed', 'merge-failed') ORDER BY id",
            )?;
            let rows = stmt
                .query_map(params![project_id, except], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Moves a `pending` task to `running`, stamping the first start time;
    /// false when it was no longer pending.
    pub async fn claim(&self, id: i64) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "UPDATE tasks SET status = 'running', hibernated_at = NULL, \
                 started_at = COALESCE(started_at, ?1) WHERE id = ?2 AND status = 'pending'",
                params![time_text(Timestamp::now()), id],
            )?;
            Ok(n > 0)
        })
        .await
    }

    /// A guarded status write; false when the transition is not allowed.
    pub async fn set_status(&self, id: i64, to: Status) -> Result<bool, StoreError> {
        self.call(move |conn| write_status(conn, id, to, None)).await
    }

    /// Fails a task with `message`. Guarded like
    /// [`Store::set_status`].
    pub async fn fail_task(&self, id: i64, message: String) -> Result<bool, StoreError> {
        self.call(move |conn| write_status(conn, id, Status::Failed, Some(&message)))
            .await
    }

    /// Marks a task `merge-failed` with `message`. Guarded like
    /// [`Store::set_status`].
    pub async fn merge_failed(&self, id: i64, message: String) -> Result<bool, StoreError> {
        self.call(move |conn| write_status(conn, id, Status::MergeFailed, Some(&message)))
            .await
    }

    /// Writes a status together with its detail as the error message, an
    /// empty detail clearing it. Guarded like
    /// [`Store::set_status`].
    pub async fn set_status_detail(&self, id: i64, to: Status, detail: String) -> Result<bool, StoreError> {
        self.call(move |conn| write_status(conn, id, to, Some(&detail))).await
    }

    /// Moves a `merge-failed` task to `finalizing` and clears its error, as
    /// one compare-and-set. False when the
    /// task was no longer `merge-failed`.
    pub async fn start_merge_retry(&self, id: i64) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "UPDATE tasks SET status = 'finalizing', error_message = '', hibernated_at = NULL \
                 WHERE id = ?1 AND status = 'merge-failed'",
                [id],
            )?;
            Ok(n > 0)
        })
        .await
    }

    /// The resume reset of startup recovery: every `running` or
    /// `summarizing_step` task returns to `pending` at the same step, with its error and completion
    /// time cleared. An `init` task moves to `pending` too; its identity
    /// refinement does not run again, so the provisional title and slug
    /// stay.
    pub async fn resume_reset(&self) -> Result<usize, StoreError> {
        self.call(|conn| {
            let running = conn.execute(
                "UPDATE tasks SET status = 'pending', hibernated_at = NULL, \
                 error_message = '', completed_at = NULL \
                 WHERE status IN ('running', 'summarizing_step')",
                [],
            )?;
            let init = conn.execute("UPDATE tasks SET status = 'pending' WHERE status = 'init'", [])?;
            Ok(running.saturating_add(init))
        })
        .await
    }

    /// Tasks a crash or shutdown left in finalization, whose run restarts
    /// at daemon start.
    pub async fn finalization_in_flight(&self) -> Result<Vec<i64>, StoreError> {
        self.call(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM tasks \
                 WHERE status IN ('finalizing', 'summarizing', 'merge-blocked', 'resolving-conflicts') \
                 ORDER BY id",
            )?;
            let ids = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
            Ok(ids)
        })
        .await
    }

    /// The resume reset for one task, used when a run is interrupted by
    /// shutdown.
    pub async fn resume_reset_task(&self, id: i64) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "UPDATE tasks SET status = 'pending', hibernated_at = NULL \
                 WHERE id = ?1 AND status IN ('running', 'summarizing_step')",
                [id],
            )?;
            Ok(n > 0)
        })
        .await
    }

    /// Records an error message without changing the task's status.
    pub async fn set_error_message(&self, id: i64, message: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute("UPDATE tasks SET error_message = ?1 WHERE id = ?2", params![message, id])?;
            Ok(())
        })
        .await
    }

    /// Records the failure class of this attempt; empty clears it.
    pub async fn set_failure_class(&self, id: i64, class: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute("UPDATE tasks SET last_failure_class = ?1 WHERE id = ?2", params![class, id])?;
            Ok(())
        })
        .await
    }

    /// Puts a `running` or `summarizing_step` task back to `pending` at the
    /// same step, claimable from `not_before`, with the failure's class and
    /// message. `count` names the
    /// counter the retry raises. Reports whether the row was written.
    pub async fn schedule_retry(&self, id: i64, not_before: Timestamp, class: String, count: RetryCount, message: String) -> Result<bool, StoreError> {
        let bump = match count {
            RetryCount::None => "",
            RetryCount::Attempt => ", step_attempts = step_attempts + 1",
        };
        self.call(move |conn| {
            let n = conn.execute(
                &format!(
                    "UPDATE tasks SET status = 'pending', hibernated_at = NULL, not_before = ?1, \
                     error_message = ?2, last_failure_class = ?3, completed_at = NULL{bump} \
                     WHERE id = ?4 AND status IN ('running', 'summarizing_step')"
                ),
                params![time_text(not_before), message, class, id],
            )?;
            Ok(n > 0)
        })
        .await
    }

    /// Counts one restore of a `tmux` task's session as an attempt of its
    /// step; returns the new count, or `None` when the task is
    /// not at `tmux`.
    pub async fn increment_tmux_step_attempts(&self, id: i64) -> Result<Option<i64>, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let n = tx.execute(
                "UPDATE tasks SET step_attempts = step_attempts + 1 WHERE id = ?1 AND status = ?2",
                params![id, Status::Tmux.as_str()],
            )?;
            let attempts = if n == 0 {
                None
            } else {
                Some(tx.query_row("SELECT step_attempts FROM tasks WHERE id = ?1", [id], |r| r.get(0))?)
            };
            tx.commit()?;
            Ok(attempts)
        })
        .await
    }

    /// Clears the retry state once a step succeeds.
    pub async fn reset_step_attempts(&self, id: i64) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE tasks SET step_attempts = 0, timeout_attempts = 0, \
                 last_failure_class = '', error_message = '' WHERE id = ?1",
                [id],
            )?;
            Ok(())
        })
        .await
    }

    /// Fails every `pending` or `init` task transitively blocked by the
    /// `failed` task `blocker`, each with `blocker task #<id> failed`
    /// naming the blocker one level up; returns their IDs.
    pub async fn fail_dependents(&self, blocker: i64) -> Result<Vec<i64>, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let status: Option<String> = tx
                .query_row("SELECT status FROM tasks WHERE id = ?1", [blocker], |r| r.get(0))
                .optional()?;
            if status.as_deref() != Some(Status::Failed.as_str()) {
                return Ok(Vec::new());
            }
            let now = time_text(Timestamp::now());
            let mut visited = std::collections::BTreeSet::from([blocker]);
            let mut queue = std::collections::VecDeque::from([blocker]);
            let mut failed = Vec::new();
            while let Some(current) = queue.pop_front() {
                let deps = {
                    let mut stmt = tx.prepare_cached(
                        "SELECT d.task_id, t.status FROM task_dependencies d \
                         JOIN tasks t ON t.id = d.task_id WHERE d.blocked_by = ?1",
                    )?;
                    stmt.query_map([current], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?
                };
                for (id, status) in deps {
                    if !visited.insert(id) {
                        continue;
                    }
                    if !matches!(Status::parse(&status), Some(Status::Pending | Status::Init)) {
                        continue;
                    }
                    tx.execute(
                        "UPDATE tasks SET status = 'failed', hibernated_at = NULL, \
                         error_message = ?1, completed_at = ?2 WHERE id = ?3",
                        params![format!("blocker task #{current} failed"), now, id],
                    )?;
                    failed.push(id);
                    queue.push_back(id);
                }
            }
            tx.commit()?;
            Ok(failed)
        })
        .await
    }

    /// Persists the step cursor.
    pub async fn set_cursor(&self, id: i64, index: i64, step: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE tasks SET step_index = ?1, current_step = ?2 WHERE id = ?3",
                params![index, step, id],
            )?;
            Ok(())
        })
        .await
    }

    /// Persists the loop counter.
    pub async fn set_loop_iteration(&self, id: i64, iteration: i64) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute("UPDATE tasks SET loop_iteration = ?1 WHERE id = ?2", params![iteration, id])?;
            Ok(())
        })
        .await
    }

    /// Resets a task for a retry: back to
    /// `pending` at `step_index` with the loop counter, current step, error
    /// and timestamps cleared, not-before included. `None`
    /// deletes every step record; otherwise the records of the named steps.
    /// `sessions` names the headless sessions it discards.
    pub async fn reset_for_retry(
        &self,
        id: i64,
        step_index: i64,
        drop_steps: Option<Vec<String>>,
        sessions: crate::DropSessions,
    ) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE tasks SET status = 'pending', step_index = ?1, loop_iteration = 0, \
                 current_step = '', error_message = '', started_at = NULL, completed_at = NULL, \
                 hibernated_at = NULL, not_before = NULL, step_attempts = 0, timeout_attempts = 0, \
                 last_failure_class = '' WHERE id = ?2",
                params![step_index, id],
            )?;
            match drop_steps {
                None => {
                    tx.execute("DELETE FROM task_steps WHERE task_id = ?1", [id])?;
                    crate::passes::end_running(&tx, id, None)?;
                }
                Some(names) => {
                    for name in names {
                        tx.execute(
                            "DELETE FROM task_steps WHERE task_id = ?1 AND step_name = ?2",
                            params![id, name],
                        )?;
                        crate::passes::end_running(&tx, id, Some(name.as_str()))?;
                    }
                }
            }
            crate::sessions::discard(&tx, id, &sessions)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Resets a terminal task to run `workflow` from its first step: back
    /// to `pending` with every step record and headless session gone.
    /// `version` is the new workflow's stored definition, or `None` when the
    /// name does not resolve, so the run reports it; the task's
    /// `workflow_overlay` is cleared because that definition lacks it. A
    /// non-empty `input` replaces the task's input.
    pub async fn reset_for_continue(
        &self,
        id: i64,
        workflow: String,
        version: Option<i64>,
        input: String,
    ) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE tasks SET status = 'pending', workflow = ?1, workflow_version = ?2, workflow_overlay = NULL, \
                 step_index = 0, current_step = '', loop_iteration = 0, error_message = '', \
                 started_at = NULL, completed_at = NULL, hibernated_at = NULL, not_before = NULL, \
                 step_attempts = 0, timeout_attempts = 0, last_failure_class = '' WHERE id = ?3",
                params![workflow, version, id],
            )?;
            if !input.is_empty() {
                tx.execute("UPDATE tasks SET input = ?1 WHERE id = ?2", params![input, id])?;
            }
            tx.execute("DELETE FROM task_steps WHERE task_id = ?1", [id])?;
            crate::passes::end_running(&tx, id, None)?;
            crate::sessions::discard(&tx, id, &crate::DropSessions::All)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Resets a failed task to re-run from its cursor: back to
    /// `pending` at the same `step_index`, with every step record and
    /// headless session gone, so earlier outputs are lost.
    pub async fn reset_at_cursor(&self, id: i64) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE tasks SET status = 'pending', current_step = '', error_message = '', \
                 started_at = NULL, completed_at = NULL, hibernated_at = NULL, not_before = NULL, \
                 step_attempts = 0, timeout_attempts = 0, last_failure_class = '' WHERE id = ?1",
                [id],
            )?;
            tx.execute("DELETE FROM task_steps WHERE task_id = ?1", [id])?;
            crate::passes::end_running(&tx, id, None)?;
            crate::sessions::discard(&tx, id, &crate::DropSessions::All)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Records the task's working directory.
    pub async fn set_worktree_path(&self, id: i64, path: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute("UPDATE tasks SET worktree_path = ?1 WHERE id = ?2", params![path, id])?;
            Ok(())
        })
        .await
    }

    /// Records whether the task's worktree is on a detached HEAD.
    pub async fn set_worktree_detached(&self, id: i64, detached: bool) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE tasks SET worktree_detached = ?1 WHERE id = ?2",
                params![detached, id],
            )?;
            Ok(())
        })
        .await
    }

    /// Records the branch a worktree was created on.
    pub async fn set_branch(&self, id: i64, branch: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute("UPDATE tasks SET branch = ?1 WHERE id = ?2", params![branch, id])?;
            Ok(())
        })
        .await
    }

    /// Records the branch a follow-up merges into, as decided from its origin; an empty branch
    /// clears it.
    pub async fn set_follow_up_target(&self, id: i64, branch: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            let marked = !branch.is_empty();
            conn.execute(
                "UPDATE tasks SET target_branch = ?1, target_from_follow_up = ?2 WHERE id = ?3",
                params![branch, marked, id],
            )?;
            Ok(())
        })
        .await
    }

    /// Claims a free slug and branch together and
    /// returns the task as stored.
    pub async fn claim_identity(&self, id: i64, project_template: String) -> Result<Task, StoreError> {
        self.call(move |conn| claim_identity(conn, id, &project_template, None)).await
    }

    /// Writes a refined title and slug, then claims a free slug and branch
    /// from them, all in one transaction.
    pub async fn refine_identity(&self, id: i64, title: String, slug: String, project_template: String) -> Result<Task, StoreError> {
        self.call(move |conn| claim_identity(conn, id, &project_template, Some((title, slug)))).await
    }

    /// Starts a step: its record is replaced by a `running` one with no
    /// output.
    pub async fn start_step(&self, task_id: i64, step: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "INSERT OR REPLACE INTO task_steps (task_id, step_name, status, output, completed_at) \
                 VALUES (?1, ?2, 'running', NULL, NULL)",
                params![task_id, step],
            )?;
            crate::passes::start(conn, task_id, &step)?;
            Ok(())
        })
        .await
    }

    /// Completes a step with its output.
    pub async fn complete_step(&self, task_id: i64, step: String, output: Option<String>) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE task_steps SET status = 'completed', output = ?1, completed_at = ?2 \
                 WHERE task_id = ?3 AND step_name = ?4",
                params![output, time_text(Timestamp::now()), task_id, step],
            )?;
            crate::passes::finish(conn, task_id, &step, "completed", Some(output.as_deref().unwrap_or_default()))?;
            Ok(())
        })
        .await
    }

    /// Whether another live task of the project now holds this task's slug
    /// or branch worktree, so a revived task must claim new names.
    pub async fn identity_held(&self, id: i64) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let task = crate::tasks::get_task(conn, id)?;
            let dir = (!task.branch.is_empty()).then(|| worktree_dir_name(&task.branch));
            held(conn, &task, &task.slug, dir.as_deref())
        })
        .await
    }

    /// Another active task of the project whose recorded worktree is
    /// `path`, so provisioning must not remove it.
    pub async fn worktree_owner(&self, id: i64, path: String) -> Result<Option<i64>, StoreError> {
        self.call(move |conn| {
            let task = crate::tasks::get_task(conn, id)?;
            let mut stmt = conn.prepare_cached(
                "SELECT id FROM tasks WHERE project_id = ?1 AND id != ?2 AND worktree = 1 \
                 AND worktree_path = ?3 AND status NOT IN ('completed', 'failed') ORDER BY id LIMIT 1",
            )?;
            let owner = stmt
                .query_map(params![task.project_id, id, path], |r| r.get::<_, i64>(0))?
                .next()
                .transpose()?;
            Ok(owner)
        })
        .await
    }

    /// Records the tmux pane activity of a task.
    pub async fn set_tmux_activity(&self, id: i64, activity: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute("UPDATE tasks SET tmux_activity = ?1 WHERE id = ?2", params![activity, id])?;
            Ok(())
        })
        .await
    }

    /// Re-stamps a completed step record's completion time with now,
    /// leaving its status and output alone.
    pub async fn stamp_step_completed_at(&self, task_id: i64, step: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE task_steps SET completed_at = ?1 \
                 WHERE task_id = ?2 AND step_name = ?3 AND status = 'completed'",
                params![time_text(Timestamp::now()), task_id, step],
            )?;
            crate::passes::stamp_completed(conn, task_id, &step)?;
            Ok(())
        })
        .await
    }

    /// Marks a step record `failed`, with `output` on the record and its
    /// pass when given.
    pub async fn fail_step(&self, task_id: i64, step: String, output: Option<String>) -> Result<(), StoreError> {
        self.call(move |conn| {
            let now = time_text(Timestamp::now());
            match &output {
                Some(out) => conn.execute(
                    "UPDATE task_steps SET status = 'failed', output = ?1, completed_at = ?2 \
                     WHERE task_id = ?3 AND step_name = ?4",
                    params![out, now, task_id, step],
                )?,
                None => conn.execute(
                    "UPDATE task_steps SET status = 'failed', completed_at = ?1 \
                     WHERE task_id = ?2 AND step_name = ?3",
                    params![now, task_id, step],
                )?,
            };
            crate::passes::finish(conn, task_id, &step, "failed", output.as_deref())?;
            Ok(())
        })
        .await
    }

    /// Records the reason the running step's agent gave for failing it.
    /// Returns the records changed: 0 when the step has no running record.
    pub async fn set_step_fail_reason(&self, task_id: i64, step: String, reason: String) -> Result<usize, StoreError> {
        self.call(move |conn| {
            let changed = conn.execute(
                "UPDATE task_steps SET fail_reason = ?1 WHERE task_id = ?2 AND step_name = ?3 AND status = 'running'",
                params![reason, task_id, step],
            )?;
            Ok(changed)
        })
        .await
    }

    /// The fail reason recorded on the step's running record, if any.
    pub async fn step_fail_reason(&self, task_id: i64, step: String) -> Result<Option<String>, StoreError> {
        self.call(move |conn| {
            let reason: Option<Option<String>> = conn
                .query_row(
                    "SELECT fail_reason FROM task_steps WHERE task_id = ?1 AND step_name = ?2 AND status = 'running'",
                    params![task_id, step],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(reason.flatten().filter(|r| !r.trim().is_empty()))
        })
        .await
    }

    /// Deletes the named step records, so those steps run again.
    pub async fn delete_steps(&self, task_id: i64, names: Vec<String>) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            for name in names {
                tx.execute(
                    "DELETE FROM task_steps WHERE task_id = ?1 AND step_name = ?2",
                    params![task_id, name],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Outputs of completed steps that have one.
    pub async fn step_outputs(&self, task_id: i64) -> Result<BTreeMap<String, String>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT step_name, output FROM task_steps WHERE task_id = ?1 \
                 AND status = 'completed' AND output IS NOT NULL AND output != ''",
            )?;
            let rows = stmt
                .query_map([task_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<BTreeMap<String, String>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Writes a published output to the step's record in `status`:
    /// `running` for a live step, `completed` for an interactive step
    /// paused at its gate. `append` joins the value to a
    /// non-empty one with a newline. Returns the records changed.
    pub async fn publish_step_output(
        &self,
        task_id: i64,
        step: String,
        value: String,
        append: bool,
        status: &'static str,
    ) -> Result<usize, StoreError> {
        self.call(move |conn| {
            let sql = if append {
                "UPDATE task_steps SET output = CASE \
                 WHEN output IS NULL OR output = '' THEN ?1 ELSE output || char(10) || ?1 END \
                 WHERE task_id = ?2 AND step_name = ?3 AND status = ?4"
            } else {
                "UPDATE task_steps SET output = ?1 WHERE task_id = ?2 AND step_name = ?3 AND status = ?4"
            };
            let changed = conn.execute(sql, params![value, task_id, step, status])?;
            crate::passes::sync_output(conn, task_id, &step, status)?;
            Ok(changed)
        })
        .await
    }

    /// The output of the step's record in `status`, when there is one
    /// (a manual value lives on the record while it is live).
    pub async fn step_output_in(&self, task_id: i64, step: String, status: &'static str) -> Result<Option<String>, StoreError> {
        self.call(move |conn| {
            let ctx: Option<Option<String>> = conn
                .query_row(
                    "SELECT output FROM task_steps WHERE task_id = ?1 AND step_name = ?2 AND status = ?3",
                    params![task_id, step, status],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(ctx.flatten())
        })
        .await
    }

    /// Replaces the output of a completed step; a step with no completed
    /// record is left alone.
    pub async fn set_completed_step_output(&self, task_id: i64, step: String, value: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE task_steps SET output = ?1 WHERE task_id = ?2 AND step_name = ?3 AND status = 'completed'",
                params![value, task_id, step],
            )?;
            crate::passes::sync_output(conn, task_id, &step, "completed")?;
            Ok(())
        })
        .await
    }

    /// The single step output, empty when absent.
    pub async fn step_output(&self, task_id: i64, step: String) -> Result<String, StoreError> {
        self.call(move |conn| {
            let ctx: Option<Option<String>> = conn
                .query_row(
                    "SELECT output FROM task_steps WHERE task_id = ?1 AND step_name = ?2",
                    params![task_id, step],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(ctx.flatten().unwrap_or_default())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewTask;

    fn new_task(project_id: i64, slug: &str) -> NewTask {
        NewTask {
            project_id,
            title: slug.into(),
            input: "in".into(),
            slug: slug.into(),
            workflow: String::new(),
            workflow_version: None,
            branch_name: String::new(),
            target_branch: String::new(),
            target_from_follow_up: false,
            checkout_branch: String::new(),
            status: Status::Pending,
            priority: Priority::Medium,
            worktree: true,
            workdir: String::new(),
            not_before: None,
            images: Vec::new(),
            fanout_origin: None,
            track_id: None,
            periodic_id: None,
            follow_up_of: None,
            workflow_overlay: String::new(),
        }
    }

    #[tokio::test]
    async fn claims_steps_and_identity() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let a = store.create_task(new_task(p.id, "fix")).await.unwrap();
        let a = store.claim_identity(a.id, "s/{{task_slug}}".into()).await.unwrap();
        let b = store.create_task(new_task(p.id, "other")).await.unwrap();
        store.update_title(b.id, "x".into()).await.unwrap();
        let b = store.create_task(new_task(p.id, "fix")).await.unwrap();
        let b = store.claim_identity(b.id, "s/{{task_slug}}".into()).await.unwrap();
        assert_eq!((a.slug.as_str(), a.branch.as_str()), ("fix", "s/fix"));
        assert_eq!((b.slug.as_str(), b.branch.as_str()), ("fix-2", "s/fix-2"));

        let ids: Vec<i64> = store.claimable(Timestamp::now()).await.unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![a.id, b.id - 1, b.id]);
        assert!(store.claim(a.id).await.unwrap());
        assert!(!store.claim(a.id).await.unwrap());
        assert!(!store.set_status(a.id, Status::Pending).await.unwrap());

        let v = store.save_workflow_version("{}".into()).await.unwrap();
        assert_eq!(store.save_workflow_version("{}".into()).await.unwrap(), v);
        assert_eq!(store.workflow_version(v).await.unwrap(), "{}");

        store.start_step(a.id, "s1".into()).await.unwrap();
        assert!(store.step_outputs(a.id).await.unwrap().is_empty());
        store.complete_step(a.id, "s1".into(), Some("ctx".into())).await.unwrap();
        assert_eq!(store.step_outputs(a.id).await.unwrap().get("s1").map(String::as_str), Some("ctx"));
        store.start_step(a.id, "s1".into()).await.unwrap();
        assert_eq!(store.step_output(a.id, "s1".into()).await.unwrap(), "");

        assert!(store.fail_task(a.id, "boom".into()).await.unwrap());
        let got = store.get_task(a.id).await.unwrap();
        assert_eq!((got.status, got.error_message.as_str()), (Status::Failed, "boom"));
        assert!(got.completed_at.is_some());
        drop(store);
        thread.join().await;
    }

    #[tokio::test]
    async fn continue_clears_the_workflow_overlay() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let t = store
            .create_task(NewTask { workflow_overlay: "remove: [a]\n".into(), ..new_task(p.id, "o") })
            .await
            .unwrap();
        store.reset_for_continue(t.id, "other".into(), None, String::new()).await.unwrap();
        let got = store.get_task(t.id).await.unwrap();
        assert_eq!((got.workflow.as_str(), got.workflow_overlay.as_str()), ("other", ""));
        drop(store);
        thread.join().await;
    }

    #[tokio::test]
    async fn follow_up_target_round_trips_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let t = store
            .create_task(NewTask { target_branch: "pr".into(), target_from_follow_up: true, ..new_task(p.id, "o") })
            .await
            .unwrap();
        assert_eq!((t.target_branch.as_str(), t.target_from_follow_up), ("pr", true));
        store.set_follow_up_target(t.id, String::new()).await.unwrap();
        let got = store.get_task(t.id).await.unwrap();
        assert_eq!((got.target_branch.as_str(), got.target_from_follow_up), ("", false));
        store.set_follow_up_target(t.id, "landed".into()).await.unwrap();
        let got = store.get_task(t.id).await.unwrap();
        assert_eq!((got.target_branch.as_str(), got.target_from_follow_up), ("landed", true));
        let plain = store.create_task(new_task(p.id, "q")).await.unwrap();
        assert!(!plain.target_from_follow_up);
        drop(store);
        thread.join().await;
    }

    #[tokio::test]
    async fn fail_reason_lives_on_the_running_record() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let t = store.create_task(new_task(p.id, "f")).await.unwrap();
        assert_eq!(store.set_step_fail_reason(t.id, "a".into(), "x".into()).await.unwrap(), 0);
        store.start_step(t.id, "a".into()).await.unwrap();
        assert_eq!(store.step_fail_reason(t.id, "a".into()).await.unwrap(), None);
        assert_eq!(store.set_step_fail_reason(t.id, "a".into(), "red CI".into()).await.unwrap(), 1);
        assert_eq!(store.step_fail_reason(t.id, "a".into()).await.unwrap().as_deref(), Some("red CI"));
        store.set_step_fail_reason(t.id, "a".into(), "still red".into()).await.unwrap();
        assert_eq!(store.step_fail_reason(t.id, "a".into()).await.unwrap().as_deref(), Some("still red"));
        store.start_step(t.id, "a".into()).await.unwrap();
        assert_eq!(store.step_fail_reason(t.id, "a".into()).await.unwrap(), None);
        store.complete_step(t.id, "a".into(), None).await.unwrap();
        assert_eq!(store.set_step_fail_reason(t.id, "a".into(), "late".into()).await.unwrap(), 0);
        assert_eq!(store.step_fail_reason(t.id, "a".into()).await.unwrap(), None);
        drop(store);
        thread.join().await;
    }

    #[tokio::test]
    async fn fail_step_with_output_records_it_on_the_row_and_pass() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        let t = store.create_task(new_task(p.id, "f")).await.unwrap();
        store.start_step(t.id, "a".into()).await.unwrap();
        store.fail_step(t.id, "a".into(), Some("what happened".into())).await.unwrap();
        let rows = store.step_rows(t.id).await.unwrap();
        let row = rows.get("a").unwrap();
        assert_eq!((row.status.as_str(), row.output.as_str()), ("failed", "what happened"));
        let passes = store.step_passes(t.id).await.unwrap();
        let last = passes.get("a").unwrap().last().unwrap();
        assert_eq!((last.status.as_str(), last.output.as_str()), ("failed", "what happened"));
        drop(store);
        thread.join().await;
    }
}
