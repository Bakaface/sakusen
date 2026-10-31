package workflow

import (
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/Bakaface/sakusen/internal/config"
)

// FailureClass says whether a failed step is worth retrying.
type FailureClass string

const (
	// FailureTransient is a temporary API or network error, retried with backoff.
	FailureTransient FailureClass = "transient"
	// FailureQuota is an exhausted usage limit, retried once it resets.
	FailureQuota FailureClass = "quota"
	// FailureTimeout is a step stopped by its wall-clock timeout, retried
	// up to retry.max_timeouts.
	FailureTimeout FailureClass = "timeout"
	// FailurePermanent is anything else; it is never retried.
	FailurePermanent FailureClass = "permanent"
)

// RawResult is the final result event of an agent's raw output stream.
type RawResult struct {
	IsError bool
	Subtype string
	Result  string
}

// FailureInput is everything known about a failed step.
type FailureInput struct {
	ExitCode   int
	LogTail    string
	ResultText string
	Raw        *RawResult
	TimedOut   bool
	Now        time.Time
}

// Failure is the classification of a failed step.
type Failure struct {
	Class  FailureClass
	Reason string
	// ResetAt is when a quota failure's limit resets, when the error says so.
	ResetAt *time.Time
}

const maxFailureReasonBytes = 200

// Patterns are anchored to error-shaped text so prose and code that merely
// mention "rate limit" or 429 stay permanent.
var (
	quotaPatterns = []*regexp.Regexp{
		regexp.MustCompile(`(?i)usage limit reached`),
		regexp.MustCompile(`(?i)5-hour limit reached`),
		regexp.MustCompile(`(?i)you['’]ve hit your limit`),
		regexp.MustCompile(`(?i)spend limit`),
	}
	permanentPatterns = []*regexp.Regexp{
		regexp.MustCompile(`(?i)credit balance is too low`),
	}
	transientPatterns = []*regexp.Regexp{
		regexp.MustCompile(`(?m)^\s*API Error: (?:5\d\d|429)\b`),
		regexp.MustCompile(`overloaded_error`),
		regexp.MustCompile(`rate_limit_error`),
		regexp.MustCompile(`"type"\s*:\s*"api_error"`),
		regexp.MustCompile(`(?m)^\s*Overloaded\b`),
		regexp.MustCompile(`Too Many Requests`),
		regexp.MustCompile(`502 Bad Gateway|503 Service Unavailable|504 Gateway Time-?out`),
		regexp.MustCompile(`\bECONNRESET\b`),
		regexp.MustCompile(`\bETIMEDOUT\b`),
		regexp.MustCompile(`(?i)socket hang up`),
		regexp.MustCompile(`fetch failed`),
		regexp.MustCompile(`(?m)^\s*Connection error`),
		regexp.MustCompile(`(?m)^\s*Request timed out`),
	}

	resetEpochRe = regexp.MustCompile(`(?i)usage limit reached\|(\d+)`)
	resetClockRe = regexp.MustCompile(`(?i)\bresets\s+(\d{1,2})(?::(\d{2}))?\s*(am|pm)(?:\s*\(([^)]+)\))?`)
)

// ClassifyFailure decides whether a failed step timed out, or is transient,
// quota-limited or permanent from its result and output tail.
func ClassifyFailure(in FailureInput) Failure {
	if in.TimedOut {
		return Failure{Class: FailureTimeout, Reason: "step timed out"}
	}

	var texts []string
	if in.Raw != nil {
		texts = append(texts, in.Raw.Result)
	}
	texts = append(texts, in.ResultText, in.LogTail)

	if text, line, ok := matchAny(texts, quotaPatterns); ok {
		return Failure{Class: FailureQuota, Reason: line, ResetAt: parseResetAt(text, in.Now)}
	}
	if _, line, ok := matchAny(texts, permanentPatterns); ok {
		return Failure{Class: FailurePermanent, Reason: line}
	}
	if _, line, ok := matchAny(texts, transientPatterns); ok {
		return Failure{Class: FailureTransient, Reason: line}
	}

	reason := fmt.Sprintf("exit %d", in.ExitCode)
	for _, t := range texts {
		if line := FirstLine(t); line != "" {
			reason = line
			break
		}
	}
	return Failure{Class: FailurePermanent, Reason: reason}
}

