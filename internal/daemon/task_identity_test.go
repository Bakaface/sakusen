package daemon

import (
	"bufio"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	gitpkg "github.com/Bakaface/sakusen/internal/git"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

func assertDistinctIdentities(t *testing.T, tasks []*task.Task) {
	t.Helper()
	slugs, branches, dirs := map[string]bool{}, map[string]bool{}, map[string]bool{}
	for _, tk := range tasks {
		dir := gitpkg.WorktreeDirName(tk.Branch)
		if tk.Slug == "" || tk.Branch == "" || slugs[tk.Slug] || branches[tk.Branch] || dirs[dir] {
			t.Errorf("task #%d has a shared or empty identity: slug %q, branch %q", tk.ID, tk.Slug, tk.Branch)
		}
		slugs[tk.Slug], branches[tk.Branch], dirs[dir] = true, true, true
	}
}

func refineConcurrently(t *testing.T, s *Server, projectID int64, n int, branchName, checkout, explicitSlug string) []*task.Task {
	t.Helper()
	tasks := make([]*task.Task, n)
	for i := range tasks {
		tk, err := s.database.CreateTask(projectID, "provisional", "input", "provisional", "default", "", task.StatusInit, nil)
		if err != nil {
			t.Fatal(err)
		}
		tasks[i] = tk
	}
	var wg sync.WaitGroup
	for _, tk := range tasks {
		wg.Add(1)
		go func(id int64) {
			defer wg.Done()
			s.refineTaskTitle(id, projectID, branchName, true, checkout, "input", "Same title", "Same title", explicitSlug)
		}(tk.ID)
	}
	wg.Wait()
	for i, tk := range tasks {
		got, err := s.database.GetTask(tk.ID)
		if err != nil {
			t.Fatal(err)
		}
		tasks[i] = got
	}
	return tasks
}

func TestRefineTaskTitle_ConcurrentIdenticalTitlesGetDistinctNames(t *testing.T) {
	cfg := &config.Config{Git: config.GitConfig{BranchTemplate: "bakaface/{{task_slug}}"}}
	s, seed := setupSlugServer(t, cfg)

	assertDistinctIdentities(t, refineConcurrently(t, s, seed.ProjectID, 8, "", "", ""))
}

func TestRefineTaskTitle_ConcurrentIdenticalAISlugsGetDistinctNames(t *testing.T) {
	cfg := &config.Config{
		Git: config.GitConfig{BranchTemplate: "bakaface/{{task_slug}}"},
		Summarizer: config.SummarizerConfig{
			Command: summarizerStub(filepath.Join(t.TempDir(), "calls.log"), map[string]string{"slug": "same-slug"}),
		},
	}
	s, seed := setupSlugServer(t, cfg)

	assertDistinctIdentities(t, refineConcurrently(t, s, seed.ProjectID, 8, "", "", ""))
}

func TestRefineTaskTitle_ExplicitPins(t *testing.T) {
	cfg := &config.Config{Git: config.GitConfig{BranchTemplate: "bakaface/{{task_slug}}"}}

	for _, tc := range []struct {
		name, branchName, checkout string
		wantBranch                 string
	}{
		{name: "static branch_name", branchName: "shared-branch", wantBranch: "shared-branch"},
		{name: "checkout_branch", checkout: "user-branch", wantBranch: "user-branch"},
	} {
		t.Run(tc.name+" stays shared", func(t *testing.T) {
			s, seed := setupSlugServer(t, cfg)
			for _, got := range refineConcurrently(t, s, seed.ProjectID, 2, tc.branchName, tc.checkout, "") {
				if got.Branch != tc.wantBranch {
					t.Errorf("task #%d branch = %q, want %q", got.ID, got.Branch, tc.wantBranch)
				}
			}
		})
	}

	t.Run("branch_name with a slug placeholder is disambiguated", func(t *testing.T) {
		s, seed := setupSlugServer(t, cfg)
		assertDistinctIdentities(t, refineConcurrently(t, s, seed.ProjectID, 2, "feat/{{task.slug}}", "", ""))
	})

	t.Run("identical explicit slug is suffixed", func(t *testing.T) {
		s, seed := setupSlugServer(t, cfg)
		assertDistinctIdentities(t, refineConcurrently(t, s, seed.ProjectID, 2, "", "", "my-slug"))
	})
}

func TestRefineTaskTitle_NoWorktreeHasNoBranchAndRepeatsKeepSlug(t *testing.T) {
	cfg := &config.Config{Git: config.GitConfig{BranchTemplate: "bakaface/{{task_slug}}"}}
	s, seed := setupSlugServer(t, cfg)

	for i := 0; i < 2; i++ {
		tk, err := s.database.CreateTaskWithPriority(seed.ProjectID, "provisional", "input", "provisional", "default", "", "", "", "", task.StatusInit, task.PriorityMedium, false, nil, nil)
		if err != nil {
			t.Fatal(err)
		}

		s.refineTaskTitle(tk.ID, seed.ProjectID, "", false, "", "input", "Nightly run", "Nightly run", "")

		got, err := s.database.GetTask(tk.ID)
		if err != nil {
			t.Fatal(err)
		}
		if got.Branch != "" || got.Slug != "nightly-run" {
			t.Fatalf("run %d: slug %q branch %q, want nightly-run with no branch", i, got.Slug, got.Branch)
		}
		if err := s.database.UpdateTaskError(tk.ID, "done"); err != nil {
			t.Fatal(err)
		}
	}
}

const tmuxDirectIdentityYML = `git:
  base_branch: main
  branch_template: bakaface/{{task_slug}}
default_agent: interactive
agents:
  interactive:
    mode: tmux
    command: 'echo fresh-session-cmd'
workflows:
  - name: default
    steps:
      - name: implement
        prompt: do it
`

func TestSetupTmuxDirect_ClaimsDistinctIdentity(t *testing.T) {
	for _, tc := range []struct {
		name, checkout, wantBranch string
	}{
		{name: "generated branch is suffixed", wantBranch: "bakaface/rotate-tokens-2"},
		{name: "checkout branch stays pinned", checkout: "user-branch", wantBranch: "user-branch"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s, projectDir, fixture := setupRestoreProject(t, tmuxDirectIdentityYML)
			runGit(t, projectDir, "init", "-q", "-b", "main")
			runGit(t, projectDir, "config", "user.email", "test@test.com")
			runGit(t, projectDir, "config", "user.name", "Test")
			runGit(t, projectDir, "add", "-A")
			runGit(t, projectDir, "commit", "-q", "-m", "init")
			runGit(t, projectDir, "branch", "user-branch")

			if _, err := s.database.CreateTaskWithPriority(fixture.ProjectID, "live", "", "rotate-tokens", "default", "", "bakaface/rotate-tokens", "", "", task.StatusRunning, task.PriorityMedium, true, nil, nil); err != nil {
				t.Fatal(err)
			}
			tk, err := s.database.CreateTaskWithPriority(fixture.ProjectID, "", "", "", "", "", "", "", tc.checkout, task.StatusInit, task.PriorityMedium, true, nil, nil)
			if err != nil {
				t.Fatal(err)
			}
			pc, err := s.getProjectContext(tk.ProjectID)
			if err != nil {
				t.Fatal(err)
			}
			session := tmux.SessionName(pc.cfg.Project.Name, fmt.Sprintf("%d", tk.ID), "rotate-tokens-2")
			t.Cleanup(func() { exec.Command("tmux", "kill-session", "-t", "="+session).Run() })

			s.setupTmuxDirect(tk.ID, tk.ProjectID, "Rotate tokens")

			got, err := s.database.GetTask(tk.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.Slug != "rotate-tokens-2" || got.Branch != tc.wantBranch {
				t.Errorf("identity %q on %q, want rotate-tokens-2 on %q", got.Slug, got.Branch, tc.wantBranch)
			}
			if !sessionExistsExactly(t, session) {
				t.Errorf("session %s not created under the claimed slug", session)
			}
		})
	}
}

// newFanoutIdentityServer loads a real project whose summarizer would give
// every task the same slug and whose branches derive from the slug only.
func newFanoutIdentityServer(t *testing.T) (*Server, *db.DB, int64) {
	t.Helper()
	t.Setenv("HOME", t.TempDir())
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())

	repoDir := initRecoveryTestRepo(t)
	stub := summarizerStub(filepath.Join(t.TempDir(), "calls.log"), map[string]string{"title": "Same", "slug": "same-slug"})
	yml := fmt.Sprintf(`git:
  base_branch: main
  branch_template: bakaface/{{task_slug}}
summarizer:
  command: %q
workflows:
  - name: default
    steps:
      - name: impl
        prompt: impl
`, stub)
	if err := os.WriteFile(filepath.Join(repoDir, ".sakusen.yml"), []byte(yml), 0644); err != nil {
		t.Fatal(err)
	}

	database, err := db.Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	s := NewServer(&config.Config{}, database)
	t.Cleanup(func() { s.cancel() })
	t.Cleanup(func() { s.manager.Shutdown(2 * time.Second) })

	proj, err := database.GetOrCreateProject(repoDir)
	if err != nil {
		t.Fatal(err)
	}
	return s, database, proj.ID
}

