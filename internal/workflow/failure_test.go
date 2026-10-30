package workflow

import (
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
)

func mustLoadLocation(t *testing.T, name string) *time.Location {
	t.Helper()
	loc, err := time.LoadLocation(name)
	if err != nil {
		t.Fatalf("LoadLocation(%q): %v", name, err)
	}
	return loc
}

func TestClassifyFailure(t *testing.T) {
	berlin := mustLoadLocation(t, "Europe/Berlin")
	newYork := mustLoadLocation(t, "America/New_York")
	now := time.Date(2026, 10, 30, 10, 0, 0, 0, berlin)
	at := func(loc *time.Location, day, hour, minute int) *time.Time {
		tm := time.Date(2026, 10, day, hour, minute, 0, 0, loc)
		return &tm
	}
	epoch := time.Unix(1793440800, 0)

	tests := []struct {
		name    string
		in      FailureInput
		class   FailureClass
		resetAt *time.Time
	}{
		// Transient.
		{
			name:  "529 overloaded_error",
			in:    FailureInput{ExitCode: 1, ResultText: `API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}`},
			class: FailureTransient,
		},
		{
			name:  "bare Overloaded line",
			in:    FailureInput{ExitCode: 1, LogTail: "some output\nOverloaded\n"},
			class: FailureTransient,
		},
		{
			name:  "API Error 429",
			in:    FailureInput{ExitCode: 1, LogTail: "API Error: 429 Too Many Requests"},
			class: FailureTransient,
		},
		{
			name:  "rate_limit_error",
			in:    FailureInput{ExitCode: 1, ResultText: `{"type":"error","error":{"type":"rate_limit_error"}}`},
			class: FailureTransient,
		},
		{
			name:  "Too Many Requests",
			in:    FailureInput{ExitCode: 1, LogTail: "HTTP/1.1 Too Many Requests"},
			class: FailureTransient,
		},
		{
			name:  "500 api_error",
			in:    FailureInput{ExitCode: 1, ResultText: `API Error: 500 {"type":"error","error":{"type":"api_error","message":"Internal server error"}}`},
			class: FailureTransient,
		},
		{
			name:  "502 Bad Gateway",
			in:    FailureInput{ExitCode: 1, LogTail: "upstream returned 502 Bad Gateway"},
			class: FailureTransient,
		},
		{
			name:  "503 Service Unavailable",
			in:    FailureInput{ExitCode: 1, LogTail: "503 Service Unavailable"},
			class: FailureTransient,
		},
		{
			name:  "504 Gateway Timeout",
			in:    FailureInput{ExitCode: 1, LogTail: "504 Gateway Time-out"},
			class: FailureTransient,
		},
		{
			name:  "ECONNRESET",
			in:    FailureInput{ExitCode: 1, LogTail: "Error: read ECONNRESET"},
			class: FailureTransient,
		},
		{
			name:  "ETIMEDOUT",
			in:    FailureInput{ExitCode: 1, LogTail: "connect ETIMEDOUT 1.2.3.4:443"},
			class: FailureTransient,
		},
		{
			name:  "socket hang up",
			in:    FailureInput{ExitCode: 1, LogTail: "Error: socket hang up"},
			class: FailureTransient,
		},
		{
			name:  "fetch failed",
			in:    FailureInput{ExitCode: 1, LogTail: "TypeError: fetch failed"},
			class: FailureTransient,
		},
		{
			name:  "Connection error",
			in:    FailureInput{ExitCode: 1, LogTail: "Connection error."},
			class: FailureTransient,
		},
		{
			name:  "Request timed out",
			in:    FailureInput{ExitCode: 1, LogTail: "Request timed out."},
			class: FailureTransient,
		},
		{
			name:  "raw result is scanned",
			in:    FailureInput{ExitCode: 1, Raw: &RawResult{IsError: true, Subtype: "error_during_execution", Result: "API Error: 503 upstream"}},
			class: FailureTransient,
		},
		// Quota.
		{
			name:    "epoch reset",
			in:      FailureInput{ExitCode: 1, ResultText: "Claude AI usage limit reached|1793440800", Now: now},
			class:   FailureQuota,
			resetAt: &epoch,
		},
		{
			name:    "local clock reset",
			in:      FailureInput{ExitCode: 1, ResultText: "5-hour limit reached ∙ resets 3pm", Now: now},
			class:   FailureQuota,
			resetAt: at(berlin, 30, 15, 0),
		},
		{
			name:    "zoned clock reset",
			in:      FailureInput{ExitCode: 1, ResultText: "You've hit your limit · resets 3pm (Europe/Berlin)", Now: now},
			class:   FailureQuota,
			resetAt: at(berlin, 30, 15, 0),
		},
		{
			name:    "other zone with minutes",
			in:      FailureInput{ExitCode: 1, ResultText: "You've hit your limit · resets 3:30pm (America/New_York)", Now: now},
			class:   FailureQuota,
			resetAt: at(newYork, 30, 15, 30),
		},
		{
			name:    "past time rolls to tomorrow",
			in:      FailureInput{ExitCode: 1, ResultText: "5-hour limit reached ∙ resets 9am", Now: now},
			class:   FailureQuota,
			resetAt: at(berlin, 31, 9, 0),
		},
		{
			name:  "unknown zone",
			in:    FailureInput{ExitCode: 1, ResultText: "You've hit your limit · resets 3pm (Mars/Olympus)", Now: now},
			class: FailureQuota,
		},
		{
			name:  "unparseable reset",
			in:    FailureInput{ExitCode: 1, ResultText: "5-hour limit reached ∙ resets soon", Now: now},
			class: FailureQuota,
		},
		{
			name:  "spend limit",
			in:    FailureInput{ExitCode: 1, LogTail: "You have reached your spend limit for this month", Now: now},
			class: FailureQuota,
		},
		// Permanent.
		{
			name:  "plain exit 1",
			in:    FailureInput{ExitCode: 1, LogTail: "panic: nil pointer dereference"},
			class: FailurePermanent,
		},
		{
			name:  "credit balance",
			in:    FailureInput{ExitCode: 1, ResultText: "Credit balance is too low"},
			class: FailurePermanent,
		},
		{
			name:  "timed out",
			in:    FailureInput{ExitCode: -1, LogTail: "API Error: 529 overloaded_error", TimedOut: true},
			class: FailurePermanent,
		},
		{
			name:  "rate limit in prose",
			in:    FailureInput{ExitCode: 1, LogTail: "I added a rate limit to the handler and a 429 response."},
			class: FailurePermanent,
		},
		{
			name:  "429 in code",
			in:    FailureInput{ExitCode: 1, LogTail: "\tif resp.StatusCode == 429 {\n\t\treturn errRateLimited\n\t}"},
			class: FailurePermanent,
		},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got := ClassifyFailure(tt.in)
			if got.Class != tt.class {
				t.Fatalf("Class = %q, want %q (reason %q)", got.Class, tt.class, got.Reason)
			}
			if got.Class != FailurePermanent && got.Reason == "" {
				t.Errorf("Reason is empty")
			}
			switch {
			case tt.resetAt == nil && got.ResetAt != nil:
				t.Errorf("ResetAt = %v, want nil", *got.ResetAt)
			case tt.resetAt != nil && got.ResetAt == nil:
				t.Errorf("ResetAt = nil, want %v", *tt.resetAt)
			case tt.resetAt != nil && !got.ResetAt.Equal(*tt.resetAt):
				t.Errorf("ResetAt = %v, want %v", *got.ResetAt, *tt.resetAt)
			}
		})
	}
}

