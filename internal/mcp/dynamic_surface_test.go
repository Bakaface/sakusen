package mcp

import (
	"context"
	"encoding/json"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/daemon"
	"github.com/mark3labs/mcp-go/mcp"
)

func updateTaskStub(fake *fakeDaemon) {
	fake.handle(daemon.MsgUpdateField, func(*daemon.Message) *daemon.Message {
		resp, _ := daemon.NewMessage(daemon.MsgUpdateField, daemon.UpdateFieldResponse{Task: daemon.TaskInfo{ID: 5}})
		return resp
	})
}

func TestMCP_UpdateTask_RejectedDefinitionSendsNothingElse(t *testing.T) {
	const text = "workflow_yaml is invalid (2 error(s)):\nfirst\nsecond"
	fake := newFakeDaemon(t)
	updateTaskStub(fake)
	fake.handle(daemon.MsgUpdateTaskWorkflow, func(*daemon.Message) *daemon.Message {
		resp, _ := daemon.NewMessage(daemon.MsgError, daemon.ErrorResponse{Message: text})
		return resp
	})

	res := callTool(t, fake, "update_task", map[string]any{
		"task_id": 5, "workflow_yaml": "steps: []\n", "input": "i", "title": "t", "priority": "high", "track": "x",
		"clear_not_before": true, "add_blocked_by": []int64{1}, "remove_blocked_by": []int64{2},
	})

	if !res.IsError || !strings.Contains(textOf(res), text) || strings.Contains(textOf(res), "already applied") {
		t.Errorf("result = %s", textOf(res))
	}
	if got := fake.requestTypes(); !slices.Equal(got, []daemon.MessageType{daemon.MsgUpdateTaskWorkflow}) {
		t.Errorf("requests = %v", got)
	}
}

func TestMCP_UpdateTask_WorkflowAppliedFirstWithWarnings(t *testing.T) {
	fake := newFakeDaemon(t)
	updateTaskStub(fake)
	var captured daemon.UpdateTaskWorkflowRequest
	fake.handle(daemon.MsgUpdateTaskWorkflow, func(msg *daemon.Message) *daemon.Message {
		_ = msg.DecodePayload(&captured)
		resp, _ := daemon.NewMessage(daemon.MsgUpdateTaskWorkflow, daemon.UpdateTaskWorkflowResponse{
			Task:     daemon.TaskInfo{ID: 5},
			Warnings: []config.Diagnostic{{Severity: "warning", Message: "careful"}},
		})
		return resp
	})

	res := callTool(t, fake, "update_task", map[string]any{"task_id": 5, "workflow_yaml": "steps: []\n", "title": "t"})

	if res.IsError {
		t.Fatalf("unexpected error: %s", textOf(res))
	}
	if captured.TaskID != 5 || captured.WorkflowYAML != "steps: []\n" {
		t.Errorf("forwarded = %+v", captured)
	}
	if got := fake.requestTypes(); len(got) != 2 || got[0] != daemon.MsgUpdateTaskWorkflow {
		t.Errorf("requests = %v", got)
	}
	var out struct {
		ID       int64               `json:"id"`
		Warnings []config.Diagnostic `json:"warnings"`
	}
	if err := json.Unmarshal([]byte(textOf(res)), &out); err != nil {
		t.Fatal(err)
	}
	if out.ID != 5 || len(out.Warnings) != 1 {
		t.Errorf("result = %+v", out)
	}
}

func TestMCP_UpdateTask_LaterFailureReportsAppliedDefinition(t *testing.T) {
	fake := newFakeDaemon(t)
	fake.handle(daemon.MsgUpdateTaskWorkflow, func(*daemon.Message) *daemon.Message {
		resp, _ := daemon.NewMessage(daemon.MsgUpdateTaskWorkflow, daemon.UpdateTaskWorkflowResponse{Task: daemon.TaskInfo{ID: 5}})
		return resp
	})
	fake.handle(daemon.MsgUpdateField, func(*daemon.Message) *daemon.Message {
		resp, _ := daemon.NewMessage(daemon.MsgError, daemon.ErrorResponse{Message: "nope"})
		return resp
	})

	res := callTool(t, fake, "update_task", map[string]any{"task_id": 5, "workflow_yaml": "steps: []\n", "input": "i"})

	if !res.IsError || !strings.Contains(textOf(res), "already applied") {
		t.Errorf("result = %s", textOf(res))
	}
}

