//! Headless agent sessions: the `chats` rows of kind `headless` and the
//! one-shot `headless_restarts` tombstones a reset leaves behind.

use crate::tasks::time_text;
use crate::{Store, StoreError};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};

const HEADLESS: &str = "headless";

/// A step's recorded headless session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessSession {
    pub session_id: String,
    pub resume_count: i64,
    pub completed: bool,
}

/// Which headless sessions a reset discards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropSessions {
    /// Every session of the task.
    All,
    /// The sessions of the named steps.
    Steps(Vec<String>),
}

/// Leaves a restart tombstone for each discarded headless session, then
/// deletes those sessions.
pub(crate) fn discard(conn: &Connection, task_id: i64, drop: &DropSessions) -> Result<(), StoreError> {
    match drop {
        DropSessions::All => {
            conn.execute(
                "INSERT OR IGNORE INTO headless_restarts (task_id, step_name) \
                 SELECT task_id, step_name FROM chats WHERE task_id = ?1 AND kind = ?2",
                params![task_id, HEADLESS],
            )?;
            conn.execute("DELETE FROM chats WHERE task_id = ?1", [task_id])?;
        }
        DropSessions::Steps(names) => {
            for name in names {
                conn.execute(
                    "INSERT OR IGNORE INTO headless_restarts (task_id, step_name) \
                     SELECT task_id, step_name FROM chats \
                     WHERE task_id = ?1 AND step_name = ?2 AND kind = ?3",
                    params![task_id, name, HEADLESS],
                )?;
                conn.execute(
                    "DELETE FROM chats WHERE task_id = ?1 AND step_name = ?2",
                    params![task_id, name],
                )?;
            }
        }
    }
    Ok(())
}

fn consume_restart(conn: &Connection, task_id: i64, step: &str) -> Result<bool, StoreError> {
    let n = conn.execute(
        "DELETE FROM headless_restarts WHERE task_id = ?1 AND step_name = ?2",
        params![task_id, step],
    )?;
    Ok(n > 0)
}

impl Store {
    /// The step's headless session, if one is recorded.
    pub async fn headless_session(&self, task_id: i64, step: String) -> Result<Option<HeadlessSession>, StoreError> {
        self.call(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT session_id, resume_count, completed_at IS NOT NULL FROM chats \
                     WHERE task_id = ?1 AND step_name = ?2 AND kind = ?3",
                    params![task_id, step, HEADLESS],
                    |r| {
                        Ok(HeadlessSession {
                            session_id: r.get(0)?,
                            resume_count: r.get(1)?,
                            completed: r.get(2)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    /// Deletes the step's restart tombstone; reports whether one existed.
    pub async fn consume_headless_restart(&self, task_id: i64, step: String) -> Result<bool, StoreError> {
        self.call(move |conn| consume_restart(conn, task_id, &step)).await
    }

    /// Records a fresh session for the step, replacing any earlier one and
    /// its tombstone.
    pub async fn record_headless_session(&self, task_id: i64, step: String, session_id: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            consume_restart(&tx, task_id, &step)?;
            tx.execute(
                "INSERT INTO chats (task_id, step_name, kind, session_id, resume_count, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 0, ?5) \
                 ON CONFLICT(task_id, step_name) DO UPDATE SET kind = excluded.kind, \
                 session_id = excluded.session_id, resume_count = 0, completed_at = NULL, \
                 created_at = excluded.created_at",
                params![task_id, step, HEADLESS, session_id, time_text(Timestamp::now())],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Counts one more resume of the step's session.
    pub async fn bump_resume_count(&self, task_id: i64, step: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE chats SET resume_count = resume_count + 1 \
                 WHERE task_id = ?1 AND step_name = ?2 AND kind = ?3",
                params![task_id, step, HEADLESS],
            )?;
            Ok(())
        })
        .await
    }

    /// Marks the step's session completed.
    pub async fn complete_headless_session(&self, task_id: i64, step: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE chats SET completed_at = ?1 \
                 WHERE task_id = ?2 AND step_name = ?3 AND kind = ?4",
                params![time_text(Timestamp::now()), task_id, step, HEADLESS],
            )?;
            Ok(())
        })
        .await
    }
}

/// A recorded tmux chat: the step or ad-hoc label it belongs to and its
/// agent session id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxChat {
    pub step: String,
    pub session_id: String,
}

