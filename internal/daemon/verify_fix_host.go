package daemon

import (
	"fmt"
	"log"
	"strings"

	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// verifyFixHost creates verify fix tasks through createTaskFromRequest and
// keeps at most one open per project.
type verifyFixHost struct {
	s *Server
}

var _ workflow.VerifyFixHost = verifyFixHost{}

// EnsureVerifyFixTask reuses the project's open fix task, appending the new
// failure to its input, or creates one marked with the merged task's id.
func (h verifyFixHost) EnsureVerifyFixTask(merged *task.Task, req workflow.VerifyFixRequest) (int64, bool, error) {
	s := h.s
	s.verifyFixMu.Lock()
	defer s.verifyFixMu.Unlock()

	open, err := s.database.GetOpenVerifyFixTask(merged.ProjectID)
	if err != nil {
		return 0, false, fmt.Errorf("failed to look up open fix task: %w", err)
	}
	if open != nil {
		if req.DedupeKey != "" && strings.Contains(open.Input, req.DedupeKey) {
			return open.ID, false, nil
		}
		if err := s.database.AppendTaskInput(open.ID, req.Addendum); err != nil {
			return open.ID, false, fmt.Errorf("failed to append to fix task #%d: %w", open.ID, err)
		}
		if updated, err := s.database.GetTask(open.ID); err == nil {
			s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(updated)})
		}
		return open.ID, false, nil
	}

	proj, err := s.database.GetProject(merged.ProjectID)
	if err != nil {
		return 0, false, fmt.Errorf("failed to resolve project: %w", err)
	}
	createReq := CreateTaskRequest{
		Title:        req.Title,
		Input:        req.Input,
		Workflow:     req.Workflow,
		Priority:     string(req.Priority),
		ProjectPath:  proj.Path,
		TargetBranch: req.TargetBranch,
		Track:        "none",
	}
	child, _, err := s.createTaskFromRequest(createReq)
	if err != nil {
		return 0, false, err
	}
	// Marked before kickOffPostCreate makes it claimable. A failure still
	// starts the task, unmarked, so it is not left in init; dedupe and the
	// recursion guard cannot see it.
	markErr := s.database.SetTaskVerifyFixFor(child.ID, merged.ID)
	if markErr == nil {
		child.VerifyFixFor = merged.ID
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(child)})
	s.kickOffPostCreate(child, createReq)
	if markErr != nil {
		return child.ID, true, fmt.Errorf("created task #%d but failed to mark it as a fix task: %w", child.ID, markErr)
	}
	log.Printf("%sTask #%d: verify failed; spawned fix task #%d", s.projectLogPrefix(merged.ProjectID), merged.ID, child.ID)
	return child.ID, true, nil
}
