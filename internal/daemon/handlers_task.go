package daemon

import (
	"context"
	"errors"
	"fmt"
	"log"
	"net"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/runner"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

const (
	// titleGenerationTimeout is the maximum time allowed for AI-based task title generation.
	titleGenerationTimeout = 30 * time.Second
)

// noiseFiles are files that don't count as meaningful changes when checking
// whether a task produced real output (e.g. when fast-tracking to completed).
// Only sakusen-written artifacts belong here: sakusen never writes files an
// agent might also legitimately edit (continue-path context flows as the
// session's initial prompt, not as a CLAUDE.md dropped into the worktree), so
// anything else — including a CLAUDE.md edit — is real work and must not be
// fast-tracked away.
var noiseFiles = []string{runner.OutputLogFileName}

// tmuxFirstTitle returns a placeholder title for a tmux-first workflow task that
// was created without an input. Falls back to a generic label if the
// workflow is unnamed.
func tmuxFirstTitle(wf *config.WorkflowConfig) string {
	if wf != nil && wf.Name != "" {
		return "tmux: " + wf.Name
	}
	return "tmux session"
}

func (s *Server) handleListTasks(conn net.Conn, req ListTasksRequest) {
	var tasks []*task.Task
	var err error

	if req.ProjectID > 0 {
		tasks, err = s.database.GetTasksByProject(req.ProjectID)
	} else if req.ProjectName != "" {
		tasks, err = s.database.GetTasksByProjectName(req.ProjectName)
	} else {
		tasks, err = s.database.GetAllTasks()
	}
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get tasks: %v", err))
		return
	}

	infos := make([]TaskInfo, len(tasks))
	for i, t := range tasks {
		infos[i] = s.taskToInfo(t)
	}

	_ = s.sendMessage(conn, MsgTaskList, TaskListResponse{Tasks: infos})
}

func (s *Server) handleGetTask(conn net.Conn, req GetTaskRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	info := s.taskToInfo(t)
	if err := s.fillFanoutInfo(&info, t); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get fanout info: %v", err))
		return
	}
	_ = s.sendMessage(conn, MsgGetTask, GetTaskResponse{Task: info})
}

// fillFanoutInfo adds t's published items, fanout children and fanout parent
// to info.
func (s *Server) fillFanoutInfo(info *TaskInfo, t *task.Task) error {
	published, err := s.database.GetAllPublishedItems(t.ID)
	if err != nil {
		return err
	}
	if len(published) > 0 {
		info.PublishedItems = make(map[string][]PublishedItemInfo, len(published))
	}
	for step, items := range published {
		out := make([]PublishedItemInfo, 0, len(items))
		for _, it := range items {
			out = append(out, PublishedItemInfo{Slug: it.Slug, Title: it.Title, Input: it.Input, Needs: it.Needs})
		}
		info.PublishedItems[step] = out
	}

	children, err := s.database.GetAllFanoutChildren(t.ID)
	if err != nil {
		return err
	}
	for _, c := range children {
		info.FanoutChildren = append(info.FanoutChildren, FanoutChildInfo{
			Step:     c.FanoutStep,
			Slug:     c.FanoutItem,
			TaskID:   c.ID,
			Status:   string(c.Status),
			Attempts: c.FanoutAttempts,
		})
	}

	if t.FanoutParentID != nil {
		info.FanoutParent = &FanoutParentInfo{TaskID: *t.FanoutParentID, Step: t.FanoutStep, Item: t.FanoutItem}
	}
	return nil
}

func (s *Server) handleCreateTask(conn net.Conn, req CreateTaskRequest) {
	t, _, warnings, err := s.createTaskWithWarnings(req)
	if err != nil {
		s.sendError(conn, err.Error())
		return
	}

	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(t)})
	_ = s.sendMessage(conn, MsgCreateTask, CreateTaskResponse{Task: s.taskToInfo(t), Warnings: warnings})

	s.kickOffPostCreate(t, req)
}

// createTaskFromRequest validates and persists a CreateTaskRequest, returning
// the created task plus the resolved title (used by callers that need it for
// the async post-create hook). User-facing errors are returned plainly so the
// caller can propagate them on whatever transport it owns.
//
// Shared by handleCreateTask and handleCreateTasksAndWait so the bundled
// spawn-and-suspend path uses exactly the same validation, dependency
// auto-collection, and project-defaults persistence as the single-create path.
func (s *Server) createTaskFromRequest(req CreateTaskRequest) (*task.Task, string, error) {
	t, title, _, err := s.createTaskWithWarnings(req)
	return t, title, err
}

// createPlan is a validated CreateTaskRequest, resolved to what persisting the
// task needs.
type createPlan struct {
	proj           *db.Project
	title          string
	input          string
	slug           string
	workflowName   string
	branchName     string
	checkoutBranch string
	targetBranch   string
	priority       task.Priority
	worktree       bool
	workdir        string
	tr             *task.Track
	autoBlockedBy  []int64
	warnings       []config.Diagnostic
	dynamic        bool
}