const TMUX: &str = "tmux";

fn latest_tmux(conn: &Connection, task_id: i64, labels: Option<&[String]>) -> Result<Option<TmuxChat>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT step_name, session_id FROM chats WHERE task_id = ?1 AND kind = ?2 \
         ORDER BY created_at DESC, rowid DESC",
    )?;
    let rows = stmt.query_map(params![task_id, TMUX], |r| {
        Ok(TmuxChat {
            step: r.get(0)?,
            session_id: r.get(1)?,
        })
    })?;
    for row in rows {
        let chat = row?;
        if labels.is_none_or(|l| l.contains(&chat.step)) {
            return Ok(Some(chat));
        }
    }
    Ok(None)
}

impl Store {
    /// The tmux chat recorded for a step or label.
    pub async fn tmux_chat(&self, task_id: i64, step: String) -> Result<Option<TmuxChat>, StoreError> {
        self.call(move |conn| latest_tmux(conn, task_id, Some(std::slice::from_ref(&step)))).await
    }

    /// The newest tmux chat recorded under one of `labels`, or under any
    /// step when `labels` is `None`.
    pub async fn latest_tmux_chat(&self, task_id: i64, labels: Option<Vec<String>>) -> Result<Option<TmuxChat>, StoreError> {
        self.call(move |conn| latest_tmux(conn, task_id, labels.as_deref())).await
    }

    /// Records the session id a turn-end sentinel reported for a tmux step
    /// or label.
    pub async fn set_tmux_chat_session(&self, task_id: i64, step: String, session_id: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "INSERT INTO chats (task_id, step_name, kind, session_id, resume_count, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 0, ?5) \
                 ON CONFLICT(task_id, step_name) DO UPDATE SET kind = excluded.kind, \
                 session_id = excluded.session_id, completed_at = NULL, created_at = excluded.created_at",
                params![task_id, step, TMUX, session_id, time_text(Timestamp::now())],
            )?;
            Ok(())
        })
        .await
    }

    /// Sets or clears a tmux task's hibernation time.
    pub async fn set_hibernated_at(&self, task_id: i64, at: Option<Timestamp>) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "UPDATE tasks SET hibernated_at = ?1 WHERE id = ?2",
                params![at.map(time_text), task_id],
            )?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::NewTask;
    use domain::task::{Priority, Status};

    fn new_task(project_id: i64) -> NewTask {
        NewTask {
            project_id,
            title: "t".into(),
            input: "in".into(),
            slug: "t".into(),
            workflow: String::new(),
            workflow_version: None,
            branch_name: String::new(),
            target_branch: String::new(),
            target_from_follow_up: false,
            checkout_branch: String::new(),
            status: Status::Init,
            priority: Priority::High,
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

    /// A tmux step's session id, reported by its turn-end sentinel, becomes
    /// the step's `chats` row; a later sentinel corrects it in place.
    #[tokio::test]
    async fn sentinel_session_is_recorded_and_corrected() {
        let dir = tempfile::tempdir().unwrap();
        let (store, thread) = crate::open(&dir.path().join("tasks.db")).await.unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let project = store.get_or_create_project(repo).await.unwrap();
        let task = store.create_task(new_task(project.id)).await.unwrap();

        assert_eq!(store.tmux_chat(task.id, "e2e-verifying".into()).await.unwrap(), None);
        store.set_tmux_chat_session(task.id, "e2e-verifying".into(), "sess-a".into()).await.unwrap();
        let want = |id: &str| super::TmuxChat { step: "e2e-verifying".into(), session_id: id.into() };
        assert_eq!(store.tmux_chat(task.id, "e2e-verifying".into()).await.unwrap(), Some(want("sess-a")));
        assert_eq!(store.latest_tmux_chat(task.id, None).await.unwrap(), Some(want("sess-a")));

        store.set_tmux_chat_session(task.id, "e2e-verifying".into(), "sess-b".into()).await.unwrap();
        assert_eq!(store.latest_tmux_chat(task.id, None).await.unwrap(), Some(want("sess-b")));
        assert_eq!(store.latest_tmux_chat(task.id, Some(vec!["continue".into()])).await.unwrap(), None);
        drop(store);
        thread.join().await;
    }
}
