package mcp

import (
	"context"
	"fmt"
	"strings"

	"github.com/Bakaface/sakusen/internal/client"
	"github.com/Bakaface/sakusen/internal/daemon"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/mark3labs/mcp-go/mcp"
	"github.com/mark3labs/mcp-go/server"
)

// ChildTaskSpec mirrors the create_task arg surface but is reused in arrays.
// Kept structurally identical to CreateTaskArgs (sans WaitForReady, plus
// MergeIntoParent) so agents can copy-paste a spec between tools without
// remapping fields.
type ChildTaskSpec struct {
	Input           string   `json:"input,omitempty" jsonschema:"The child task input — what the child agent should do. Required unless checkout_branch is set or the workflow's first step is tmux."`
	ProjectPath     string   `json:"project_path,omitempty" jsonschema:"Absolute path to the project repo root. Defaults to the parent task's project. May point at a DIFFERENT project than the parent — the parent still suspends until the child reaches terminal status, and the child runs under its own project's .sakusen.yml and workflows."`
	Title           string   `json:"title,omitempty" jsonschema:"Skip AI title generation and use this title verbatim."`
	Slug            string   `json:"slug,omitempty" jsonschema:"Skip AI slug generation and use this slug (short kebab-case, e.g. 'fix-login-redirect'). Normalized to lowercase letters, digits and dashes and capped at 24 characters."`
	Workflow        string   `json:"workflow,omitempty" jsonschema:"Workflow name to run — call list_workflows to see available workflows. This or workflow_yaml is required for every child except tmux_direct ones (tmux_direct skips the workflow entirely, so the field is ignored there). checkout_branch children still run their workflow steps, so the requirement applies to them too."`
	WorkflowYAML    string   `json:"workflow_yaml,omitempty" jsonschema:"Contents of a workflow YAML file for this child to run instead of a named workflow; see the validate_workflow description for the format and an example. Mutually exclusive with workflow; rejected with tmux_direct."`
	Priority        string   `json:"priority,omitempty" jsonschema:"Task priority: low, medium, high, or urgent."`
	BranchName      string   `json:"branch_name,omitempty" jsonschema:"Branch template, e.g. 'feat/{{task.slug}}'."`
	TargetBranch    string   `json:"target_branch,omitempty" jsonschema:"Base/merge branch override."`
	MergeIntoParent bool     `json:"merge_into_parent,omitempty" jsonschema:"Branch the child from the parent task's branch and merge it back into that branch (in the parent's worktree) instead of the project base branch, so nothing reaches main before the parent's own steps. The parent must be a worktree task in the same project, and target_branch, if set, must equal the parent's branch. The merge waits (merge-blocked) until the parent is suspended or otherwise idle and its worktree is clean, so commit the parent's own work before spawning. Default false: the child merges into the project base branch."`
	CheckoutBranch  string   `json:"checkout_branch,omitempty" jsonschema:"Check out an existing branch instead of creating a new one."`
	Worktree        *bool    `json:"worktree,omitempty" jsonschema:"Run in an isolated git worktree."`
	Workdir         string   `json:"workdir,omitempty" jsonschema:"Subdirectory, relative to the task's worktree (or main checkout when worktree is false), where agents and tmux sessions start. Must be a relative path inside the checkout and exist when the agent starts. Defaults to the workflow's workdir pin, else the checkout root."`
	TmuxDirect      bool     `json:"tmux_direct,omitempty" jsonschema:"Skip the workflow and drop straight into an interactive agent session in tmux."`
	Images          []string `json:"images,omitempty" jsonschema:"Absolute paths to image attachments for the initial prompt."`
	BlockedBy       []int64  `json:"blocked_by,omitempty" jsonschema:"Task IDs that must complete before this child runs."`
	Track           string   `json:"track,omitempty" jsonschema:"Track to attach (slug or numeric ID). Empty inherits the parent task's track ONLY when the child is in the parent's project — a child in a different project starts trackless unless you pass an explicit track, which is resolved in the child's own project. Pass 'none' to explicitly detach."`
	IdempotencyKey  string   `json:"idempotency_key,omitempty" jsonschema:"Optional stable key identifying this child. Without it, the child spec itself (plus the calling step and loop iteration) is the key. A repeated call with the same key from the same step returns the existing child instead of creating a new one, unless that child failed."`
}

// CreateTasksAndWaitArgs is the input schema for create_tasks_and_wait.
type CreateTasksAndWaitArgs struct {
	// ParentTaskID is the calling task whose currently-executing step will
	// suspend pending child completion. Defaults to the value of the
	// SAKUSEN_TASK_ID env var injected by the workflow engine, so an agent
	// running inside a step does not need to pass it explicitly.
	ParentTaskID int64           `json:"parent_task_id,omitempty" jsonschema:"Task ID that should suspend on the spawned children. Defaults to $SAKUSEN_TASK_ID (set by the workflow engine for the active step)."`
	Tasks        []ChildTaskSpec `json:"tasks" jsonschema:"One spec per child task to spawn. Must be non-empty."`
}