// planCreateTask runs every check of a task create without writing a task.
func (s *Server) planCreateTask(req CreateTaskRequest) (*createPlan, error) {
	input := strings.TrimSpace(req.Input)

	dynamic := strings.TrimSpace(req.WorkflowYAML) != ""
	if dynamic && req.Workflow != "" {
		return nil, fmt.Errorf("workflow and workflow_yaml are mutually exclusive")
	}
	if dynamic && req.TmuxDirect {
		return nil, fmt.Errorf("workflow_yaml and tmux_direct are mutually exclusive")
	}

	// Normalize the explicit-none track sentinel ("none" = explicitly
	// trackless) so it works uniformly from every surface — most importantly
	// create_tasks_and_wait children opting out of parent-track inheritance.
	if strings.EqualFold(strings.TrimSpace(req.Track), "none") {
		req.Track = ""
	}

	projectPath := req.ProjectPath
	if projectPath == "" {
		return nil, fmt.Errorf("project_path is required")
	}

	proj, err := s.database.GetOrCreateProject(projectPath)
	if err != nil {
		return nil, fmt.Errorf("failed to resolve project: %v", err)
	}

	// Resolve workflow against the project config so we can decide whether
	// empty inputs are permitted (tmux-first workflows allow them).
	projCfg := s.cfg
	pc, pcErr := s.getProjectContext(proj.ID)
	if pcErr == nil {
		projCfg = pc.cfg
	} else if dynamic {
		return nil, fmt.Errorf("cannot validate workflow_yaml: %v", pcErr)
	}

	// Resolve the track (slug or numeric ID; project shadows global). An
	// unknown track fails the create — silently dropping a requested track
	// association would be worse than erroring.
	var tr *task.Track
	if req.Track != "" {
		tr, err = s.resolveTrackRef(&proj.ID, req.Track)
		if err != nil {
			return nil, err
		}
	}

	// Workflow precedence: explicit request > track's workflow field >
	// project default. Every named source is validated up front with the
	// strict lookup — GetWorkflow silently falls back to the built-in
	// single-step default, so a name that doesn't resolve would create a task
	// whose stored workflow drives a pipeline nobody asked for. An empty name
	// is the project default and needs no check.
	workflowName := req.Workflow
	if workflowName == "" && tr != nil && tr.Workflow != "" && !dynamic {
		workflowName = tr.Workflow
		if config.IsDynamicWorkflowName(workflowName) || projCfg.GetTaskWorkflow(workflowName) == nil {
			return nil, fmt.Errorf("track %q references unknown workflow %q", tr.Slug, workflowName)
		}
	} else if workflowName != "" && (config.IsDynamicWorkflowName(workflowName) || projCfg.GetTaskWorkflow(workflowName) == nil) {
		return nil, fmt.Errorf("unknown workflow %q for project %s (check the `workflows:` list in .sakusen.yml)", workflowName, proj.Path)
	}

	var wf *config.WorkflowConfig
	var tmuxFirst bool
	var warnings []config.Diagnostic
	if dynamic {
		// Against baseCfg so a fan-out cannot name another task's dynamic:<id>.
		res := parseDynamic(pc.baseCfg, proj.Path, []byte(req.WorkflowYAML))
		if len(res.Errors) > 0 {
			return nil, &dynamicWorkflowError{errs: res.Errors}
		}
		wf = res.Workflow
		warnings = res.Diagnostics
		tmuxFirst = withAgents(pc.baseCfg, res.ComposedAgents).FirstStepIsTmux(wf)
	} else {
		wf = projCfg.GetWorkflow(workflowName)
		tmuxFirst = projCfg.FirstStepIsTmux(wf)
	}

	// Apply workflow-level pins as fallbacks below explicit request values.
	// Precedence: explicit request value > workflow config pin > project default.
	if input == "" && wf != nil {
		input = strings.TrimSpace(wf.Input)
	}

	// Branch/checkout pins form a mutually-exclusive pair (branch-mode choice).
	// Apply them only when the request specified neither, so an explicit
	// --branch/--checkout fully overrides the workflow's branch-mode pin.
	branchName := req.BranchName
	checkoutBranch := req.CheckoutBranch
	if branchName == "" && checkoutBranch == "" && wf != nil {
		branchName = wf.Branch
		checkoutBranch = wf.Checkout
	}

	targetBranch := req.TargetBranch
	if targetBranch == "" && wf != nil {
		targetBranch = wf.Target
	}

	// Routine fires are exempt from the empty-input rule: a routine whose
	// effective input is empty either never references {{task.input}}, or it
	// requires the caller to pass one (enforced in fireRoutine).
	if input == "" && checkoutBranch == "" && !tmuxFirst && req.PeriodicID == nil {
		return nil, fmt.Errorf("input cannot be empty")
	}

	// Validate any {{tasks.<id>.<field>}} references and collect auto-blockers.
	// selfID is 0 — the task row doesn't exist yet, so no self-references are
	// possible (any future cycle would have to be in req.BlockedBy explicitly).
	autoBlockedBy, refErr := s.validateTaskRefs(input, proj.ID, 0, "input")
	if refErr != nil {
		return nil, refErr
	}

	// Explicit blocked_by edges get the same failed-blocker guard. Validated
	// before the row is inserted so a rejected request leaves nothing behind.
	if err := s.validateBlockedBy(req.BlockedBy); err != nil {
		return nil, err
	}

	// Caller-supplied title wins. Otherwise: branch-derived for checkout-only,
	// workflow-derived for tmux-first with no input, else sanitized input.
	var title string
	switch {
	case strings.TrimSpace(req.Title) != "":
		title = strings.TrimSpace(req.Title)
	case input == "" && checkoutBranch != "":
		title = "⎇ " + checkoutBranch
	case input == "" && tmuxFirst:
		title = tmuxFirstTitle(wf)
	default:
		title = task.SanitizeTitle(input)
	}

	// Provisional slug: an explicit one is honoured verbatim (normalized),
	// otherwise refineTaskTitle replaces this title-derived value.
	slug := task.Slugify(title)
	if explicit := task.Slugify(req.Slug); explicit != "" {
		slug = explicit
	}

	priority := task.PriorityMedium
	if req.Priority != "" && task.IsValidPriority(req.Priority) {
		priority = task.Priority(req.Priority)
	} else if proj.DefaultPriority != "" {
		priority = proj.DefaultPriority
	}

	if checkoutBranch != "" && branchName != "" {
		return nil, fmt.Errorf("cannot specify both --checkout and --branch")
	}

	// Worktree precedence: explicit request > workflow pin > project default.
	worktree := proj.DefaultWorktree
	if wf != nil && wf.Worktree != nil {
		worktree = *wf.Worktree
	}
	if req.Worktree != nil {
		worktree = *req.Worktree
	}

	if worktree && checkoutBranch == "" {
		if err := checkBranchNotTarget(projCfg, branchName, slug, task.Slugify(req.Slug) != "", targetBranch); err != nil {
			return nil, err
		}
	}

	// Workdir precedence: explicit request > workflow pin > checkout root.
	// Never persisted as a project default.
	workdir := ""
	if wf != nil {
		workdir = config.CleanWorkdir(wf.Workdir)
	}
	if reqWorkdir := strings.TrimSpace(req.Workdir); reqWorkdir != "" {
		if err := config.ValidateWorkdir(reqWorkdir); err != nil {
			return nil, err
		}
		workdir = config.CleanWorkdir(reqWorkdir)
	}

	return &createPlan{
		proj: proj, title: title, input: input, slug: slug, workflowName: workflowName,
		branchName: branchName, checkoutBranch: checkoutBranch, targetBranch: targetBranch,
		priority: priority, worktree: worktree, workdir: workdir, tr: tr,
		autoBlockedBy: autoBlockedBy, warnings: warnings, dynamic: dynamic,
	}, nil
}

