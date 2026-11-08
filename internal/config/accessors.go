package config

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"gopkg.in/yaml.v3"
)

// GetStepTimeout parses the step's timeout string or returns the default.
func (c *Config) GetStepTimeout(step StepConfig) time.Duration {
	if step.Timeout != "" {
		if d, err := time.ParseDuration(step.Timeout); err == nil {
			return d
		}
	}
	return DefaultStepTimeout
}

// StepIdleTimeout resolves a step's idle_timeout: step, then workflow, then
// the merged project/global value, then DefaultIdleTimeout. The first set
// value wins, so an explicit 0 (disabled) beats an inherited value. wf and
// step may be nil.
func (c *Config) StepIdleTimeout(wf *WorkflowConfig, step *StepConfig) time.Duration {
	var tiers []string
	if step != nil {
		tiers = append(tiers, step.IdleTimeout)
	}
	if wf != nil {
		tiers = append(tiers, wf.IdleTimeout)
	}
	for _, v := range tiers {
		if v == "" {
			continue
		}
		if d, err := parseIdleTimeout(v); err == nil {
			return d
		}
	}
	if c.IdleTimeout != nil {
		return *c.IdleTimeout
	}
	return DefaultIdleTimeout
}

// GetWorkflow returns the workflow with the given name.
// If name is empty, returns the first non-hidden workflow (hidden workflows —
// unreferenced files and namespaced track workflows — are only reachable by
// exact name, never as an implicit default).
// If the workflow is not found, returns the default workflow.
func (c *Config) GetWorkflow(name string) *WorkflowConfig {
	for i := range c.Workflows {
		if c.Workflows[i].Name == name {
			return &c.Workflows[i]
		}
	}
	if name == "" {
		for i := range c.Workflows {
			if !c.Workflows[i].Hidden {
				return &c.Workflows[i]
			}
		}
	}
	// Return default
	def := DefaultWorkflow()
	return &def
}

// EffectiveOnComplete resolves the finalization action for a task running the
// named workflow. Precedence is a plain most-specific-wins cascade:
//
//  1. the workflow's own on_complete, wherever the workflow was defined
//  2. the project .sakusen.yml top-level on_complete
//  3. the inherited top-level on_complete (~/.sakusen.yml or built-in default)
//
// on_complete is a property of the workflow's shape — whether its last step is
// a human gate — so an explicit workflow value is authoritative regardless of
// scope. A project that needs a different value for a global workflow shadows
// it by name and sets on_complete there.
//
// A dynamic workflow whose definition is gone resolves to "none": its intended
// finalization is unknown, and GetWorkflow's default must not merge it.
func (c *Config) EffectiveOnComplete(workflowName string) string {
	if IsDynamicWorkflowName(workflowName) && c.GetTaskWorkflow(workflowName) == nil {
		return "none"
	}
	wf := c.GetWorkflow(workflowName)
	if wf != nil && wf.OnComplete != "" {
		return wf.OnComplete
	}
	return c.OnComplete
}

// EffectiveNotifications is the per-event notification decision for one task.
// The *Overridden fields record that the value came from a routine or
// workflow override rather than the global config.
type EffectiveNotifications struct {
	OnComplete     bool
	OnFailed       bool
	OnWaitingInput bool

	OnCompleteOverridden     bool
	OnFailedOverridden       bool
	OnWaitingInputOverridden bool

	// NotifyIf, when non-nil, gates completion notifications.
	NotifyIf *NotifyCondition
}

