package config

import (
	"fmt"
	"time"

	"gopkg.in/yaml.v3"
)

// Defaults for retrying transiently failed steps.
const (
	DefaultRetryMaxAttempts = 5
	DefaultRetryBackoffMin  = 30 * time.Second
	DefaultRetryBackoffMax  = 15 * time.Minute
	DefaultRetryQuotaWait   = 30 * time.Minute
	DefaultRetryMaxResumes  = 3
	DefaultRetryMaxTimeouts = 1
)

// RetryPolicy is the resolved retry policy for a step's transient and quota
// failures.
type RetryPolicy struct {
	MaxAttempts int
	BackoffMin  time.Duration
	BackoffMax  time.Duration
	// QuotaWait is how long to wait after a quota failure whose reset time
	// could not be parsed.
	QuotaWait time.Duration
	// MaxResumes caps how often one recorded headless session is resumed
	// instead of starting fresh; 0 never resumes.
	MaxResumes int
	// MaxTimeouts caps how often a step that hit its wall-clock timeout is
	// retried; 0 never retries. Idle timeouts are transient and count against
	// MaxAttempts instead.
	MaxTimeouts int
}

// DefaultRetryPolicy returns the policy used when no retry config is set.
func DefaultRetryPolicy() RetryPolicy {
	return RetryPolicy{
		MaxAttempts: DefaultRetryMaxAttempts,
		BackoffMin:  DefaultRetryBackoffMin,
		BackoffMax:  DefaultRetryBackoffMax,
		QuotaWait:   DefaultRetryQuotaWait,
		MaxResumes:  DefaultRetryMaxResumes,
		MaxTimeouts: DefaultRetryMaxTimeouts,
	}
}

// RetryConfig is one tier's `retry:` block (global, project, workflow or
// step). Each field overrides independently; unset fields inherit the next
// tier out.
type RetryConfig struct {
	MaxAttempts *int   `yaml:"max_attempts,omitempty"`
	BackoffMin  string `yaml:"backoff_min,omitempty"`
	BackoffMax  string `yaml:"backoff_max,omitempty"`
	// QuotaWait "0" makes quota failures fail permanently.
	QuotaWait   string `yaml:"quota_wait,omitempty"`
	MaxResumes  *int   `yaml:"max_resumes,omitempty"`
	MaxTimeouts *int   `yaml:"max_timeouts,omitempty"`
}

// UnmarshalYAML decodes strictly: workflow and step entries tolerate unknown
// keys, but a typo here would silently keep the default policy.
func (r *RetryConfig) UnmarshalYAML(value *yaml.Node) error {
	if err := checkKnownMappingKeys(value, "retry", "max_attempts", "backoff_min", "backoff_max", "quota_wait", "max_resumes", "max_timeouts"); err != nil {
		return err
	}
	type raw RetryConfig
	var v raw
	if err := value.Decode(&v); err != nil {
		return err
	}
	*r = RetryConfig(v)
	return nil
}

// overlay returns p with r's set fields applied. It checks each field but not
// the policy as a whole (see RetryPolicy.validate).
func (p RetryPolicy) overlay(r *RetryConfig) (RetryPolicy, error) {
	if r == nil {
		return p, nil
	}
	if r.MaxAttempts != nil {
		if *r.MaxAttempts < 1 {
			return p, fmt.Errorf("invalid retry.max_attempts %d: must be at least 1", *r.MaxAttempts)
		}
		p.MaxAttempts = *r.MaxAttempts
	}
	if r.MaxResumes != nil {
		if *r.MaxResumes < 0 {
			return p, fmt.Errorf("invalid retry.max_resumes %d: must not be negative", *r.MaxResumes)
		}
		p.MaxResumes = *r.MaxResumes
	}
	if r.MaxTimeouts != nil {
		if *r.MaxTimeouts < 0 {
			return p, fmt.Errorf("invalid retry.max_timeouts %d: must not be negative", *r.MaxTimeouts)
		}
		p.MaxTimeouts = *r.MaxTimeouts
	}
	for _, f := range []struct {
		key string
		val string
		dst *time.Duration
	}{
		{"backoff_min", r.BackoffMin, &p.BackoffMin},
		{"backoff_max", r.BackoffMax, &p.BackoffMax},
		{"quota_wait", r.QuotaWait, &p.QuotaWait},
	} {
		if f.val == "" {
			continue
		}
		d, err := time.ParseDuration(f.val)
		if err != nil {
			return p, fmt.Errorf("invalid retry.%s %q: %w", f.key, f.val, err)
		}
		if d < 0 {
			return p, fmt.Errorf("invalid retry.%s %q: must not be negative", f.key, f.val)
		}
		*f.dst = d
	}
	return p, nil
}

