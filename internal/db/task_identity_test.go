package db

import (
	"fmt"
	"path/filepath"
	"sync"
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
)

type identityFixture struct {
	t        *testing.T
	database *DB
	project  int64
}

func newIdentityFixture(t *testing.T) *identityFixture {
	t.Helper()
	database, err := Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject("/tmp/identity-a")
	if err != nil {
		t.Fatal(err)
	}
	return &identityFixture{t: t, database: database, project: proj.ID}
}

// add inserts a worktree task in projectID holding the given names.
func (f *identityFixture) add(projectID int64, status task.Status, slug, branch, path string) *task.Task {
	f.t.Helper()
	tk, err := f.database.CreateTaskWithPriority(projectID, "t", "", slug, "default", "", branch, "", "", status, task.PriorityMedium, true, nil, nil)
	if err != nil {
		f.t.Fatal(err)
	}
	if path != "" {
		if err := f.database.UpdateTaskWorktreePath(tk.ID, path); err != nil {
			f.t.Fatal(err)
		}
	}
	return tk
}

func (f *identityFixture) addNoWorktree(status task.Status, slug, branch, path string) {
	f.t.Helper()
	tk, err := f.database.CreateTaskWithPriority(f.project, "t", "", slug, "default", "", branch, "", "", status, task.PriorityMedium, false, nil, nil)
	if err != nil {
		f.t.Fatal(err)
	}
	if path != "" {
		if err := f.database.UpdateTaskWorktreePath(tk.ID, path); err != nil {
			f.t.Fatal(err)
		}
	}
}

func (f *identityFixture) claim(tk *task.Task, slug string, branchFor func(string) string) (string, string) {
	f.t.Helper()
	gotSlug, gotBranch, err := f.database.ClaimTaskIdentity(tk.ID, "t", slug, branchFor)
	if err != nil {
		f.t.Fatal(err)
	}
	return gotSlug, gotBranch
}

func slugBranch(slug string) string { return "feat/" + slug }

func TestClaimTaskIdentity_SuffixesTakenNames(t *testing.T) {
	f := newIdentityFixture(t)
	f.add(f.project, task.StatusRunning, "login", "feat/login", "")

	second := f.add(f.project, task.StatusInit, "other-a", "", "")
	if slug, branch := f.claim(second, "login", slugBranch); slug != "login-2" || branch != "feat/login-2" {
		t.Fatalf("second claim = %q, %q", slug, branch)
	}
	third := f.add(f.project, task.StatusInit, "other-b", "", "")
	if slug, branch := f.claim(third, "login", slugBranch); slug != "login-3" || branch != "feat/login-3" {
		t.Fatalf("third claim = %q, %q", slug, branch)
	}
}

func TestClaimTaskIdentity_SuffixStaysWithinSlugCap(t *testing.T) {
	f := newIdentityFixture(t)
	const capped = "abcdefghijklmnopqrstuvwx"
	f.add(f.project, task.StatusRunning, capped, "feat/"+capped, "")

	first := f.add(f.project, task.StatusInit, "prov-a", "", "")
	slug, branch := f.claim(first, capped, slugBranch)
	if slug != "abcdefghijklmnopqrstuv-2" || branch != "feat/"+slug {
		t.Fatalf("claim = %q, %q", slug, branch)
	}
	if len(slug) > task.MaxSlugLength {
		t.Errorf("slug %q exceeds the %d-char cap", slug, task.MaxSlugLength)
	}

	second := f.add(f.project, task.StatusInit, "prov-b", "", "")
	if slug, _ := f.claim(second, capped, slugBranch); slug != "abcdefghijklmnopqrstuv-3" {
		t.Errorf("next claim = %q", slug)
	}
}