// createTaskWithWarnings is createTaskFromRequest that also returns the
// warnings on a dynamic workflow.
func (s *Server) createTaskWithWarnings(req CreateTaskRequest) (*task.Task, string, []config.Diagnostic, error) {
	plan, err := s.planCreateTask(req)
	if err != nil {
		return nil, "", nil, err
	}
	proj, title, input, slug, workflowName := plan.proj, plan.title, plan.input, plan.slug, plan.workflowName
	branchName, checkoutBranch, targetBranch := plan.branchName, plan.checkoutBranch, plan.targetBranch
	priority, worktree, workdir, tr := plan.priority, plan.worktree, plan.workdir, plan.tr
	autoBlockedBy, warnings, dynamic := plan.autoBlockedBy, plan.warnings, plan.dynamic

	// Persist form preferences for this project, only when the caller opts in
	// (the TUI new-task form). Only explicit request values may overwrite the
	// saved defaults — pin-derived worktree values must not leak into them.
	if req.PersistDefaults {
		persistWorktree := proj.DefaultWorktree
		if req.Worktree != nil {
			persistWorktree = *req.Worktree
		}
		branchMode := 0
		if req.BranchMode != nil {
			branchMode = *req.BranchMode
		}
		if err := s.database.UpdateProjectDefaults(proj.ID, persistWorktree, branchMode, req.Workflow); err != nil {
			log.Printf("%sFailed to update project defaults for project %d: %v", s.projectLogPrefix(proj.ID), proj.ID, err)
		}
	}

	var trackID *int64
	if tr != nil {
		trackID = &tr.ID
	}
	var t *task.Task
	if dynamic {
		t, err = s.database.CreateDynamicWorkflowTask(proj.ID, title, input, slug, branchName, "", targetBranch, checkoutBranch, task.StatusInit, priority, worktree, req.Images, trackID, req.WorkflowYAML, req.FanoutOrigin, req.SpawnOrigin)
	} else if req.FanoutOrigin != nil {
		t, err = s.database.CreateFanoutChildTask(proj.ID, title, input, slug, workflowName, branchName, "", targetBranch, checkoutBranch, task.StatusInit, priority, worktree, req.Images, trackID, *req.FanoutOrigin)
	} else if req.SpawnOrigin != nil {
		t, err = s.database.CreateSpawnedChildTask(proj.ID, title, input, slug, workflowName, branchName, "", targetBranch, checkoutBranch, task.StatusInit, priority, worktree, req.Images, trackID, *req.SpawnOrigin)
	} else {
		t, err = s.database.CreateTaskWithPriority(proj.ID, title, input, slug, workflowName, branchName, "", targetBranch, checkoutBranch, task.StatusInit, priority, worktree, req.Images, trackID)
	}
	if err != nil {
		return nil, "", nil, fmt.Errorf("failed to create task: %v", err)
	}

	if workdir != "" {
		if err := s.database.SetTaskWorkdir(t.ID, workdir); err != nil {
			return nil, "", nil, fmt.Errorf("failed to set workdir: %v", err)
		}
		t.Workdir = workdir
	}

	// Link the task to the routine that fired it.
	if req.PeriodicID != nil {
		if err := s.database.SetTaskPeriodicID(t.ID, *req.PeriodicID); err != nil {
			log.Printf("%sFailed to set periodic_id for task #%d: %v", s.projectLogPrefix(proj.ID), t.ID, err)
		} else if updated, err := s.database.GetTask(t.ID); err == nil {
			t = updated
		}
	}

	if req.NotBefore != nil {
		if err := s.database.SetTaskNotBefore(t.ID, req.NotBefore); err != nil {
			log.Printf("%sFailed to set not_before for task #%d: %v", s.projectLogPrefix(proj.ID), t.ID, err)
		} else if updated, err := s.database.GetTask(t.ID); err == nil {
			t = updated
		}
	}

	// Merge auto-blockers (from {{tasks.<id>.<field>}} refs) into req.BlockedBy,
	// deduplicating so an explicit --blocked-by overlap doesn't double-insert.
	blockedBy := mergeBlockedBy(req.BlockedBy, autoBlockedBy)

	if len(blockedBy) > 0 {
		if err := s.database.SetTaskDependencies(t.ID, blockedBy); err != nil {
			log.Printf("%sFailed to set dependencies for task #%d: %v", s.projectLogPrefix(proj.ID), t.ID, err)
		} else {
			if updated, err := s.database.GetTask(t.ID); err == nil {
				t = updated
			}
		}
	}

	return t, title, warnings, nil
}

// kickOffPostCreate starts the async title/branch refinement (or tmux setup)
// that transitions a newly-created task out of StatusInit. Extracted so
// handleCreateTask and handleCreateTasksAndWait fire the same goroutine on
// every child without duplicating the branch logic.
func (s *Server) kickOffPostCreate(t *task.Task, req CreateTaskRequest) {
	title := t.Title
	// Use the persisted (resolved) input, not req.Input: a workflow may have
	// pinned the input when the request left it empty, and title refinement
	// must see the resolved value (otherwise AI title generation is wrongly
	// skipped for pinned-input tasks).
	input := strings.TrimSpace(t.Input)
	if req.TmuxDirect {
		go s.setupTmuxDirect(t.ID, t.ProjectID, title)
	} else {
		go s.refineTaskTitle(t.ID, t.ProjectID, t.BranchName, t.Worktree, t.CheckoutBranch, input, title, req.Title, req.Slug)
	}
}

func (s *Server) handleDeleteTask(conn net.Conn, req DeleteTaskRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	agentID := fmt.Sprintf("%d", t.ID)
	_ = s.manager.StopAgent(agentID)

	// A terminal dynamic task's definition goes with the row, so its cleanup
	// context has to be resolved first.
	var pc *projectContext
	if config.IsDynamicWorkflowName(t.Workflow) {
		if base, err := s.getProjectContext(t.ProjectID); err == nil {
			pc = s.contextForTask(base, t)
		}
	}

	// Delete the DB row first and respond immediately: this is the
	// authoritative state change and takes milliseconds. The heavyweight
	// resource teardown (removing a large worktree can take ~10s) runs in
	// the background — it is best-effort and only needs the task snapshot
	// already loaded above, not the row.
	if err := s.database.DeleteTask(t.ID); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to delete task: %v", err))
		return
	}

	_ = s.sendMessage(conn, MsgOK, OKResponse{Message: fmt.Sprintf("task #%d deleted", t.ID)})

	go s.cleanupDeletedTaskResources(t, pc)
}

// cleanupDeletedTaskResources tears down the runtime resources of an
// already-deleted task: tmux sessions, git worktree + branch, and the log
// directory. It runs after the task row is gone so slow filesystem work never
// delays the delete response. Every step is best-effort (logged, not
// returned); the ClearWorktreePath call inside cleanupWorktreeAndBranch is a
// harmless no-op UPDATE once the row has been removed. A nil pc is looked up.
func (s *Server) cleanupDeletedTaskResources(t *task.Task, pc *projectContext) {
	if pc == nil {
		var err error
		if pc, err = s.getProjectContext(t.ProjectID); err != nil {
			removeTaskLogDir(s.projectLogPrefix(t.ProjectID), config.GetGlobalDataDir(), t)
			return
		}
	}
	s.releaseTaskResources(pc, t)
}

// releaseTaskResources is cleanupDeletedTaskResources against an explicit
// project context, for callers whose project row may already be gone.
func (s *Server) releaseTaskResources(pc *projectContext, t *task.Task) {
	prefix := s.projectLogPrefix(t.ProjectID)
	if err := tmux.KillSessionsForTask(pc.cfg.Project.Name, fmt.Sprintf("%d", t.ID), t.Slug); err != nil {
		log.Printf("%sWarning: failed to kill tmux sessions for task #%d: %v", prefix, t.ID, err)
	}
	if t.Worktree && pc.repoRoot != "" {
		s.cleanupWorktreeAndBranch(pc, t)
	}
	removeTaskLogDir(prefix, filepath.Join(pc.repoRoot, ".sakusen"), t)
}

func removeTaskLogDir(logPrefix, dataDir string, t *task.Task) {
	if err := os.RemoveAll(workflow.ProjectLogsDir(dataDir, t.ID)); err != nil {
		log.Printf("%sWarning: failed to remove log dir for task #%d: %v", logPrefix, t.ID, err)
	}
}

// retryStopTimeout bounds the wait for a cancelled run to unwind.
const retryStopTimeout = 30 * time.Second

// stopRunForRetry stops t's run and waits for it to unwind, so nothing from
// that run can land after the caller's reset. An error means the run is still
// alive and the task must not be reset.
func (s *Server) stopRunForRetry(t *task.Task) error {
	if err := s.manager.StopAgentAndWait(fmt.Sprintf("%d", t.ID), s.retryStopWait); err != nil {
		if errors.Is(err, agent.ErrStopTimeout) {
			return fmt.Errorf("task #%d: previous run is still stopping; retry again", t.ID)
		}
		return fmt.Errorf("task #%d: failed to stop previous run: %w", t.ID, err)
	}
	// A superseded run skips the StateFailed path that normally drops this.
	_ = s.consumeEnginePaused(t.ID)
	return nil
}

