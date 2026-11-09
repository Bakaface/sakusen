package workflow

import (
	"context"
	"errors"
	"testing"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

func newSlugBranchEngine(t *testing.T) (*Engine, *db.DB, int64) {
	t.Helper()
	repoRoot := initFastTrackTestRepo(t)
	database, err := db.Open(":memory:")
	if err != nil {
		t.Fatalf("db.Open: %v", err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject(repoRoot)
	if err != nil {
		t.Fatalf("GetOrCreateProject: %v", err)
	}
	cfg := &config.Config{Git: config.GitConfig{BranchTemplate: "bakaface/{{task_slug}}"}}
	return NewEngine(cfg, database, nil, repoRoot), database, proj.ID
}

func provisionedTask(t *testing.T, e *Engine, database *db.DB, projectID int64, status task.Status) *task.Task {
	t.Helper()
	tk, err := database.CreateTask(projectID, "live", "desc", "slug", "default", "", status, nil)
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := e.EnsureWorktree(tk, true); err != nil {
		t.Fatalf("EnsureWorktree: %v", err)
	}
	return tk
}

func TestEnsureWorktree_RevivedTaskCannotTakeLiveBranch(t *testing.T) {
	e, database, projectID := newSlugBranchEngine(t)
	live := provisionedTask(t, e, database, projectID, task.StatusRunning)

	revived, err := database.CreateTask(projectID, "revived", "desc", "slug", "default", live.Branch, task.StatusFailed, nil)
	if err != nil {
		t.Fatal(err)
	}

	if _, _, err := e.EnsureWorktree(revived, true); err != nil {
		t.Fatalf("EnsureWorktree: %v", err)
	}

	if revived.Branch != "bakaface/slug-2" || revived.WorktreePath == live.WorktreePath {
		t.Errorf("revived task on branch %q at %q, live task at %q", revived.Branch, revived.WorktreePath, live.WorktreePath)
	}
	stored, err := database.GetTask(revived.ID)
	if err != nil {
		t.Fatal(err)
	}
	if stored.Branch != revived.Branch || stored.Slug != revived.Slug {
		t.Errorf("stored %q/%q, want %q/%q", stored.Slug, stored.Branch, revived.Slug, revived.Branch)
	}
	if !dirExists(live.WorktreePath) || !e.repo.BranchExists(live.Branch) {
		t.Error("the live task's worktree or branch was disturbed")
	}
}

func TestEnsureWorktree_UnbranchedTaskCannotTakeHeldBranch(t *testing.T) {
	e, database, projectID := newSlugBranchEngine(t)
	first := provisionedTask(t, e, database, projectID, task.StatusRunning)

	second := provisionedTask(t, e, database, projectID, task.StatusRunning)

	if second.Branch != "bakaface/slug-2" || second.Slug != "slug-2" || second.WorktreePath == first.WorktreePath {
		t.Errorf("second task %q on %q at %q, first at %q", second.Slug, second.Branch, second.WorktreePath, first.WorktreePath)
	}
	stored, err := database.GetTask(second.ID)
	if err != nil {
		t.Fatal(err)
	}
	if stored.Branch != second.Branch || stored.Slug != second.Slug {
		t.Errorf("stored %q/%q, want %q/%q", stored.Slug, stored.Branch, second.Slug, second.Branch)
	}
	if !dirExists(first.WorktreePath) || !e.repo.BranchExists(first.Branch) {
		t.Error("the first task's worktree or branch was disturbed")
	}
}

func TestEnsureWorktree_RevivalKeepsPinnedAndFreeBranches(t *testing.T) {
	for _, tc := range []struct {
		name, branch, branchName, checkout string
		liveSharer                         bool
	}{
		{name: "checkout pin", branch: "user-branch", checkout: "user-branch", liveSharer: true},
		{name: "static pin", branch: "shared-branch", branchName: "shared-branch", liveSharer: true},
		{name: "free branch", branch: "bakaface/slug"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			e, database, projectID := newSlugBranchEngine(t)
			runFastTrackGit(t, e.repoRoot, "branch", "user-branch")
			if tc.liveSharer {
				if _, err := database.CreateTaskWithPriority(projectID, "live", "", "live", "default", "", tc.branch, "", "", task.StatusRunning, task.PriorityMedium, true, nil, nil); err != nil {
					t.Fatal(err)
				}
			}
			revived, err := database.CreateTaskWithPriority(projectID, "revived", "", "slug", "default", tc.branchName, tc.branch, "", tc.checkout, task.StatusFailed, task.PriorityMedium, true, nil, nil)
			if err != nil {
				t.Fatal(err)
			}

			if _, _, err := e.EnsureWorktree(revived, true); err != nil {
				t.Fatalf("EnsureWorktree: %v", err)
			}

			if revived.Branch != tc.branch || revived.Slug != "slug" {
				t.Errorf("revived task %q on %q, want slug on %q", revived.Slug, revived.Branch, tc.branch)
			}
		})
	}
}

// identityFaultStore fails the name-ownership calls it has an error for.
type identityFaultStore struct {
	taskStore
	claimErr, heldErr, releaseErr error
}

func (s identityFaultStore) ClaimTaskIdentity(id int64, title, slug string, branchFor func(string) string) (string, string, error) {
	if s.claimErr != nil {
		return "", "", s.claimErr
	}
	return s.taskStore.ClaimTaskIdentity(id, title, slug, branchFor)
}

func (s identityFaultStore) OtherLiveTaskOnBranch(projectID, id int64, branch string) (bool, error) {
	if s.heldErr != nil {
		return false, s.heldErr
	}
	return s.taskStore.OtherLiveTaskOnBranch(projectID, id, branch)
}

func (s identityFaultStore) ReleaseSharedWorktree(projectID, id int64, path string) (bool, error) {
	if s.releaseErr != nil {
		return false, s.releaseErr
	}
	return s.taskStore.ReleaseSharedWorktree(projectID, id, path)
}

func TestEnsureWorktree_ClaimErrorProvisionsNothing(t *testing.T) {
	e, database, projectID := newSlugBranchEngine(t)
	boom := errors.New("boom")
	e.database = identityFaultStore{taskStore: database, claimErr: boom}
	tk, err := database.CreateTask(projectID, "t", "desc", "slug", "default", "", task.StatusRunning, nil)
	if err != nil {
		t.Fatal(err)
	}

	if _, _, err := e.EnsureWorktree(tk, true); !errors.Is(err, boom) {
		t.Fatalf("EnsureWorktree error = %v, want wrapped %v", err, boom)
	}
	if tk.WorktreePath != "" || e.repo.BranchExists("bakaface/slug") {
		t.Errorf("provisioned %q despite the failed claim", tk.WorktreePath)
	}
}

func TestEnsureWorktree_OwnershipQueryErrorKeepsRecordedBranch(t *testing.T) {
	e, database, projectID := newSlugBranchEngine(t)
	e.database = identityFaultStore{taskStore: database, heldErr: errors.New("boom")}
	tk, err := database.CreateTask(projectID, "t", "desc", "slug", "default", "bakaface/recorded", task.StatusRunning, nil)
	if err != nil {
		t.Fatal(err)
	}

	if _, _, err := e.EnsureWorktree(tk, true); err != nil {
		t.Fatalf("EnsureWorktree: %v", err)
	}
	if tk.Branch != "bakaface/recorded" || !dirExists(tk.WorktreePath) {
		t.Errorf("branch %q at %q, want the recorded branch provisioned", tk.Branch, tk.WorktreePath)
	}
}

func TestCleanupMergedWorktree_GuardErrorKeepsEverything(t *testing.T) {
	e, database, projectID := newSlugBranchEngine(t)
	finishing := provisionedTask(t, e, database, projectID, task.StatusFinalizing)
	e.database = identityFaultStore{taskStore: database, releaseErr: errors.New("boom")}

	e.cleanupMergedWorktree(finishing, func(string, ...any) {})

	if !dirExists(finishing.WorktreePath) || !e.repo.BranchExists(finishing.Branch) {
		t.Error("worktree or branch was removed despite the failed check")
	}
}

func TestCleanupMergedWorktree_SharedKeepsIsolatedBranchWorktrees(t *testing.T) {
	e, tk, _, database := newIsolatedTestEngine(t, isolatedWorkflow("all", "impl-a", "impl-b"))
	if err := e.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	other, err := database.CreateTask(tk.ProjectID, "other", "desc", "other", "default", tk.Branch, task.StatusRunning, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskWorktreePath(other.ID, tk.WorktreePath); err != nil {
		t.Fatal(err)
	}

	e.cleanupMergedWorktree(tk, func(string, ...any) {})

	for _, name := range []string{"impl-a", "impl-b"} {
		if !dirExists(IsolatedBranchWorktreePath(tk.WorktreePath, name)) {
			t.Errorf("isolated worktree %s was removed", name)
		}
		if !e.repo.BranchExists(IsolatedBranchGitBranch(tk.Branch, name)) {
			t.Errorf("isolated branch %s was deleted", name)
		}
	}
}

func TestCleanupMergedWorktree_SharedWorktreeGuard(t *testing.T) {
	share := func(t *testing.T, status task.Status) (*Engine, *db.DB, *task.Task, *task.Task) {
		t.Helper()
		e, database, projectID := newSlugBranchEngine(t)
		finishing := provisionedTask(t, e, database, projectID, task.StatusFinalizing)
		other, err := database.CreateTask(projectID, "other", "desc", "other", "default", finishing.Branch, status, nil)
		if err != nil {
			t.Fatal(err)
		}
		if err := database.UpdateTaskWorktreePath(other.ID, finishing.WorktreePath); err != nil {
			t.Fatal(err)
		}
		other.WorktreePath = finishing.WorktreePath
		return e, database, finishing, other
	}
	noLog := func(string, ...any) {}

	for _, status := range []task.Status{task.StatusRunning, task.StatusMergeFailed} {
		t.Run(string(status)+" other keeps it", func(t *testing.T) {
			e, database, finishing, _ := share(t, status)

			e.cleanupMergedWorktree(finishing, noLog)

			if !dirExists(finishing.WorktreePath) || !e.repo.BranchExists(finishing.Branch) {
				t.Error("shared worktree or branch was removed")
			}
			got, err := database.GetTask(finishing.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.WorktreePath != "" {
				t.Errorf("finishing task still records %q", got.WorktreePath)
			}
		})
	}

	t.Run("completed other does not block removal", func(t *testing.T) {
		e, _, finishing, _ := share(t, task.StatusCompleted)

		e.cleanupMergedWorktree(finishing, noLog)

		if dirExists(finishing.WorktreePath) || e.repo.BranchExists(finishing.Branch) {
			t.Error("worktree or branch survived with no live sharer")
		}
	})

	t.Run("last holder removes it", func(t *testing.T) {
		e, _, finishing, other := share(t, task.StatusRunning)

		e.cleanupMergedWorktree(finishing, noLog)
		e.cleanupMergedWorktree(other, noLog)

		if dirExists(finishing.WorktreePath) || e.repo.BranchExists(finishing.Branch) {
			t.Error("last holder left the worktree or branch behind")
		}
	})
}