func TestMCP_UpdateTask_BlankWorkflowYAML(t *testing.T) {
	fake := newFakeDaemon(t)
	res := callTool(t, fake, "update_task", map[string]any{"task_id": 5, "workflow_yaml": " \n"})
	if !res.IsError || !strings.Contains(textOf(res), "workflow_yaml must not be empty") {
		t.Errorf("result = %s", textOf(res))
	}
	if got := fake.requestTypes(); len(got) != 0 {
		t.Errorf("requests = %v", got)
	}
}

func TestMCP_CreateTasksAndWait_WorkflowYAML(t *testing.T) {
	fake := newFakeDaemon(t)
	var captured daemon.CreateTasksAndWaitRequest
	fake.handle(daemon.MsgCreateTasksAndWait, func(msg *daemon.Message) *daemon.Message {
		_ = msg.DecodePayload(&captured)
		resp, _ := daemon.NewMessage(daemon.MsgCreateTasksAndWait, daemon.CreateTasksAndWaitResponse{
			ParentTaskID: 1,
			Children:     []daemon.TaskInfo{{ID: 2}},
			Warnings:     []string{"child 1: human"},
		})
		return resp
	})

	res := callTool(t, fake, "create_tasks_and_wait", map[string]any{
		"parent_task_id": 1,
		"tasks":          []map[string]any{{"input": "x", "workflow_yaml": "steps: []\n"}},
	})

	if res.IsError {
		t.Fatalf("unexpected error: %s", textOf(res))
	}
	if len(captured.Tasks) != 1 || captured.Tasks[0].WorkflowYAML != "steps: []\n" {
		t.Errorf("forwarded = %+v", captured.Tasks)
	}
	var out CreateTasksAndWaitResult
	if err := json.Unmarshal([]byte(textOf(res)), &out); err != nil {
		t.Fatal(err)
	}
	if len(out.Warnings) != 1 || !strings.Contains(out.Message, "See warnings") {
		t.Errorf("result = %+v", out)
	}
}

func TestMCP_CreateTasksAndWait_ReportsEveryChildMissingAWorkflow(t *testing.T) {
	fake := newFakeDaemon(t)
	res := callTool(t, fake, "create_tasks_and_wait", map[string]any{
		"parent_task_id": 1,
		"tasks":          []map[string]any{{"input": "a"}, {"input": "b", "workflow": "w"}, {"input": "c", "workflow_yaml": " "}},
	})

	text := textOf(res)
	if !res.IsError || !strings.Contains(text, "child 1: workflow or workflow_yaml is required") || !strings.Contains(text, "child 3: workflow or workflow_yaml is required") || strings.Contains(text, "child 2:") {
		t.Errorf("result = %s", text)
	}
	if got := fake.requestTypes(); slices.Contains(got, daemon.MsgCreateTasksAndWait) {
		t.Errorf("requests = %v", got)
	}
}

func TestMCP_ValidateWorkflow_DescriptionHasReference(t *testing.T) {
	c := startMCPServer(t, newFakeDaemon(t))
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	tools, err := c.ListTools(ctx, mcp.ListToolsRequest{})
	if err != nil {
		t.Fatal(err)
	}
	for _, tool := range tools.Tools {
		if tool.Name == "validate_workflow" {
			if !strings.Contains(tool.Description, config.DynamicWorkflowReference) {
				t.Errorf("description lacks the reference: %s", tool.Description)
			}
			return
		}
	}
	t.Fatal("validate_workflow not registered")
}