// retryTaskFull kills id's tmux sessions and agent, resets it to pending at
// the first step with every step record cleared, and broadcasts the result.
func (s *Server) retryTaskFull(id int64) (*task.Task, error) {
	t, err := s.database.GetTask(id)
	if err != nil {
		return nil, fmt.Errorf("failed to get task: %w", err)
	}
	if pc, err := s.getProjectContext(t.ProjectID); err == nil {
		s.killTaskTmux(pc, t)
	}
	if err := s.stopRunForRetry(t); err != nil {
		return nil, err
	}

	if err := s.database.ResetTaskForRetry(id); err != nil {
		return nil, fmt.Errorf("failed to reset task: %w", err)
	}
	s.noteDynamicReactivated(t)
	refreshed, err := s.database.GetTask(id)
	if err != nil {
		return nil, fmt.Errorf("failed to load task after retry: %w", err)
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
	return refreshed, nil
}

func (s *Server) handleRetryTask(conn net.Conn, req RetryTaskRequest) {
	if req.Resume {
		s.handleResumeRetry(conn, req)
		return
	}
	// Full retry (legacy path) when no specific step is requested.
	if req.StepName == "" {
		refreshed, err := s.retryTaskFull(req.TaskID)
		if err != nil {
			s.sendError(conn, err.Error())
			return
		}
		_ = s.sendMessage(conn, MsgRetryTask, RetryTaskResponse{Task: s.taskToInfo(refreshed)})
		return
	}

	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	// Per-step retry: look up the workflow, find the chosen step, and reset
	// state only from that step onward. Earlier completed work is preserved.
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get project context: %v", err))
		return
	}
	pc = s.contextForTask(pc, t)
	wf := pc.cfg.GetTaskWorkflow(t.Workflow)
	if wf == nil {
		s.sendError(conn, fmt.Sprintf("workflow %q not found", t.Workflow))
		return
	}
	stepIdx := -1
	for i, st := range wf.Steps {
		if st.Name == req.StepName {
			stepIdx = i
			break
		}
	}
	if stepIdx < 0 {
		// A branch is not independently retryable: it is one arm of a group
		// that owns the join policy and the aggregate context.
		if group, _, ok := wf.BranchGroup(req.StepName); ok {
			s.sendError(conn, fmt.Sprintf("step %q is a branch of parallel group %q; retry the group", req.StepName, group.Name))
			return
		}
		s.sendError(conn, fmt.Sprintf("step %q not found in workflow %q", req.StepName, t.Workflow))
		return
	}

	s.killTaskTmux(pc, t)
	if err := s.stopRunForRetry(t); err != nil {
		s.sendError(conn, err.Error())
		return
	}

	// First step → full retry (avoids the from-step delete dance when there's
	// nothing prior to preserve).
	if stepIdx == 0 {
		if err := s.database.ResetTaskForRetry(req.TaskID); err != nil {
			s.sendError(conn, fmt.Sprintf("failed to reset task: %v", err))
			return
		}
		s.noteDynamicReactivated(t)
		refreshed, err := s.database.GetTask(req.TaskID)
		if err != nil {
			s.sendError(conn, fmt.Sprintf("failed to load task after retry: %v", err))
			return
		}
		s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
		_ = s.sendMessage(conn, MsgRetryTask, RetryTaskResponse{Task: s.taskToInfo(refreshed)})
		return
	}

	// Rows to drop: every step from stepIdx onward, plus their branch rows.
	// The ONE exception is the retried step itself when it is a group: its
	// already-completed branch rows survive. A completed branch row is never
	// re-run (see internal/workflow/parallel.go), which is precisely what makes
	// "retry the group" re-run only the branches that failed or were cut short.
	// A group LATER than stepIdx loses all of its branch rows — its branches
	// reviewed work that the retry is about to redo, so reusing them would
	// feed stale reviews into the next pass.
	stepsFromIdx := s.retryStepNames(t, wf, stepIdx)
	if err := s.database.ResetTaskForRetryAtStep(req.TaskID, stepIdx, stepsFromIdx); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to reset task: %v", err))
		return
	}
	s.noteDynamicReactivated(t)

	refreshed, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after retry: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
	_ = s.sendMessage(conn, MsgRetryTask, RetryTaskResponse{Task: s.taskToInfo(refreshed)})
}

// retryStepNames lists the rows a retry from stepIdx drops: that step and
// every later one, each followed by its branch rows. A group at stepIdx keeps
// its completed branch rows; later groups lose all of theirs.
func (s *Server) retryStepNames(t *task.Task, wf *config.WorkflowConfig, stepIdx int) []string {
	rows, err := s.database.GetTaskStepRows(t.ID)
	if err != nil {
		log.Printf("%sWarning: failed to read step rows for retry of task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
	}
	names := make([]string, 0, len(wf.Steps)-stepIdx)
	for i := stepIdx; i < len(wf.Steps); i++ {
		st := &wf.Steps[i]
		names = append(names, st.Name)
		if !st.IsParallel() {
			continue
		}
		for _, b := range st.Parallel.Branches {
			if i == stepIdx {
				if row, ok := rows[b.Name]; ok && row.Status == "completed" {
					continue
				}
			}
			names = append(names, b.Name)
		}
	}
	return names
}

// killTaskTmux kills t's tmux sessions ahead of a retry.
func (s *Server) killTaskTmux(pc *projectContext, t *task.Task) {
	if err := tmux.KillSessionsForTask(pc.cfg.Project.Name, fmt.Sprintf("%d", t.ID), t.Slug); err != nil {
		log.Printf("%sWarning: failed to kill tmux sessions for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
	}
}

// handleResumeRetry resets a task to the step it stopped at, keeping that
// step's chat row so its headless session resumes. Every check runs before
// any side effect, so a rejected request leaves the task untouched.
func (s *Server) handleResumeRetry(conn net.Conn, req RetryTaskRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get project context: %v", err))
		return
	}
	pc = s.contextForTask(pc, t)
	wf := pc.cfg.GetTaskWorkflow(t.Workflow)
	if wf == nil {
		s.sendError(conn, fmt.Sprintf("workflow %q not found", t.Workflow))
		return
	}
	stepIdx := t.StepIndex
	// A dynamic task's cursor moves past its last step when the step loop ends.
	if stepIdx == len(wf.Steps) && config.IsDynamicWorkflowName(t.Workflow) {
		stepIdx--
	}
	if stepIdx < 0 || stepIdx >= len(wf.Steps) {
		s.sendError(conn, fmt.Sprintf("task #%d is not stopped at a step of workflow %q (step_index %d); resume is not possible", t.ID, t.Workflow, stepIdx))
		return
	}
	step := &wf.Steps[stepIdx]
	if req.StepName != "" && req.StepName != step.Name {
		s.sendError(conn, fmt.Sprintf("resume retry must target the step the task stopped at (%q), got %q", step.Name, req.StepName))
		return
	}
	switch {
	case step.IsParallel():
		s.sendError(conn, fmt.Sprintf("step %q is a parallel group; resume is not supported for groups", step.Name))
		return
	case step.IsFanout():
		s.sendError(conn, fmt.Sprintf("step %q is a fanout step; resume is not supported for fanouts", step.Name))
		return
	}
	_, agentCfg, err := pc.cfg.StepAgent(wf, step)
	if err != nil {
		s.sendError(conn, err.Error())
		return
	}
	if agentCfg.IsTmux() {
		s.sendError(conn, fmt.Sprintf("step %q runs a tmux-mode agent; resume is only supported for headless steps", step.Name))
		return
	}

	s.killTaskTmux(pc, t)
	if err := s.stopRunForRetry(t); err != nil {
		s.sendError(conn, err.Error())
		return
	}

	// Not ResetTaskForRetry even at step 0: that deletes every chat row,
	// including the one being resumed.
	if err := s.database.ResetTaskForRetryAtStepResume(t.ID, stepIdx, s.retryStepNames(t, wf, stepIdx)); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to reset task: %v", err))
		return
	}
	s.noteDynamicReactivated(t)
	refreshed, err := s.database.GetTask(t.ID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after retry: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
	_ = s.sendMessage(conn, MsgRetryTask, RetryTaskResponse{Task: s.taskToInfo(refreshed)})
}

func (s *Server) handleUpdatePriority(conn net.Conn, req UpdatePriorityRequest) {
	if !task.IsValidPriority(req.Priority) {
		s.sendError(conn, fmt.Sprintf("invalid priority: %s", req.Priority))
		return
	}

	if err := s.database.UpdateTaskPriority(req.TaskID, task.Priority(req.Priority)); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update priority: %v", err))
		return
	}

	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after priority update: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(t)})
	_ = s.sendMessage(conn, MsgUpdatePriority, UpdatePriorityResponse{Task: s.taskToInfo(t)})
}

