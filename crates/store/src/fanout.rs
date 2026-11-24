//! Published items, fanout children and the parents waiting on them.

use crate::tasks::{TASK_COLUMNS, fill_lists, scan_task};
use crate::{Store, StoreError, Task};
use domain::fanout::Item;
use rusqlite::{Connection, params};
use std::collections::BTreeMap;

/// Statuses a waited child ends in.
const TERMINAL: &str = "('completed', 'failed', 'merge-failed')";

fn read_items(conn: &Connection, task_id: i64, step: Option<&str>) -> Result<BTreeMap<String, Vec<Item>>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT step_name, slug, title, input, needs FROM published_items \
         WHERE task_id = ?1 AND (?2 IS NULL OR step_name = ?2) ORDER BY step_name, position",
    )?;
    let rows = stmt
        .query_map(params![task_id, step], |r| {
            let needs: String = r.get(4)?;
            Ok((
                r.get::<_, String>(0)?,
                Item {
                    slug: r.get(1)?,
                    title: r.get(2)?,
                    input: r.get(3)?,
                    needs: needs.split('\n').filter(|n| !n.is_empty()).map(str::to_owned).collect(),
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for (step, item) in rows {
        out.entry(step).or_default().push(item);
    }
    Ok(out)
}

impl Store {
    /// Replaces the list `step` of the task published.
    pub async fn publish_items(&self, task_id: i64, step: String, items: Vec<Item>) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM published_items WHERE task_id = ?1 AND step_name = ?2",
                params![task_id, step],
            )?;
            for (position, it) in items.iter().enumerate() {
                tx.execute(
                    "INSERT INTO published_items (task_id, step_name, position, slug, title, input, needs) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        task_id,
                        step,
                        i64::try_from(position).unwrap_or(i64::MAX),
                        it.slug,
                        it.title,
                        it.input,
                        it.needs.join("\n")
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The list `step` of the task published, empty when none.
    pub async fn published_items(&self, task_id: i64, step: String) -> Result<Vec<Item>, StoreError> {
        self.call(move |conn| Ok(read_items(conn, task_id, Some(&step))?.remove(&step).unwrap_or_default()))
            .await
    }

    /// Every list the task published, by step.
    pub async fn all_published_items(&self, task_id: i64) -> Result<BTreeMap<String, Vec<Item>>, StoreError> {
        self.call(move |conn| read_items(conn, task_id, None)).await
    }

    /// Drops the list `step` of the task published.
    pub async fn clear_published_items(&self, task_id: i64, step: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "DELETE FROM published_items WHERE task_id = ?1 AND step_name = ?2",
                params![task_id, step],
            )?;
            Ok(())
        })
        .await
    }

    /// The children the parent's fanout steps spawned, oldest first; only
    /// those of `step` when given.
    pub async fn fanout_children(&self, parent_id: i64, step: Option<String>) -> Result<Vec<Task>, StoreError> {
        self.call(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks WHERE fanout_parent_id = ?1 \
                 AND (?2 IS NULL OR fanout_step = ?2) ORDER BY id"
            ))?;
            let mut tasks = stmt
                .query_map(params![parent_id, step], scan_task)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for t in &mut tasks {
                fill_lists(conn, t)?;
            }
            Ok(tasks)
        })
        .await
    }

    /// The number of fanout-parent hops above the task; a parent loop ends
    /// the count.
    pub async fn fanout_depth(&self, task_id: i64) -> Result<i64, StoreError> {
        self.call(move |conn| {
            let mut seen = std::collections::BTreeSet::from([task_id]);
            let mut current = task_id;
            let mut depth = 0_i64;
            loop {
                let parent: Option<i64> = conn
                    .query_row("SELECT fanout_parent_id FROM tasks WHERE id = ?1", [current], |r| r.get(0))
                    .map_err(StoreError::from)
                    .or_else(|e| if e == StoreError::NotFound { Ok(None) } else { Err(e) })?;
                let Some(parent) = parent else {
                    return Ok(depth);
                };
                if !seen.insert(parent) {
                    return Ok(depth);
                }
                depth = depth.saturating_add(1);
                current = parent;
            }
        })
        .await
    }

    /// Sets a fanout child's used retries.
    pub async fn set_fanout_attempts(&self, task_id: i64, attempts: i64) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE tasks SET fanout_attempts = ?1 WHERE id = ?2",
                params![attempts, task_id],
            )?;
            Ok(())
        })
        .await
    }

    /// Parks the task at `awaiting-children` until its waited children end:
    /// any one of them with `wake_any`, else all.
    /// Returns false when the task could not move.
    pub async fn suspend_for_children(&self, task_id: i64, children: Vec<i64>, wake_any: bool) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM task_waits_on WHERE task_id = ?1", [task_id])?;
            for child in &children {
                tx.execute(
                    "INSERT OR IGNORE INTO task_waits_on (task_id, child_id, wake_any) VALUES (?1, ?2, ?3)",
                    params![task_id, child, wake_any],
                )?;
            }
            let moved = tx.execute(
                "UPDATE tasks SET status = 'awaiting-children' WHERE id = ?1 AND status = 'running'",
                [task_id],
            )?;
            tx.commit()?;
            Ok(moved == 1)
        })
        .await
    }

    /// Moves every parked parent whose wake rule holds back to `pending`
    /// and returns their IDs.
    pub async fn wake_parents(&self) -> Result<Vec<i64>, StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let ids: Vec<i64> = {
                let mut stmt = tx.prepare(&format!(
                    "SELECT t.id FROM tasks t WHERE t.status = 'awaiting-children' AND ( \
                       NOT EXISTS (SELECT 1 FROM task_waits_on w WHERE w.task_id = t.id) \
                       OR EXISTS (SELECT 1 FROM task_waits_on w JOIN tasks c ON c.id = w.child_id \
                                  WHERE w.task_id = t.id AND w.wake_any = 1 AND c.status IN {TERMINAL}) \
                       OR NOT EXISTS (SELECT 1 FROM task_waits_on w JOIN tasks c ON c.id = w.child_id \
                                      WHERE w.task_id = t.id AND c.status NOT IN {TERMINAL})) \
                     ORDER BY t.id"
                ))?;
                stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for id in &ids {
                tx.execute("DELETE FROM task_waits_on WHERE task_id = ?1", [id])?;
                tx.execute(
                    "UPDATE tasks SET status = 'pending' WHERE id = ?1 AND status = 'awaiting-children'",
                    [id],
                )?;
            }
            tx.commit()?;
            Ok(ids)
        })
        .await
    }
}
