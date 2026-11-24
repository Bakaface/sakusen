//! The process group of each running headless agent, kept so a daemon
//! start can stop agents a crashed predecessor left running.

use crate::tasks::time_text;
use crate::{Store, StoreError};
use jiff::Timestamp;
use rusqlite::params;

/// One recorded agent: identity only, never command, environment or prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProcess {
    pub task_id: i64,
    pub step_name: String,
    pub pid: i64,
    pub pgid: i64,
    /// The start time as `ps -o lstart=` prints it.
    pub start_time: String,
}

impl Store {
    /// Records the agent of a step, replacing an earlier record.
    pub async fn record_agent_process(&self, p: AgentProcess) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "INSERT OR REPLACE INTO agent_processes \
                 (task_id, step_name, pid, pgid, start_time, recorded_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![p.task_id, p.step_name, p.pid, p.pgid, p.start_time, time_text(Timestamp::now())],
            )?;
            Ok(())
        })
        .await
    }

    /// Forgets the agent of a step.
    pub async fn delete_agent_process(&self, task_id: i64, step: String) -> Result<(), StoreError> {
        self.call(move |conn| {
            conn.execute(
                "DELETE FROM agent_processes WHERE task_id = ?1 AND step_name = ?2",
                params![task_id, step],
            )?;
            Ok(())
        })
        .await
    }

    /// Every recorded agent, oldest task first.
    pub async fn agent_processes(&self) -> Result<Vec<AgentProcess>, StoreError> {
        self.call(|conn| {
            let mut stmt = conn.prepare(
                "SELECT task_id, step_name, pid, pgid, start_time FROM agent_processes \
                 ORDER BY task_id, step_name",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(AgentProcess {
                        task_id: r.get(0)?,
                        step_name: r.get(1)?,
                        pid: r.get(2)?,
                        pgid: r.get(3)?,
                        start_time: r.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }
}