// WaitForTasksArgs is the input schema for wait_for_tasks.
type WaitForTasksArgs struct {
	ParentTaskID int64   `json:"parent_task_id,omitempty" jsonschema:"Task ID that should suspend. Defaults to $SAKUSEN_TASK_ID."`
	ChildTaskIDs []int64 `json:"child_task_ids" jsonschema:"IDs of pre-existing tasks the parent will wait on. Already-terminal tasks are skipped."`
}

// CreateTasksAndWaitResult is the structured tool response. We return the IDs
// up front so an agent that ignores the body still has the most-important
// signal in its tool-result text.
type CreateTasksAndWaitResult struct {
	ParentTaskID int64             `json:"parent_task_id"`
	ChildIDs     []int64           `json:"child_ids"`
	Children     []daemon.TaskInfo `json:"children"`
	// ReusedChildIDs are the children an earlier call from the same step
	// already created.
	ReusedChildIDs []int64  `json:"reused_child_ids,omitempty"`
	Warnings       []string `json:"warnings,omitempty"`
	Message        string   `json:"message"`
}

type WaitForTasksResult struct {
	ParentTaskID int64             `json:"parent_task_id"`
	ChildIDs     []int64           `json:"child_ids"`
	Children     []daemon.TaskInfo `json:"children"`
	Message      string            `json:"message"`
}

func registerCreateTasksAndWait(s *server.MCPServer, c *client.Client) {
	tool := mcp.NewTool(
		"create_tasks_and_wait",
		mcp.WithDescription(
			"Spawn one or more child sakusen tasks and suspend the calling task's current step until ALL children reach a terminal status (completed or failed). "+
				"The calling step is paused on the daemon side; this tool returns immediately with the child task IDs. "+
				"When the children all finish, the calling step is re-run from the same step index — the agent must check {{children.<id>.status}} to detect failures and decide whether to proceed, retry, or abort. "+
				"Children may be created in a different project via project_path; the parent suspends and resumes identically. On resume, check {{children.<id>.status}} — it is 'completed' or 'failed' regardless of which project the child ran in. "+
				"Each child spec must name a workflow (call list_workflows to see available workflows) or give workflow_yaml; only tmux_direct children may omit both. "+
				"Every child is validated before any is created: an invalid child creates nothing and the error reports each invalid child. A child with a human step is allowed, but the result's warnings name it because the parent stays blocked until someone acts on it. "+
				"By default a child merges into the project base branch; set merge_into_parent on a child to land it on the parent task's branch instead — its worktree branches from the parent branch's tip, its merge fast-forwards the parent's worktree while the parent is suspended, and on resume the parent's worktree contains every merged child's commits. "+
				"Repeated calls from the same step are idempotent: a child whose spec (or idempotency_key) matches one an earlier call of this step created is returned instead of duplicated and listed in reused_child_ids; a reused child that already finished causes no suspension, and a reused child that failed is replaced by a fresh one.",
		),
		mcp.WithInputSchema[CreateTasksAndWaitArgs](),
	)
	s.AddTool(tool, mcp.NewTypedToolHandler(func(_ context.Context, _ mcp.CallToolRequest, args CreateTasksAndWaitArgs) (*mcp.CallToolResult, error) {
		return handleCreateTasksAndWait(c, args)
	}))
}

func registerWaitForTasks(s *server.MCPServer, c *client.Client) {
	tool := mcp.NewTool(
		"wait_for_tasks",
		mcp.WithDescription(
			"Suspend the calling task's current step until each named pre-existing task reaches a terminal status. "+
				"For spawning + waiting in one atomic operation, prefer create_tasks_and_wait. Children already in completed/failed state are silently skipped. "+
				"The named tasks may live in any project.",
		),
		mcp.WithInputSchema[WaitForTasksArgs](),
	)
	s.AddTool(tool, mcp.NewTypedToolHandler(func(_ context.Context, _ mcp.CallToolRequest, args WaitForTasksArgs) (*mcp.CallToolResult, error) {
		return handleWaitForTasks(c, args)
	}))
}

