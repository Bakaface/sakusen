package db

import (
	"path/filepath"
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
)

// TestMigrateV34VerifyColumns rolls a database back to version 33 by dropping
// the verify columns, then checks migrate() restores them and that re-running
// migrateV34 is a no-op.
func TestMigrateV34VerifyColumns(t *testing.T) {
	database, err := Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	defer database.Close()

	pid := mustProject(t, database, "/p")
	seeded := mustCreateTaskForWaits(t, database, pid, "legacy")
	for _, stmt := range []string{
		`ALTER TABLE tasks DROP COLUMN verify_note`,
		`ALTER TABLE tasks DROP COLUMN verify_fix_for`,
		`UPDATE schema_version SET version = 33`,
	} {
		if _, err := database.sqlDB.Exec(stmt); err != nil {
			t.Fatalf("%s: %v", stmt, err)
		}
	}
	if err := database.migrate(); err != nil {
		t.Fatalf("migrate: %v", err)
	}
	for _, col := range []string{"verify_note", "verify_fix_for"} {
		if has, err := database.tasksHasColumn(col); err != nil || !has {
			t.Errorf("tasks.%s missing after migrate (err=%v)", col, err)
		}
	}
	got, err := database.GetTask(seeded.ID)
	if err != nil {
		t.Fatalf("GetTask after migrate: %v", err)
	}
	if got.VerifyNote != "" || got.VerifyFixFor != 0 {
		t.Errorf("pre-existing row verify_note/verify_fix_for = %q/%d, want empty/0", got.VerifyNote, got.VerifyFixFor)
	}
	if err := migrateV34(database); err != nil {
		t.Fatalf("re-running migrateV34: %v", err)
	}
}

func TestVerifyNoteAndFixForRoundTrip(t *testing.T) {
	db := openTestDBForWaits(t)
	pid := mustProject(t, db, "/p")
	tk := mustCreateTaskForWaits(t, db, pid, "a")

	if err := db.SetTaskVerifyNote(tk.ID, "Verify note: broke"); err != nil {
		t.Fatalf("SetTaskVerifyNote: %v", err)
	}
	if err := db.SetTaskVerifyFixFor(tk.ID, 42); err != nil {
		t.Fatalf("SetTaskVerifyFixFor: %v", err)
	}
	got, err := db.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.VerifyNote != "Verify note: broke" || got.VerifyFixFor != 42 {
		t.Errorf("verify_note/verify_fix_for = %q/%d, want note/42", got.VerifyNote, got.VerifyFixFor)
	}
	tasks, err := db.GetTasksByProject(pid)
	if err != nil || len(tasks) != 1 || tasks[0].VerifyFixFor != 42 {
		t.Errorf("GetTasksByProject = %+v, %v; want the marker on the listed row", tasks, err)
	}
}

func TestGetOpenVerifyFixTask(t *testing.T) {
	db := openTestDBForWaits(t)
	pid := mustProject(t, db, "/p")
	other := mustProject(t, db, "/other")

	if got, err := db.GetOpenVerifyFixTask(pid); err != nil || got != nil {
		t.Fatalf("GetOpenVerifyFixTask on empty project = %v, %v; want nil, nil", got, err)
	}

	mustCreateTaskForWaits(t, db, pid, "plain") // verify_fix_for = 0
	markFix := func(projectID int64, title string, status task.Status) *task.Task {
		t.Helper()
		tk := mustCreateTaskForWaits(t, db, projectID, title)
		if err := db.SetTaskVerifyFixFor(tk.ID, 1); err != nil {
			t.Fatal(err)
		}
		if _, err := db.sqlDB.Exec(`UPDATE tasks SET status = ? WHERE id = ?`, status, tk.ID); err != nil {
			t.Fatal(err)
		}
		return tk
	}
	markFix(pid, "done", task.StatusCompleted)
	markFix(pid, "dead", task.StatusFailed)
	markFix(other, "elsewhere", task.StatusPending)
	if got, err := db.GetOpenVerifyFixTask(pid); err != nil || got != nil {
		t.Fatalf("GetOpenVerifyFixTask with only closed/foreign fix tasks = %v, %v; want nil, nil", got, err)
	}

	open := markFix(pid, "open", task.StatusMergeFailed)
	got, err := db.GetOpenVerifyFixTask(pid)
	if err != nil || got == nil || got.ID != open.ID {
		t.Fatalf("GetOpenVerifyFixTask = %v, %v; want #%d", got, err, open.ID)
	}
}

func TestAppendTaskInput(t *testing.T) {
	db := openTestDBForWaits(t)
	pid := mustProject(t, db, "/p")
	tk := mustCreateTaskForWaits(t, db, pid, "a")

	if err := db.AppendTaskInput(tk.ID, "\n\nmore"); err != nil {
		t.Fatalf("AppendTaskInput: %v", err)
	}
	got, err := db.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if want := tk.Input + "\n\nmore"; got.Input != want {
		t.Errorf("Input = %q, want %q", got.Input, want)
	}
}
