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
	if _, err := parseIdleTimeout(val); err != nil {
		return fmt.Errorf("%s: %w", tier, err)
	}
	cfg.IdleTimeout = val
	return nil
}

// validateWorkflowIdleTimeouts checks the workflow's, its steps' and its
// parallel branches' own idle_timeout values.
func validateWorkflowIdleTimeouts(wf *WorkflowConfig) error {
	check := func(where, val string) error {
		if val == "" {
			return nil
		}
		if _, err := parseIdleTimeout(val); err != nil {
			if where == "" {
				return err
			}
			return fmt.Errorf("%s: %w", where, err)
		}
		return nil
	}
	if err := check("", wf.IdleTimeout); err != nil {
		return err
	}
	for i := range wf.Steps {
		step := &wf.Steps[i]
		if err := check(fmt.Sprintf("step %q", step.Name), step.IdleTimeout); err != nil {
			return err
		}
		if !step.IsParallel() {
			continue
		}
		for _, b := range step.Parallel.Branches {
			if err := check(fmt.Sprintf("step %q branch %q", step.Name, b.Name), b.IdleTimeout); err != nil {
				return err
			}
		}
	}
	return nil
}
