package db

import (
	"database/sql"
	_ "embed"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"time"

	_ "modernc.org/sqlite"
)

//go:embed schema.sql
var schema string

// storedTimeLayout is the layout the driver writes under _time_format=sqlite.
const storedTimeLayout = "2006-01-02 15:04:05.999999999-07:00"

// DB wraps a *sql.DB. The connection is held in an unexported field rather
// than embedded so the raw Query/Exec/QueryRow/Begin surface is NOT promoted
// onto DB — every query must go through a named method on this type. That is
// the enforcement mechanism for the "no SQL outside internal/db" convention;
// see internal/db/CLAUDE.md.
type DB struct {
	sqlDB *sql.DB
	path  string

	dynamicGenMu sync.Mutex
	dynamicGen   map[int64]uint64 // per-project; see DynamicWorkflowGeneration
}

func Open(path string) (*DB, error) {
	if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		return nil, fmt.Errorf("failed to create database directory: %w", err)
	}

	// Without _time_format the driver writes time.Time.String() (local zone
	// plus an "m=" monotonic suffix), which SQLite date functions can't
	// parse. _time_format=sqlite with _timezone=UTC stores every bound time
	// as UTC storedTimeLayout; reads still parse the legacy forms.
	sqlDB, err := sql.Open("sqlite", path+"?_pragma=journal_mode(WAL)&_pragma=busy_timeout(5000)&_pragma=foreign_keys(ON)&_time_format=sqlite&_timezone=UTC")
	if err != nil {
		return nil, fmt.Errorf("failed to open database: %w", err)
	}

	// SQLite is single-writer; limit connections to prevent contention
	sqlDB.SetMaxOpenConns(1)

	db := &DB{sqlDB: sqlDB, path: path}

	if err := db.migrate(); err != nil {
		_ = sqlDB.Close()
		return nil, fmt.Errorf("failed to run migrations: %w", err)
	}

	return db, nil
}

// Close closes the underlying database connection.
func (db *DB) Close() error {
	return db.sqlDB.Close()
}

// migrations is the upgrade ladder, one func per schema version starting at
// 2 (index 0 brings a pre-migration-system database, implicitly version 1,
// up to version 2). The terminal schema version is derived from its length
// (see latestSchemaVersion) instead of being hardcoded a second time — before
// this, a fresh install's `INSERT ... VALUES (19)` and the last `if version <
// 19` block both encoded "19", and adding a migration meant remembering to
// update both.
//
// Each func performs only the schema/data change for its version; migrate()
// wraps the call with the version < N gate and the schema_version bookkeeping
// so individual migrations don't repeat that boilerplate.
var migrations = []func(db *DB) error{
	migrateV2,
	migrateV3,
	migrateV4,
	migrateV5,
	migrateV6,
	migrateV7,
	migrateV8,
	migrateV9,
	migrateV10,
	migrateV11,
	migrateV12,
	migrateV13,
	migrateV14,
	migrateV15,
	migrateV16,
	migrateV17,
	migrateV18,
	migrateV19,
	migrateV20,
	migrateV21,
	migrateV22,
	migrateV23,
	migrateV24,
	migrateV25,
	migrateV26,
	migrateV27,
	migrateV28,
	migrateV29,
	migrateV30,
	migrateV31,
	migrateV32,
	migrateV33,
	migrateV34,
	migrateV35,
}

// latestSchemaVersion is the schema version a fresh install lands on after
// applying schema.sql directly (schema.sql already reflects every migration
// below). migrations[0] upgrades the implicit version 1 to version 2, so the
// last migration's target version is len(migrations)+1.
var latestSchemaVersion = 1 + len(migrations)

