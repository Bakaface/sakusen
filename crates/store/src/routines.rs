//! Routine records: reconciliation, soft deletion, fire claims and run
//! history.
//!
//! Fire times are stored as whole-second UTC text of one fixed width, so
//! due checks compare text whatever the daemon's zone.

use crate::tasks::{TASK_COLUMNS, fill_lists, parse_time, scan_task};
use crate::{Store, StoreError, Task};
use domain::task::Status;
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, params};

/// A stored routine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routine {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub cadence: String,
    pub workflow: String,
    pub input: String,
    /// Empty means the project default at fire time.
    pub priority: String,
    pub paused: bool,
    pub after: String,
    /// The upstream run last consumed by an `after` routine.
    pub after_last_task_id: Option<i64>,
    /// Only meaningful with a cadence.
    pub next_fire_at: Option<Timestamp>,
    pub last_fired_at: Option<Timestamp>,
    pub last_task_id: Option<i64>,
    /// Soft-deleted: removed from the config.
    pub deleted: bool,
}

/// What reconciliation writes for one declared routine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredRoutine {
    pub name: String,
    pub cadence: String,
    pub workflow: String,
    pub input: String,
    pub priority: String,
    pub paused: bool,
    pub after: String,
    /// The first slot after now under `cadence`; used only when the
    /// schedule is (re)computed.
    pub next_fire_at: Option<Timestamp>,
}

const COLUMNS: &str = "id, project_id, name, cadence, workflow_ref, input, priority, paused, after_name, \
    after_last_task_id, next_fire_at, last_fired_at, last_task_id, deleted_at";

/// The stored form of a fire time.
pub fn fire_time_text(t: Timestamp) -> String {
    Timestamp::from_second(t.as_second()).unwrap_or(t).to_string()
}

fn opt_parse(text: Option<String>) -> rusqlite::Result<Option<Timestamp>> {
    text.as_deref().map(parse_time).transpose()
}

fn scan(row: &Row<'_>) -> rusqlite::Result<Routine> {
    Ok(Routine {
        id: row.get(0)?,
        project_id: row.get(1)?,
        name: row.get(2)?,
        cadence: row.get(3)?,
        workflow: row.get(4)?,
        input: row.get(5)?,
        priority: row.get(6)?,
        paused: row.get(7)?,
        after: row.get(8)?,
        after_last_task_id: row.get(9)?,
        next_fire_at: opt_parse(row.get(10)?)?,
        last_fired_at: opt_parse(row.get(11)?)?,
        last_task_id: row.get(12)?,
        deleted: row.get::<_, Option<String>>(13)?.is_some(),
    })
}

fn by_name(conn: &Connection, project_id: i64, name: &str) -> Result<Option<Routine>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM periodic_definitions WHERE project_id = ?1 AND name = ?2"),
            params![project_id, name],
            scan,
        )
        .optional()?)
}

fn by_id(conn: &Connection, id: i64) -> Result<Routine, StoreError> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM periodic_definitions WHERE id = ?1"), [id], scan)?)
}

/// The latest run of the live routine `upstream` in the project.
fn upstream_latest(conn: &Connection, project_id: i64, upstream: &str) -> Result<Option<i64>, StoreError> {
    if upstream.is_empty() {
        return Ok(None);
    }
    Ok(by_name(conn, project_id, upstream)?.and_then(|r| r.last_task_id))
}

/// Whether task `id` exists and is terminal.
fn finished(conn: &Connection, id: i64) -> Result<bool, StoreError> {
    let status: Option<String> = conn
        .query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
        .optional()?;
    Ok(status.and_then(|s| Status::parse(&s)).is_some_and(Status::is_terminal))
}

/// On unpausing an `after` routine, an upstream run that already finished
/// counts as consumed; a running one stays unconsumed.
fn consume_finished_upstream(conn: &Connection, r: &Routine) -> Result<(), StoreError> {
    if r.after.is_empty() {
        return Ok(());
    }
    if let Some(latest) = upstream_latest(conn, r.project_id, &r.after)?
        && finished(conn, latest)?
    {
        conn.execute(
            "UPDATE periodic_definitions SET after_last_task_id = ?2 WHERE id = ?1",
            params![r.id, latest],
        )?;
    }
    Ok(())
}

