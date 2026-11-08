package mcp

import (
	"context"
	"strings"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/mark3labs/mcp-go/mcp"
	"github.com/mark3labs/mcp-go/server"
)

// ValidateWorkflowArgs is the typed input schema for validate_workflow.
type ValidateWorkflowArgs struct {
	WorkflowYAML string `json:"workflow_yaml" jsonschema:"The workflow definition as YAML contents: top-level workflow fields and a steps list. Must not set name (the daemon assigns it)."`
	ProjectPath  string `json:"project_path,omitempty" jsonschema:"Absolute path to the project repo root whose agents, workflows and prompts references resolve against. Defaults to the nearest ancestor of the MCP process's cwd containing .sakusen.yml (not crossing the git toplevel), else the git toplevel."`
}

type validateWorkflowResult struct {
	Valid    bool                   `json:"valid"`
	Errors   []config.WorkflowError `json:"errors"`
	Warnings []config.Diagnostic    `json:"warnings"`
}

func registerValidateWorkflow(s *server.MCPServer) {
	tool := mcp.NewTool(
		"validate_workflow",
		mcp.WithDescription("Dry-run a dynamic workflow: validate YAML contents against a project's merged config without storing or running anything. Returns {valid, errors, warnings}. Every problem is reported in one pass; each error has path, line, kind and message, plus value, did_you_mean and valid_values when known. A workflow that fails validation is a successful call with valid: false.\n\n"+config.DynamicWorkflowReference),
		mcp.WithInputSchema[ValidateWorkflowArgs](),
	)
	s.AddTool(tool, mcp.NewTypedToolHandler(func(_ context.Context, _ mcp.CallToolRequest, args ValidateWorkflowArgs) (*mcp.CallToolResult, error) {
		return handleValidateWorkflow(args)
	}))
}

func handleValidateWorkflow(args ValidateWorkflowArgs) (*mcp.CallToolResult, error) {
	if strings.TrimSpace(args.WorkflowYAML) == "" {
		return resultErr("workflow_yaml is required")
	}
	projectPath, err := resolveProjectPath(args.ProjectPath)
	if err != nil {
		return resultErr("%v", err)
	}
	base, err := config.LoadForProject(projectPath)
	if err != nil {
		return resultErr("load config for %s: %v", projectPath, err)
	}
	res := config.ParseDynamicWorkflow([]byte(args.WorkflowYAML), base)
	out := validateWorkflowResult{
		Valid:    len(res.Errors) == 0,
		Errors:   res.Errors,
		Warnings: res.Diagnostics,
	}
	if out.Errors == nil {
		out.Errors = []config.WorkflowError{}
	}
	if out.Warnings == nil {
		out.Warnings = []config.Diagnostic{}
	}
	return jsonResult(out)
}