func (db *DB) migrate() error {
	// Create schema version tracking
	_, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)`)
	if err != nil {
		return fmt.Errorf("failed to create schema_version table: %w", err)
	}

	var version int
	row := db.sqlDB.QueryRow(`SELECT COALESCE(MAX(version), 0) FROM schema_version`)
	if err := row.Scan(&version); err != nil {
		return fmt.Errorf("failed to read schema version: %w", err)
	}

	if version == 0 {
		// Fresh database — apply full schema
		if _, err := db.sqlDB.Exec(schema); err != nil {
			return fmt.Errorf("failed to apply schema: %w", err)
		}
		if _, err := db.sqlDB.Exec(`INSERT INTO schema_version (version) VALUES (?)`, latestSchemaVersion); err != nil {
			return fmt.Errorf("failed to set schema version: %w", err)
		}
		return nil
	}

	for i, m := range migrations {
		target := i + 2
		if version >= target {
			continue
		}
		if err := m(db); err != nil {
			return err
		}
		if _, err := db.sqlDB.Exec(`UPDATE schema_version SET version = ?`, target); err != nil {
			return fmt.Errorf("failed to set schema version: %w", err)
		}
	}

	return nil
}

// migrateV2 adds the workflow column to tasks.
func migrateV2(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN workflow TEXT NOT NULL DEFAULT ''`); err != nil {
		return fmt.Errorf("failed to add workflow column: %w", err)
	}
	return nil
}

// migrateV3 adds the context column to tasks.
func migrateV3(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN context TEXT`); err != nil {
		return fmt.Errorf("failed to add context column: %w", err)
	}
	return nil
}

// migrateV4 renames status values.
func migrateV4(db *DB) error {
	if _, err := db.sqlDB.Exec(`UPDATE tasks SET status = 'init' WHERE status = 'generating-title'`); err != nil {
		return fmt.Errorf("failed to rename generating-title status: %w", err)
	}
	if _, err := db.sqlDB.Exec(`UPDATE tasks SET status = 'awaiting-approval' WHERE status = 'awaiting_approval'`); err != nil {
		return fmt.Errorf("failed to rename awaiting_approval status: %w", err)
	}
	return nil
}

// migrateV5 adds the projects table and project_id to tasks.
func migrateV5(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS projects (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		path TEXT NOT NULL UNIQUE,
		name TEXT NOT NULL DEFAULT '',
		created_at DATETIME DEFAULT CURRENT_TIMESTAMP
	)`); err != nil {
		return fmt.Errorf("failed to create projects table: %w", err)
	}

	// Add project_id column (nullable initially for migration)
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN project_id INTEGER REFERENCES projects(id)`); err != nil {
		return fmt.Errorf("failed to add project_id column: %w", err)
	}

	// Create a default project for existing tasks
	if _, err := db.sqlDB.Exec(`INSERT OR IGNORE INTO projects (path, name) VALUES ('unknown', 'unknown')`); err != nil {
		return fmt.Errorf("failed to create default project: %w", err)
	}

	// Assign all existing tasks to the default project
	if _, err := db.sqlDB.Exec(`UPDATE tasks SET project_id = (SELECT id FROM projects WHERE path = 'unknown') WHERE project_id IS NULL`); err != nil {
		return fmt.Errorf("failed to assign tasks to default project: %w", err)
	}

	if _, err := db.sqlDB.Exec(`CREATE INDEX IF NOT EXISTS idx_tasks_project_id ON tasks(project_id)`); err != nil {
		return fmt.Errorf("failed to create project_id index: %w", err)
	}

	return nil
}

// migrateV6 adds the images column to tasks.
func migrateV6(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN images TEXT`); err != nil {
		return fmt.Errorf("failed to add images column: %w", err)
	}
	return nil
}

// migrateV7 adds priority to tasks and default_priority to projects.
func migrateV7(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN priority TEXT NOT NULL DEFAULT 'medium'`); err != nil {
		return fmt.Errorf("failed to add priority column to tasks: %w", err)
	}
	if _, err := db.sqlDB.Exec(`ALTER TABLE projects ADD COLUMN default_priority TEXT NOT NULL DEFAULT 'medium'`); err != nil {
		return fmt.Errorf("failed to add default_priority column to projects: %w", err)
	}
	return nil
}

// migrateV8 adds loop_iteration to tasks.
func migrateV8(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN loop_iteration INTEGER NOT NULL DEFAULT 0`); err != nil {
		return fmt.Errorf("failed to add loop_iteration column: %w", err)
	}
	return nil
}