func (s *Server) handleUpdateNotBefore(conn net.Conn, req UpdateNotBeforeRequest) {
	ok, err := s.database.SetPendingTaskNotBefore(req.TaskID, req.NotBefore)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update not_before: %v", err))
		return
	}
	if !ok {
		status := "not found"
		if t, err := s.database.GetTask(req.TaskID); err == nil {
			status = string(t.Status)
		}
		s.sendError(conn, fmt.Sprintf("not_before can only be changed on a pending task (task #%d is %s)", req.TaskID, status))
		return
	}

	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after not_before update: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(t)})
	_ = s.sendMessage(conn, MsgUpdateNotBefore, UpdateNotBeforeResponse{Task: s.taskToInfo(t)})
}

func (s *Server) handleUpdateField(conn net.Conn, req UpdateFieldRequest) {
	// For input/context edits, validate any {{tasks.<id>.<field>}} refs
	// against the new value and collect newly active references as auto-blockers.
	// Validation runs before the mutation so a bad ref leaves the field untouched.
	var autoBlockedBy []int64
	if req.Field == "input" || req.Field == "context" {
		t, err := s.database.GetTask(req.TaskID)
		if err != nil {
			s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
			return
		}
		auto, refErr := s.validateTaskRefs(req.Value, t.ProjectID, req.TaskID, req.Field)
		if refErr != nil {
			s.sendError(conn, refErr.Error())
			return
		}
		autoBlockedBy = auto
	}

	var err error
	switch req.Field {
	case "title":
		err = s.database.UpdateTaskTitle(req.TaskID, req.Value)
	case "input":
		err = s.database.UpdateTaskInput(req.TaskID, req.Value)
	case "context":
		err = s.database.UpdateTaskContext(req.TaskID, req.Value)
	case "track":
		err = s.updateTaskTrack(req.TaskID, req.Value)
	default:
		s.sendError(conn, fmt.Sprintf("unknown field: %s", req.Field))
		return
	}
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update %s: %v", req.Field, err))
		return
	}

	// Additive only — never remove existing edges (user may have added some
	// manually). AddTaskDependency is an INSERT OR IGNORE so duplicates are
	// harmless.
	for _, dep := range autoBlockedBy {
		if err := s.database.AddTaskDependency(req.TaskID, dep); err != nil {
			log.Printf("Warning: failed to auto-add dependency %d -> %d: %v", req.TaskID, dep, err)
		}
	}

	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after field update: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(t)})
	_ = s.sendMessage(conn, MsgUpdateField, UpdateFieldResponse{Task: s.taskToInfo(t)})
}

// updateTaskTrack attaches an existing task to a track, or detaches it when
// the value is the explicit-none sentinel the create tools already document.
// The reference is resolved exactly as task creation resolves its track
// argument — slug or numeric ID, visible from the task's own project (project
// tracks shadow global, a track owned by another project is rejected).
func (s *Server) updateTaskTrack(taskID int64, value string) error {
	t, err := s.database.GetTask(taskID)
	if err != nil {
		return fmt.Errorf("failed to get task: %v", err)
	}
	if strings.EqualFold(strings.TrimSpace(value), "none") {
		return s.database.UpdateTaskTrack(taskID, nil)
	}
	tr, err := s.resolveTrackRef(&t.ProjectID, value)
	if err != nil {
		return err
	}
	return s.database.UpdateTaskTrack(taskID, &tr.ID)
}

func (s *Server) handleRevertTask(conn net.Conn, req RevertTaskRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	if !t.Status.IsTerminal() {
		s.sendError(conn, fmt.Sprintf("task must be completed or failed to revert (status: %s)", t.Status))
		return
	}

	commits, err := s.database.GetTaskCommits(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task commits: %v", err))
		return
	}

	if len(commits) == 0 {
		s.sendError(conn, "no commits found for this task")
		return
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get project context: %v", err))
		return
	}

	// Serialize against in-progress merges via the per-repo merge coordinator —
	// revert mutates the base repo so it must not race with MergeBranch.
	var revertErr error
	pc.engine.Coord().Lock().WithLock(func() {
		revertErr = pc.repo.RevertCommits(commits)
	})
	if revertErr != nil {
		s.sendError(conn, fmt.Sprintf("failed to revert commits: %v", revertErr))
		return
	}

	log.Printf("%sTask #%d reverted (%d commits)", s.projectLogPrefix(t.ProjectID), t.ID, len(commits))

	refreshed, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after revert: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
	_ = s.sendMessage(conn, MsgRevertTask, RevertTaskResponse{Task: s.taskToInfo(refreshed)})
}

func (s *Server) handleUpdateDependency(conn net.Conn, req UpdateDependencyRequest) {
	// Validate both tasks exist
	if _, err := s.database.GetTask(req.TaskID); err != nil {
		s.sendError(conn, fmt.Sprintf("task #%d not found: %v", req.TaskID, err))
		return
	}
	if _, err := s.database.GetTask(req.BlockedBy); err != nil {
		s.sendError(conn, fmt.Sprintf("task #%d not found: %v", req.BlockedBy, err))
		return
	}

	switch req.Action {
	case "add":
		// Check for circular dependency
		circular, err := s.database.HasCircularDependency(req.TaskID, req.BlockedBy)
		if err != nil {
			s.sendError(conn, fmt.Sprintf("failed to check circular dependency: %v", err))
			return
		}
		if circular {
			s.sendError(conn, "adding this dependency would create a cycle")
			return
		}
		if err := s.database.AddTaskDependency(req.TaskID, req.BlockedBy); err != nil {
			s.sendError(conn, fmt.Sprintf("failed to add dependency: %v", err))
			return
		}
	case "remove":
		if err := s.database.RemoveTaskDependency(req.TaskID, req.BlockedBy); err != nil {
			s.sendError(conn, fmt.Sprintf("failed to remove dependency: %v", err))
			return
		}
	default:
		s.sendError(conn, fmt.Sprintf("invalid action: %s (must be 'add' or 'remove')", req.Action))
		return
	}

	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after dependency update: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(t)})
	_ = s.sendMessage(conn, MsgUpdateDependency, UpdateDependencyResponse{Task: s.taskToInfo(t)})
}