// matchAny returns the first text matching any pattern and the trimmed line
// holding the match.
func matchAny(texts []string, patterns []*regexp.Regexp) (string, string, bool) {
	for _, text := range texts {
		if text == "" {
			continue
		}
		for _, re := range patterns {
			loc := re.FindStringIndex(text)
			if loc == nil {
				continue
			}
			start := strings.LastIndexByte(text[:loc[0]], '\n') + 1
			end := len(text)
			if i := strings.IndexByte(text[loc[0]:], '\n'); i >= 0 {
				end = loc[0] + i
			}
			return text, capReason(text[start:end]), true
		}
	}
	return "", "", false
}

// FirstLine returns text's first non-blank line, trimmed and capped like a
// failure reason.
func FirstLine(text string) string {
	for _, line := range strings.Split(text, "\n") {
		if strings.TrimSpace(line) != "" {
			return capReason(line)
		}
	}
	return ""
}

func capReason(s string) string {
	s = strings.TrimSpace(s)
	if len(s) <= maxFailureReasonBytes {
		return s
	}
	cut := maxFailureReasonBytes
	for cut > 0 && !utf8.RuneStart(s[cut]) {
		cut--
	}
	return s[:cut]
}

// parseResetAt extracts a quota reset time: an epoch after
// "usage limit reached|", or "resets 3pm" / "resets 3:30pm (Zone)" resolved
// to the next such wall-clock time after now. Nil when absent or unparseable.
func parseResetAt(text string, now time.Time) *time.Time {
	if m := resetEpochRe.FindStringSubmatch(text); m != nil {
		epoch, err := strconv.ParseInt(m[1], 10, 64)
		if err != nil {
			return nil
		}
		t := time.Unix(epoch, 0)
		return &t
	}

	m := resetClockRe.FindStringSubmatch(text)
	if m == nil {
		return nil
	}
	hour, _ := strconv.Atoi(m[1])
	minute := 0
	if m[2] != "" {
		minute, _ = strconv.Atoi(m[2])
	}
	if hour < 1 || hour > 12 || minute > 59 {
		return nil
	}
	hour %= 12
	if strings.EqualFold(m[3], "pm") {
		hour += 12
	}

	loc := now.Location()
	if zone := strings.TrimSpace(m[4]); zone != "" {
		l, err := time.LoadLocation(zone)
		if err != nil {
			return nil
		}
		loc = l
	}
	local := now.In(loc)
	t := time.Date(local.Year(), local.Month(), local.Day(), hour, minute, 0, 0, loc)
	if !t.After(local) {
		t = time.Date(local.Year(), local.Month(), local.Day()+1, hour, minute, 0, 0, loc)
	}
	return &t
}

// NextRetryDelay is the backoff before retry number attempt (1-based):
// BackoffMin doubled per attempt, capped at BackoffMax, with ±20% jitter
// from rnd (in [0,1)) that never exceeds BackoffMax.
func NextRetryDelay(p config.RetryPolicy, attempt int, rnd func() float64) time.Duration {
	if attempt < 1 {
		attempt = 1
	}
	base := p.BackoffMin
	for i := 1; i < attempt && base > 0 && base < p.BackoffMax; i++ {
		base *= 2
	}
	if base > p.BackoffMax {
		base = p.BackoffMax
	}
	d := time.Duration(float64(base) * (0.8 + 0.4*rnd()))
	if d > p.BackoffMax {
		d = p.BackoffMax
	}
	return d
}

// QuotaRetryAt is when to retry after a quota failure: a minute past its
// reset (no sooner than a minute and no later than a day from now), or
// QuotaWait from now when the reset is unknown.
func QuotaRetryAt(p config.RetryPolicy, f Failure, now time.Time) time.Time {
	if f.ResetAt == nil {
		return now.Add(p.QuotaWait)
	}
	at := f.ResetAt.Add(time.Minute)
	if earliest := now.Add(time.Minute); at.Before(earliest) {
		return earliest
	}
	if latest := now.Add(24 * time.Hour); at.After(latest) {
		return latest
	}
	return at
}
