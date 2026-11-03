package workflow

import (
	"fmt"
	"log"
	"strings"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/merge"
	"github.com/Bakaface/sakusen/internal/task"
)

// VerifyFixHost creates or reuses the project's open verify fix task. The
// engine never creates tasks itself.
type VerifyFixHost interface {
	EnsureVerifyFixTask(merged *task.Task, req VerifyFixRequest) (fixID int64, created bool, err error)
}

// VerifyFixRequest describes the fix task for a merged task's failed verify.
type VerifyFixRequest struct {
	Title, Input, Workflow string
	Priority               task.Priority
	// TargetBranch is the merged task's target branch ("" = project base).
	TargetBranch string
	// Addendum is appended to an already-open fix task's input.
	Addendum string
	// DedupeKey, when non-empty, skips the append if the open fix task's
	// input already contains it.
	DedupeKey string
}

// SetVerifyFixHost registers the host verify fix tasks are created through.
// Without one, no fix task is spawned.
func (e *Engine) SetVerifyFixHost(h VerifyFixHost) {
	e.verifyFixHost = h
}

// recordVerifyReport is the coordinator's VerifyReporter: it records a note
// on the merged task for a failed or flaky verify and, for a failure under
// git.verify_on_failure: fix_task, creates or reuses the fix task.
func (e *Engine) recordVerifyReport(t *task.Task, r merge.VerifyReport) {
	note := verifyNote(r, e.cfg.VerifyOnFailure)
	if r.Failed && e.cfg.VerifyOnFailure == config.GitVerifyOnFailureFixTask {
		note += "\n" + e.ensureVerifyFixTask(t, r)
	}

	if err := e.database.SetTaskVerifyNote(t.ID, note); err != nil {
		log.Printf("Warning: task #%d: failed to record verify note: %v", t.ID, err)
	}
	t.VerifyNote = note
	e.appendTaskLog(t.ID, "Recorded verify note: %s", FirstLine(note))
	if i := strings.Index(note, "\nFix task: "); i >= 0 {
		e.appendTaskLog(t.ID, "%s", note[i+1:])
	}
}

// ensureVerifyFixTask asks the host for a fix task and returns the note's
// "Fix task:" line.
func (e *Engine) ensureVerifyFixTask(t *task.Task, r merge.VerifyReport) string {
	switch {
	case t.VerifyFixFor != 0:
		return fmt.Sprintf("Fix task: not spawned — this task is itself a verify fix task (for #%d).", t.VerifyFixFor)
	case r.ParentMerge:
		return fmt.Sprintf("Fix task: not spawned — merged into parent task branch %s; the parent's own merge is verified.", r.BaseBranch)
	case e.verifyFixHost == nil:
		return "Fix task: not spawned — no task host."
	}
	id, created, err := e.verifyFixHost.EnsureVerifyFixTask(t, VerifyFixRequest{
		Title:        fmt.Sprintf("Fix failing verify after #%d", t.ID),
		Input:        verifyFixInput(t, r),
		Workflow:     e.cfg.VerifyFixWorkflow,
		Priority:     e.cfg.VerifyFixPriority,
		TargetBranch: t.TargetBranch,
		Addendum:     verifyFixAddendum(t, r),
		DedupeKey:    verifyFixDedupeKey(r),
	})
	switch {
	case err != nil && created:
		return fmt.Sprintf("Fix task: #%d created with an error: %v.", id, err)
	case err != nil && id != 0:
		return fmt.Sprintf("Fix task: #%d already open; recording the failure in its input failed: %v.", id, err)
	case err != nil:
		return fmt.Sprintf("Fix task: could not be created: %v.", err)
	case created:
		return fmt.Sprintf("Fix task: #%d created.", id)
	default:
		return fmt.Sprintf("Fix task: #%d already open; failure recorded in its input.", id)
	}
}

// verifyNote is the human-readable note for a failed or flaky merged tip.
func verifyNote(r merge.VerifyReport, mode string) string {
	var b strings.Builder
	if r.Failed {
		fmt.Fprintf(&b, "Verify note: `%s` %s%s on merged commit %s; merged anyway (git.verify_on_failure: %s).",
			r.Command, r.Reason, attemptsNote(r.Attempts), shortHash(r.MergedCommit), mode)
	} else {
		fmt.Fprintf(&b, "Verify note: `%s` passed on attempt %d after failing (flaky) on merged commit %s.",
			r.Command, r.Attempts, shortHash(r.MergedCommit))
	}
	if r.LogPath != "" {
		b.WriteString("\nFull output: " + r.LogPath)
	}
	if r.Failed && r.Salient != "" {
		b.WriteString("\nFailures:\n" + r.Salient)
	}
	return b.String()
}

// verifyFixInput is the input of a new fix task.
func verifyFixInput(t *task.Task, r merge.VerifyReport) string {
	logPath := r.LogPath
	if logPath == "" {
		logPath = "(not recorded)"
	}
	salient := r.Salient
	if salient == "" {
		salient = "(no failure lines recognised; read the full output)"
	}
	hash := shortHash(r.MergedCommit)
	return fmt.Sprintf(`The pre-merge verify command failed on %[1]s after task #%[2]d %[3]q was merged anyway (commit %[4]s; git.verify_on_failure: fix_task).

Verify command: %[5]s
Result: %[6]s%[7]s
Full output: %[8]s
Merged task: #%[2]d %[9]s, commit %[4]s
Reproduces on %[1]s before this merge: unknown (not checked)

Failures:
%[10]s

Fix the tests or the code so that `+"`%[5]s`"+` passes on %[1]s. If a test is flaky, make it deterministic rather than deleting or skipping it.`,
		r.BaseBranch, t.ID, t.Title, hash, r.Command, r.Reason, attemptsNote(r.Attempts), logPath, t.Title, salient)
}

// verifyFixDedupeKey identifies a failure already recorded in the open fix
// task's input. Without recognised failure lines (any non-Go verify command)
// it falls back to the result line, so a repeating failure is not appended on
// every merge.
func verifyFixDedupeKey(r merge.VerifyReport) string {
	if r.Salient != "" {
		return r.Salient
	}
	return "Result: " + r.Reason
}

// verifyFixAddendum is appended to an already-open fix task's input.
func verifyFixAddendum(t *task.Task, r merge.VerifyReport) string {
	var b strings.Builder
	fmt.Fprintf(&b, "\n\nAnother verify failure, after task #%d %q merged (commit %s):\nResult: %s%s",
		t.ID, t.Title, shortHash(r.MergedCommit), r.Reason, attemptsNote(r.Attempts))
	if r.LogPath != "" {
		b.WriteString("\nFull output: " + r.LogPath)
	}
	if r.Salient != "" {
		b.WriteString("\nFailures:\n" + r.Salient)
	}
	return b.String()
}

func attemptsNote(attempts int) string {
	if attempts > 1 {
		return fmt.Sprintf(" after %d attempts", attempts)
	}
	return ""
}

func shortHash(h string) string {
	if h == "" {
		return "(unknown)"
	}
	return h[:min(len(h), 12)]
}
