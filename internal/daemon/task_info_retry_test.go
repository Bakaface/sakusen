package daemon

import (
	"testing"

	"github.com/Bakaface/sakusen/internal/task"
)

func TestTaskInfoFromTask_CopiesStepRetryFields(t *testing.T) {
	info := TaskInfoFromTask(&task.Task{StepAttempts: 3, LastFailureClass: "quota"})
	if info.StepAttempts != 3 || info.LastFailureClass != "quota" {
		t.Errorf("got StepAttempts=%d LastFailureClass=%q, want 3/quota", info.StepAttempts, info.LastFailureClass)
	}
}
