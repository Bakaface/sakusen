package daemon

import (
	"database/sql"
	"errors"
	"fmt"
	"log"
	"maps"
	"net"
	"slices"
	"strings"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// dynamicWorkflowError reports every validation error of a workflow_yaml.
type dynamicWorkflowError struct {
	errs []config.WorkflowError
}

func (e *dynamicWorkflowError) Error() string {
	var b strings.Builder
	fmt.Fprintf(&b, "workflow_yaml is invalid (%d error(s)):", len(e.errs))
	for _, we := range e.errs {
		b.WriteString("\n")
		b.WriteString(we.Error())
	}
	return b.String()
}

// parseDynamic validates yaml against base for the project at repoRoot. On the
// fallback branch base is the daemon's own config, whose ProjectDir is not the
// project.
func parseDynamic(base *config.Config, repoRoot string, yaml []byte) *config.DynamicWorkflowResult {
	scoped := *base
	scoped.ProjectDir = repoRoot
	return config.ParseDynamicWorkflow(yaml, &scoped)
}

// withAgents returns a copy of cfg whose registry also holds agents.
func withAgents(cfg *config.Config, agents map[string]config.AgentConfig) *config.Config {
	out := *cfg
	out.Agents = maps.Clone(cfg.Agents)
	if out.Agents == nil {
		out.Agents = make(map[string]config.AgentConfig, len(agents))
	}
	maps.Copy(out.Agents, agents)
	return &out
}

// withDynamicWorkflows returns base plus a hidden entry for each row that still
// validates. A row that does not is dropped and logged, leaving its task to
// fail on the missing workflow. base is never mutated, and is returned as is
// when no row validates.
func withDynamicWorkflows(logPrefix string, base *config.Config, repoRoot string, rows []db.DynamicWorkflowRow) *config.Config {
	var entries []config.WorkflowConfig
	agents := make(map[string]config.AgentConfig)
	for _, row := range rows {
		name := config.DynamicWorkflowName(row.TaskID)
		res := parseDynamic(base, repoRoot, []byte(row.YAML))
		if len(res.Errors) > 0 {
			log.Printf("%sDropping dynamic workflow of task #%d: %v", logPrefix, row.TaskID, &dynamicWorkflowError{errs: res.Errors})
			continue
		}
		entry := *res.Workflow
		entry.Name = name
		entry.Hidden = true
		entry.Source = "dynamic"
		entries = append(entries, entry)
		maps.Copy(agents, res.ComposedAgents)
	}
	if len(entries) == 0 {
		return base
	}

	out := withAgents(base, agents)
	// A track directory named "dynamic" could produce a colliding name; the
	// task's own definition wins.
	out.Workflows = slices.DeleteFunc(slices.Clone(base.Workflows), func(wf config.WorkflowConfig) bool {
		return slices.ContainsFunc(entries, func(e config.WorkflowConfig) bool { return e.Name == wf.Name })
	})
	out.Workflows = append(out.Workflows, entries...)
	return out
}

// contextForTask returns a project context whose cfg can resolve t's dynamic
// workflow even while t is terminal and so not injected. Without a usable
// definition it returns pc. For lookups and resource cleanup only: the copy's
// engine does not see the added entry, so never run or finalize with it.
func (s *Server) contextForTask(pc *projectContext, t *task.Task) *projectContext {
	if !config.IsDynamicWorkflowName(t.Workflow) || pc.cfg.GetTaskWorkflow(t.Workflow) != nil || pc.baseCfg == nil {
		return pc
	}
	yaml, err := s.database.GetDynamicWorkflow(t.ID)
	if err != nil {
		if !errors.Is(err, sql.ErrNoRows) {
			log.Printf("%sFailed to read dynamic workflow of task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		}
		return pc
	}
	withEntry := *pc
	withEntry.cfg = withDynamicWorkflows(s.projectLogPrefix(t.ProjectID), pc.baseCfg, pc.repoRoot, []db.DynamicWorkflowRow{{TaskID: t.ID, YAML: yaml}})
	return &withEntry
}

// noteDynamicReactivated evicts the project context after t left a terminal
// status, since injection only covers non-terminal tasks.
func (s *Server) noteDynamicReactivated(t *task.Task) {
	if config.IsDynamicWorkflowName(t.Workflow) {
		s.database.BumpDynamicWorkflowGeneration(t.ProjectID)
	}
}

func (s *Server) handleUpdateTaskWorkflow(conn net.Conn, req UpdateTaskWorkflowRequest) {
	res, err := s.replaceDynamicWorkflow(req)
	if err != nil {
		s.sendError(conn, err.Error())
		return
	}
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task: %v", err))
		return
	}
	info := s.taskToInfo(t)
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: info})
	_ = s.sendMessage(conn, MsgUpdateTaskWorkflow, UpdateTaskWorkflowResponse{Task: info, Warnings: res.Diagnostics})
}