// validate checks the cross-field rules of a resolved policy.
func (p RetryPolicy) validate() error {
	if p.BackoffMax < p.BackoffMin {
		return fmt.Errorf("invalid retry: backoff_max (%s) is less than backoff_min (%s)", p.BackoffMax, p.BackoffMin)
	}
	return nil
}

// applyRetryConfig merges one config-file tier's retry: block into the
// resolved policy, per field.
func applyRetryConfig(cfg *Config, r *RetryConfig) error {
	p, err := cfg.RetryPolicy.overlay(r)
	if err != nil {
		return err
	}
	if err := p.validate(); err != nil {
		return err
	}
	cfg.RetryPolicy = p
	return nil
}

// retryIssues checks each field of a retry: block in isolation, in overlay's
// field order. path is the block's YAML path; prefix starts each message.
func retryIssues(r *RetryConfig, path, prefix string) []workflowIssue {
	if r == nil {
		return nil
	}
	var out []workflowIssue
	for _, f := range []struct {
		key  string
		only RetryConfig
	}{
		{"max_attempts", RetryConfig{MaxAttempts: r.MaxAttempts}},
		{"max_resumes", RetryConfig{MaxResumes: r.MaxResumes}},
		{"max_timeouts", RetryConfig{MaxTimeouts: r.MaxTimeouts}},
		{"backoff_min", RetryConfig{BackoffMin: r.BackoffMin}},
		{"backoff_max", RetryConfig{BackoffMax: r.BackoffMax}},
		{"quota_wait", RetryConfig{QuotaWait: r.QuotaWait}},
	} {
		if _, err := DefaultRetryPolicy().overlay(&f.only); err != nil {
			out = append(out, newIssue(issueRetry, path+"."+f.key, "%s%v", prefix, err))
		}
	}
	return out
}

// validateStepRetries checks that every workflow and step resolves to a
// coherent policy against the merged global and project tiers.
func validateStepRetries(cfg *Config) error {
	for i := range cfg.Workflows {
		wf := &cfg.Workflows[i]
		wp, err := cfg.baseRetryPolicy().overlay(wf.Retry)
		if err == nil {
			err = wp.validate()
		}
		if err != nil {
			return fmt.Errorf("workflow %q: %w", wf.Name, err)
		}
		check := func(step *StepConfig) error {
			sp, err := wp.overlay(step.Retry)
			if err == nil {
				err = sp.validate()
			}
			if err != nil {
				return fmt.Errorf("workflow %q step %q: %w", wf.Name, step.Name, err)
			}
			return nil
		}
		for j := range wf.Steps {
			step := &wf.Steps[j]
			if err := check(step); err != nil {
				return err
			}
			for _, b := range step.EffectiveBranches() {
				if err := check(&b); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

// baseRetryPolicy is the resolved global+project policy. A Config built
// without defaultConfig (as in tests) has a zero policy and gets the defaults.
func (c *Config) baseRetryPolicy() RetryPolicy {
	if c.RetryPolicy.MaxAttempts == 0 {
		return DefaultRetryPolicy()
	}
	return c.RetryPolicy
}

// StepRetry resolves the retry policy for a step: global and project tiers,
// then the workflow's retry:, then the step's. wf and step may be nil. Load
// has already validated every tier, so a tier that fails to apply is skipped
// and the policy resolved so far is kept.
func (c *Config) StepRetry(wf *WorkflowConfig, step *StepConfig) RetryPolicy {
	p := c.baseRetryPolicy()
	var tiers []*RetryConfig
	if wf != nil {
		tiers = append(tiers, wf.Retry)
	}
	if step != nil {
		tiers = append(tiers, step.Retry)
	}
	for _, r := range tiers {
		next, err := p.overlay(r)
		if err == nil && next.validate() == nil {
			p = next
		}
	}
	return p
}