// migrateV9 adds branch_name to tasks (user-provided branch template).
func migrateV9(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN branch_name TEXT NOT NULL DEFAULT ''`); err != nil {
		return fmt.Errorf("failed to add branch_name column: %w", err)
	}
	return nil
}

// migrateV10 adds the worktree boolean to tasks.
func migrateV10(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN worktree INTEGER NOT NULL DEFAULT 1`); err != nil {
		return fmt.Errorf("failed to add worktree column: %w", err)
	}
	return nil
}

// migrateV11 adds default_worktree to projects.
func migrateV11(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE projects ADD COLUMN default_worktree INTEGER NOT NULL DEFAULT 1`); err != nil {
		return fmt.Errorf("failed to add default_worktree column to projects: %w", err)
	}
	return nil
}

// migrateV12 adds the commits column to tasks.
func migrateV12(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN commits TEXT`); err != nil {
		return fmt.Errorf("failed to add commits column: %w", err)
	}
	return nil
}

// migrateV13 adds the task_dependencies table.
func migrateV13(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS task_dependencies (
		task_id INTEGER NOT NULL REFERENCES tasks(id),
		blocked_by INTEGER NOT NULL REFERENCES tasks(id),
		PRIMARY KEY (task_id, blocked_by)
	)`); err != nil {
		return fmt.Errorf("failed to create task_dependencies table: %w", err)
	}
	return nil
}

// migrateV14 adds target_branch and checkout_branch to tasks.
func migrateV14(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN target_branch TEXT NOT NULL DEFAULT ''`); err != nil {
		return fmt.Errorf("failed to add target_branch column: %w", err)
	}
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN checkout_branch TEXT NOT NULL DEFAULT ''`); err != nil {
		return fmt.Errorf("failed to add checkout_branch column: %w", err)
	}
	return nil
}

// migrateV15 adds worktree_detached to tasks.
func migrateV15(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN worktree_detached INTEGER NOT NULL DEFAULT 0`); err != nil {
		return fmt.Errorf("failed to add worktree_detached column: %w", err)
	}
	return nil
}

// migrateV16 adds the task_steps table.
func migrateV16(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS task_steps (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
		step_name TEXT NOT NULL,
		status TEXT NOT NULL DEFAULT 'running',
		context TEXT,
		exit_code INTEGER,
		started_at DATETIME,
		completed_at DATETIME,
		UNIQUE(task_id, step_name)
	)`); err != nil {
		return fmt.Errorf("failed to create task_steps table: %w", err)
	}
	return nil
}

// migrateV17 adds default_branch_mode and default_workflow to projects.
func migrateV17(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE projects ADD COLUMN default_branch_mode INTEGER NOT NULL DEFAULT 0`); err != nil {
		return fmt.Errorf("failed to add default_branch_mode column to projects: %w", err)
	}
	if _, err := db.sqlDB.Exec(`ALTER TABLE projects ADD COLUMN default_workflow TEXT NOT NULL DEFAULT ''`); err != nil {
		return fmt.Errorf("failed to add default_workflow column to projects: %w", err)
	}
	return nil
}

// migrateV18 adds the chats table.
func migrateV18(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS chats (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
		session_id TEXT NOT NULL,
		tmux_session_name TEXT,
		step_name TEXT,
		created_at DATETIME DEFAULT CURRENT_TIMESTAMP
	)`); err != nil {
		return fmt.Errorf("failed to create chats table: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE INDEX IF NOT EXISTS idx_chats_task_id ON chats(task_id)`); err != nil {
		return fmt.Errorf("failed to create idx_chats_task_id index: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE UNIQUE INDEX IF NOT EXISTS idx_chats_task_step ON chats(task_id, step_name)`); err != nil {
		return fmt.Errorf("failed to create idx_chats_task_step index: %w", err)
	}
	return nil
}

