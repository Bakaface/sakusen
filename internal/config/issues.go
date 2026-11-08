package config

import (
	"errors"
	"fmt"
	"slices"
)

// Stable WorkflowError.Kind values.
const (
	issueSyntax        = "syntax"
	issueUnknownField  = "unknown_field"
	issueRemovedField  = "removed_field"
	issueInvalidType   = "invalid_type"
	issueNameForbidden = "name_forbidden"
	issueMissingSteps  = "missing_steps"
	issueStepRef       = "step_ref"
	issuePins          = "pins"
	issueLoop          = "loop"
	issueStep          = "step"
	issueOnComplete    = "on_complete"
	issueNotifications = "notifications"
	issueRetry         = "retry"
	issueUnknownAgent  = "unknown_agent"
	issueAgent         = "agent"
	issuePromptInclude = "prompt_include"
	issueFanoutTarget  = "fanout_target"

	issueFrozenStep          = "frozen_step"
	issueFrozenWorkflowField = "frozen_workflow_field"
	issueStepNameReused      = "step_name_reused"
)

// workflowIssue is one validation problem found in a workflow. msg is the text
// normal config loading reports; brief replaces it for a dynamic workflow when
// msg would name the workflow, which has no name yet.
type workflowIssue struct {
	kind, path, msg, brief, value string
	// candidates feeds suggestions and never alters msg.
	candidates []string
	// listValid appends the candidates to the dynamic message.
	listValid bool
}

func newIssue(kind, path, format string, args ...any) workflowIssue {
	return workflowIssue{kind: kind, path: path, msg: fmt.Sprintf(format, args...)}
}

// suggest records the offending value and what it could have been.
func (i workflowIssue) suggest(value string, candidates []string) workflowIssue {
	i.value = value
	i.candidates = slices.DeleteFunc(slices.Clone(candidates), func(c string) bool { return c == "" })
	return i
}

// firstIssueErr is the first-failure view the Validate* functions return.
func firstIssueErr(issues []workflowIssue) error {
	if len(issues) == 0 {
		return nil
	}
	return errors.New(issues[0].msg)
}
