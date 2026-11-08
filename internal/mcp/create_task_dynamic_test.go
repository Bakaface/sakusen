package mcp

import (
	"context"
	"encoding/json"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/daemon"
	"github.com/mark3labs/mcp-go/mcp"
)

func callCreateTask(t *testing.T, fake *fakeDaemon, args map[string]any) *mcp.CallToolResult {
	t.Helper()
	c := startMCPServer(t, fake)
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	res, err := c.CallTool(ctx, mcp.CallToolRequest{Params: mcp.CallToolParams{Name: "create_task", Arguments: args}})
	if err != nil {
		t.Fatalf("CallTool: %v", err)
	}
	return res
}

func TestMCP_CreateTask_WorkflowYAMLAlone(t *testing.T) {
	fake := newFakeDaemon(t)
	var captured daemon.CreateTaskRequest
	fake.handle(daemon.MsgCreateTask, func(msg *daemon.Message) *daemon.Message {
		_ = msg.DecodePayload(&captured)
		resp, _ := daemon.NewMessage(daemon.MsgCreateTask, daemon.CreateTaskResponse{Task: daemon.TaskInfo{ID: 3}})
		return resp
	})

	res := callCreateTask(t, fake, map[string]any{"input": "x", "project_path": "/tmp/proj", "workflow_yaml": "steps: []\n"})

	if res.IsError {
		t.Fatalf("unexpected error: %s", textOf(res))
	}
	if captured.WorkflowYAML != "steps: []\n" || captured.Workflow != "" {
		t.Errorf("forwarded request = %+v", captured)
	}
	if strings.Contains(textOf(res), "warnings") {
		t.Errorf("no warnings expected in output: %s", textOf(res))
	}
}

func TestMCP_CreateTask_NeitherWorkflowNorYAML(t *testing.T) {
	res := callCreateTask(t, newFakeDaemon(t), map[string]any{"input": "x", "project_path": "/tmp/proj", "workflow_yaml": "  \n"})
	if !res.IsError || !strings.Contains(textOf(res), "workflow or workflow_yaml is required") {
		t.Errorf("got %s", textOf(res))
	}
}

func TestMCP_CreateTask_ReturnsAllValidationErrors(t *testing.T) {
	const text = "workflow_yaml is invalid (2 error(s)):\nsteps[0] (line 2): first\nsteps[1] (line 4): second"
	fake := newFakeDaemon(t)
	fake.handle(daemon.MsgCreateTask, func(*daemon.Message) *daemon.Message {
		resp, _ := daemon.NewMessage(daemon.MsgError, daemon.ErrorResponse{Message: text})
		return resp
	})

	res := callCreateTask(t, fake, map[string]any{"input": "x", "project_path": "/tmp/proj", "workflow_yaml": "steps: []\n"})

	if !res.IsError || !strings.Contains(textOf(res), text) {
		t.Errorf("got %s", textOf(res))
	}
}

func TestMCP_CreateTask_ReturnsWarningsBesideTaskFields(t *testing.T) {
	fake := newFakeDaemon(t)
	fake.handle(daemon.MsgCreateTask, func(*daemon.Message) *daemon.Message {
		resp, _ := daemon.NewMessage(daemon.MsgCreateTask, daemon.CreateTaskResponse{
			Task:     daemon.TaskInfo{ID: 3},
			Warnings: []config.Diagnostic{{Severity: "warning", Message: "careful", Path: "steps[0]", Line: 2}},
		})
		return resp
	})

	res := callCreateTask(t, fake, map[string]any{"input": "x", "project_path": "/tmp/proj", "workflow_yaml": "steps: []\n"})

	if res.IsError {
		t.Fatalf("unexpected error: %s", textOf(res))
	}
	var out struct {
		ID       int64               `json:"id"`
		Warnings []config.Diagnostic `json:"warnings"`
	}
	if err := json.Unmarshal([]byte(textOf(res)), &out); err != nil {
		t.Fatal(err)
	}
	if out.ID != 3 || len(out.Warnings) != 1 || out.Warnings[0].Message != "careful" {
		t.Errorf("result = %+v", out)
	}
}