// migrateV19 adds the task_waits_on table for mid-step child-task suspension
// (StatusAwaitingChildren). Distinct from task_dependencies: edges here are
// inserted by create_tasks_and_wait/wait_for_tasks at suspend time and
// removed automatically when the parent resumes.
func migrateV19(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS task_waits_on (
		task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
		waits_on_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
		PRIMARY KEY (task_id, waits_on_id)
	)`); err != nil {
		return fmt.Errorf("failed to create task_waits_on table: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE INDEX IF NOT EXISTS idx_task_waits_on_waits_on ON task_waits_on(waits_on_id)`); err != nil {
		return fmt.Errorf("failed to create idx_task_waits_on_waits_on index: %w", err)
	}
	return nil
}

// migrateV20 adds the tracks table and tasks.track_id. A track is a named,
// mutable, hierarchical context container (see internal/task/track.go); tasks
// attach to one at create time and step prompts opt into its ancestor-
// concatenated context via {{track.*}} template vars. project_id NULL = global
// track (visible from every project). Slug uniqueness is per-scope, which a
// plain UNIQUE(project_id, slug) cannot express (SQLite treats NULLs as
// distinct), hence the two partial unique indexes.
func migrateV20(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS tracks (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		project_id INTEGER REFERENCES projects(id),
		parent_id INTEGER REFERENCES tracks(id),
		name TEXT NOT NULL DEFAULT '',
		slug TEXT NOT NULL DEFAULT '',
		workflow TEXT NOT NULL DEFAULT '',
		context TEXT NOT NULL DEFAULT '',
		created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
		updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
	)`); err != nil {
		return fmt.Errorf("failed to create tracks table: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_project_slug ON tracks(project_id, slug) WHERE project_id IS NOT NULL`); err != nil {
		return fmt.Errorf("failed to create idx_tracks_project_slug index: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_global_slug ON tracks(slug) WHERE project_id IS NULL`); err != nil {
		return fmt.Errorf("failed to create idx_tracks_global_slug index: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE INDEX IF NOT EXISTS idx_tracks_project_id ON tracks(project_id)`); err != nil {
		return fmt.Errorf("failed to create idx_tracks_project_id index: %w", err)
	}
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN track_id INTEGER REFERENCES tracks(id)`); err != nil {
		return fmt.Errorf("failed to add track_id column: %w", err)
	}
	return nil
}

// migrateV21 adds the description column to tracks: a stable one-liner
// describing the track's purpose, distinct from the accumulating context.
func migrateV21(db *DB) error {
	if _, err := db.sqlDB.Exec(`ALTER TABLE tracks ADD COLUMN description TEXT NOT NULL DEFAULT ''`); err != nil {
		return fmt.Errorf("failed to add description column to tracks: %w", err)
	}
	return nil
}

// migrateV22 renames the tasks.description column to tasks.input. The field was
// repurposed: `description` at the workflow/step level is now human-readable
// metadata, while the task's user-supplied input (formerly stored as
// "description") is now "input" — seeding {{task.input}} and step prompts.
// SQLite supports RENAME COLUMN since 3.25 (modernc.org/sqlite is well past it).
//
// The rename is guarded by a column-existence check so replaying the ladder on
// a database that already has the final schema (e.g. a fresh install rolled
// back to an earlier version) is a no-op rather than an error.
func migrateV22(db *DB) error {
	hasDescription, err := db.tasksHasColumn("description")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if !hasDescription {
		return nil // already renamed (or a fresh schema that never had it)
	}
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks RENAME COLUMN description TO input`); err != nil {
		return fmt.Errorf("failed to rename tasks.description to input: %w", err)
	}
	return nil
}