// replaceDynamicWorkflow validates and stores req's definition. The scheduler
// claims a task without taskFlowLock, so the checks here only produce precise
// errors; ReplacePendingDynamicWorkflow re-checks them atomically with the write.
func (s *Server) replaceDynamicWorkflow(req UpdateTaskWorkflowRequest) (*config.DynamicWorkflowResult, error) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		return nil, fmt.Errorf("failed to get task: %v", err)
	}
	if t.Workflow != config.DynamicWorkflowName(t.ID) {
		return nil, fmt.Errorf("task #%d runs the named workflow %q and cannot be converted to a dynamic workflow", t.ID, t.Workflow)
	}
	stepRows, err := s.database.GetTaskStepRows(t.ID)
	if err != nil {
		return nil, fmt.Errorf("failed to read task steps: %v", err)
	}
	if err := dynamicEditBlocked(t, stepRows); err != nil {
		return nil, err
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return nil, fmt.Errorf("cannot validate workflow_yaml: %v", err)
	}
	res := parseDynamic(pc.baseCfg, pc.repoRoot, []byte(req.WorkflowYAML))
	if len(res.Errors) > 0 {
		return nil, &dynamicWorkflowError{errs: res.Errors}
	}

	stored, err := s.database.GetDynamicWorkflow(t.ID)
	if err != nil {
		return nil, fmt.Errorf("failed to read stored workflow: %v", err)
	}
	var old config.WorkflowConfig
	if prior := parseDynamic(pc.baseCfg, pc.repoRoot, []byte(stored)); len(prior.Errors) == 0 && prior.Workflow != nil {
		old = *prior.Workflow
	}
	if changed := changedWorkflowPins(&old, res.Workflow); len(changed) > 0 {
		return nil, fmt.Errorf("workflow_yaml changes the pinned %s; pins are applied when a task is created, so create a new task instead", strings.Join(changed, ", "))
	}

	if t.Input == "" && t.CheckoutBranch == "" && !withAgents(pc.baseCfg, res.ComposedAgents).FirstStepIsTmux(res.Workflow) {
		return nil, fmt.Errorf("task #%d has no input and this workflow's first step is not tmux; set the input in an earlier call", t.ID)
	}

	replaced, err := s.database.ReplacePendingDynamicWorkflow(t.ID, t.ProjectID, req.WorkflowYAML)
	if err != nil {
		return nil, fmt.Errorf("failed to store workflow: %v", err)
	}
	if !replaced {
		return nil, fmt.Errorf("task #%d started or changed while being edited; its workflow was not changed", t.ID)
	}
	return res, nil
}

// dynamicEditBlocked rejects a task that may already have run. A status check
// alone is not enough: ScheduleStepRetry requeues a partly run task to pending.
func dynamicEditBlocked(t *task.Task, stepRows map[string]db.TaskStepRow) error {
	if t.Status == task.StatusInit {
		return fmt.Errorf("task #%d is still initializing; retry once it is pending", t.ID)
	}
	if t.Status != task.StatusPending {
		return fmt.Errorf("task #%d is %s; workflow_yaml can only be edited while a task is pending and has not started", t.ID, t.Status)
	}
	if t.StepIndex != 0 || len(stepRows) > 0 {
		return fmt.Errorf("task #%d already ran and may be requeued for retry; workflow_yaml can only be edited before a task starts", t.ID)
	}
	return nil
}

// changedWorkflowPins names the pins that differ between two definitions.
func changedWorkflowPins(old, updated *config.WorkflowConfig) []string {
	var changed []string
	check := func(name string, differs bool) {
		if differs {
			changed = append(changed, name)
		}
	}
	check("input", strings.TrimSpace(old.Input) != strings.TrimSpace(updated.Input))
	check("branch", old.Branch != updated.Branch)
	check("checkout", old.Checkout != updated.Checkout)
	check("target", old.Target != updated.Target)
	check("worktree", (old.Worktree == nil) != (updated.Worktree == nil) || (old.Worktree != nil && *old.Worktree != *updated.Worktree))
	check("workdir", config.CleanWorkdir(old.Workdir) != config.CleanWorkdir(updated.Workdir))
	return changed
}

func (s *Server) handleGetDynamicWorkflow(conn net.Conn, req GetDynamicWorkflowRequest) {
	yaml, err := s.database.GetDynamicWorkflow(req.TaskID)
	if errors.Is(err, sql.ErrNoRows) {
		s.sendError(conn, fmt.Sprintf("task #%d has no dynamic workflow", req.TaskID))
		return
	}
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to read dynamic workflow: %v", err))
		return
	}
	_ = s.sendMessage(conn, MsgGetDynamicWorkflow, GetDynamicWorkflowResponse{YAML: yaml})
}