func (s *Server) handleGetStepContexts(conn net.Conn, req GetStepContextsRequest) {
	steps, err := s.database.GetAllTaskStepContexts(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get step contexts: %v", err))
		return
	}
	_ = s.sendMessage(conn, MsgGetStepContexts, GetStepContextsResponse{Steps: steps})
}

func (s *Server) handleGetTaskSteps(conn net.Conn, req GetTaskStepsRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	projCfg := s.cfg
	if pc, err := s.getProjectContext(t.ProjectID); err == nil {
		projCfg = s.contextForTask(pc, t).cfg
	}

	wf := projCfg.GetTaskWorkflow(t.Workflow)
	if wf == nil {
		_ = s.sendMessage(conn, MsgGetTaskSteps, GetTaskStepsResponse{Steps: nil})
		return
	}

	rows, err := s.database.GetTaskStepRows(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get step rows: %v", err))
		return
	}

	// Workflow order, with each parallel group immediately followed by its
	// branch rows (Parent = group name) so clients get the nesting explicitly.
	detail := func(name, parent, agent string) TaskStepDetail {
		d := TaskStepDetail{Name: name, Status: "pending", Parent: parent, Agent: agent}
		if row, ok := rows[name]; ok {
			d.Status = row.Status
			d.Context = row.Context
			if row.CompletedAt.Valid {
				ts := row.CompletedAt.Time
				d.CompletedAt = &ts
			}
		}
		return d
	}

	details := make([]TaskStepDetail, 0, len(wf.Steps))
	for i := range wf.Steps {
		step := &wf.Steps[i]
		if step.IsParallel() {
			// A group runs no agent of its own, so it reports none.
			details = append(details, detail(step.Name, "", ""))
			for j := range step.Parallel.Branches {
				b := step.Parallel.EffectiveBranch(j, step)
				details = append(details, detail(b.Name, step.Name, projCfg.StepAgentSlug(wf, &b)))
			}
			continue
		}
		details = append(details, detail(step.Name, "", projCfg.StepAgentSlug(wf, step)))
	}

	_ = s.sendMessage(conn, MsgGetTaskSteps, GetTaskStepsResponse{Steps: details})
}

func (s *Server) handleUpdateStepContext(conn net.Conn, req UpdateStepContextRequest) {
	if strings.TrimSpace(req.StepName) == "" {
		s.sendError(conn, "step_name is required")
		return
	}
	if err := s.database.UpdateTaskStepContext(req.TaskID, req.StepName, req.Context); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update step context: %v", err))
		return
	}
	s.broadcastTaskUpdate(req.TaskID)
	_ = s.sendMessage(conn, MsgOK, OKResponse{Message: fmt.Sprintf("step %q context updated", req.StepName)})
}

// handleUpdateActiveStepContext writes context for the task's currently-active
// (running) step. Used by the MCP update_step_context tool so an agent can
// publish a canonical artifact mid-session instead of waiting for the post-
// session summarizer. The handler enforces the safety invariant that the step
// must be the task's current step; which task_steps row that write actually
// targets (running vs. paused-tmux) is decided entirely inside the Engine —
// see workflow.Engine.ResolveActiveStep / PublishManualStepContext in
// internal/workflow/stepcontext.go. The daemon carries the resulting
// pausedTmux flag through unchanged; it never branches on row status itself.
func (s *Server) handleUpdateActiveStepContext(conn net.Conn, req UpdateActiveStepContextRequest) {
	if strings.TrimSpace(req.StepName) == "" {
		s.sendError(conn, "step_name is required")
		return
	}
	if req.TaskID <= 0 {
		s.sendError(conn, "task_id is required")
		return
	}

	mode := strings.ToLower(strings.TrimSpace(req.Mode))
	if mode == "" {
		mode = "replace"
	}
	if mode != "replace" && mode != "append" {
		s.sendError(conn, fmt.Sprintf("invalid mode %q: must be \"replace\" or \"append\"", req.Mode))
		return
	}

	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task #%d: %v", req.TaskID, err))
		return
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get project context for task #%d: %v", req.TaskID, err))
		return
	}

	activeStep, pausedTmux := pc.engine.ResolveActiveStep(t)
	if activeStep == "" {
		s.sendError(conn, fmt.Sprintf("task #%d has no active step", req.TaskID))
		return
	}
	if activeStep != req.StepName {
		// A branch of the currently-running parallel group writes to its OWN
		// row: the group is the cursor slot, but each branch is a real step
		// with a running row and its own {{steps.<branch>.context}}.
		if !s.branchOfActiveGroup(t, pc, activeStep, req.StepName) {
			s.sendError(conn, fmt.Sprintf("step %q is not the active step (current: %q)", req.StepName, activeStep))
			return
		}
		// A branch is always mid-run when it writes: branches are headless and
		// a group never pauses, so the target is its RUNNING row.
		pausedTmux = false
	} else if wf := pc.cfg.GetWorkflow(t.Workflow); wf != nil {
		// The group row holds the engine-assembled aggregate; a manual write
		// there would be silently overwritten at the join.
		for i := range wf.Steps {
			if wf.Steps[i].Name == req.StepName && wf.Steps[i].IsParallel() {
				s.sendError(conn, fmt.Sprintf("%q is a parallel group; branches publish their own context", req.StepName))
				return
			}
		}
	}

	rows, err := pc.engine.PublishManualStepContext(req.TaskID, req.StepName, req.Context, mode == "append", pausedTmux)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update step context: %v", err))
		return
	}
	if rows == 0 {
		// The step matched but no task_steps row was updated — it either hasn't
		// started yet or its status no longer matches what we resolved.
		s.sendError(conn, fmt.Sprintf("step %q has no writable row for task #%d", req.StepName, req.TaskID))
		return
	}

	s.broadcastTaskUpdate(req.TaskID)
	_ = s.sendMessage(conn, MsgOK, OKResponse{Message: fmt.Sprintf("step %q context updated (%s)", req.StepName, mode)})
}

// branchOfActiveGroup reports whether stepName is a branch of the parallel
// group the task is currently sitting on (activeStep). Branches of a group
// that is not the active step are rejected like any other non-active step.
func (s *Server) branchOfActiveGroup(t *task.Task, pc *projectContext, activeStep, stepName string) bool {
	if t.Workflow == "" {
		return false
	}
	wf := pc.cfg.GetWorkflow(t.Workflow)
	if wf == nil {
		return false
	}
	group, _, ok := wf.BranchGroup(stepName)
	return ok && group.Name == activeStep
}

