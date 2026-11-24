//! Durable per-pass step records. `task_steps`
//! holds a step's current record; `task_step_passes` keeps one row per run
//! of a step, so a loop's earlier passes stay readable.
//!
//! The helpers here take the connection of the `task_steps` write they
//! mirror, so both tables change together.

use crate::tasks::{opt_time, time_text};
use crate::{Store, StoreError};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

/// A loop's decision after one pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitGate {
    /// `continue`, `exit`, `max_iterations` or `fail`.
    pub verdict: String,
    /// The exit form that decided, when one did.
    pub condition: Option<String>,
    /// The exit command's output tail, when the command ran.
    pub output_tail: Option<String>,
}

/// One pass record of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepPass {
    pub pass: i64,
    pub status: String,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub context: String,
    pub exit_gate: Option<ExitGate>,
}

/// The latest pass of a step: its number and status.
fn latest(conn: &Connection, task_id: i64, step: &str) -> rusqlite::Result<Option<(i64, String)>> {
    conn.query_row(
        "SELECT pass, status FROM task_step_passes WHERE task_id = ?1 AND step_name = ?2 \
         ORDER BY pass DESC LIMIT 1",
        params![task_id, step],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

/// Opens a new pass for a step that starts; a pass still running is the
/// same run resumed and keeps its record.
pub(crate) fn start(conn: &Connection, task_id: i64, step: &str) -> rusqlite::Result<()> {
    let next = match latest(conn, task_id, step)? {
        Some((_, status)) if status == "running" => return Ok(()),
        Some((pass, _)) => pass.saturating_add(1),
        None => 1,
    };
    conn.execute(
        "INSERT INTO task_step_passes (task_id, step_name, pass, status, started_at) \
         VALUES (?1, ?2, ?3, 'running', ?4)",
        params![task_id, step, next, time_text(Timestamp::now())],
    )?;
    Ok(())
}

/// Ends the latest pass with `status`; a step completed without having
/// started gets a pass of its own.
pub(crate) fn finish(conn: &Connection, task_id: i64, step: &str, status: &str, context: Option<&str>) -> rusqlite::Result<()> {
    if !matches!(latest(conn, task_id, step)?, Some((_, s)) if s == "running") {
        start_new(conn, task_id, step)?;
    }
    let now = time_text(Timestamp::now());
    match context {
        Some(c) => conn.execute(
            "UPDATE task_step_passes SET status = ?1, context = ?2, completed_at = ?3 \
             WHERE task_id = ?4 AND step_name = ?5 AND pass = (SELECT MAX(pass) FROM task_step_passes \
             WHERE task_id = ?4 AND step_name = ?5)",
            params![status, c, now, task_id, step],
        )?,
        None => conn.execute(
            "UPDATE task_step_passes SET status = ?1, completed_at = ?2 \
             WHERE task_id = ?3 AND step_name = ?4 AND pass = (SELECT MAX(pass) FROM task_step_passes \
             WHERE task_id = ?3 AND step_name = ?4)",
            params![status, now, task_id, step],
        )?,
    };
    Ok(())
}

/// Opens a pass even when the latest one is not running.
fn start_new(conn: &Connection, task_id: i64, step: &str) -> rusqlite::Result<()> {
    let next = latest(conn, task_id, step)?.map_or(1, |(pass, _)| pass.saturating_add(1));
    conn.execute(
        "INSERT INTO task_step_passes (task_id, step_name, pass, status, started_at) \
         VALUES (?1, ?2, ?3, 'running', ?4)",
        params![task_id, step, next, time_text(Timestamp::now())],
    )?;
    Ok(())
}

/// Mirrors the current record's context onto the latest pass when that
/// pass is in `status`.
pub(crate) fn sync_context(conn: &Connection, task_id: i64, step: &str, status: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE task_step_passes SET context = (SELECT context FROM task_steps \
         WHERE task_id = ?1 AND step_name = ?2) \
         WHERE task_id = ?1 AND step_name = ?2 AND status = ?3 AND pass = (SELECT MAX(pass) \
         FROM task_step_passes WHERE task_id = ?1 AND step_name = ?2)",
        params![task_id, step, status],
    )?;
    Ok(())
}

/// Re-stamps the latest completed pass with now.
pub(crate) fn stamp_completed(conn: &Connection, task_id: i64, step: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE task_step_passes SET completed_at = ?1 \
         WHERE task_id = ?2 AND step_name = ?3 AND status = 'completed' AND pass = (SELECT MAX(pass) \
         FROM task_step_passes WHERE task_id = ?2 AND step_name = ?3)",
        params![time_text(Timestamp::now()), task_id, step],
    )?;
    Ok(())
}

