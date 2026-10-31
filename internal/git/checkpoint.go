package git

import (
	"bytes"
	"fmt"
	"os/exec"
	"strings"
)

// CheckpointPrefix is the subject prefix of every checkpoint commit of
// taskID. The trailing space keeps task 71's prefix from matching task 714.
func CheckpointPrefix(taskID int64) string {
	return fmt.Sprintf("wip(sakusen): %d ", taskID)
}

// CheckpointMessage is the subject of a checkpoint commit taken after step
// succeeded, or before it is retried/resumed when interrupted is true.
func CheckpointMessage(taskID int64, step string, interrupted bool) string {
	msg := CheckpointPrefix(taskID) + step
	if interrupted {
		msg += " interrupted"
	}
	return msg
}

// maxCheckpointWalk caps how many commits SquashTrailingCheckpoints inspects.
const maxCheckpointWalk = 1000

// SquashTrailingCheckpoints soft-resets workDir past the contiguous run of
// taskID's checkpoint commits at HEAD (first-parent, single-parent commits
// only), leaving their changes staged. Any other commit, a merge or a root
// commit ends the run, so nothing else is rewritten. Returns how many commits
// were squashed; a second call finds none.
func (r *Repo) SquashTrailingCheckpoints(workDir string, taskID int64) (int, error) {
	// Bounded so a large history is never read in full; a longer run simply
	// keeps its older checkpoints in history.
	cmd := exec.Command("git", "log", "--first-parent", fmt.Sprintf("--max-count=%d", maxCheckpointWalk), "--format=%H%x1f%P%x1f%s")
	cmd.Dir = workDir
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		return 0, fmt.Errorf("git log failed: %w (stderr: %s)", err, stderr.String())
	}

	prefix := CheckpointPrefix(taskID)
	count := 0
	var parent string
	for _, line := range strings.Split(stdout.String(), "\n") {
		fields := strings.SplitN(line, "\x1f", 3)
		if len(fields) != 3 || !strings.HasPrefix(fields[2], prefix) {
			break
		}
		parents := strings.Fields(fields[1])
		if len(parents) != 1 {
			break
		}
		count++
		parent = parents[0]
	}
	if count == 0 {
		return 0, nil
	}

	reset := exec.Command("git", "reset", "--soft", parent)
	reset.Dir = workDir
	var resetErr bytes.Buffer
	reset.Stderr = &resetErr
	if err := reset.Run(); err != nil {
		return 0, fmt.Errorf("git reset --soft failed: %w (stderr: %s)", err, resetErr.String())
	}
	return count, nil
}