// EffectiveNotifications resolves the notification switches for a task running
// workflowName, fired by the routine routineName ("" when the task was not
// fired by a routine). Each field cascades independently: routine, then
// workflow, then base. A routine or workflow that cannot be found is skipped.
// base.Enabled is not part of the result: it stays the notifier's master gate.
func (c *Config) EffectiveNotifications(workflowName, routineName string, base NotificationsConfig) EffectiveNotifications {
	eff := EffectiveNotifications{
		OnComplete:     base.OnComplete,
		OnFailed:       base.OnFailed,
		OnWaitingInput: base.OnWaitingInput,
	}
	var tiers []*NotificationOverrides
	if routineName != "" {
		if r := c.GetRoutine(routineName); r != nil {
			tiers = append(tiers, r.Notifications)
		}
	}
	if wf := c.GetTaskWorkflow(workflowName); wf != nil {
		tiers = append(tiers, wf.Notifications)
	}
	// Apply least specific first so more specific tiers overwrite.
	for i := len(tiers) - 1; i >= 0; i-- {
		o := tiers[i]
		if o == nil {
			continue
		}
		if o.OnComplete != nil {
			eff.OnComplete, eff.OnCompleteOverridden = *o.OnComplete, true
		}
		if o.OnFailed != nil {
			eff.OnFailed, eff.OnFailedOverridden = *o.OnFailed, true
		}
		if o.OnWaitingInput != nil {
			eff.OnWaitingInput, eff.OnWaitingInputOverridden = *o.OnWaitingInput, true
		}
		if o.NotifyIf != nil {
			eff.NotifyIf = o.NotifyIf
		}
	}
	return eff
}

// ListWorkflowNames returns the names of active (non-hidden) workflows used for
// new task creation menus. If none configured, returns ["default"]. Use
// ListAllWorkflowNames for picker surfaces that should expose hidden workflows
// too.
func (c *Config) ListWorkflowNames() []string {
	return c.listNames(false)
}

// ListAllWorkflowNames returns the names of all workflows including hidden
// ones. Used by pickers and tab completion where every reachable workflow
// should be selectable.
func (c *Config) ListAllWorkflowNames() []string {
	return c.listNames(true)
}

func (c *Config) listNames(includeHidden bool) []string {
	if len(c.Workflows) == 0 {
		return []string{"default"}
	}
	names := make([]string, 0, len(c.Workflows))
	for _, w := range c.Workflows {
		if !includeHidden && w.Hidden {
			continue
		}
		names = append(names, w.Name)
	}
	if len(names) == 0 && !includeHidden {
		// All workflows hidden — fall back to default so menu surfaces still
		// have something to display.
		return []string{"default"}
	}
	return names
}

// EffectiveGitVerifyOnFailure returns git.verify_on_failure, defaulting to
// "block".
func (c *Config) EffectiveGitVerifyOnFailure() string {
	if c.Git.VerifyOnFailure == "" {
		return GitVerifyOnFailureBlock
	}
	return c.Git.VerifyOnFailure
}

// EffectiveGitVerifyFixPriority returns git.verify_fix_priority, defaulting
// to "high".
func (c *Config) EffectiveGitVerifyFixPriority() string {
	if c.Git.VerifyFixPriority == "" {
		return "high"
	}
	return c.Git.VerifyFixPriority
}

// GetTaskWorkflow returns the workflow config with the given name, or nil.
// Returns hidden workflows too. When name is empty, returns the first
// non-hidden workflow (or nil if none).
func (c *Config) GetTaskWorkflow(name string) *WorkflowConfig {
	if name == "" {
		for i := range c.Workflows {
			if !c.Workflows[i].Hidden {
				return &c.Workflows[i]
			}
		}
		return nil
	}
	for i := range c.Workflows {
		if c.Workflows[i].Name == name {
			return &c.Workflows[i]
		}
	}
	return nil
}

// GetRoutine returns the routine with the given name, or nil when absent.
func (c *Config) GetRoutine(name string) *RoutineConfig {
	for i := range c.Routines {
		if c.Routines[i].Name == name {
			return &c.Routines[i]
		}
	}
	return nil
}

// ListRoutineNames returns every routine name in config order.
func (c *Config) ListRoutineNames() []string {
	names := make([]string, 0, len(c.Routines))
	for i := range c.Routines {
		names = append(names, c.Routines[i].Name)
	}
	return names
}

// RoutineRequiresInput reports whether firing the routine needs an input
// argument: its effective input is empty and the workflow it binds references
// {{task.input}} somewhere. Such a routine is on-demand only (a triggered one
// is a load error) and its run surfaces demand the argument. Returns false for
// a routine whose workflow no longer resolves — the fire fails on that instead.
func (c *Config) RoutineRequiresInput(r *RoutineConfig) bool {
	wf := c.GetTaskWorkflow(r.Workflow)
	if wf == nil {
		return false
	}
	if r.EffectivePins(wf).Input != "" {
		return false
	}
	_, ok := findTaskInputRef(wf)
	return ok
}

