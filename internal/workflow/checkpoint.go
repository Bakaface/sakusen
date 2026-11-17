package workflow

import (
	"log"

	"github.com/Bakaface/sakusen/internal/config"
	gitpkg "github.com/Bakaface/sakusen/internal/git"
	"github.com/Bakaface/sakusen/internal/runner"
	"github.com/Bakaface/sakusen/internal/task"
)

// checkpointsEnabled reports whether git.checkpoint_commits applies to t.
func (e *Engine) checkpointsEnabled(t *task.Task) bool {
	return t.Worktree && t.WorktreePath != "" && e.cfg.GitCheckpointCommits
}

// checkpoint commits t's worktree as a checkpoint of step when it has at
// least one dirty path besides the raw output log, so a checkpoint is never a
// noise-only commit (HasMeaningfulChanges falls back to HEAD~1). Best-effort:
// a failure is logged and never fails the step.
func (e *Engine) checkpoint(t *task.Task, step string, interrupted bool) {
	paths, err := e.repo.ChangedPathsIn(t.WorktreePath, []string{runner.OutputLogFileName})
	if err != nil {
		log.Printf("Warning: checkpoint for step %q of task #%d: %v", step, t.ID, err)
		return
	}
	if len(paths) == 0 {
		return
	}
	if err := e.repo.Commit(t.WorktreePath, gitpkg.CheckpointMessage(t.ID, step, interrupted)); err != nil {
		log.Printf("Warning: checkpoint commit for step %q of task #%d failed: %v", step, t.ID, err)
		return
	}
	hash, err := e.repo.GetLastCommitHash(t.WorktreePath)
	if err != nil {
		log.Printf("Warning: checkpoint for step %q of task #%d: %v", step, t.ID, err)
	}
	if len(hash) > 7 {
		hash = hash[:7]
	}
	suffix := ""
	if interrupted {
		suffix = " (interrupted)"
	}
	e.appendTaskLog(t.ID, "=== Step %s: checkpoint commit %s%s ===", step, hash, suffix)
}

// checkpointStep takes the success checkpoint of a completed step.
func (e *Engine) checkpointStep(t *task.Task, step string, useTmux bool) {
	if useTmux || !e.checkpointsEnabled(t) {
		return
	}
	e.checkpoint(t, step, false)
}

// checkpointInterrupted commits a dirty worktree before the step at
// t.StepIndex re-runs after an interruption: its task_steps row is still
// running, or (retry_task --resume, which deletes the row) its headless
// session is still open. Reads only — decideHeadlessSession has side effects.
func (e *Engine) checkpointInterrupted(t *task.Task, wf *config.WorkflowConfig) {
	if !e.checkpointsEnabled(t) || t.StepIndex < 0 || t.StepIndex >= len(wf.Steps) {
		return
	}
	step := wf.Steps[t.StepIndex]
	if e.cfg.StepIsTmux(wf, &step) {
		return
	}
	if !e.stepInterrupted(t.ID, step.Name) {
		return
	}
	e.checkpoint(t, step.Name, true)
}

func (e *Engine) stepInterrupted(taskID int64, stepName string) bool {
	rows, err := e.database.GetTaskStepRows(taskID)
	if err != nil {
		log.Printf("Warning: failed to read step rows for task #%d: %v", taskID, err)
	} else if row, ok := rows[stepName]; ok && row.Status == "running" {
		return true
	}
	chat, err := e.database.GetHeadlessChat(taskID, stepName)
	if err != nil {
		log.Printf("Warning: failed to read headless session for step %q of task #%d: %v", stepName, taskID, err)
		return false
	}
	return chat != nil && chat.CompletedAt == nil
}

// squashCheckpointsBeforeTmux soft-resets t's trailing checkpoint run before a
// tmux step launches, so the agent finds the combined changes staged rather
// than a clean tree ahead by wip(sakusen) commits it might push. Runs on every
// engine entry of a tmux step (retry, retry-from-step, loop pass) and is a
// no-op once any non-checkpoint commit is at HEAD (the agent's own, or a
// child's merge into this branch); checkpoints beneath it stay. Session
// restores do not call it: nothing is checkpointed while a tmux step is
// current. Not gated on git.checkpoint_commits, like the finalize squash.
// Best-effort: a failure is task-logged and never fails the step.
func (e *Engine) squashCheckpointsBeforeTmux(t *task.Task, step string) {
	if !t.Worktree || t.WorktreePath == "" {
		return
	}
	n, err := e.repo.SquashTrailingCheckpoints(t.WorktreePath, t.ID)
	if err != nil {
		log.Printf("Warning: checkpoint squash before tmux step %q of task #%d failed: %v", step, t.ID, err)
		e.appendTaskLog(t.ID, "=== Step %s: checkpoint squash failed: %v ===", step, err)
		return
	}
	if n > 0 {
		e.appendTaskLog(t.ID, "=== Step %s: squashed %d checkpoint commit(s) before tmux step; changes left staged ===", step, n)
	}
}
