//! The one embedded baseline schema, checked with `PRAGMA user_version`.
//! The baseline is extended in place while no database exists outside
//! development; the version moves when it must refuse an older file.

use crate::StoreError;
use rusqlite::Connection;

/// The schema version this build writes.
pub const VERSION: i64 = 14;

const BASELINE: &str = "
CREATE TABLE IF NOT EXISTS workflow_versions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    definition TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    default_priority TEXT NOT NULL DEFAULT 'medium',
    default_worktree INTEGER NOT NULL DEFAULT 1,
    default_branch_mode INTEGER NOT NULL DEFAULT 0,
    default_workflow TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS tracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER REFERENCES projects(id),
    parent_id INTEGER REFERENCES tracks(id),
    name TEXT NOT NULL DEFAULT '',
    slug TEXT NOT NULL DEFAULT '',
    workflow TEXT NOT NULL DEFAULT '',
    context TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_project_slug ON tracks(project_id, slug) WHERE project_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_global_slug ON tracks(slug) WHERE project_id IS NULL;

CREATE TABLE IF NOT EXISTS tasks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    track_id INTEGER,
    periodic_id INTEGER,
    title TEXT NOT NULL DEFAULT '',
    input TEXT NOT NULL,
    slug TEXT NOT NULL DEFAULT '',
    workflow TEXT NOT NULL DEFAULT '',
    workflow_version INTEGER REFERENCES workflow_versions(id),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN (
        'pending', 'init', 'running', 'awaiting-approval', 'awaiting-children',
        'tmux', 'finalizing', 'summarizing', 'summarizing_step', 'merge-blocked',
        'resolving-conflicts', 'completed', 'failed', 'merge-failed')),
    priority TEXT NOT NULL DEFAULT 'medium',
    step_index INTEGER NOT NULL DEFAULT 0,
    current_step TEXT NOT NULL DEFAULT '',
    loop_iteration INTEGER NOT NULL DEFAULT 0,
    branch_name TEXT NOT NULL DEFAULT '',
    branch TEXT NOT NULL DEFAULT '',
    target_branch TEXT NOT NULL DEFAULT '',
    checkout_branch TEXT NOT NULL DEFAULT '',
    worktree INTEGER NOT NULL DEFAULT 1,
    worktree_path TEXT NOT NULL DEFAULT '',
    worktree_detached INTEGER NOT NULL DEFAULT 0,
    workdir TEXT NOT NULL DEFAULT '',
    error_message TEXT NOT NULL DEFAULT '',
    context TEXT NOT NULL DEFAULT '',
    step_attempts INTEGER NOT NULL DEFAULT 0,
    timeout_attempts INTEGER NOT NULL DEFAULT 0,
    last_failure_class TEXT NOT NULL DEFAULT '',
    verify_note TEXT NOT NULL DEFAULT '',
    verify_fix_for INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    started_at TEXT,
    completed_at TEXT,
    not_before TEXT,
    hibernated_at TEXT,
    tmux_activity TEXT NOT NULL DEFAULT '',
    fanout_parent_id INTEGER,
    fanout_step TEXT NOT NULL DEFAULT '',
    fanout_item TEXT NOT NULL DEFAULT '',
    fanout_attempts INTEGER NOT NULL DEFAULT 0,
    follow_up_of INTEGER,
    workflow_overlay TEXT
);

CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id);

CREATE INDEX IF NOT EXISTS idx_tasks_follow_up_of ON tasks(follow_up_of) WHERE follow_up_of IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_fanout_origin
    ON tasks(fanout_parent_id, fanout_step, fanout_item) WHERE fanout_parent_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS published_items (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_name TEXT NOT NULL,
    position INTEGER NOT NULL,
    slug TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    input TEXT NOT NULL,
    needs TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (task_id, step_name, position)
);

CREATE TABLE IF NOT EXISTS task_waits_on (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    child_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    wake_any INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (task_id, child_id)
);

CREATE TABLE IF NOT EXISTS task_images (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    path TEXT NOT NULL,
    PRIMARY KEY (task_id, position)
);

CREATE TABLE IF NOT EXISTS task_commits (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    hash TEXT NOT NULL,
    PRIMARY KEY (task_id, position)
);

CREATE TABLE IF NOT EXISTS task_step_prompt_appends (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_name TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (task_id, step_name)
);

CREATE TABLE IF NOT EXISTS task_dependencies (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    blocked_by INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, blocked_by)
);

CREATE INDEX IF NOT EXISTS idx_task_dependencies_blocked_by ON task_dependencies(blocked_by);

CREATE TABLE IF NOT EXISTS task_steps (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_name TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('running', 'completed', 'failed')),
    context TEXT,
    completed_at TEXT,
    PRIMARY KEY (task_id, step_name)
);

