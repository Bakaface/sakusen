package db

import (
	"database/sql"
	"errors"
	"fmt"
	"path/filepath"
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
)

const dynamicYAML = "steps:\n  - name: one\n    prompt: go\n"

func openDynamicTestDB(t *testing.T) (*DB, *Project) {
	t.Helper()
	database, err := Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject("/tmp/dyn-a")
	if err != nil {
		t.Fatal(err)
	}
	return database, proj
}

func createDynamic(database *DB, projectID int64, status task.Status, yaml string) (*task.Task, error) {
	return database.CreateDynamicWorkflowTask(projectID, "t", "in", "t", "", "", "", "", status, task.PriorityMedium, true, nil, nil, yaml, nil, nil)
}

func mustCreateDynamic(t *testing.T, database *DB, projectID int64, status task.Status) *task.Task {
	t.Helper()
	tk, err := createDynamic(database, projectID, status, dynamicYAML)
	if err != nil {
		t.Fatal(err)
	}
	return tk
}

func TestCreateDynamicWorkflowTask_NamesTaskAndStoresDefinition(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	before := database.DynamicWorkflowGeneration(proj.ID)

	tk := mustCreateDynamic(t, database, proj.ID, task.StatusPending)

	if want := fmt.Sprintf("dynamic:%d", tk.ID); tk.Workflow != want {
		t.Errorf("workflow = %q, want %q", tk.Workflow, want)
	}
	got, err := database.GetDynamicWorkflow(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got != dynamicYAML {
		t.Errorf("yaml = %q, want %q", got, dynamicYAML)
	}
	if after := database.DynamicWorkflowGeneration(proj.ID); after != before+1 {
		t.Errorf("generation = %d, want %d", after, before+1)
	}
}

func TestCreateDynamicWorkflowTask_RecordsOrigins(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	parent := mustCreateDynamic(t, database, proj.ID, task.StatusRunning)
	origin := task.FanoutOrigin{ParentID: parent.ID, Step: "fan", Item: "a"}

	child, err := database.CreateDynamicWorkflowTask(proj.ID, "c", "in", "c", "", "", "", "", task.StatusPending, task.PriorityMedium, true, nil, nil, dynamicYAML, &origin, nil)
	if err != nil {
		t.Fatal(err)
	}
	if child.FanoutParentID == nil || *child.FanoutParentID != parent.ID || child.FanoutStep != "fan" || child.FanoutItem != "a" {
		t.Errorf("fanout origin not recorded: %+v", child)
	}
}

func TestCreateDynamicWorkflowTask_RecordsSpawnOrigin(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	parent := mustCreateDynamic(t, database, proj.ID, task.StatusRunning)
	origin := task.SpawnOrigin{ParentID: parent.ID, Step: "spawn", Key: "k"}

	child, err := database.CreateDynamicWorkflowTask(proj.ID, "c", "in", "c", "", "", "", "", task.StatusPending, task.PriorityMedium, true, nil, nil, dynamicYAML, nil, &origin)
	if err != nil {
		t.Fatal(err)
	}

	got, err := database.GetSpawnedChild(parent.ID, "spawn", "k")
	if err != nil {
		t.Fatal(err)
	}
	if got == nil || got.ID != child.ID {
		t.Errorf("GetSpawnedChild = %+v, want task %d", got, child.ID)
	}
}

func TestCreateDynamicWorkflowTask_IsAtomic(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	if _, err := database.sqlDB.Exec(`CREATE TRIGGER reject_dynamic BEFORE INSERT ON dynamic_workflows
		BEGIN SELECT RAISE(ABORT, 'rejected'); END`); err != nil {
		t.Fatal(err)
	}
	before := database.DynamicWorkflowGeneration(proj.ID)

	if _, err := createDynamic(database, proj.ID, task.StatusPending, dynamicYAML); err == nil {
		t.Fatal("expected the definition insert to fail")
	}

	if n := countRows(t, database, "tasks", "project_id = ?", proj.ID); n != 0 {
		t.Errorf("tasks rows = %d, want 0", n)
	}
	if after := database.DynamicWorkflowGeneration(proj.ID); after != before {
		t.Errorf("generation moved to %d on a failed create", after)
	}
}

func TestDynamicWorkflow_RemovedWithTask(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	tk := mustCreateDynamic(t, database, proj.ID, task.StatusCompleted)

	if err := database.DeleteTask(tk.ID); err != nil {
		t.Fatal(err)
	}

	if _, err := database.GetDynamicWorkflow(tk.ID); !errors.Is(err, sql.ErrNoRows) {
		t.Errorf("GetDynamicWorkflow after delete: err = %v, want ErrNoRows", err)
	}
}

func TestDynamicWorkflow_RemovedWithProject(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	tk := mustCreateDynamic(t, database, proj.ID, task.StatusCompleted)

	if err := database.DeleteProject(proj.ID); err != nil {
		t.Fatal(err)
	}

	if _, err := database.GetDynamicWorkflow(tk.ID); !errors.Is(err, sql.ErrNoRows) {
		t.Errorf("GetDynamicWorkflow after project delete: err = %v, want ErrNoRows", err)
	}
}

func TestListActiveDynamicWorkflows(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	other, err := database.GetOrCreateProject("/tmp/dyn-b")
	if err != nil {
		t.Fatal(err)
	}

	pending := mustCreateDynamic(t, database, proj.ID, task.StatusPending)
	running := mustCreateDynamic(t, database, proj.ID, task.StatusRunning)
	for _, status := range []task.Status{task.StatusCompleted, task.StatusFailed, task.StatusMergeFailed} {
		mustCreateDynamic(t, database, proj.ID, status)
	}
	mustCreateDynamic(t, database, other.ID, task.StatusPending)
	replaced := mustCreateDynamic(t, database, proj.ID, task.StatusFailed)
	if err := database.ResetTaskForContinue(replaced.ID, "named", "again"); err != nil {
		t.Fatal(err)
	}

	rows, err := database.ListActiveDynamicWorkflows(proj.ID)
	if err != nil {
		t.Fatal(err)
	}
	if len(rows) != 2 || rows[0].TaskID != pending.ID || rows[1].TaskID != running.ID {
		t.Fatalf("rows = %+v, want tasks %d and %d", rows, pending.ID, running.ID)
	}
	if rows[0].YAML != dynamicYAML {
		t.Errorf("yaml = %q", rows[0].YAML)
	}
}

func TestDynamicWorkflowGeneration_IsPerProject(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	other, err := database.GetOrCreateProject("/tmp/dyn-b")
	if err != nil {
		t.Fatal(err)
	}

	database.BumpDynamicWorkflowGeneration(proj.ID)

	if got := database.DynamicWorkflowGeneration(proj.ID); got != 1 {
		t.Errorf("generation = %d, want 1", got)
	}
	if got := database.DynamicWorkflowGeneration(other.ID); got != 0 {
		t.Errorf("other project's generation = %d, want 0", got)
	}
}

func TestMigrateV35AddsDynamicWorkflows(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	if _, err := database.sqlDB.Exec(`DROP TABLE dynamic_workflows`); err != nil {
		t.Fatal(err)
	}
	if _, err := database.sqlDB.Exec(`UPDATE schema_version SET version = 34`); err != nil {
		t.Fatal(err)
	}

	if err := database.migrate(); err != nil {
		t.Fatalf("migrate: %v", err)
	}

	tk := mustCreateDynamic(t, database, proj.ID, task.StatusPending)
	if _, err := database.GetDynamicWorkflow(tk.ID); err != nil {
		t.Errorf("GetDynamicWorkflow after migrating: %v", err)
	}
	if n := countRows(t, database, "sqlite_master", "type = 'index' AND name = ?", "idx_dynamic_workflows_project"); n != 1 {
		t.Errorf("project index count = %d, want 1", n)
	}
	if err := database.DeleteTask(tk.ID); err != nil {
		t.Fatalf("DeleteTask on the migrated table: %v", err)
	}
	if _, err := database.GetDynamicWorkflow(tk.ID); !errors.Is(err, sql.ErrNoRows) {
		t.Errorf("GetDynamicWorkflow after delete: err = %v, want ErrNoRows", err)
	}
}

func TestReplacePendingDynamicWorkflow(t *testing.T) {
	const replacement = "steps:\n  - name: new\n    prompt: go\n"
	database, proj := openDynamicTestDB(t)

	assertOutcome := func(t *testing.T, id int64, want bool) {
		t.Helper()
		gen := database.DynamicWorkflowGeneration(proj.ID)
		got, err := database.ReplacePendingDynamicWorkflow(id, proj.ID, replacement)
		if err != nil || got != want {
			t.Fatalf("Replace = %v, %v, want %v", got, err, want)
		}
		stored, err := database.GetDynamicWorkflow(id)
		if err != nil {
			t.Fatal(err)
		}
		wantGen, wantYAML := gen, dynamicYAML
		if want {
			wantGen, wantYAML = gen+1, replacement
		}
		if stored != wantYAML || database.DynamicWorkflowGeneration(proj.ID) != wantGen {
			t.Errorf("stored %q generation %d, want %q and %d", stored, database.DynamicWorkflowGeneration(proj.ID), wantYAML, wantGen)
		}
	}

	t.Run("pending", func(t *testing.T) {
		assertOutcome(t, mustCreateDynamic(t, database, proj.ID, task.StatusPending).ID, true)
	})
	t.Run("init", func(t *testing.T) {
		assertOutcome(t, mustCreateDynamic(t, database, proj.ID, task.StatusInit).ID, false)
	})
	t.Run("after claim", func(t *testing.T) {
		tk := mustCreateDynamic(t, database, proj.ID, task.StatusPending)
		if ok, err := database.ClaimTask(tk.ID); err != nil || !ok {
			t.Fatalf("claim = %v, %v", ok, err)
		}
		assertOutcome(t, tk.ID, false)
	})
	t.Run("past the first step", func(t *testing.T) {
		tk := mustCreateDynamic(t, database, proj.ID, task.StatusPending)
		if err := database.UpdateTaskStep(tk.ID, 1, "two"); err != nil {
			t.Fatal(err)
		}
		assertOutcome(t, tk.ID, false)
	})
	t.Run("with a step row", func(t *testing.T) {
		tk := mustCreateDynamic(t, database, proj.ID, task.StatusPending)
		if err := database.CreateTaskStep(tk.ID, "one"); err != nil {
			t.Fatal(err)
		}
		assertOutcome(t, tk.ID, false)
	})
	t.Run("continued under a named workflow", func(t *testing.T) {
		tk := mustCreateDynamic(t, database, proj.ID, task.StatusFailed)
		if err := database.ResetTaskForContinue(tk.ID, "named", "again"); err != nil {
			t.Fatal(err)
		}
		assertOutcome(t, tk.ID, false)
	})
}

func TestReplaceStartedDynamicWorkflow(t *testing.T) {
	const replacement = "steps:\n  - name: two\n    prompt: go\n"
	setup := func(t *testing.T) (*DB, *Project, *task.Task) {
		t.Helper()
		database, proj := openDynamicTestDB(t)
		tk := mustCreateDynamic(t, database, proj.ID, task.StatusAwaitingApproval)
		if err := database.UpdateTaskStep(tk.ID, 1, "one"); err != nil {
			t.Fatal(err)
		}
		return database, proj, tk
	}
	assertUnchanged := func(t *testing.T, database *DB, proj *Project, id int64, gen uint64) {
		t.Helper()
		if got, err := database.GetDynamicWorkflow(id); err != nil || got != dynamicYAML {
			t.Errorf("yaml = %q, %v", got, err)
		}
		if got := database.DynamicWorkflowGeneration(proj.ID); got != gen {
			t.Errorf("generation = %d, want %d", got, gen)
		}
	}

	t.Run("matching snapshot replaces", func(t *testing.T) {
		database, proj, tk := setup(t)
		gen := database.DynamicWorkflowGeneration(proj.ID)
		ok, err := database.ReplaceStartedDynamicWorkflow(tk.ID, proj.ID, 1, "one", task.StatusAwaitingApproval, replacement)
		if err != nil || !ok {
			t.Fatalf("replace = %v, %v", ok, err)
		}
		if got, _ := database.GetDynamicWorkflow(tk.ID); got != replacement {
			t.Errorf("yaml = %q", got)
		}
		if got := database.DynamicWorkflowGeneration(proj.ID); got != gen+1 {
			t.Errorf("generation = %d, want %d", got, gen+1)
		}
	})

	mismatches := []struct {
		name        string
		stepIndex   int
		currentStep string
		status      task.Status
	}{
		{"status", 1, "one", task.StatusRunning},
		{"step index", 2, "one", task.StatusAwaitingApproval},
		{"current step", 1, "two", task.StatusAwaitingApproval},
	}
	for _, tc := range mismatches {
		t.Run(tc.name+" moved", func(t *testing.T) {
			database, proj, tk := setup(t)
			gen := database.DynamicWorkflowGeneration(proj.ID)
			ok, err := database.ReplaceStartedDynamicWorkflow(tk.ID, proj.ID, tc.stepIndex, tc.currentStep, tc.status, replacement)
			if err != nil || ok {
				t.Fatalf("replace = %v, %v", ok, err)
			}
			assertUnchanged(t, database, proj, tk.ID, gen)
		})
	}

	t.Run("task now runs a named workflow", func(t *testing.T) {
		database, proj := openDynamicTestDB(t)
		tk := mustCreateDynamic(t, database, proj.ID, task.StatusFailed)
		if err := database.ResetTaskForContinue(tk.ID, "named", "again"); err != nil {
			t.Fatal(err)
		}
		cur, err := database.GetTask(tk.ID)
		if err != nil {
			t.Fatal(err)
		}
		gen := database.DynamicWorkflowGeneration(proj.ID)
		ok, err := database.ReplaceStartedDynamicWorkflow(tk.ID, proj.ID, cur.StepIndex, cur.CurrentStep, cur.Status, replacement)
		if err != nil || ok {
			t.Fatalf("replace = %v, %v", ok, err)
		}
		assertUnchanged(t, database, proj, tk.ID, gen)
	})
}

func TestEnterDynamicStep(t *testing.T) {
	database, proj := openDynamicTestDB(t)
	tk := mustCreateDynamic(t, database, proj.ID, task.StatusRunning)

	ok, err := database.EnterDynamicStep(tk.ID, 3, "stale", "steps: []\n")
	if err != nil || ok {
		t.Fatalf("enter with a stale definition = %v, %v", ok, err)
	}
	if got, _ := database.GetTask(tk.ID); got.StepIndex != 0 || got.CurrentStep == "stale" {
		t.Errorf("cursor moved to %d %q", got.StepIndex, got.CurrentStep)
	}

	ok, err = database.EnterDynamicStep(tk.ID, 3, "next", dynamicYAML)
	if err != nil || !ok {
		t.Fatalf("enter = %v, %v", ok, err)
	}
	if got, _ := database.GetTask(tk.ID); got.StepIndex != 3 || got.CurrentStep != "next" {
		t.Errorf("cursor = %d %q", got.StepIndex, got.CurrentStep)
	}
}
