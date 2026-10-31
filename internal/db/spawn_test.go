package db

import (
	"path/filepath"
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
)

func mustCreateSpawnedChild(t *testing.T, db *DB, projectID int64, origin task.SpawnOrigin) *task.Task {
	t.Helper()
	tk, err := db.CreateSpawnedChildTask(projectID, "child-"+origin.Key, "input", "", "wf", "", "", "", "", task.StatusPending, task.PriorityMedium, true, nil, nil, origin)
	if err != nil {
		t.Fatalf("create spawned child %+v: %v", origin, err)
	}
	return tk
}

func TestSpawnedChildIdentity(t *testing.T) {
	db := openTestDBForWaits(t)
	pid := mustProject(t, db, "/p")
	parent := mustCreateTaskForWaits(t, db, pid, "parent")
	origin := task.SpawnOrigin{ParentID: parent.ID, Step: "spawn", Key: "k1"}

	if got, err := db.GetSpawnedChild(parent.ID, "spawn", "k1"); err != nil || got != nil {
		t.Fatalf("GetSpawnedChild before create = %v, %v; want nil, nil", got, err)
	}
	child := mustCreateSpawnedChild(t, db, pid, origin)
	got, err := db.GetSpawnedChild(parent.ID, "spawn", "k1")
	if err != nil || got == nil || got.ID != child.ID {
		t.Fatalf("GetSpawnedChild = %v, %v; want #%d", got, err, child.ID)
	}

	if _, err := db.CreateSpawnedChildTask(pid, "dup", "dup", "", "wf", "", "", "", "", task.StatusPending, task.PriorityMedium, true, nil, nil, origin); err == nil {
		t.Fatal("duplicate (parent, step, key) insert succeeded, want constraint error")
	}
	mustCreateSpawnedChild(t, db, pid, task.SpawnOrigin{ParentID: parent.ID, Step: "other", Key: "k1"})

	if err := db.ReleaseSpawnKey(child.ID); err != nil {
		t.Fatalf("ReleaseSpawnKey: %v", err)
	}
	if got, _ := db.GetSpawnedChild(parent.ID, "spawn", "k1"); got != nil {
		t.Errorf("released key still finds #%d", got.ID)
	}
	again := mustCreateSpawnedChild(t, db, pid, origin)

	if err := db.DeleteTask(parent.ID); err != nil {
		t.Fatalf("DeleteTask: %v", err)
	}
	var parentID *int64
	if err := db.sqlDB.QueryRow(`SELECT spawn_parent_id FROM tasks WHERE id = ?`, again.ID).Scan(&parentID); err != nil {
		t.Fatalf("child gone after parent delete: %v", err)
	}
	if parentID != nil {
		t.Errorf("spawn_parent_id = %d, want NULL", *parentID)
	}
}

func TestMigrateV32AddsSpawnIdentity(t *testing.T) {
	database, err := Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	defer database.Close()

	pid := mustProject(t, database, "/p")
	seeded := mustCreateTaskForWaits(t, database, pid, "legacy")
	for _, stmt := range []string{
		`DROP INDEX idx_tasks_spawn_key`,
		`ALTER TABLE tasks DROP COLUMN spawn_parent_id`,
		`ALTER TABLE tasks DROP COLUMN spawn_step`,
		`ALTER TABLE tasks DROP COLUMN spawn_key`,
		`UPDATE schema_version SET version = 31`,
	} {
		if _, err := database.sqlDB.Exec(stmt); err != nil {
			t.Fatalf("%s: %v", stmt, err)
		}
	}
	if err := database.migrate(); err != nil {
		t.Fatalf("migrate: %v", err)
	}

	origin := task.SpawnOrigin{ParentID: seeded.ID, Step: "s", Key: "k"}
	mustCreateSpawnedChild(t, database, pid, origin)
	if _, err := database.CreateSpawnedChildTask(pid, "dup", "dup", "", "wf", "", "", "", "", task.StatusPending, task.PriorityMedium, true, nil, nil, origin); err == nil {
		t.Error("duplicate spawned child insert succeeded; idx_tasks_spawn_key missing")
	}
}
