package config

import "time"

// Defaults for retrying transiently failed steps.
const (
	DefaultRetryMaxAttempts = 5
	DefaultRetryBackoffMin  = 30 * time.Second
	DefaultRetryBackoffMax  = 15 * time.Minute
	DefaultRetryQuotaWait   = 30 * time.Minute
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
}

// DefaultRetryPolicy returns the policy used when no retry config is set.
func DefaultRetryPolicy() RetryPolicy {
	return RetryPolicy{
		MaxAttempts: DefaultRetryMaxAttempts,
		BackoffMin:  DefaultRetryBackoffMin,
		BackoffMax:  DefaultRetryBackoffMax,
		QuotaWait:   DefaultRetryQuotaWait,
	}
}