// GetWorktreeSyncPaths returns the sync paths for a workflow, falling back to the global config.
func (c *Config) GetWorktreeSyncPaths(wf *WorkflowConfig) WorktreeSyncPathsConfig {
	var wfVal WorktreeSyncPathsConfig
	if wf != nil {
		wfVal = wf.WorktreeSyncPaths
	}
	return firstNonEmptyValue(wfVal, c.WorktreeSyncPaths)
}

// GetWorktreeSetupCommand returns the setup command for a workflow, falling back to the global config.
func (c *Config) GetWorktreeSetupCommand(wf *WorkflowConfig) string {
	var wfVal string
	if wf != nil {
		wfVal = wf.WorktreeSetupCommand
	}
	return firstNonZero(wfVal, c.WorktreeSetupCommand)
}

// GetWorktreeSetupCommands returns the setup commands for a workflow, falling back to the global config.
func (c *Config) GetWorktreeSetupCommands(wf *WorkflowConfig) []string {
	var wfVal []string
	if wf != nil {
		wfVal = wf.WorktreeSetupCommands
	}
	return firstNonEmptySlice(wfVal, c.WorktreeSetupCommands)
}

// GetTmuxSetupCommand returns the tmux setup command for a workflow, falling back to the global config.
func (c *Config) GetTmuxSetupCommand(wf *WorkflowConfig) string {
	var wfVal string
	if wf != nil {
		wfVal = wf.TmuxSetupCommand
	}
	return firstNonZero(wfVal, c.TmuxSetupCommand)
}

// ResolveBranchForTask resolves the branch name for a task. If branchName is non-empty,
// it uses ResolveBranchTemplate; otherwise falls back to the config's branch template.
func (c *Config) ResolveBranchForTask(taskID int64, taskTitle, taskSlug, branchName string) string {
	if branchName != "" {
		return ResolveBranchTemplate(branchName, taskID, taskTitle, taskSlug)
	}
	return c.ResolveBranchName(taskID, taskSlug)
}

// ResolveBranchName applies the branch template for a task.
func (c *Config) ResolveBranchName(taskID int64, taskSlug string) string {
	tmpl := c.Git.BranchTemplate
	tmpl = strings.ReplaceAll(tmpl, "{{task_id}}", fmt.Sprintf("%d", taskID))
	tmpl = strings.ReplaceAll(tmpl, "{{task_slug}}", taskSlug)
	return tmpl
}

// ResolveBranchTemplate resolves a branch name template with task variables.
// Supports both config-style ({{task_id}}, {{task_slug}}) and workflow-style
// ({{task.title}}, {{task.id}}) placeholders.
func ResolveBranchTemplate(tmpl string, taskID int64, taskTitle, taskSlug string) string {
	// Config-style placeholders
	tmpl = strings.ReplaceAll(tmpl, "{{task_id}}", fmt.Sprintf("%d", taskID))
	tmpl = strings.ReplaceAll(tmpl, "{{task_slug}}", taskSlug)

	// Workflow-style placeholders
	tmpl = strings.ReplaceAll(tmpl, "{{task.id}}", fmt.Sprintf("%d", taskID))
	tmpl = strings.ReplaceAll(tmpl, "{{task.title}}", taskTitle)
	tmpl = strings.ReplaceAll(tmpl, "{{task.slug}}", taskSlug)

	return tmpl
}

// WriteProjectConfig writes a .sakusen.yml file.
func WriteProjectConfig(path string, proj *ProjectConfig) error {
	data, err := yaml.Marshal(proj)
	if err != nil {
		return err
	}
	return os.WriteFile(path, data, 0644)
}

func (c *Config) Save() error {
	configPath := getGlobalConfigPath()
	if configPath == "" {
		return nil
	}

	if err := os.MkdirAll(filepath.Dir(configPath), 0755); err != nil {
		return err
	}

	global := GlobalConfig{
		MaxWorkers:               c.MaxWorkers,
		Notifications:            c.Notifications,
		TmuxNestedAttachBehavior: c.TmuxNestedAttachBehavior,
	}

	data, err := yaml.Marshal(global)
	if err != nil {
		return err
	}

	return os.WriteFile(configPath, data, 0644)
}
