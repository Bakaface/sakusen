package mcp

import (
	"encoding/json"
	"testing"

	"github.com/Bakaface/sakusen/internal/daemon"
)

func TestMCP_GetTask_SurfacesStepRetryFields(t *testing.T) {
	fake := newFakeDaemon(t)
	fake.handle(daemon.MsgGetTask, func(msg *daemon.Message) *daemon.Message {
		resp, _ := daemon.NewMessage(daemon.MsgGetTask, daemon.GetTaskResponse{
			Task: daemon.TaskInfo{ID: 7, Status: "pending", StepAttempts: 2, LastFailureClass: "transient"},
		})
		return resp
	})

	res := callTool(t, fake, "get_task", map[string]any{"task_id": 7})
	if res.IsError {
		t.Fatalf("tool returned error: %s", textOf(res))
	}
	var out struct {
		Task map[string]any `json:"task"`
	}
	if err := json.Unmarshal([]byte(textOf(res)), &out); err != nil {
		t.Fatalf("unmarshal: %v", err)
	}
	if got := out.Task["step_attempts"]; got != float64(2) {
		t.Errorf("step_attempts = %v, want 2", got)
	}
	if got := out.Task["last_failure_class"]; got != "transient" {
		t.Errorf("last_failure_class = %v, want transient", got)
	}
}