func spawnRefinedChild(t *testing.T, s *Server, database *db.DB, parent *task.Task, item string) *task.Task {
	t.Helper()
	child, err := (fanoutHost{s: s}).SpawnChild(parent, workflow.FanoutSpawnRequest{
		Workflow: "default", Input: "do " + item, Item: item, Step: "fan", Priority: task.PriorityMedium,
	})
	if err != nil {
		t.Fatalf("SpawnChild(%s): %v", item, err)
	}
	deadline := time.Now().Add(30 * time.Second)
	for {
		got, err := database.GetTask(child.ID)
		if err != nil {
			t.Fatal(err)
		}
		if got.Status != task.StatusInit {
			return got
		}
		if time.Now().After(deadline) {
			t.Fatalf("child #%d never left init", child.ID)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func TestFanoutChildren_TakeItemSlugs(t *testing.T) {
	s, database, projectID := newFanoutIdentityServer(t)
	parent, err := database.CreateTask(projectID, "parent", "", "parent", "default", "", task.StatusRunning, nil)
	if err != nil {
		t.Fatal(err)
	}

	a := spawnRefinedChild(t, s, database, parent, "workflow-keys-a")
	b := spawnRefinedChild(t, s, database, parent, "workflow-keys-b")

	if a.Slug != "workflow-keys-a" || b.Slug != "workflow-keys-b" {
		t.Errorf("slugs = %q, %q; want the item slugs", a.Slug, b.Slug)
	}
	assertDistinctIdentities(t, []*task.Task{a, b})
}

func TestFanoutChildren_SameItemAcrossParentsGetsDistinctBranches(t *testing.T) {
	s, database, projectID := newFanoutIdentityServer(t)
	var children []*task.Task
	for _, name := range []string{"p1", "p2"} {
		parent, err := database.CreateTask(projectID, name, "", name, "default", "", task.StatusRunning, nil)
		if err != nil {
			t.Fatal(err)
		}
		children = append(children, spawnRefinedChild(t, s, database, parent, "item-1"))
	}
	assertDistinctIdentities(t, children)
}

// addWorktreeSharer records another task on tk's worktree and branch.
func addWorktreeSharer(t *testing.T, s *Server, tk *task.Task, status task.Status) *task.Task {
	t.Helper()
	other, err := s.database.CreateTaskWithPriority(tk.ProjectID, "other", "", "other", "default", "", tk.Branch, "", "", status, task.PriorityMedium, true, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.database.UpdateTaskWorktreePath(other.ID, tk.WorktreePath); err != nil {
		t.Fatal(err)
	}
	return other
}

func assertWorktreeKept(t *testing.T, pc *projectContext, tk *task.Task) {
	t.Helper()
	if !dirExists(tk.WorktreePath) {
		t.Error("shared worktree was removed")
	}
	if !pc.repo.BranchExists(tk.Branch) {
		t.Error("shared branch was deleted")
	}
	for _, name := range isolatedBranchNames {
		if !dirExists(workflow.IsolatedBranchWorktreePath(tk.WorktreePath, name)) {
			t.Errorf("isolated worktree %s was removed", name)
		}
	}
}

func TestCleanupWorktreeAndBranch_SharedWorktreeGuard(t *testing.T) {
	for _, status := range []task.Status{task.StatusRunning, task.StatusMergeFailed} {
		t.Run(string(status)+" other keeps it", func(t *testing.T) {
			s, pc, tk := setupIsolatedCleanupTask(t, false)
			addWorktreeSharer(t, s, tk, status)

			s.cleanupWorktreeAndBranch(pc, tk)

			assertWorktreeKept(t, pc, tk)
			got, err := s.database.GetTask(tk.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.WorktreePath != "" {
				t.Errorf("finishing task still records %q", got.WorktreePath)
			}
		})
	}

	t.Run("deleted row respects the guard", func(t *testing.T) {
		s, pc, tk := setupIsolatedCleanupTask(t, false)
		addWorktreeSharer(t, s, tk, task.StatusRunning)
		if err := s.database.DeleteTask(tk.ID); err != nil {
			t.Fatal(err)
		}

		s.cleanupWorktreeAndBranch(pc, tk)

		assertWorktreeKept(t, pc, tk)
	})

	t.Run("completed other does not block removal", func(t *testing.T) {
		s, pc, tk := setupIsolatedCleanupTask(t, false)
		addWorktreeSharer(t, s, tk, task.StatusCompleted)

		s.cleanupWorktreeAndBranch(pc, tk)

		if dirExists(tk.WorktreePath) || pc.repo.BranchExists(tk.Branch) {
			t.Error("worktree or branch survived with no live sharer")
		}
	})

	t.Run("last holder removes it", func(t *testing.T) {
		s, pc, tk := setupIsolatedCleanupTask(t, false)
		other := addWorktreeSharer(t, s, tk, task.StatusRunning)

		s.cleanupWorktreeAndBranch(pc, tk)
		lastHolder, err := s.database.GetTask(other.ID)
		if err != nil {
			t.Fatal(err)
		}
		s.cleanupWorktreeAndBranch(pc, lastHolder)

		if dirExists(tk.WorktreePath) || pc.repo.BranchExists(tk.Branch) {
			t.Error("last holder left the worktree or branch behind")
		}
	})
}

func TestCleanupWorktreeAndBranch_NoPathBranchGuard(t *testing.T) {
	for _, tc := range []struct {
		name       string
		sharer     bool
		wantBranch bool
	}{
		{name: "branch another task holds is kept", sharer: true, wantBranch: true},
		{name: "unheld branch is deleted", sharer: false, wantBranch: false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s, pc, tk := setupIsolatedCleanupTask(t, false)
			if tc.sharer {
				addWorktreeSharer(t, s, tk, task.StatusMergeFailed)
			}
			runGit(t, pc.repo.Root(), "worktree", "remove", "--force", tk.WorktreePath)
			tk.WorktreePath = ""

			s.cleanupWorktreeAndBranch(pc, tk)

			if got := pc.repo.BranchExists(tk.Branch); got != tc.wantBranch {
				t.Errorf("branch exists = %v, want %v", got, tc.wantBranch)
			}
		})
	}
}

// guardFaultStore makes the shared-worktree check fail.
type guardFaultStore struct{ taskStore }

func (guardFaultStore) ReleaseSharedWorktree(int64, int64, string) (bool, error) {
	return false, errors.New("boom")
}

func TestCleanupWorktreeAndBranch_GuardErrorKeepsEverything(t *testing.T) {
	s, pc, tk := setupIsolatedCleanupTask(t, false)
	s.database = guardFaultStore{s.database}

	s.cleanupWorktreeAndBranch(pc, tk)

	assertWorktreeKept(t, pc, tk)
}

func addPendingDependent(t *testing.T, f *mergeFailureFixture) *task.Task {
	t.Helper()
	dep, err := f.database.CreateTask(f.tk.ProjectID, "dependent", "", "dependent", "default", "", task.StatusPending, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := f.database.AddTaskDependency(dep.ID, f.tk.ID); err != nil {
		t.Fatal(err)
	}
	return dep
}

func (f *mergeFailureFixture) removeWorktree(t *testing.T) {
	t.Helper()
	runGit(t, f.repoDir, "worktree", "remove", "--force", f.worktreePath)
}

func assertUnrecoverableFailure(t *testing.T, f *mergeFailureFixture, got, dep *task.Task) {
	t.Helper()
	if got.Status != task.StatusFailed {
		t.Fatalf("status = %s (error %q), want failed", got.Status, got.ErrorMessage)
	}
	if !strings.Contains(got.ErrorMessage, "no longer exist") {
		t.Errorf("error %q does not name the condition", got.ErrorMessage)
	}
	if got.WorktreePath != "" {
		t.Errorf("worktree path = %q, want cleared", got.WorktreePath)
	}
	refreshed, err := f.database.GetTask(dep.ID)
	if err != nil {
		t.Fatal(err)
	}
	if refreshed.Status != task.StatusFailed || !strings.Contains(refreshed.ErrorMessage, "blocker task #") {
		t.Errorf("dependent = %s (%q), want failed by cascade", refreshed.Status, refreshed.ErrorMessage)
	}
}

func TestRunFinalization_VanishedWorktreeAndBranchFailsAndCascades(t *testing.T) {
	f := newMergeFailureFixture(t)
	dep := addPendingDependent(t, f)
	f.removeWorktree(t)
	runGit(t, f.repoDir, "branch", "-D", f.branch)

	f.s.runFinalization(f.tk, f.pc)

	got, err := f.database.GetTask(f.tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	assertUnrecoverableFailure(t, f, got, dep)
}

func TestRunFinalization_SurvivingBranchStaysMergeFailed(t *testing.T) {
	f := newMergeFailureFixture(t)
	dep := addPendingDependent(t, f)
	f.removeWorktree(t)

	f.s.runFinalization(f.tk, f.pc)

	got, err := f.database.GetTask(f.tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusMergeFailed {
		t.Fatalf("status = %s (error %q), want merge-failed", got.Status, got.ErrorMessage)
	}
	refreshed, err := f.database.GetTask(dep.ID)
	if err != nil {
		t.Fatal(err)
	}
	if refreshed.Status != task.StatusPending {
		t.Errorf("dependent = %s, want pending (no cascade)", refreshed.Status)
	}
}

func TestRunFinalization_SurvivingDirectoryStaysMergeFailed(t *testing.T) {
	f := newMergeFailureFixture(t)
	dep := addPendingDependent(t, f)
	f.removeWorktree(t)
	runGit(t, f.repoDir, "branch", "-D", f.branch)
	if err := os.MkdirAll(f.worktreePath, 0755); err != nil {
		t.Fatal(err)
	}

	f.s.runFinalization(f.tk, f.pc)

	got, err := f.database.GetTask(f.tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusMergeFailed || got.WorktreePath == "" {
		t.Fatalf("status = %s, path %q (error %q), want merge-failed with the path kept", got.Status, got.WorktreePath, got.ErrorMessage)
	}
	refreshed, err := f.database.GetTask(dep.ID)
	if err != nil {
		t.Fatal(err)
	}
	if refreshed.Status != task.StatusPending {
		t.Errorf("dependent = %s, want pending (no cascade)", refreshed.Status)
	}
}

func TestRunFinalization_ConflictFailureDoesNotCascade(t *testing.T) {
	f := newMergeFailureFixture(t)
	dep := addPendingDependent(t, f)

	f.s.runFinalization(f.tk, f.pc)

	refreshed, err := f.database.GetTask(dep.ID)
	if err != nil {
		t.Fatal(err)
	}
	if refreshed.Status != task.StatusPending {
		t.Errorf("dependent = %s, want pending (no cascade)", refreshed.Status)
	}
}

func TestRetryMerge_VanishedWorktreeAndBranchFailsAndCascades(t *testing.T) {
	f := newMergeFailureFixture(t)
	dep := addPendingDependent(t, f)
	f.removeWorktree(t)
	runGit(t, f.repoDir, "branch", "-D", f.branch)
	if err := f.database.UpdateTaskStatusError(f.tk.ID, task.StatusMergeFailed, "stranded"); err != nil {
		t.Fatal(err)
	}

	clientConn, serverConn := pipeForHandler(t)
	go func() {
		scanner := bufio.NewScanner(clientConn)
		for scanner.Scan() {
		}
	}()
	f.s.handleRetryMerge(serverConn, RetryMergeRequest{TaskID: f.tk.ID})

	deadline := time.Now().Add(30 * time.Second)
	for {
		got, err := f.database.GetTask(f.tk.ID)
		if err != nil {
			t.Fatal(err)
		}
		// The cascade is finalization's last write.
		dependent, err := f.database.GetTask(dep.ID)
		if err != nil {
			t.Fatal(err)
		}
		if dependent.Status.IsTerminal() {
			assertUnrecoverableFailure(t, f, got, dep)
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("finalization did not finish; status %s, dependent %s", got.Status, dependent.Status)
		}
		time.Sleep(20 * time.Millisecond)
	}
}