// migrateV23 adds the periodic_definitions table and tasks.periodic_id — the
// storage behind routines:. priority is stored raw (” = fall back to the
// project default at fire time). The partial idx_periodic_due index covers the
// scheduler's due-scan predicate.
func migrateV23(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS periodic_definitions (
		id INTEGER PRIMARY KEY AUTOINCREMENT,
		project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
		name TEXT NOT NULL,
		cadence TEXT NOT NULL,
		workflow_ref TEXT NOT NULL DEFAULT '',
		input TEXT NOT NULL DEFAULT '',
		priority TEXT NOT NULL DEFAULT '',
		paused INTEGER NOT NULL DEFAULT 0,
		config_paused INTEGER NOT NULL DEFAULT 0,
		next_fire_at DATETIME NOT NULL,
		last_fired_at DATETIME,
		last_task_id INTEGER REFERENCES tasks(id),
		deleted_at DATETIME,
		created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
		updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
		UNIQUE(project_id, name)
	)`); err != nil {
		return fmt.Errorf("failed to create periodic_definitions table: %w", err)
	}
	// Guarded by a column-existence check so replaying the ladder on a
	// database that already has the final schema (e.g. a fresh install rolled
	// back to an earlier version) is a no-op rather than an error — the CREATE
	// statements above/below are already idempotent via IF NOT EXISTS.
	hasPeriodicID, err := db.tasksHasColumn("periodic_id")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if !hasPeriodicID {
		if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN periodic_id INTEGER REFERENCES periodic_definitions(id)`); err != nil {
			return fmt.Errorf("failed to add periodic_id column: %w", err)
		}
	}
	if _, err := db.sqlDB.Exec(`CREATE INDEX IF NOT EXISTS idx_tasks_periodic_id ON tasks(periodic_id) WHERE periodic_id IS NOT NULL`); err != nil {
		return fmt.Errorf("failed to create idx_tasks_periodic_id index: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE INDEX IF NOT EXISTS idx_periodic_due ON periodic_definitions(next_fire_at) WHERE deleted_at IS NULL AND paused = 0`); err != nil {
		return fmt.Errorf("failed to create idx_periodic_due index: %w", err)
	}
	return nil
}

// migrateV24 adds tasks.hibernated_at — the marker set while a tmux task's
// interactive session has been hibernated (see the tmux: config block). The
// task stays in 'tmux' status; only restore, wake and the render sites read
// the column.
func migrateV24(db *DB) error {
	hasHibernatedAt, err := db.tasksHasColumn("hibernated_at")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if hasHibernatedAt {
		return nil
	}
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN hibernated_at DATETIME`); err != nil {
		return fmt.Errorf("failed to add hibernated_at column: %w", err)
	}
	return nil
}

// migrateV25 adds tasks.workdir — the agent start directory relative to the
// task's checkout. Existing rows read as empty (the checkout root).
func migrateV25(db *DB) error {
	hasWorkdir, err := db.tasksHasColumn("workdir")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if hasWorkdir {
		return nil
	}
	if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN workdir TEXT NOT NULL DEFAULT ''`); err != nil {
		return fmt.Errorf("failed to add workdir column: %w", err)
	}
	return nil
}

