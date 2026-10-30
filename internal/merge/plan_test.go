package merge

import (
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
)

func TestPlanParentMerge(t *testing.T) {
	for _, skip := range []bool{false, true} {
		f := newParentFixture(t)
		child := f.child(t, 1, "child-a", "a.txt")
		c := f.coordinator(Config{VerifyCommand: "true", SkipVerifyParentMerges: skip}, nil)

		got := c.Plan(child, "parent", ActionMerge)
		want := Plan{Action: ActionMerge, ParentMerge: true, VerifyApplies: !skip}
		if got != want {
			t.Errorf("skip=%v: Plan = %+v, want %+v", skip, got, want)
		}
	}
}

func TestPlanBaseMerge(t *testing.T) {
	f := newParentFixture(t)
	c := f.coordinator(Config{VerifyCommand: "true", SkipVerifyParentMerges: true}, nil)
	parent := &task.Task{ID: parentTaskID, Branch: "parent", Worktree: true, WorktreePath: f.parentWT}

	got := c.Plan(parent, "main", ActionMerge)
	want := Plan{Action: ActionMerge, VerifyApplies: true}
	if got != want {
		t.Errorf("Plan = %+v, want %+v", got, want)
	}
}

func TestPlanNoWorktreeAndNone(t *testing.T) {
	c := NewCoordinator(t.TempDir(), &Lock{}, Config{VerifyCommand: "true"}, nil, nil, nil, nil, nil)

	got := c.Plan(&task.Task{ID: 1}, "main", ActionMerge)
	if want := (Plan{Action: ActionMerge, NoWorktree: true}); got != want {
		t.Errorf("no-worktree merge: Plan = %+v, want %+v", got, want)
	}
	got = c.Plan(&task.Task{ID: 1}, "main", ActionCommit)
	if want := (Plan{Action: ActionCommit, NoWorktree: true}); got != want {
		t.Errorf("no-worktree commit: Plan = %+v, want %+v", got, want)
	}
	got = c.Plan(&task.Task{ID: 1, Worktree: true}, "main", "")
	if want := (Plan{Action: ActionNone}); got != want {
		t.Errorf("empty action: Plan = %+v, want %+v", got, want)
	}
	got = c.Plan(&task.Task{ID: 1, Worktree: true}, "main", ActionMerge)
	if want := (Plan{Action: ActionMerge, VerifyApplies: true}); got != want {
		t.Errorf("worktree merge without lister: Plan = %+v, want %+v", got, want)
	}
}
