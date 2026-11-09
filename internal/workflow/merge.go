package workflow

import (
	"context"
	"errors"
	"fmt"
	"log"
	"strings"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
)

// executeOnComplete runs the configured on_complete action after all steps
// finish. All the locality of the merge invariant — serialization, retry on
// conflict, waiting for the main checkout to be clean and on the base branch
// — lives in internal/merge. This wrapper exists only because the engine
// still needs to resolve the effective base branch and forward a log
// function; both are engine-level concerns.
func (e *Engine) executeOnComplete(ctx context.Context, t *task.Task, _ func([]string), logFn func(string, ...any)) error {
	return e.coord.Finalize(ctx, t, e.effectiveBaseBranch(t), e.effectiveOnComplete(t), logFn)
}

// bindConflictResolver returns a merge.ConflictResolver closure that spawns a
// headless agent to fix conflict markers in the task worktree. The closure is
// captured once at Engine construction so the merge package never has to
// import workflow or runner.
func (e *Engine) bindConflictResolver() func(ctx context.Context, t *task.Task, conflictFiles []string) error {
	return func(ctx context.Context, t *task.Task, conflictFiles []string) error {
		return e.resolveConflicts(ctx, t, conflictFiles, nil)
	}
}

// defaultConflictPrompt is the resolver's built-in prompt body, used when
// `merge_conflicts.prompt:` is unset. It is a template like any override, so
// both go through one resolution path.
const defaultConflictPrompt = "You are resolving merge conflicts in an automated merge pipeline.\n" +
	"\n" +
	"The branch `{{git.base_branch}}` is being merged into `{{task.branch}}`, and the following files have conflicts:\n" +
	"\n" +
	"{{conflict.files}}\n" +
	"\n" +
	"Your job:\n" +
	"1. Open each conflicted file and resolve all `<<<<<<<`, `=======`, `>>>>>>>` conflict markers\n" +
	"2. Choose the correct resolution by understanding both sides of the conflict\n" +
	"3. Run `git add <file>` on each resolved file\n" +
	"4. Do NOT run `git commit` — the merge commit will be created automatically\n" +
	"5. Do NOT modify any files that are not conflicted\n" +
	"6. Verify the code compiles after resolving conflicts (run `go build ./...` or equivalent)\n"

// resolveConflicts spawns a headless agent to resolve merge conflicts in the
// worktree. The agent is resolved via merge_conflicts.agent → workflow.agent →
// default_agent → "claude" and must be headless-mode: an interactive tmux
// agent cannot run a synchronous conflict-resolution pass.
func (e *Engine) resolveConflicts(ctx context.Context, t *task.Task, conflictFiles []string, outputFn func([]string)) error {
	wf := e.cfg.GetTaskWorkflow(t.Workflow)
	slug, agent, err := e.cfg.MergeConflictAgent(wf)
	if err != nil {
		return fmt.Errorf("failed to resolve merge conflicts: %w", err)
	}

	body := e.cfg.MergeConflicts.Prompt
	if strings.TrimSpace(body) == "" {
		body = defaultConflictPrompt
	}
	// No step ran here, so the prompt only gets task, git and conflict vars —
	// {{steps.*}} / {{loop.*}} / {{children.*}} / {{track.*}} resolve empty.
	tmplCtx := TemplateContext{
		Task: TaskVars{
			ID:      t.ID,
			Title:   t.Title,
			Input:   t.Input,
			Context: t.Context,
			Slug:    t.Slug,
			Branch:  t.Branch,
		},
		Git: GitVars{
			BaseBranch:   e.cfg.BaseBranch,
			TargetBranch: e.effectiveBaseBranch(t),
			RepoRoot:     e.repoRoot,
		},
		Conflict:   ConflictVars{Files: conflictFiles},
		PromptDirs: e.cfg.PromptDirs,
	}
	e.applyFinalizeVars(&tmplCtx, t)
	prompt, err := ResolveTemplate(body, &tmplCtx)
	if err != nil {
		return fmt.Errorf("merge_conflicts.prompt: %w", err)
	}

	step := config.StepConfig{
		Name:    "resolve-conflicts",
		Timeout: e.cfg.MergeConflicts.EffectiveTimeout(),
	}

	env := map[string]string{
		"SAKUSEN_TASK_ID":      fmt.Sprintf("%d", t.ID),
		"SAKUSEN_STEP":         step.Name,
		"SAKUSEN_WORKTREE":     t.WorktreePath,
		"SAKUSEN_PROJECT_PATH": e.repoRoot,
		"SAKUSEN_PURPOSE":      "merge_conflict",
		"SAKUSEN_AGENT":        slug,
	}
	if t.TrackID != nil {
		// Parity with step agents — merge-conflict agents belong to the same task.
		env["SAKUSEN_TRACK_ID"] = fmt.Sprintf("%d", *t.TrackID)
	}

	exitCode, _, outputTail, err := e.runHeadlessAgent(ctx, t, step, agent, prompt, env, outputFn, headlessSpawn{})
	if err != nil {
		return fmt.Errorf("conflict resolution agent failed: %w", err)
	}
	if exitCode != 0 {
		errMsg := fmt.Sprintf("conflict resolution exited with code %d", exitCode)
		if outputTail != "" {
			errMsg += "\n" + outputTail
		}
		return errors.New(errMsg)
	}

	return nil
}

// cleanupMergedWorktree removes the worktree and branch after a successful merge.
func (e *Engine) cleanupMergedWorktree(t *task.Task, logf func(string, ...any)) {
	shared, err := e.database.ReleaseSharedWorktree(t.ProjectID, t.ID, t.WorktreePath)
	if err != nil {
		log.Printf("Warning: keeping worktree for task #%d: could not check for other users: %v", t.ID, err)
		return
	}
	if shared {
		logf("Keeping worktree and branch: another task still uses %s", t.WorktreePath)
		return
	}
	logf("Cleaning up worktree and branch...")
	if err := e.repo.RemoveWorktree(t.WorktreePath); err != nil {
		log.Printf("Warning: failed to remove worktree: %v", err)
	}
	RemoveIsolatedBranchWorktrees(e.repo, e.cfg.GetTaskWorkflow(t.Workflow), t, t.CheckoutBranch == "", log.Printf)
	// Prune stale worktree references so git doesn't think the branch
	// is still checked out in a (now-removed) worktree.
	if err := e.repo.CleanupWorktrees(); err != nil {
		log.Printf("Warning: failed to prune worktrees: %v", err)
	}
	// Only delete branches that sakusen created; preserve user-provided branches
	if t.CheckoutBranch == "" {
		if err := e.repo.ForceDeleteBranch(t.Branch); err != nil {
			log.Printf("Warning: failed to delete branch: %v", err)
		}
	}
	// Clear worktree path in DB
	if err := e.database.ClearWorktreePath(t.ID); err != nil {
		log.Printf("Warning: failed to clear worktree path: %v", err)
	}
	logf("Cleanup completed")
}
