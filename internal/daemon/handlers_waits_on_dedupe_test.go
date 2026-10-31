package daemon

import (
	"slices"
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
)

// spawningParent is a running parent sitting at step "spawn".
func spawningParent(t *testing.T, s *Server, projA int64) *task.Task {
	t.Helper()
	parent := newParent(t, s, projA, nil)
	if err := s.database.UpdateTaskStep(parent.ID, 0, "spawn"); err != nil {
		t.Fatal(err)
	}
	return parent
}

func createAndWait(t *testing.T, s *Server, parentID int64, specs ...CreateTaskRequest) CreateTasksAndWaitResponse {
	t.Helper()
	clientConn, serverConn := pipeForHandler(t)
	go s.handleCreateTasksAndWait(serverConn, CreateTasksAndWaitRequest{ParentTaskID: parentID, Tasks: specs})
	msg := readOneMessage(t, clientConn)
	mustNotError(t, msg)
	resp := decodePayload[CreateTasksAndWaitResponse](t, msg)
	for _, id := range resp.Children {
		if !slices.Contains(resp.Reused, id.ID) {
			waitTaskLeavesInit(t, s, id.ID)
		}
	}
	return resp
}

func childIDs(resp CreateTasksAndWaitResponse) []int64 {
	out := make([]int64, len(resp.Children))
	for i, c := range resp.Children {
		out[i] = c.ID
	}
	return out
}

func taskCount(t *testing.T, s *Server) int {
	t.Helper()
	all, err := s.database.GetAllTasks()
	if err != nil {
		t.Fatal(err)
	}
	return len(all)
}

func setTaskStatus(t *testing.T, s *Server, id int64, statuses ...task.Status) {
	t.Helper()
	for _, st := range statuses {
		if st == task.StatusFailed {
			if err := s.database.UpdateTaskStatusError(id, st, "boom"); err != nil {
				t.Fatalf("#%d -> %s: %v", id, st, err)
			}
			continue
		}
		if err := s.database.UpdateTaskStatus(id, st); err != nil {
			t.Fatalf("#%d -> %s: %v", id, st, err)
		}
	}
}

func TestCreateTasksAndWait_RepeatReusesChildren(t *testing.T) {
	s, projA := setupServerWithProject(t)
	parent := spawningParent(t, s, projA)
	spec := CreateTaskRequest{Title: "child", Input: "do it"}

	first := createAndWait(t, s, parent.ID, spec)
	if len(first.Reused) != 0 {
		t.Errorf("first call reused %v", first.Reused)
	}
	n := taskCount(t, s)

	second := createAndWait(t, s, parent.ID, spec)
	if !slices.Equal(childIDs(second), childIDs(first)) || !slices.Equal(second.Reused, childIDs(first)) {
		t.Errorf("second call = %v reused %v, want %v reused", childIDs(second), second.Reused, childIDs(first))
	}
	if got := taskCount(t, s); got != n {
		t.Errorf("task count = %d after repeat, want %d", got, n)
	}
	if ids := waitsOnIDs(t, s, parent.ID); !slices.Equal(ids, childIDs(first)) {
		t.Errorf("waits-on = %v, want %v", ids, childIDs(first))
	}
}

func TestCreateTasksAndWait_ReusedChildIsLeftAlone(t *testing.T) {
	s, projA := setupServerWithProject(t)
	parent := spawningParent(t, s, projA)
	spec := CreateTaskRequest{Title: "child", Input: "do it"}
	first := createAndWait(t, s, parent.ID, spec)
	id := first.Children[0].ID
	setTaskStatus(t, s, id, task.StatusRunning)
	if err := s.database.UpdateTaskTitle(id, "renamed by the run"); err != nil {
		t.Fatal(err)
	}

	createAndWait(t, s, parent.ID, spec)
	got, err := s.database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusRunning || got.Title != "renamed by the run" {
		t.Errorf("reused child = %s %q, want it untouched (running, renamed by the run)", got.Status, got.Title)
	}
}

func TestCreateTasksAndWait_NoDedupeOutsideAStep(t *testing.T) {
	s, projA := setupServerWithProject(t)
	parent := newParent(t, s, projA, nil)
	spec := CreateTaskRequest{Title: "child", Input: "do it"}
	first := createAndWait(t, s, parent.ID, spec)
	second := createAndWait(t, s, parent.ID, spec)
	if len(second.Reused) != 0 || second.Children[0].ID == first.Children[0].ID {
		t.Errorf("second call reused %v (child #%d), want a new child", second.Reused, second.Children[0].ID)
	}
}

