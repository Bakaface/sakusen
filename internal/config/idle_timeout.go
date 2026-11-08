package config

import (
	"fmt"
	"time"
)

// parseIdleTimeout parses an idle_timeout value. "0" disables the watchdog.
func parseIdleTimeout(val string) (time.Duration, error) {
	d, err := time.ParseDuration(val)
	if err != nil {
		return 0, fmt.Errorf("invalid idle_timeout %q: %w", val, err)
	}
	if d < 0 {
		return 0, fmt.Errorf("invalid idle_timeout %q: must not be negative", val)
	}
	return d, nil
}

// applyIdleTimeout merges one config-file tier's top-level idle_timeout into
// cfg; an empty value inherits the previous tier.
func applyIdleTimeout(cfg *Config, tier, val string) error {
	if val == "" {
		return nil
	}
	d, err := parseIdleTimeout(val)
	if err != nil {
		return fmt.Errorf("%s: %w", tier, err)
	}
	cfg.IdleTimeout = &d
	return nil
}

// idleTimeoutIssues checks the workflow's, its steps' and its parallel
// branches' own idle_timeout values.
func idleTimeoutIssues(wf *WorkflowConfig) []workflowIssue {
	var out []workflowIssue
	check := func(path, where, val string) {
		if val == "" {
			return
		}
		if _, err := parseIdleTimeout(val); err != nil {
			msg := err.Error()
			if where != "" {
				msg = where + ": " + msg
			}
			out = append(out, newIssue(issueStep, path, "%s", msg))
		}
	}
	check("idle_timeout", "", wf.IdleTimeout)
	for i := range wf.Steps {
		step := &wf.Steps[i]
		check(fmt.Sprintf("steps[%d].idle_timeout", i), fmt.Sprintf("step %q", step.Name), step.IdleTimeout)
		if !step.IsParallel() {
			continue
		}
		for j, b := range step.Parallel.Branches {
			check(fmt.Sprintf("steps[%d].parallel.branches[%d].idle_timeout", i, j), fmt.Sprintf("step %q branch %q", step.Name, b.Name), b.IdleTimeout)
		}
	}
	return out
}