/// Ends every running pass of a task whose run was reset: those runs are
/// over, and a re-run opens passes of its own.
pub(crate) fn end_running(conn: &Connection, task_id: i64, step: Option<&str>) -> rusqlite::Result<()> {
    let now = time_text(Timestamp::now());
    match step {
        None => conn.execute(
            "UPDATE task_step_passes SET status = 'failed', completed_at = ?1 \
             WHERE task_id = ?2 AND status = 'running'",
            params![now, task_id],
        )?,
        Some(s) => conn.execute(
            "UPDATE task_step_passes SET status = 'failed', completed_at = ?1 \
             WHERE task_id = ?2 AND step_name = ?3 AND status = 'running'",
            params![now, task_id, s],
        )?,
    };
    Ok(())
}

impl Store {
    /// Records the loop's decision on the step's latest pass.
    pub async fn set_exit_gate(&self, task_id: i64, step: String, gate: ExitGate) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE task_step_passes SET exit_verdict = ?1, exit_condition = ?2, exit_output_tail = ?3 \
                 WHERE task_id = ?4 AND step_name = ?5 AND pass = (SELECT MAX(pass) FROM task_step_passes \
                 WHERE task_id = ?4 AND step_name = ?5)",
                params![gate.verdict, gate.condition, gate.output_tail, task_id, step],
            )?;
            Ok(())
        })
        .await
    }

    /// Every pass record of a task by step name, in pass order.
    pub async fn step_passes(&self, task_id: i64) -> Result<BTreeMap<String, Vec<StepPass>>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT step_name, pass, status, started_at, completed_at, context, \
                 exit_verdict, exit_condition, exit_output_tail \
                 FROM task_step_passes WHERE task_id = ?1 ORDER BY step_name, pass",
            )?;
            let rows = stmt.query_map([task_id], |r| {
                let verdict: Option<String> = r.get(6)?;
                let condition: Option<String> = r.get(7)?;
                let output_tail: Option<String> = r.get(8)?;
                Ok((
                    r.get::<_, String>(0)?,
                    StepPass {
                        pass: r.get(1)?,
                        status: r.get(2)?,
                        started_at: opt_time(r.get(3)?)?,
                        completed_at: opt_time(r.get(4)?)?,
                        context: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                        exit_gate: verdict.map(|verdict| ExitGate { verdict, condition, output_tail }),
                    },
                ))
            })?;
            let mut out: BTreeMap<String, Vec<StepPass>> = BTreeMap::new();
            for row in rows {
                let (name, pass) = row?;
                out.entry(name).or_default().push(pass);
            }
            Ok(out)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> rusqlite::Result<Connection> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE task_steps (task_id INTEGER, step_name TEXT, status TEXT, context TEXT, completed_at TEXT);
             CREATE TABLE task_step_passes (task_id INTEGER NOT NULL, step_name TEXT NOT NULL, pass INTEGER NOT NULL,
               status TEXT NOT NULL, context TEXT, started_at TEXT, completed_at TEXT, exit_verdict TEXT,
               exit_condition TEXT, exit_output_tail TEXT, PRIMARY KEY (task_id, step_name, pass));",
        )?;
        Ok(c)
    }

    #[test]
    fn passes_number_per_run_and_resume_keeps_the_running_one() -> rusqlite::Result<()> {
        let c = conn()?;
        start(&c, 1, "a")?;
        start(&c, 1, "a")?;
        assert_eq!(latest(&c, 1, "a")?, Some((1, "running".to_owned())));
        finish(&c, 1, "a", "completed", Some("one"))?;
        start(&c, 1, "a")?;
        finish(&c, 1, "a", "completed", Some("two"))?;
        assert_eq!(latest(&c, 1, "a")?, Some((2, "completed".to_owned())));
        finish(&c, 1, "b", "completed", None)?;
        let n: i64 = c.query_row("SELECT COUNT(*) FROM task_step_passes", [], |r| r.get(0))?;
        assert_eq!(n, 3);
        Ok(())
    }
}
