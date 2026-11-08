package mcp

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/mark3labs/mcp-go/mcp"
)

func validateProject(t *testing.T) string {
	t.Helper()
	t.Setenv("HOME", t.TempDir())
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, ".sakusen.yml"), []byte("agents:\n  claude:\n    command: claude\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	return dir
}

func callValidate(t *testing.T, args map[string]any) *mcp.CallToolResult {
	t.Helper()
	client := startMCPServer(t, newFakeDaemon(t))
	var req mcp.CallToolRequest
	req.Params.Name = "validate_workflow"
	req.Params.Arguments = args
	res, err := client.CallTool(context.Background(), req)
	if err != nil {
		t.Fatalf("CallTool: %v", err)
	}
	return res
}

func resultText(t *testing.T, res *mcp.CallToolResult) string {
	t.Helper()
	text, ok := res.Content[0].(mcp.TextContent)
	if !ok {
		t.Fatalf("content = %#v", res.Content[0])
	}
	return text.Text
}

func TestValidateWorkflow_Valid(t *testing.T) {
	res := callValidate(t, map[string]any{
		"project_path":  validateProject(t),
		"workflow_yaml": "steps:\n  - {name: a, prompt: b}\n",
	})
	if res.IsError {
		t.Fatalf("unexpected tool error: %s", resultText(t, res))
	}
	text := resultText(t, res)
	var got struct {
		Valid    bool  `json:"valid"`
		Errors   []any `json:"errors"`
		Warnings []any `json:"warnings"`
	}
	if err := json.Unmarshal([]byte(text), &got); err != nil {
		t.Fatal(err)
	}
	if !got.Valid || got.Errors == nil || got.Warnings == nil {
		t.Errorf("result = %s", text)
	}
}

func TestValidateWorkflow_InvalidIsSuccessfulResult(t *testing.T) {
	res := callValidate(t, map[string]any{
		"project_path":  validateProject(t),
		"workflow_yaml": "steps:\n  - name: a\n    agent: claud\n    loop:\n      goto: a\n      max_iterations: 2\n      exit_conditon: {command: x}\n",
	})
	if res.IsError {
		t.Fatalf("validation failure must not be a tool error: %s", resultText(t, res))
	}
	var got struct {
		Valid  bool `json:"valid"`
		Errors []struct {
			Path       string   `json:"path"`
			Line       int      `json:"line"`
			Kind       string   `json:"kind"`
			Message    string   `json:"message"`
			DidYouMean string   `json:"did_you_mean"`
			Valid      []string `json:"valid_values"`
		} `json:"errors"`
	}
	if err := json.Unmarshal([]byte(resultText(t, res)), &got); err != nil {
		t.Fatal(err)
	}
	if got.Valid || len(got.Errors) != 2 {
		t.Fatalf("got %+v", got)
	}
	if e := got.Errors[0]; e.Path != "steps[0].agent" || e.Line != 3 || e.Kind != "unknown_agent" || e.DidYouMean != "claude" || len(e.Valid) == 0 {
		t.Errorf("agent error = %+v", e)
	}
	if e := got.Errors[1]; e.Path != "steps[0].loop.exit_conditon" || e.Line != 7 || e.DidYouMean != "exit_condition" {
		t.Errorf("field error = %+v", e)
	}
}

func TestValidateWorkflow_BlankYAMLIsToolError(t *testing.T) {
	res := callValidate(t, map[string]any{"project_path": validateProject(t), "workflow_yaml": "  \n"})
	if !res.IsError || !strings.Contains(resultText(t, res), "workflow_yaml is required") {
		t.Errorf("got %+v", res)
	}
}

func TestValidateWorkflow_DefaultsToCwdProject(t *testing.T) {
	t.Chdir(validateProject(t))
	res := callValidate(t, map[string]any{"workflow_yaml": "steps:\n  - {name: a, prompt: b, agent: claude}\n"})
	if res.IsError || !strings.Contains(resultText(t, res), `"valid": true`) {
		t.Errorf("got %s", resultText(t, res))
	}
}

type validateWarning struct {
	Path    string `json:"path"`
	Line    int    `json:"line"`
	Message string `json:"message"`
}

func TestValidateWorkflow_ReturnsWarnings(t *testing.T) {
	for name, tc := range map[string]struct {
		doc   string
		valid bool
		line  int
	}{
		"valid":   {"steps:\n  - {name: plan, prompt: x}\n  - {name: b, prompt: '{{steps.pln.context}}'}\n", true, 3},
		"invalid": {"bogus: 1\nsteps:\n  - {name: plan, prompt: x}\n  - {name: b, prompt: '{{steps.pln.context}}'}\n", false, 4},
	} {
		t.Run(name, func(t *testing.T) {
			res := callValidate(t, map[string]any{"project_path": validateProject(t), "workflow_yaml": tc.doc})
			var got struct {
				Valid    bool              `json:"valid"`
				Warnings []validateWarning `json:"warnings"`
			}
			if err := json.Unmarshal([]byte(resultText(t, res)), &got); err != nil {
				t.Fatal(err)
			}
			if got.Valid != tc.valid || len(got.Warnings) != 1 {
				t.Fatalf("got %+v", got)
			}
			if w := got.Warnings[0]; w.Path != "steps[1].prompt" || w.Line != tc.line || !strings.Contains(w.Message, `did you mean "plan"?`) {
				t.Errorf("warning = %+v", w)
			}
		})
	}
}

func TestValidateWorkflow_ConfigLoadFailureIsToolError(t *testing.T) {
	dir := validateProject(t)
	if err := os.WriteFile(filepath.Join(dir, ".sakusen.yml"), []byte("on_complete: [\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	res := callValidate(t, map[string]any{"project_path": dir, "workflow_yaml": "steps:\n  - {name: a, prompt: b}\n"})
	if !res.IsError || !strings.Contains(resultText(t, res), "load config") {
		t.Errorf("got %s", resultText(t, res))
	}
}