func TestClaimTaskIdentity_Collisions(t *testing.T) {
	for _, tc := range []struct {
		name         string
		status       task.Status
		heldSlug     string
		heldBranch   string
		heldPath     string
		wantSlug     string
		slug, branch string
	}{
		{name: "worktree directory collision", status: task.StatusRunning, heldSlug: "zzz", heldBranch: "feat-login", slug: "login", branch: "feat/login", wantSlug: "login-2"},
		{name: "case-different slug", status: task.StatusRunning, heldSlug: "LOGIN", heldBranch: "x", slug: "login", branch: "feat/login", wantSlug: "login-2"},
		{name: "case-different branch", status: task.StatusRunning, heldSlug: "zzz", heldBranch: "FEAT/LOGIN", slug: "login", branch: "feat/login", wantSlug: "login-2"},
		{name: "completed without worktree frees names", status: task.StatusCompleted, heldSlug: "login", heldBranch: "feat/login", slug: "login", branch: "feat/login", wantSlug: "login"},
		{name: "failed without worktree frees names", status: task.StatusFailed, heldSlug: "login", heldBranch: "feat/login", slug: "login", branch: "feat/login", wantSlug: "login"},
		{name: "failed retaining worktree holds", status: task.StatusFailed, heldSlug: "login", heldBranch: "feat/login", heldPath: "/wt/feat-login", slug: "login", branch: "feat/login", wantSlug: "login-2"},
		{name: "merge-failed holds", status: task.StatusMergeFailed, heldSlug: "login", heldBranch: "feat/login", heldPath: "/wt/feat-login", slug: "login", branch: "feat/login", wantSlug: "login-2"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newIdentityFixture(t)
			f.add(f.project, tc.status, tc.heldSlug, tc.heldBranch, tc.heldPath)
			tk := f.add(f.project, task.StatusInit, "prov", "", "")

			if slug, _ := f.claim(tk, tc.slug, slugBranch); slug != tc.wantSlug {
				t.Errorf("slug = %q, want %q", slug, tc.wantSlug)
			}
		})
	}
}

func TestClaimTaskIdentity_OtherProjectUnaffected(t *testing.T) {
	f := newIdentityFixture(t)
	other, err := f.database.GetOrCreateProject("/tmp/identity-b")
	if err != nil {
		t.Fatal(err)
	}
	f.add(other.ID, task.StatusRunning, "login", "feat/login", "")
	tk := f.add(f.project, task.StatusInit, "prov", "", "")

	if slug, branch := f.claim(tk, "login", slugBranch); slug != "login" || branch != "feat/login" {
		t.Errorf("claim = %q, %q", slug, branch)
	}
}

func TestClaimTaskIdentity_StaticBranchIsShared(t *testing.T) {
	f := newIdentityFixture(t)
	f.add(f.project, task.StatusRunning, "login", "shared", "")
	tk := f.add(f.project, task.StatusInit, "prov", "", "")

	slug, branch := f.claim(tk, "login", func(string) string { return "shared" })
	if slug != "login-2" || branch != "shared" {
		t.Errorf("claim = %q, %q; want a suffixed slug on the shared branch", slug, branch)
	}
}

func TestClaimTaskIdentity_NoWorktreeRepeatsDoNotAccumulate(t *testing.T) {
	f := newIdentityFixture(t)
	noBranch := func(string) string { return "" }
	for i := 0; i < 3; i++ {
		tk, err := f.database.CreateTaskWithPriority(f.project, "t", "", "prov", "default", "", "", "", "", task.StatusInit, task.PriorityMedium, false, nil, nil)
		if err != nil {
			t.Fatal(err)
		}
		if slug, _ := f.claim(tk, "nightly", noBranch); slug != "nightly" {
			t.Fatalf("run %d slug = %q", i, slug)
		}
		if err := f.database.UpdateTaskStatusError(tk.ID, task.StatusFailed, "done"); err != nil {
			t.Fatal(err)
		}
	}
}

func TestClaimTaskIdentity_EmptySlugIsNotSuffixed(t *testing.T) {
	f := newIdentityFixture(t)
	f.add(f.project, task.StatusRunning, "", "", "")
	tk := f.add(f.project, task.StatusInit, "prov", "", "")

	if slug, _ := f.claim(tk, "", slugBranch); slug != "" {
		t.Errorf("slug = %q, want empty", slug)
	}
}

func TestOtherLiveTaskOnBranch(t *testing.T) {
	const branch = "a/b"
	for _, tc := range []struct {
		name string
		add  func(f *identityFixture)
		want bool
	}{
		{"no other task", func(f *identityFixture) {}, false},
		{"completed other", func(f *identityFixture) { f.add(f.project, task.StatusCompleted, "o", "a-b", "") }, false},
		{"failed other without worktree", func(f *identityFixture) { f.add(f.project, task.StatusFailed, "o", "a-b", "") }, false},
		{"failed other retaining worktree", func(f *identityFixture) { f.add(f.project, task.StatusFailed, "o", "a-b", "/wt/a-b") }, true},
		{"live other, same directory and case-different", func(f *identityFixture) { f.add(f.project, task.StatusRunning, "o", "A-B", "") }, true},
		{"live other on another branch", func(f *identityFixture) { f.add(f.project, task.StatusRunning, "o", "c/d", "") }, false},
		{"live other in another project", func(f *identityFixture) {
			other, err := f.database.GetOrCreateProject("/tmp/identity-b")
			if err != nil {
				f.t.Fatal(err)
			}
			f.add(other.ID, task.StatusRunning, "o", "a/b", "")
		}, false},
		{"live no-worktree other", func(f *identityFixture) { f.addNoWorktree(task.StatusRunning, "o", "a/b", "") }, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newIdentityFixture(t)
			self := f.add(f.project, task.StatusFailed, "self", branch, "")
			tc.add(f)

			got, err := f.database.OtherLiveTaskOnBranch(f.project, self.ID, branch)
			if err != nil {
				t.Fatal(err)
			}
			if got != tc.want {
				t.Errorf("OtherLiveTaskOnBranch = %v, want %v", got, tc.want)
			}
		})
	}
}