// migrateV26 adds tasks.not_before (earliest claim time for a pending task)
// and the after:-trigger columns on periodic_definitions.
func migrateV26(db *DB) error {
	hasNotBefore, err := db.tasksHasColumn("not_before")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if !hasNotBefore {
		if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN not_before DATETIME`); err != nil {
			return fmt.Errorf("failed to add not_before column: %w", err)
		}
	}
	hasAfterName, err := db.tableHasColumn("periodic_definitions", "after_name")
	if err != nil {
		return fmt.Errorf("failed to inspect periodic_definitions columns: %w", err)
	}
	if !hasAfterName {
		if _, err := db.sqlDB.Exec(`ALTER TABLE periodic_definitions ADD COLUMN after_name TEXT NOT NULL DEFAULT ''`); err != nil {
			return fmt.Errorf("failed to add after_name column: %w", err)
		}
		if _, err := db.sqlDB.Exec(`ALTER TABLE periodic_definitions ADD COLUMN after_last_task_id INTEGER`); err != nil {
			return fmt.Errorf("failed to add after_last_task_id column: %w", err)
		}
	}
	return nil
}

// migrateV27 adds the fanout child identity columns on tasks, their unique
// index, and the task_published_items table.
func migrateV27(db *DB) error {
	hasParent, err := db.tasksHasColumn("fanout_parent_id")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if !hasParent {
		for _, stmt := range []string{
			`ALTER TABLE tasks ADD COLUMN fanout_parent_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL`,
			`ALTER TABLE tasks ADD COLUMN fanout_step TEXT NOT NULL DEFAULT ''`,
			`ALTER TABLE tasks ADD COLUMN fanout_item TEXT NOT NULL DEFAULT ''`,
			`ALTER TABLE tasks ADD COLUMN fanout_attempts INTEGER NOT NULL DEFAULT 0`,
		} {
			if _, err := db.sqlDB.Exec(stmt); err != nil {
				return fmt.Errorf("failed to add fanout columns: %w", err)
			}
		}
	}
	if _, err := db.sqlDB.Exec(`CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_fanout_item ON tasks(fanout_parent_id, fanout_step, fanout_item) WHERE fanout_parent_id IS NOT NULL`); err != nil {
		return fmt.Errorf("failed to create idx_tasks_fanout_item index: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS task_published_items (
		task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
		step_name TEXT NOT NULL,
		items_json TEXT NOT NULL,
		published_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
		PRIMARY KEY (task_id, step_name)
	)`); err != nil {
		return fmt.Errorf("failed to create task_published_items table: %w", err)
	}
	return nil
}

// timeColumns lists every time column in the schema. Its identifiers are
// interpolated into SQL by migrateV28 (placeholders can't bind identifiers),
// so it must only ever hold constants.
var timeColumns = []struct{ table, column string }{
	{"tasks", "created_at"},
	{"tasks", "started_at"},
	{"tasks", "completed_at"},
	{"tasks", "updated_at"},
	{"tasks", "hibernated_at"},
	{"tasks", "not_before"},
	{"task_steps", "started_at"},
	{"task_steps", "completed_at"},
	{"chats", "created_at"},
	{"chats", "completed_at"},
	{"projects", "created_at"},
	{"tracks", "created_at"},
	{"tracks", "updated_at"},
	{"periodic_definitions", "next_fire_at"},
	{"periodic_definitions", "last_fired_at"},
	{"periodic_definitions", "deleted_at"},
	{"periodic_definitions", "created_at"},
	{"periodic_definitions", "updated_at"},
	{"task_published_items", "published_at"},
	{"agent_processes", "recorded_at"},
	{"dynamic_workflows", "created_at"},
}