// refineTaskTitle resolves a freshly-created task's final title, slug, and
// branch, then transitions it out of StatusInit. explicitSlug is the
// caller-supplied slug ("" = generate one).
func (s *Server) refineTaskTitle(taskID, projectID int64, branchName string, worktree bool, checkoutBranch string, input string, initialTitle string, manualTitle string, explicitSlug string) {
	projCfg := s.cfg
	var projectDir string
	if pc, err := s.getProjectContext(projectID); err == nil {
		projCfg = pc.cfg
		projectDir = pc.repoRoot
	}

	var title string

	// AI runs only with an input to describe and a summarizer to describe it
	// with; each of title/slug additionally yields to a caller-supplied value.
	// Slugs have their own runner override, so they can be enabled
	// independently.
	wantAITitle := input != "" && projCfg.Summarizer.Configured() && manualTitle == ""
	wantAISlug := input != "" && projCfg.Summarizer.SlugConfigured() && strings.TrimSpace(explicitSlug) == ""

	// Use manual title if provided, skipping AI generation
	if manualTitle != "" {
		title = manualTitle
	} else if input == "" {
		// Skip AI title generation when input is empty (existing branch with no prompt)
		title = initialTitle
	} else if !projCfg.Summarizer.Configured() {
		// No summarizer → no AI titles. Degrade to a sanitized,
		// truncated slice of the input instead of blocking task creation.
		title = task.SanitizeTitle(truncateTitleInput(input))
		if title == "" {
			title = initialTitle
		}
	}

	var aiSlug string
	if wantAITitle || wantAISlug {
		ctx, cancel := context.WithTimeout(s.ctx, titleGenerationTimeout)
		defer cancel()

		// Title and slug are separate single-purpose calls; run them
		// concurrently so a task never pays for both sequentially.
		var wg sync.WaitGroup
		var titleErr error
		if wantAITitle {
			wg.Add(1)
			go func() {
				defer wg.Done()
				title, titleErr = s.generateTitle(ctx, input, projCfg, projectDir)
			}()
		}
		if wantAISlug {
			wg.Add(1)
			go func() {
				defer wg.Done()
				generated, err := s.generateSlug(ctx, input, projCfg, projectDir)
				if err != nil {
					// A missing slug is recoverable (Slugify(title) below), so
					// the task proceeds rather than stalling in init.
					log.Printf("%sFailed to generate AI slug for task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
					return
				}
				aiSlug = generated
			}()
		}
		wg.Wait()

		if titleErr != nil {
			log.Printf("%sFailed to generate AI title for task #%d: %v", s.projectLogPrefix(projectID), taskID, titleErr)
			// Keep the title the task was created with and carry on, so a failed
			// title call doesn't also throw away a slug the summarizer did return.
			title = initialTitle
		}
	}

	slug := task.Slugify(explicitSlug)
	if slug == "" {
		slug = aiSlug
	}
	if slug == "" {
		slug = task.Slugify(title)
	}

	branchFor := func(candidate string) string {
		switch {
		case !worktree:
			return ""
		case checkoutBranch != "":
			return checkoutBranch
		default:
			return projCfg.ResolveBranchForTask(taskID, title, candidate, branchName)
		}
	}

	slug, branch, err := s.database.ClaimTaskIdentity(taskID, title, slug, branchFor)
	if err != nil {
		log.Printf("%sFailed to update title for task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
		s.promoteInitTaskToPending(taskID, projectID)
		s.broadcastTaskUpdate(taskID)
		return
	}

	s.promoteInitTaskToPending(taskID, projectID)
	s.broadcastTaskUpdate(taskID)
	log.Printf("%sAI title for task #%d: %s (slug: %s, branch: %s)", s.projectLogPrefix(projectID), taskID, title, slug, branch)
}

// promoteInitTaskToPending flips a freshly-refined task out of StatusInit.
//
// The write is conditional on the task still being in init because a task can
// leave init while its title is still being generated — most importantly via
// cascadeFailDependents, which fails tasks whose blocker failed and does not
// spare ones still in init. Writing `pending` over that would put the task
// straight back into the unclaimable-forever state the cascade exists to end.
func (s *Server) promoteInitTaskToPending(taskID, projectID int64) {
	err := s.database.TransitionTaskStatus(taskID, task.StatusInit, task.StatusPending)
	var terr *task.TransitionError
	switch {
	case errors.As(err, &terr):
		log.Printf("%sTask #%d left init as %s during title refinement; leaving its status alone", s.projectLogPrefix(projectID), taskID, terr.From)
	case err != nil:
		log.Printf("%sFailed to transition task #%d to pending: %v", s.projectLogPrefix(projectID), taskID, err)
	}
}

const (
	defaultTitlePrompt = "Generate a concise task title (one short sentence, max 80 characters, no quotes, no prefix like 'Title:') for the task in <task-input>. Base the title solely on that text — ignore any project instructions or codebase context you may have been given.\n\n<task-input>\n{{input}}\n</task-input>"
	// The format is described without naming a format the model could mistake
	// for subject matter: an answer echoing "kebab" or "slug" back as a word
	// ends up in the branch name. The input sits in explicit <task-input>
	// delimiters with an instruction to ignore ambient context: commands like
	// `claude -p` inject the cwd's CLAUDE.md, and without the guard its
	// wording bleeds into the answer (a task once got slugged after the
	// daemon's own project description instead of the task text).
	defaultSlugPrompt = "Name the task in <task-input> in 2-4 lowercase words joined by dashes (letters and digits only). Base the name solely on the text inside <task-input> — ignore any project instructions or codebase context you may have been given. The name must describe what the task is about, and must never contain format or meta words such as \"kebab\", \"slug\", \"case\", \"task\" or \"name\". Answer with the name alone: no quotes, no prose, no prefix like 'Slug:'.\n\n<task-input>\n{{input}}\n</task-input>"
)

// summarizerPrompt renders a summarizer prompt from the configured override
// (falling back to the built-in default), substituting the task input for
// {{input}}. An override that omits the placeholder gets the input appended,
// so a prompt written as a bare instruction still sees the task.
func summarizerPrompt(override, fallback, input string) string {
	tmpl := strings.TrimSpace(override)
	if tmpl == "" {
		tmpl = fallback
	}
	if strings.Contains(tmpl, "{{input}}") {
		return strings.ReplaceAll(tmpl, "{{input}}", input)
	}
	return tmpl + "\n\n" + input
}

// generateTitle asks the summarizer for a task title. cfg supplies both the
// summarizer block and the agent registry its `agent:` slug resolves against.
// workDir anchors the call in the task's project so context-loading tools
// (e.g. `claude -p` reading the cwd's CLAUDE.md) see that project rather than
// wherever the daemon happens to run.
func (s *Server) generateTitle(ctx context.Context, input string, cfg *config.Config, workDir string) (string, error) {
	prompt := summarizerPrompt(cfg.Summarizer.TitlePrompt, defaultTitlePrompt, input)

	inv, ok := cfg.SummarizerInvocation()
	if !ok {
		return "", workflow.ErrNoSummarizer
	}
	out, err := workflow.RunSummarizer(ctx, inv, prompt, workDir, workDir, "title")
	if err != nil {
		return "", fmt.Errorf("title generation failed: %w", err)
	}

	title := task.SanitizeTitle(out)
	if title == "" {
		return "", fmt.Errorf("summarizer returned empty title")
	}

	return title, nil
}

// generateSlug asks the summarizer for a task slug and uses the answer as-is.
// Nothing here truncates, shortens or re-shapes it — task.MaxSlugLength does
// not apply to generated slugs — so the wording the model chose is the wording
// that reaches the branch name. Only surrounding whitespace is stripped; an
// answer that isn't a single path-safe token is rejected, leaving the caller's
// title-derived fallback in place. workDir anchors the call in the task's
// project (see generateTitle).
func (s *Server) generateSlug(ctx context.Context, input string, cfg *config.Config, workDir string) (string, error) {
	prompt := summarizerPrompt(cfg.Summarizer.SlugPrompt, defaultSlugPrompt, input)

	inv, ok := cfg.SummarizerSlugInvocation()
	if !ok {
		return "", workflow.ErrNoSummarizer
	}
	out, err := workflow.RunSummarizer(ctx, inv, prompt, workDir, workDir, "slug")
	if err != nil {
		return "", fmt.Errorf("slug generation failed: %w", err)
	}

	slug := strings.TrimSpace(out)
	if slug == "" {
		return "", fmt.Errorf("summarizer returned empty slug")
	}
	if !slugTokenRe.MatchString(slug) || strings.Contains(slug, "..") {
		return "", fmt.Errorf("summarizer returned a non-slug answer: %q", slug)
	}

	return slug, nil
}

// slugTokenRe matches a generated slug that is safe to drop unchanged into a
// branch name and worktree path: one token of letters, digits, dashes,
// underscores or dots, opening and closing on a letter or digit. It bounds the
// character set only — never the length.
var slugTokenRe = regexp.MustCompile(`^[\p{L}\p{N}]([\p{L}\p{N}._-]*[\p{L}\p{N}])?$`)

// truncateTitleInput clips a task input's first line to a title-sized slice
// for the no-summarizer fallback title.
func truncateTitleInput(input string) string {
	line := strings.TrimSpace(input)
	if idx := strings.IndexByte(line, '\n'); idx >= 0 {
		line = strings.TrimSpace(line[:idx])
	}
	const maxLen = 80
	if len(line) > maxLen {
		line = strings.TrimSpace(line[:maxLen])
	}
	return line
}

// validateTaskRefs scans value for {{tasks.<id>.<field>}} references and
// classifies each by referenced-task status, returning a deduped list of
// referenced tasks that are currently active (and so should be merged into the
// task's BlockedBy edges). Returns an error for any of the disallowed cases:
//   - unsupported field name
//   - referenced task missing
//   - cross-project reference
//   - referenced task in failed or merge-failed status
//
// fieldLabel is used in error messages ("description" / "context") to identify
// where the offending reference lives. selfID is the ID of the task being
// validated (0 at create time, since no row exists yet); refs to selfID are
// never auto-added as blockers — a task cannot block itself.
func (s *Server) validateTaskRefs(value string, projectID, selfID int64, fieldLabel string) ([]int64, error) {
	refs := workflow.ExtractTaskRefs(value)
	if len(refs) == 0 {
		return nil, nil
	}
	if err := workflow.ValidateTaskRefs(refs); err != nil {
		return nil, err
	}

	seenAny := make(map[int64]bool) // avoid hitting the DB twice for repeated ids
	var autoBlockedBy []int64
	for _, r := range refs {
		if seenAny[r.ID] {
			continue
		}
		seenAny[r.ID] = true
		// A task referencing itself is fine (the lookup resolves it at runtime),
		// but it must never become its own blocker — that would deadlock the
		// claim filter on this task forever.
		if r.ID == selfID {
			continue
		}
		ref, err := s.database.GetTask(r.ID)
		if err != nil || ref == nil {
			return nil, fmt.Errorf("task #%d referenced in %s does not exist", r.ID, fieldLabel)
		}
		if ref.ProjectID != projectID {
			return nil, fmt.Errorf("task #%d referenced in %s belongs to another project", r.ID, fieldLabel)
		}
		switch ref.Status {
		case task.StatusFailed, task.StatusMergeFailed:
			// Terminal without a landed result: auto-adding these as deps would
			// deadlock the referencing task forever, since GetClaimableTasks
			// only unblocks on a `completed` blocker.
			return nil, fmt.Errorf("task #%d referenced in %s is %s", r.ID, fieldLabel, ref.Status)
		case task.StatusCompleted:
			// Already resolved — value will be available at run time.
		default:
			// Active (pending, init, running, awaiting-approval, tmux,
			// finalizing, summarizing, merge-blocked) — auto-add as dep.
			autoBlockedBy = append(autoBlockedBy, r.ID)
		}
	}
	return autoBlockedBy, nil
}

// validateBlockedBy rejects an explicit blocked_by edge pointing at a task
// that has already failed. GetClaimableTasks only treats a `completed`
// blocker as satisfying a dependency, so such an edge would leave the new
// task pending forever — the same deadlock validateTaskRefs already rejects
// for {{tasks.<id>.<field>}} references, which is why the wording matches.
//
// merge-failed blockers pass: every workflow step of such a task succeeded
// and only its merge did not land, so the user can retry it into `completed`,
// which unblocks the dependent normally. This mirrors the cascade's
// failed-only scope (see db.FailDependentTasks).
func (s *Server) validateBlockedBy(blockedBy []int64) error {
	for _, id := range blockedBy {
		b, err := s.database.GetTask(id)
		if err != nil || b == nil {
			// Unknown ids keep their existing handling (the dependency insert
			// fails and is logged); this guard only covers the failed case.
			continue
		}
		if b.Status == task.StatusFailed {
			return fmt.Errorf("task #%d in blocked_by is %s", id, b.Status)
		}
	}
	return nil
}

// mergeBlockedBy returns the union of explicit and auto-collected BlockedBy
// task IDs, preserving the order of explicit IDs first.
func mergeBlockedBy(explicit, auto []int64) []int64 {
	if len(explicit) == 0 && len(auto) == 0 {
		return nil
	}
	seen := make(map[int64]bool, len(explicit)+len(auto))
	merged := make([]int64, 0, len(explicit)+len(auto))
	for _, id := range explicit {
		if seen[id] {
			continue
		}
		seen[id] = true
		merged = append(merged, id)
	}
	for _, id := range auto {
		if seen[id] {
			continue
		}
		seen[id] = true
		merged = append(merged, id)
	}
	return merged
}

// checkBranchNotTarget rejects a new-branch task whose work branch would be its
// own target, which would commit straight onto the target and never merge. The
// branch is checked only when it is already final: it must not depend on the
// task ID or title, and may depend on the slug only when the slug is explicit
// (a generated slug arrives later; EnsureWorktree catches that case before any
// step runs).
func checkBranchNotTarget(cfg *config.Config, branchName, slug string, slugExplicit bool, targetBranch string) error {
	target := targetBranch
	if target == "" {
		target = cfg.Git.BaseBranch
	}
	if target == "" {
		target = "main"
	}
	branch := cfg.ResolveBranchForTask(1, "", slug, branchName)
	if branch != cfg.ResolveBranchForTask(2, "x", slug, branchName) {
		return nil
	}
	if !slugExplicit && branch != cfg.ResolveBranchForTask(1, "", slug+"-x", branchName) {
		return nil
	}
	if branch != target {
		return nil
	}
	return fmt.Errorf("work branch %q equals the target branch %q, so the task would commit onto its own target and never merge; pick a different slug or branch_name (or use checkout_branch to work on an existing branch)", branch, target)
}
