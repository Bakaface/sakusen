package daemon

import (
	"database/sql"
	"errors"
	"fmt"
	"log"
	"maps"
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