// migrateV28 rewrites legacy timestamp text (Go time.Time.String() with a
// local offset and "m=" suffix, plus older ±HH:MM and T…Z forms) into UTC
// storedTimeLayout, so SQLite date functions and text comparisons work.
// Plain CURRENT_TIMESTAMP values are already UTC and are kept; values the
// driver can't parse are left untouched.
//
// The scan runs outside the transaction: in WAL mode a transaction that reads
// first and then writes fails with SQLITE_BUSY_SNAPSHOT (busy_timeout does not
// retry it) if another process commits in between, e.g. a still-running older
// daemon. Each UPDATE matches the scanned text so a value changed since the
// scan is not overwritten.
func migrateV28(db *DB) error {
	type rewrite struct {
		table, column string
		rowid         int64
		old, value    string
	}
	var rewrites []rewrite
	for _, c := range timeColumns {
		// Columns added by later migrations don't exist yet and hold no legacy text.
		has, err := db.tableHasColumn(c.table, c.column)
		if err != nil {
			return fmt.Errorf("failed to inspect %s columns: %w", c.table, err)
		}
		if !has {
			continue
		}
		rows, err := db.sqlDB.Query(fmt.Sprintf(`SELECT rowid, %[2]s, CAST(%[2]s AS TEXT) FROM %[1]s WHERE %[2]s IS NOT NULL`, c.table, c.column))
		if err != nil {
			return fmt.Errorf("failed to normalize %s.%s: %w", c.table, c.column, err)
		}
		for rows.Next() {
			var rowid int64
			var parsed any
			var raw string
			if err := rows.Scan(&rowid, &parsed, &raw); err != nil {
				_ = rows.Close()
				return fmt.Errorf("failed to normalize %s.%s: %w", c.table, c.column, err)
			}
			t, ok := parsed.(time.Time)
			if !ok {
				continue
			}
			if _, err := time.Parse(time.DateTime, raw); err == nil {
				continue
			}
			if v := t.UTC().Format(storedTimeLayout); v != raw {
				rewrites = append(rewrites, rewrite{c.table, c.column, rowid, raw, v})
			}
		}
		if err := rows.Close(); err != nil {
			return fmt.Errorf("failed to normalize %s.%s: %w", c.table, c.column, err)
		}
		if err := rows.Err(); err != nil {
			return fmt.Errorf("failed to normalize %s.%s: %w", c.table, c.column, err)
		}
	}
	if len(rewrites) == 0 {
		return nil
	}

	tx, err := db.sqlDB.Begin()
	if err != nil {
		return fmt.Errorf("failed to begin timestamp migration: %w", err)
	}
	defer func() { _ = tx.Rollback() }()
	for _, r := range rewrites {
		q := fmt.Sprintf(`UPDATE %[1]s SET %[2]s = ? WHERE rowid = ? AND CAST(%[2]s AS TEXT) = ?`, r.table, r.column)
		if _, err := tx.Exec(q, r.value, r.rowid, r.old); err != nil {
			return fmt.Errorf("failed to normalize %s.%s: %w", r.table, r.column, err)
		}
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("failed to commit timestamp migration: %w", err)
	}
	return nil
}

// migrateV29 adds the per-step automatic retry counter and the last step
// failure's class on tasks.
func migrateV29(db *DB) error {
	has, err := db.tasksHasColumn("step_attempts")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if has {
		return nil
	}
	for _, stmt := range []string{
		`ALTER TABLE tasks ADD COLUMN step_attempts INTEGER NOT NULL DEFAULT 0`,
		`ALTER TABLE tasks ADD COLUMN last_failure_class TEXT`,
	} {
		if _, err := db.sqlDB.Exec(stmt); err != nil {
			return fmt.Errorf("failed to add step retry columns: %w", err)
		}
	}
	return nil
}

// migrateV30 adds the chat kind (tmux | headless), the headless resume
// counter and the headless completion stamp on chats. Existing rows are tmux.
func migrateV30(db *DB) error {
	for _, col := range []struct{ name, def string }{
		{"kind", `kind TEXT NOT NULL DEFAULT 'tmux'`},
		{"resume_count", `resume_count INTEGER NOT NULL DEFAULT 0`},
		{"completed_at", `completed_at DATETIME`},
	} {
		has, err := db.tableHasColumn("chats", col.name)
		if err != nil {
			return fmt.Errorf("failed to inspect chats columns: %w", err)
		}
		if has {
			continue
		}
		if _, err := db.sqlDB.Exec(`ALTER TABLE chats ADD COLUMN ` + col.def); err != nil {
			return fmt.Errorf("failed to add chats.%s: %w", col.name, err)
		}
	}
	return nil
}