func TestCreateTasksAndWait_RecordsEdgeAfterCrash(t *testing.T) {
	s, projA := setupServerWithProject(t)
	parent := spawningParent(t, s, projA)
	spec := CreateTaskRequest{Title: "child", Input: "do it"}
	first := createAndWait(t, s, parent.ID, spec)
	if err := s.database.RemoveAllTaskWaitsOn(parent.ID); err != nil {
		t.Fatal(err)
	}
	n := taskCount(t, s)

	second := createAndWait(t, s, parent.ID, spec)
	if !slices.Equal(childIDs(second), childIDs(first)) {
		t.Errorf("children = %v, want %v", childIDs(second), childIDs(first))
	}
	if got := taskCount(t, s); got != n {
		t.Errorf("task count = %d, want %d", got, n)
	}
	if ids := waitsOnIDs(t, s, parent.ID); !slices.Equal(ids, childIDs(first)) {
		t.Errorf("waits-on = %v, want the edge re-recorded", ids)
	}
}

func TestCreateTasksAndWait_NewChildWhenIdentityDiffers(t *testing.T) {
	spec := CreateTaskRequest{Title: "child", Input: "do it"}
	cases := []struct {
		name   string
		change func(t *testing.T, s *Server, parentID int64) CreateTaskRequest
	}{
		{"spec", func(*testing.T, *Server, int64) CreateTaskRequest {
			c := spec
			c.Input = "do something else"
			return c
		}},
		{"step", func(t *testing.T, s *Server, id int64) CreateTaskRequest {
			if err := s.database.UpdateTaskStep(id, 1, "other"); err != nil {
				t.Fatal(err)
			}
			return spec
		}},
		{"loop iteration", func(t *testing.T, s *Server, id int64) CreateTaskRequest {
			if err := s.database.UpdateTaskLoopIteration(id, 1); err != nil {
				t.Fatal(err)
			}
			return spec
		}},
		{"idempotency key", func(*testing.T, *Server, int64) CreateTaskRequest {
			c := spec
			c.IdempotencyKey = "k2"
			return c
		}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			s, projA := setupServerWithProject(t)
			parent := spawningParent(t, s, projA)
			first := createAndWait(t, s, parent.ID, spec)
			second := createAndWait(t, s, parent.ID, tc.change(t, s, parent.ID))
			if len(second.Reused) != 0 || second.Children[0].ID == first.Children[0].ID {
				t.Errorf("second call reused %v (child #%d), want a new child", second.Reused, second.Children[0].ID)
			}
		})
	}
}

func TestCreateTasksAndWait_IdempotencyKeyWinsOverSpec(t *testing.T) {
	s, projA := setupServerWithProject(t)
	parent := spawningParent(t, s, projA)
	first := createAndWait(t, s, parent.ID, CreateTaskRequest{Title: "child", Input: "v1", IdempotencyKey: "k"})
	second := createAndWait(t, s, parent.ID, CreateTaskRequest{Title: "child", Input: "v2", IdempotencyKey: "k"})
	if !slices.Equal(second.Reused, childIDs(first)) {
		t.Errorf("reused = %v, want %v", second.Reused, childIDs(first))
	}
}

func TestCreateTasksAndWait_IdenticalSpecsInOneCall(t *testing.T) {
	s, projA := setupServerWithProject(t)
	parent := spawningParent(t, s, projA)
	spec := CreateTaskRequest{Title: "child", Input: "same"}
	first := createAndWait(t, s, parent.ID, spec, spec)
	ids := childIDs(first)
	if len(ids) != 2 || ids[0] == ids[1] {
		t.Fatalf("children = %v, want two distinct", ids)
	}
	second := createAndWait(t, s, parent.ID, spec, spec)
	if !slices.Equal(childIDs(second), ids) || !slices.Equal(second.Reused, ids) {
		t.Errorf("repeat = %v reused %v, want both reused in order %v", childIDs(second), second.Reused, ids)
	}
}

