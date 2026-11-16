package daemon

import (
	"strings"
	"testing"

	"github.com/Bakaface/sakusen/internal/config"
)

func TestCheckBranchNotTarget(t *testing.T) {
	tests := []struct {
		name         string
		baseBranch   string
		template     string
		branchName   string
		slug         string
		slugExplicit bool
		target       string
		wantErr      bool
	}{
		{name: "explicit slug resolves to explicit target", template: "bakaface/{{task_slug}}", slug: "remove-runner-pool", slugExplicit: true, target: "bakaface/remove-runner-pool", wantErr: true},
		{name: "explicit slug resolves to base branch", baseBranch: "develop", template: "{{task_slug}}", slug: "develop", slugExplicit: true, wantErr: true},
		{name: "default target is main", template: "{{task_slug}}", slug: "main", slugExplicit: true, wantErr: true},
		{name: "static branch_name equals target", branchName: "release", target: "release", wantErr: true},
		{name: "static branch_name equals target without explicit slug", branchName: "release", slug: "anything", target: "release", wantErr: true},
		{name: "different branch", template: "bakaface/{{task_slug}}", slug: "other", slugExplicit: true, target: "bakaface/remove-runner-pool"},
		{name: "generated slug is not final", template: "bakaface/{{task_slug}}", slug: "remove-runner-pool", target: "bakaface/remove-runner-pool"},
		{name: "id-dependent template", template: "task-{{task_id}}", slug: "x", slugExplicit: true, target: "task-1"},
		{name: "title-dependent branch_name", branchName: "{{task.title}}", slug: "x", slugExplicit: true, target: ""},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			cfg := &config.Config{Git: config.GitConfig{BaseBranch: tt.baseBranch, BranchTemplate: tt.template}}
			err := checkBranchNotTarget(cfg, tt.branchName, tt.slug, tt.slugExplicit, tt.target)
			if (err != nil) != tt.wantErr {
				t.Fatalf("err = %v, wantErr %v", err, tt.wantErr)
			}
			if err != nil && (!strings.Contains(err.Error(), "slug") || !strings.Contains(err.Error(), "branch_name")) {
				t.Errorf("error should suggest a different slug or branch_name: %v", err)
			}
		})
	}
}

// A create whose branch would be its own target is rejected before any task
// row is written; checkout_branch and no-worktree tasks are exempt.
func TestCreateTaskFromRequest_RejectsBranchEqualToTarget(t *testing.T) {
	cfg := &config.Config{Git: config.GitConfig{BranchTemplate: "bakaface/{{task_slug}}"}}
	s, seed := setupSlugServer(t, cfg)
	proj, err := s.database.GetProject(seed.ProjectID)
	if err != nil {
		t.Fatal(err)
	}
	yes, no := true, false

	_, _, err = s.createTaskFromRequest(CreateTaskRequest{
		ProjectPath: proj.Path, Input: "do it", Slug: "remove-runner-pool",
		TargetBranch: "bakaface/remove-runner-pool", Worktree: &yes,
	})
	if err == nil || !strings.Contains(err.Error(), "equals the target branch") {
		t.Fatalf("expected rejection, got %v", err)
	}
	tasks, err := s.database.GetAllTasks()
	if err != nil {
		t.Fatal(err)
	}
	if len(tasks) != 1 {
		t.Errorf("rejected create wrote a task: %d tasks", len(tasks))
	}

	for _, req := range []CreateTaskRequest{
		{ProjectPath: proj.Path, Input: "do it", Slug: "remove-runner-pool", TargetBranch: "bakaface/remove-runner-pool", Worktree: &no},
		{ProjectPath: proj.Path, Input: "do it", CheckoutBranch: "bakaface/remove-runner-pool", TargetBranch: "bakaface/remove-runner-pool", Worktree: &yes},
		{ProjectPath: proj.Path, Input: "do it", Slug: "other", TargetBranch: "bakaface/remove-runner-pool", Worktree: &yes},
	} {
		if _, _, err := s.createTaskFromRequest(req); err != nil {
			t.Errorf("create %+v: %v", req, err)
		}
	}
}