// migrateV31 adds headless_restarts, the tombstones an explicit reset leaves
// for the headless chats it deletes.
func migrateV31(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS headless_restarts (
		task_id INTEGER NOT NULL,
		step_name TEXT NOT NULL,
		PRIMARY KEY (task_id, step_name)
	)`); err != nil {
		return fmt.Errorf("failed to create headless_restarts: %w", err)
	}
	return nil
}

// migrateV32 adds the create_tasks_and_wait child identity columns on tasks
// and their unique index.
func migrateV32(db *DB) error {
	hasParent, err := db.tasksHasColumn("spawn_parent_id")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if !hasParent {
		for _, stmt := range []string{
			`ALTER TABLE tasks ADD COLUMN spawn_parent_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL`,
			`ALTER TABLE tasks ADD COLUMN spawn_step TEXT NOT NULL DEFAULT ''`,
			`ALTER TABLE tasks ADD COLUMN spawn_key TEXT NOT NULL DEFAULT ''`,
		} {
			if _, err := db.sqlDB.Exec(stmt); err != nil {
				return fmt.Errorf("failed to add spawn columns: %w", err)
			}
		}
	}
	if _, err := db.sqlDB.Exec(`CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_spawn_key ON tasks(spawn_parent_id, spawn_step, spawn_key) WHERE spawn_parent_id IS NOT NULL`); err != nil {
		return fmt.Errorf("failed to create idx_tasks_spawn_key index: %w", err)
	}
	return nil
}

// migrateV33 adds the wall-clock timeout retry counter on tasks and
// agent_processes, the live agent process group of each running task step.
// The table holds only identity (pid, pgid, start time), never a command,
// env or prompt.
func migrateV33(db *DB) error {
	has, err := db.tasksHasColumn("timeout_attempts")
	if err != nil {
		return fmt.Errorf("failed to inspect tasks columns: %w", err)
	}
	if !has {
		if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN timeout_attempts INTEGER NOT NULL DEFAULT 0`); err != nil {
			return fmt.Errorf("failed to add tasks.timeout_attempts: %w", err)
		}
	}
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS agent_processes (
		task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
		step_name TEXT NOT NULL,
		pid INTEGER NOT NULL,
		pgid INTEGER NOT NULL,
		start_time TEXT NOT NULL,
		recorded_at DATETIME NOT NULL,
		PRIMARY KEY (task_id, step_name)
	)`); err != nil {
		return fmt.Errorf("failed to create agent_processes: %w", err)
	}
	return nil
}

// migrateV34 adds the verify note of a task's last merge and the verify fix
// task marker (the id of the merged task whose failed verify spawned it; a
// plain integer so deleting that task keeps the marker).
func migrateV34(db *DB) error {
	for _, col := range []struct{ name, def string }{
		{"verify_note", `TEXT NOT NULL DEFAULT ''`},
		{"verify_fix_for", `INTEGER NOT NULL DEFAULT 0`},
	} {
		has, err := db.tasksHasColumn(col.name)
		if err != nil {
			return fmt.Errorf("failed to inspect tasks columns: %w", err)
		}
		if has {
			continue
		}
		if _, err := db.sqlDB.Exec(`ALTER TABLE tasks ADD COLUMN ` + col.name + ` ` + col.def); err != nil {
			return fmt.Errorf("failed to add tasks.%s: %w", col.name, err)
		}
	}
	return nil
}

// migrateV35 adds dynamic_workflows, the YAML definitions of tasks created with
// workflow_yaml.
func migrateV35(db *DB) error {
	if _, err := db.sqlDB.Exec(`CREATE TABLE IF NOT EXISTS dynamic_workflows (
		task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
		project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
		yaml TEXT NOT NULL,
		created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
	)`); err != nil {
		return fmt.Errorf("failed to create dynamic_workflows: %w", err)
	}
	if _, err := db.sqlDB.Exec(`CREATE INDEX IF NOT EXISTS idx_dynamic_workflows_project ON dynamic_workflows(project_id)`); err != nil {
		return fmt.Errorf("failed to create idx_dynamic_workflows_project: %w", err)
	}
	return nil
}

// tasksHasColumn reports whether the tasks table has a column with the given
// name, via PRAGMA table_info.
func (db *DB) tasksHasColumn(name string) (bool, error) {
	return db.tableHasColumn("tasks", name)
}

// tableHasColumn reports whether table has a column with the given name.
func (db *DB) tableHasColumn(table, name string) (bool, error) {
	var n int
	err := db.sqlDB.QueryRow(`SELECT COUNT(*) FROM pragma_table_info(?) WHERE name = ?`, table, name).Scan(&n)
	return n > 0, err
}

func (db *DB) Path() string {
	return db.path
}