fn upsert(conn: &mut Connection, project_id: i64, d: &DeclaredRoutine) -> Result<(), StoreError> {
    let tx = conn.transaction()?;
    let next = d.next_fire_at.map(fire_time_text);
    match by_name(&tx, project_id, &d.name)? {
        None => {
            let seed = upstream_latest(&tx, project_id, &d.after)?;
            tx.execute(
                "INSERT INTO periodic_definitions (project_id, name, cadence, workflow_ref, input, priority, \
                 paused, config_paused, after_name, after_last_task_id, next_fire_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10)",
                params![project_id, d.name, d.cadence, d.workflow, d.input, d.priority, d.paused, d.after, seed, next],
            )?;
        }
        Some(old) => {
            let config_paused: bool = tx.query_row(
                "SELECT config_paused FROM periodic_definitions WHERE id = ?1",
                [old.id],
                |r| r.get(0),
            )?;
            // The schedule moves only for a new cadence or a revival.
            let reschedule = old.deleted || old.cadence != d.cadence;
            let next = if reschedule { next } else { old.next_fire_at.map(fire_time_text) };
            // The file wins only when its declared value changed.
            let paused = if config_paused == d.paused { old.paused } else { d.paused };
            let reseed = old.deleted || old.after != d.after;
            let marker = if reseed {
                upstream_latest(&tx, project_id, &d.after)?
            } else {
                old.after_last_task_id
            };
            tx.execute(
                "UPDATE periodic_definitions SET cadence = ?2, workflow_ref = ?3, input = ?4, priority = ?5, \
                 paused = ?6, config_paused = ?7, after_name = ?8, after_last_task_id = ?9, next_fire_at = ?10, \
                 deleted_at = NULL WHERE id = ?1",
                params![old.id, d.cadence, d.workflow, d.input, d.priority, paused, d.paused, d.after, marker, next],
            )?;
            if old.paused && !paused && !reseed {
                consume_finished_upstream(&tx, &by_id(&tx, old.id)?)?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

fn list_where(conn: &Connection, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Routine>, StoreError> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM periodic_definitions WHERE {filter}"))?;
    let rows = stmt.query_map(args, scan)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

impl Store {
    /// Stores one declared routine.
    pub async fn upsert_routine(&self, project_id: i64, declared: DeclaredRoutine) -> Result<(), StoreError> {
        self.call(move |conn| upsert(conn, project_id, &declared)).await
    }

    /// Soft-deletes the project's live routines not named in `keep`;
    /// returns the names removed.
    pub async fn soft_delete_routines(&self, project_id: i64, keep: Vec<String>) -> Result<Vec<String>, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let live = list_where(&tx, "project_id = ?1 AND deleted_at IS NULL", &[&project_id])?;
            let mut removed = Vec::new();
            for r in live.into_iter().filter(|r| !keep.contains(&r.name)) {
                tx.execute(
                    "UPDATE periodic_definitions SET deleted_at = ?2 WHERE id = ?1",
                    params![r.id, fire_time_text(Timestamp::now())],
                )?;
                removed.push(r.name);
            }
            tx.commit()?;
            Ok(removed)
        })
        .await
    }

    /// The project's live routines ordered by name.
    pub async fn list_routines(&self, project_id: i64) -> Result<Vec<Routine>, StoreError> {
        self.call(move |conn| list_where(conn, "project_id = ?1 AND deleted_at IS NULL ORDER BY name", &[&project_id]))
            .await
    }

    /// One routine row by ID, removed ones included.
    pub async fn routine_by_id(&self, id: i64) -> Result<Routine, StoreError> {
        self.call(move |conn| by_id(conn, id)).await
    }

    /// A routine by name, removed ones included.
    pub async fn routine_by_name(&self, project_id: i64, name: String) -> Result<Option<Routine>, StoreError> {
        self.call(move |conn| by_name(conn, project_id, &name)).await
    }

    /// Sets the runtime paused flag; unpausing an `after` routine consumes
    /// an upstream run that already finished.
    pub async fn set_routine_paused(&self, id: i64, paused: bool) -> Result<Routine, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let old = by_id(&tx, id)?;
            tx.execute("UPDATE periodic_definitions SET paused = ?2 WHERE id = ?1", params![id, paused])?;
            if old.paused && !paused {
                consume_finished_upstream(&tx, &old)?;
            }
            let r = by_id(&tx, id)?;
            tx.commit()?;
            Ok(r)
        })
        .await
    }

    /// Routines due at `now`, earliest first.
    pub async fn due_routines(&self, now: Timestamp) -> Result<Vec<Routine>, StoreError> {
        self.call(move |conn| {
            list_where(
                conn,
                "deleted_at IS NULL AND paused = 0 AND cadence != '' AND after_name = '' \
                 AND next_fire_at IS NOT NULL AND next_fire_at <= ?1 ORDER BY next_fire_at, id",
                &[&fire_time_text(now)],
            )
        })
        .await
    }

    /// Live, unpaused `after` routines in registration order.
    pub async fn after_routines(&self) -> Result<Vec<Routine>, StoreError> {
        self.call(|conn| list_where(conn, "deleted_at IS NULL AND paused = 0 AND after_name != '' ORDER BY id", &[]))
            .await
    }

    /// Claims a scheduled slot: moves the next fire and stamps the last
    /// fire only while the routine is still due.
    pub async fn claim_routine_fire(&self, id: i64, now: Timestamp, next: Timestamp) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let n = conn.execute(
                "UPDATE periodic_definitions SET next_fire_at = ?3, last_fired_at = ?2 WHERE id = ?1 \
                 AND deleted_at IS NULL AND paused = 0 AND cadence != '' AND after_name = '' \
                 AND next_fire_at IS NOT NULL AND next_fire_at <= ?2",
                params![id, fire_time_text(now), fire_time_text(next)],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Consumes upstream run `run` for an `after` routine, only while the
    /// consumed marker is still `seen`; stamps the last fire when `fires`.
    pub async fn claim_after_fire(&self, id: i64, seen: Option<i64>, run: i64, fires: bool) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let stamp = fires.then(|| fire_time_text(Timestamp::now()));
            let n = conn.execute(
                "UPDATE periodic_definitions SET after_last_task_id = ?3, \
                 last_fired_at = COALESCE(?4, last_fired_at) WHERE id = ?1 AND after_last_task_id IS ?2",
                params![id, seen, run, stamp],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Records the routine's most recent task.
    pub async fn set_routine_last_task(&self, id: i64, task_id: i64) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE periodic_definitions SET last_task_id = ?2 WHERE id = ?1",
                params![id, task_id],
            )?;
            Ok(())
        })
        .await
    }

    /// The tasks a routine created, newest first.
    pub async fn routine_runs(&self, id: i64) -> Result<Vec<Task>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(&format!("SELECT {TASK_COLUMNS} FROM tasks WHERE periodic_id = ?1 ORDER BY id DESC"))?;
            let mut tasks = stmt.query_map([id], scan_task)?.collect::<rusqlite::Result<Vec<_>>>()?;
            for t in &mut tasks {
                fill_lists(conn, t)?;
            }
            Ok(tasks)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(name: &str, cadence: &str, paused: bool) -> DeclaredRoutine {
        DeclaredRoutine {
            name: name.to_owned(),
            cadence: cadence.to_owned(),
            workflow: "w".to_owned(),
            input: String::new(),
            priority: String::new(),
            paused,
            after: String::new(),
            next_fire_at: Some(Timestamp::from_second(2_000_000_000).unwrap()),
        }
    }

    #[tokio::test]
    async fn interactive_pause_survives_until_config_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("db")).await.unwrap();
        let p = store.get_or_create_project(dir.path().to_path_buf()).await.unwrap();
        store.upsert_routine(p.id, declared("r", "@daily", false)).await.unwrap();
        let r = store.routine_by_name(p.id, "r".into()).await.unwrap().unwrap();
        store.set_routine_paused(r.id, true).await.unwrap();
        store.upsert_routine(p.id, declared("r", "@daily", false)).await.unwrap();
        assert!(store.routine_by_name(p.id, "r".into()).await.unwrap().unwrap().paused);
        store.upsert_routine(p.id, declared("r", "@daily", true)).await.unwrap();
        store.upsert_routine(p.id, declared("r", "@daily", false)).await.unwrap();
        assert!(!store.routine_by_name(p.id, "r".into()).await.unwrap().unwrap().paused);
        let removed = store.soft_delete_routines(p.id, Vec::new()).await.unwrap();
        assert_eq!(removed, vec!["r".to_owned()]);
        assert!(store.list_routines(p.id).await.unwrap().is_empty());
        drop(store);
        thread.join().await;
    }

    #[test]
    fn fire_times_have_one_width() {
        let a = fire_time_text(Timestamp::from_second(1_700_000_000).unwrap());
        let b = fire_time_text("2023-11-14T22:13:20.5Z".parse().unwrap());
        assert_eq!(a, b);
    }
}