CREATE TABLE IF NOT EXISTS task_step_passes (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_name TEXT NOT NULL,
    pass INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('running', 'completed', 'failed')),
    context TEXT,
    started_at TEXT,
    completed_at TEXT,
    exit_verdict TEXT,
    exit_condition TEXT,
    exit_output_tail TEXT,
    PRIMARY KEY (task_id, step_name, pass)
);

CREATE TABLE IF NOT EXISTS chats (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('tmux', 'headless')),
    session_id TEXT NOT NULL,
    resume_count INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    completed_at TEXT,
    PRIMARY KEY (task_id, step_name)
);

CREATE TABLE IF NOT EXISTS dynamic_workflows (
    task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    yaml TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_processes (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_name TEXT NOT NULL,
    pid INTEGER NOT NULL,
    pgid INTEGER NOT NULL,
    start_time TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (task_id, step_name)
);

CREATE TABLE IF NOT EXISTS periodic_definitions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    cadence TEXT NOT NULL DEFAULT '',
    workflow_ref TEXT NOT NULL DEFAULT '',
    input TEXT NOT NULL DEFAULT '',
    priority TEXT NOT NULL DEFAULT '',
    paused INTEGER NOT NULL DEFAULT 0,
    config_paused INTEGER NOT NULL DEFAULT 0,
    after_name TEXT NOT NULL DEFAULT '',
    after_last_task_id INTEGER,
    next_fire_at TEXT,
    last_fired_at TEXT,
    last_task_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL,
    deleted_at TEXT,
    UNIQUE (project_id, name)
);

CREATE TABLE IF NOT EXISTS headless_restarts (
    task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    step_name TEXT NOT NULL,
    PRIMARY KEY (task_id, step_name)
);
";

/// Applies the baseline to a fresh database, accepts the current version,
/// upgrades versions 9 to 13, and refuses any other.
pub fn apply(conn: &Connection) -> Result<(), StoreError> {
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| StoreError::Open(e.to_string()))?;
    match version {
        0 => {
            conn.execute_batch(BASELINE)
                .map_err(|e| StoreError::Open(format!("failed to apply schema: {e}")))?;
            conn.pragma_update(None, "user_version", VERSION)
                .map_err(|e| StoreError::Open(format!("failed to set schema version: {e}")))
        }
        VERSION => Ok(()),
        // Versions 9 to 13 lack only tables, which the baseline creates if
        // missing, and the nullable `tasks.follow_up_of` and
        // `tasks.workflow_overlay` columns, added before the baseline indexes
        // `follow_up_of`.
        9..=13 => {
            add_task_column(conn, "follow_up_of", "INTEGER")?;
            add_task_column(conn, "workflow_overlay", "TEXT")?;
            conn.execute_batch(BASELINE)
                .map_err(|e| StoreError::Open(format!("failed to apply schema: {e}")))?;
            conn.pragma_update(None, "user_version", VERSION)
                .map_err(|e| StoreError::Open(format!("failed to set schema version: {e}")))
        }
        other => Err(StoreError::Open(format!(
            "database schema version {other} is not supported (this build uses {VERSION})"
        ))),
    }
}

/// Adds the nullable `tasks.<column>` when it is missing.
fn add_task_column(conn: &Connection, column: &str, kind: &str) -> Result<(), StoreError> {
    let fail = |e: rusqlite::Error| StoreError::Open(format!("failed to apply schema: {e}"));
    let has = conn
        .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = ?1")
        .and_then(|mut stmt| stmt.exists([column]))
        .map_err(fail)?;
    if !has {
        conn.execute(&format!("ALTER TABLE tasks ADD COLUMN {column} {kind}"), [])
            .map_err(fail)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_9_to_13_gain_the_nullable_task_columns() {
        for old in 9..=13 {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(BASELINE).unwrap();
            conn.execute_batch(&format!(
                "DROP INDEX idx_tasks_follow_up_of; ALTER TABLE tasks DROP COLUMN follow_up_of; \
                 ALTER TABLE tasks DROP COLUMN workflow_overlay; DROP TABLE task_step_prompt_appends; \
                 INSERT INTO projects (path, name) VALUES ('/p', 'p'); \
                 INSERT INTO tasks (project_id, input, created_at) VALUES (1, 'in', '2026-01-01T00:00:00Z'); \
                 PRAGMA user_version = {old};"
            ))
            .unwrap();
            apply(&conn).unwrap();
            let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
            assert_eq!(version, VERSION);
            let task = conn
                .query_row(&format!("SELECT {} FROM tasks WHERE id = 1", crate::tasks::TASK_COLUMNS), [], crate::tasks::scan_task)
                .unwrap();
            assert_eq!((task.input.as_str(), task.follow_up_of, task.workflow_overlay.as_str()), ("in", None, ""));
            let indexed: bool = conn
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_tasks_follow_up_of'", [], |r| r.get(0))
                .unwrap();
            assert!(indexed, "version {old}");
            let appends: bool = conn
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = 'task_step_prompt_appends'", [], |r| r.get(0))
                .unwrap();
            assert!(appends, "version {old}");
            apply(&conn).unwrap();
        }
    }
}