func handleCreateTasksAndWait(c *client.Client, args CreateTasksAndWaitArgs) (*mcp.CallToolResult, error) {
	parentID, err := resolveParentTaskID(args.ParentTaskID)
	if err != nil {
		return resultErr("%v", err)
	}
	if len(args.Tasks) == 0 {
		return resultErr("tasks must contain at least one child spec")
	}

	reqs := make([]daemon.CreateTaskRequest, len(args.Tasks))
	var invalid []string
	for i, t := range args.Tasks {
		// Same rule as create_task: an explicit workflow is required so a
		// child never silently falls back to the project's first workflow.
		// tmux_direct children are exempt — the daemon skips the workflow
		// engine entirely for them.
		if t.Workflow == "" && strings.TrimSpace(t.WorkflowYAML) == "" && !t.TmuxDirect {
			invalid = append(invalid, fmt.Sprintf("child %d: workflow or workflow_yaml is required — call list_workflows to see available workflows (only tmux_direct children may omit both)", i+1))
		}
		projectPath := t.ProjectPath
		if projectPath != "" {
			abs, perr := resolveProjectPath(projectPath)
			if perr != nil {
				invalid = append(invalid, fmt.Sprintf("child %d: %v", i+1, perr))
				continue
			}
			projectPath = abs
		}
		reqs[i] = daemon.CreateTaskRequest{
			Title:           t.Title,
			Slug:            t.Slug,
			Input:           t.Input,
			Workflow:        t.Workflow,
			WorkflowYAML:    t.WorkflowYAML,
			Priority:        t.Priority,
			BranchName:      t.BranchName,
			TargetBranch:    t.TargetBranch,
			MergeIntoParent: t.MergeIntoParent,
			CheckoutBranch:  t.CheckoutBranch,
			ProjectPath:     projectPath,
			Worktree:        t.Worktree,
			Workdir:         t.Workdir,
			TmuxDirect:      t.TmuxDirect,
			Images:          t.Images,
			BlockedBy:       t.BlockedBy,
			Track:           t.Track,
			IdempotencyKey:  t.IdempotencyKey,
		}
	}

	if len(invalid) > 0 {
		return resultErr("%s", strings.Join(invalid, "\n"))
	}

	resp, err := c.CreateTasksAndWait(parentID, reqs)
	if err != nil {
		return resultErr("create_tasks_and_wait failed: %v", err)
	}

	children := resp.Children
	ids := make([]int64, len(children))
	for i, c := range children {
		ids[i] = c.ID
	}
	msg := fmt.Sprintf(
		"Spawned %d child task(s) %v. Parent task #%d will suspend at the current step until all children reach terminal status, then re-run this step with {{children.<id>.context}}, {{children.<id>.status}}, {{children.<id>.title}}, and {{children.summary}} populated. "+
			"Each entry in children carries project_name/project_path so you can confirm where each child landed.",
		len(children), ids, parentID,
	)
	if len(resp.Reused) > 0 {
		msg += fmt.Sprintf(" Reused %v from an earlier call of this step instead of creating duplicates; already-finished reused children cause no suspension.", resp.Reused)
		if allFinished(children) {
			msg = fmt.Sprintf("Parent task #%d: every child %v was created by an earlier call of this step and has already finished — no suspension recorded.", parentID, ids)
		}
	}
	if len(resp.Warnings) > 0 {
		msg += " See warnings for workflow diagnostics and children that need a person to act before the parent can resume."
	}
	return jsonResult(CreateTasksAndWaitResult{
		ParentTaskID:   parentID,
		ChildIDs:       ids,
		Children:       children,
		ReusedChildIDs: resp.Reused,
		Warnings:       resp.Warnings,
		Message:        msg,
	})
}

func allFinished(children []daemon.TaskInfo) bool {
	for _, c := range children {
		if !task.Status(c.Status).IsTerminal() {
			return false
		}
	}
	return true
}

func handleWaitForTasks(c *client.Client, args WaitForTasksArgs) (*mcp.CallToolResult, error) {
	parentID, err := resolveParentTaskID(args.ParentTaskID)
	if err != nil {
		return resultErr("%v", err)
	}
	if len(args.ChildTaskIDs) == 0 {
		return resultErr("child_task_ids must contain at least one ID")
	}
	children, err := c.WaitForTasks(parentID, args.ChildTaskIDs)
	if err != nil {
		return resultErr("wait_for_tasks failed: %v", err)
	}
	ids := make([]int64, len(children))
	for i, c := range children {
		ids[i] = c.ID
	}
	msg := fmt.Sprintf("Parent task #%d will suspend on %d child task(s): %v.", parentID, len(children), ids)
	if len(children) == 0 {
		msg = fmt.Sprintf("Parent task #%d: every supplied child was already terminal — no suspension recorded.", parentID)
	}
	return jsonResult(WaitForTasksResult{
		ParentTaskID: parentID,
		ChildIDs:     ids,
		Children:     children,
		Message:      msg,
	})
}