func TestClassifyFailureReasonIsMatchedLineCapped(t *testing.T) {
	long := "API Error: 529 " + strings.Repeat("x", 500)
	got := ClassifyFailure(FailureInput{ExitCode: 1, LogTail: "first line\n  " + long + "\nlast"})
	if got.Class != FailureTransient {
		t.Fatalf("Class = %q, want transient", got.Class)
	}
	if len(got.Reason) != maxFailureReasonBytes || got.Reason[:14] != "API Error: 529" {
		t.Errorf("Reason = %q (len %d)", got.Reason, len(got.Reason))
	}
}

func TestNextRetryDelay(t *testing.T) {
	p := config.DefaultRetryPolicy()
	fixed := func(v float64) func() float64 { return func() float64 { return v } }

	for attempt, want := range map[int]time.Duration{
		0: 30 * time.Second,
		1: 30 * time.Second,
		2: 60 * time.Second,
		3: 120 * time.Second,
	} {
		if got := NextRetryDelay(p, attempt, fixed(0.5)); got != want {
			t.Errorf("attempt %d: got %v, want %v", attempt, got, want)
		}
	}

	for _, attempt := range []int{20, 100, 1 << 30} {
		if got := NextRetryDelay(p, attempt, fixed(0.5)); got != p.BackoffMax {
			t.Errorf("attempt %d: got %v, want cap %v", attempt, got, p.BackoffMax)
		}
		if got := NextRetryDelay(p, attempt, fixed(0)); got != p.BackoffMax*8/10 {
			t.Errorf("attempt %d rnd 0: got %v, want %v", attempt, got, p.BackoffMax*8/10)
		}
		if got := NextRetryDelay(p, attempt, fixed(1)); got != p.BackoffMax {
			t.Errorf("attempt %d rnd 1: got %v, want cap %v", attempt, got, p.BackoffMax)
		}
	}

	if got, want := NextRetryDelay(p, 2, fixed(0)), 48*time.Second; got != want {
		t.Errorf("rnd 0: got %v, want %v", got, want)
	}
	if got, want := NextRetryDelay(p, 2, fixed(1)), 72*time.Second; got != want {
		t.Errorf("rnd 1: got %v, want %v", got, want)
	}
}

func TestQuotaRetryAt(t *testing.T) {
	p := config.DefaultRetryPolicy()
	now := time.Date(2026, 10, 30, 10, 0, 0, 0, time.UTC)
	ptr := func(tm time.Time) *time.Time { return &tm }

	tests := []struct {
		name    string
		resetAt *time.Time
		want    time.Time
	}{
		{"parsed reset", ptr(now.Add(2 * time.Hour)), now.Add(2*time.Hour + time.Minute)},
		{"capped at 24h", ptr(now.Add(48 * time.Hour)), now.Add(24 * time.Hour)},
		{"past reset", ptr(now.Add(-time.Hour)), now.Add(time.Minute)},
		{"unknown reset", nil, now.Add(p.QuotaWait)},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got := QuotaRetryAt(p, Failure{Class: FailureQuota, ResetAt: tt.resetAt}, now)
			if !got.Equal(tt.want) {
				t.Errorf("got %v, want %v", got, tt.want)
			}
		})
	}
}
