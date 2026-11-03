package daemon

import (
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// setupVerifyFixProject registers a project whose .sakusen.yml defines the
// "fixer" workflow, and returns a merged task in it.
func setupVerifyFixProject(t *testing.T) (*Server, *task.Task) {
	t.Helper()
	s, _ := setupServerWithProject(t)
	dir := t.TempDir()
	yml := "workflows:\n  - name: fixer\n    steps:\n      - name: fix\n        prompt: fix it\n"
	if err := os.WriteFile(filepath.Join(dir, ".sakusen.yml"), []byte(yml), 0644); err != nil {
		t.Fatal(err)
	}
	proj, err := s.database.GetOrCreateProject(dir)
	if err != nil {
		t.Fatal(err)
	}
	merged, err := s.database.CreateTask(proj.ID, "merged", "input", "merged", "", "", task.StatusCompleted, nil)
	if err != nil {
		t.Fatal(err)
	}
	return s, merged
}

func verifyFixRequest(salient string) workflow.VerifyFixRequest {
	return workflow.VerifyFixRequest{
		Title:        "Fix failing verify after #1",
		Input:        "make it pass\n" + salient,
		Workflow:     "fixer",
		Priority:     task.PriorityHigh,
		TargetBranch: "release",
		Addendum:     "\n\nAnother verify failure:\n" + salient,
		DedupeKey:    salient,
	}
}

func TestVerifyFixHostCreatesThenReuses(t *testing.T) {
	s, merged := setupVerifyFixProject(t)
	host := verifyFixHost{s: s}

	id, created, err := host.EnsureVerifyFixTask(merged, verifyFixRequest("--- FAIL: TestA"))
	if err != nil || !created {
		t.Fatalf("first EnsureVerifyFixTask = %d, %v, %v; want a created task", id, created, err)
	}
	waitTaskLeavesInit(t, s, id)
	fix, err := s.database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	if fix.VerifyFixFor != merged.ID || fix.Priority != task.PriorityHigh || fix.Workflow != "fixer" ||
		fix.TargetBranch != "release" || fix.Input != "make it pass\n--- FAIL: TestA" || fix.ProjectID != merged.ProjectID {
		t.Errorf("fix task = %+v, want marked for #%d, high, fixer, release, the given input, same project", fix, merged.ID)
	}

	// A different failure while it is open is appended.
	id2, created, err := host.EnsureVerifyFixTask(merged, verifyFixRequest("--- FAIL: TestB"))
	if err != nil || created || id2 != id {
		t.Fatalf("second EnsureVerifyFixTask = %d, %v, %v; want reuse of #%d", id2, created, err, id)
	}
	fix, _ = s.database.GetTask(id)
	if !strings.HasSuffix(fix.Input, "\n\nAnother verify failure:\n--- FAIL: TestB") {
		t.Errorf("input = %q, want the addendum appended", fix.Input)
	}

	// The same failure again is not appended twice.
	before := fix.Input
	if id3, created, err := host.EnsureVerifyFixTask(merged, verifyFixRequest("--- FAIL: TestB")); err != nil || created || id3 != id {
		t.Fatalf("third EnsureVerifyFixTask = %d, %v, %v; want reuse of #%d", id3, created, err, id)
	}
	if fix, _ = s.database.GetTask(id); fix.Input != before {
		t.Errorf("input = %q, want unchanged %q", fix.Input, before)
	}
	if n := countTasks(t, s, merged.ProjectID); n != 2 {
		t.Errorf("project has %d tasks, want 2 (merged + one fix task)", n)
	}

	// Once the fix task completes, the next failure gets a new one.
	for _, st := range []task.Status{task.StatusRunning, task.StatusCompleted} {
		if err := s.database.UpdateTaskStatus(id, st); err != nil {
			t.Fatal(err)
		}
	}
	id4, created, err := host.EnsureVerifyFixTask(merged, verifyFixRequest("--- FAIL: TestC"))
	if err != nil || !created || id4 == id {
		t.Fatalf("EnsureVerifyFixTask after completion = %d, %v, %v; want a new task", id4, created, err)
	}
	waitTaskLeavesInit(t, s, id4)
}

func TestVerifyFixHostConcurrentCallsCreateOne(t *testing.T) {
	s, merged := setupVerifyFixProject(t)
	host := verifyFixHost{s: s}

	const n = 5
	ids := make([]int64, n)
	var wg sync.WaitGroup
	for i := range n {
		wg.Add(1)
		go func() {
			defer wg.Done()
			id, _, err := host.EnsureVerifyFixTask(merged, verifyFixRequest("--- FAIL: TestA"))
			if err != nil {
				t.Errorf("EnsureVerifyFixTask: %v", err)
			}
			ids[i] = id
		}()
	}
	wg.Wait()
	for _, id := range ids[1:] {
		if id != ids[0] {
			t.Fatalf("ids = %v, want all the same fix task", ids)
		}
	}
	waitTaskLeavesInit(t, s, ids[0])
	if got := countTasks(t, s, merged.ProjectID); got != 2 {
		t.Errorf("project has %d tasks, want 2 (merged + one fix task)", got)
	}
}

func countTasks(t *testing.T, s *Server, projectID int64) int {
	t.Helper()
	tasks, err := s.database.GetTasksByProject(projectID)
	if err != nil {
		t.Fatal(err)
	}
	return len(tasks)
}