func TestReleaseSharedWorktree(t *testing.T) {
	const path = "/wt/shared"
	for _, tc := range []struct {
		name       string
		other      task.Status
		otherPath  string
		worktree   bool
		wantShared bool
	}{
		{"running other", task.StatusRunning, path, true, true},
		{"merge-failed other", task.StatusMergeFailed, path, true, true},
		{"completed other", task.StatusCompleted, path, true, false},
		{"failed other", task.StatusFailed, path, true, false},
		{"case-different path", task.StatusRunning, "/wt/SHARED", true, true},
		{"different path", task.StatusRunning, "/wt/elsewhere", true, false},
		{"no-worktree other", task.StatusRunning, path, false, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newIdentityFixture(t)
			self := f.add(f.project, task.StatusFinalizing, "a", "b", path)
			if tc.worktree {
				f.add(f.project, tc.other, "c", "b", tc.otherPath)
			} else {
				f.addNoWorktree(tc.other, "c", "b", tc.otherPath)
			}

			shared, err := f.database.ReleaseSharedWorktree(f.project, self.ID, path)
			if err != nil {
				t.Fatal(err)
			}
			if shared != tc.wantShared {
				t.Fatalf("shared = %v, want %v", shared, tc.wantShared)
			}
			got, err := f.database.GetTask(self.ID)
			if err != nil {
				t.Fatal(err)
			}
			if cleared := got.WorktreePath == ""; cleared != tc.wantShared {
				t.Errorf("worktree path = %q with shared=%v", got.WorktreePath, tc.wantShared)
			}
		})
	}
}

func TestReleaseSharedWorktree_EmptyPathIsNotShared(t *testing.T) {
	f := newIdentityFixture(t)
	self := f.add(f.project, task.StatusFinalizing, "a", "b", "")
	f.add(f.project, task.StatusRunning, "c", "b", "")

	shared, err := f.database.ReleaseSharedWorktree(f.project, self.ID, "")
	if err != nil || shared {
		t.Errorf("shared = %v, err = %v; want false", shared, err)
	}
}

func TestReleaseSharedWorktree_DeletedRowRespectsGuard(t *testing.T) {
	const path = "/wt/shared"
	f := newIdentityFixture(t)
	self := f.add(f.project, task.StatusCompleted, "a", "b", path)
	f.add(f.project, task.StatusRunning, "c", "b", path)
	if err := f.database.DeleteTask(self.ID); err != nil {
		t.Fatal(err)
	}

	shared, err := f.database.ReleaseSharedWorktree(f.project, self.ID, path)
	if err != nil || !shared {
		t.Errorf("shared = %v, err = %v; want true", shared, err)
	}
}

func TestReleaseSharedWorktree_ConcurrentFinishLeavesOneRemover(t *testing.T) {
	f := newIdentityFixture(t)
	for round := 0; round < 50; round++ {
		path := fmt.Sprintf("/wt/shared-%d", round)
		first := f.add(f.project, task.StatusFinalizing, "a", "b", path)
		second := f.add(f.project, task.StatusFinalizing, "c", "b", path)

		results := make([]bool, 2)
		var wg sync.WaitGroup
		for i, id := range []int64{first.ID, second.ID} {
			wg.Add(1)
			go func(i int, id int64) {
				defer wg.Done()
				shared, err := f.database.ReleaseSharedWorktree(f.project, id, path)
				if err != nil {
					t.Error(err)
				}
				results[i] = shared
			}(i, id)
		}
		wg.Wait()

		if results[0] == results[1] {
			t.Fatalf("round %d: shared results = %v, want exactly one remover", round, results)
		}
	}
}