func TestCreateTasksAndWait_TerminalReusedChild(t *testing.T) {
	t.Run("completed: reused without an edge", func(t *testing.T) {
		s, projA := setupServerWithProject(t)
		parent := spawningParent(t, s, projA)
		spec := CreateTaskRequest{Title: "child", Input: "do it"}
		first := createAndWait(t, s, parent.ID, spec)
		id := first.Children[0].ID
		setTaskStatus(t, s, id, task.StatusRunning, task.StatusCompleted)
		if err := s.database.RemoveAllTaskWaitsOn(parent.ID); err != nil {
			t.Fatal(err)
		}

		second := createAndWait(t, s, parent.ID, spec)
		if !slices.Equal(second.Reused, []int64{id}) {
			t.Errorf("reused = %v, want [%d]", second.Reused, id)
		}
		has, err := s.database.HasAnyWaitsOn(parent.ID)
		if err != nil || has {
			t.Errorf("HasAnyWaitsOn = %v, %v; want no edge for a completed child", has, err)
		}
	})

	t.Run("merge-failed: reused without an edge", func(t *testing.T) {
		s, projA := setupServerWithProject(t)
		parent := spawningParent(t, s, projA)
		spec := CreateTaskRequest{Title: "child", Input: "do it"}
		first := createAndWait(t, s, parent.ID, spec)
		id := first.Children[0].ID
		setTaskStatus(t, s, id, task.StatusRunning, task.StatusFinalizing, task.StatusMergeFailed)
		if err := s.database.RemoveAllTaskWaitsOn(parent.ID); err != nil {
			t.Fatal(err)
		}

		second := createAndWait(t, s, parent.ID, spec)
		if !slices.Equal(second.Reused, []int64{id}) {
			t.Errorf("reused = %v, want [%d]", second.Reused, id)
		}
		has, err := s.database.HasAnyWaitsOn(parent.ID)
		if err != nil || has {
			t.Errorf("HasAnyWaitsOn = %v, %v; want no edge for a merge-failed child", has, err)
		}
	})

	t.Run("failed: a fresh child replaces it", func(t *testing.T) {
		s, projA := setupServerWithProject(t)
		parent := spawningParent(t, s, projA)
		spec := CreateTaskRequest{Title: "child", Input: "do it"}
		first := createAndWait(t, s, parent.ID, spec)
		id := first.Children[0].ID
		setTaskStatus(t, s, id, task.StatusRunning, task.StatusFailed)

		second := createAndWait(t, s, parent.ID, spec)
		if len(second.Reused) != 0 || second.Children[0].ID == id {
			t.Errorf("second = #%d reused %v, want a new child", second.Children[0].ID, second.Reused)
		}
		third := createAndWait(t, s, parent.ID, spec)
		if !slices.Equal(third.Reused, childIDs(second)) {
			t.Errorf("third reused %v, want the replacement %v", third.Reused, childIDs(second))
		}
	})
}

// racingStore inserts a child under the looked-up key right after the
// handler's first lookup misses, as a concurrent call would.
type racingStore struct {
	taskStore
	projectID int64
	raced     *task.Task
}

func (r *racingStore) GetSpawnedChild(parentID int64, step, key string) (*task.Task, error) {
	got, err := r.taskStore.GetSpawnedChild(parentID, step, key)
	if err != nil || got != nil || r.raced != nil {
		return got, err
	}
	r.raced, err = r.CreateSpawnedChildTask(r.projectID, "winner", "do it", "", "", "", "", "", "", task.StatusPending, task.PriorityMedium, false, nil, nil,
		task.SpawnOrigin{ParentID: parentID, Step: step, Key: key})
	return nil, err
}

func TestCreateTasksAndWait_LostRaceReusesWinner(t *testing.T) {
	s, projA := setupServerWithProject(t)
	parent := spawningParent(t, s, projA)
	racer := &racingStore{taskStore: s.database, projectID: projA}
	s.database = racer
	n := taskCount(t, s)

	clientConn, serverConn := pipeForHandler(t)
	go s.handleCreateTasksAndWait(serverConn, CreateTasksAndWaitRequest{ParentTaskID: parent.ID, Tasks: []CreateTaskRequest{{Title: "child", Input: "do it"}}})
	msg := readOneMessage(t, clientConn)
	mustNotError(t, msg)
	resp := decodePayload[CreateTasksAndWaitResponse](t, msg)

	if racer.raced == nil {
		t.Fatal("race was not injected")
	}
	if !slices.Equal(resp.Reused, []int64{racer.raced.ID}) {
		t.Errorf("reused = %v, want the race winner #%d", resp.Reused, racer.raced.ID)
	}
	if got := taskCount(t, s); got != n+1 {
		t.Errorf("task count = %d, want only the winner added", got)
	}
	if ids := waitsOnIDs(t, s, parent.ID); !slices.Equal(ids, []int64{racer.raced.ID}) {
		t.Errorf("waits-on = %v, want the winner", ids)
	}
}
