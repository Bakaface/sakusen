package workflow

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestReadRawResult(t *testing.T) {
	cases := []struct {
		name    string
		content *string
		want    *RawResult
	}{
		{name: "missing file", content: nil, want: nil},
		{name: "empty file", content: ptr(""), want: nil},
		{name: "malformed", content: ptr("not json\n{broken\n"), want: nil},
		{name: "no result line", content: ptr(`{"type":"assistant","is_error":true,"result":"x"}` + "\n"), want: nil},
		{
			name: "last result wins",
			content: ptr(`{"type":"result","is_error":true,"subtype":"error_during_execution","result":"Overloaded"}` + "\n" +
				`{"type":"assistant"}` + "\n" +
				`{"type":"result","is_error":false,"subtype":"success","result":"done"}`),
			want: &RawResult{IsError: false, Subtype: "success", Result: "done"},
		},
		{
			name:    "long result line",
			content: ptr(`{"type":"result","is_error":true,"subtype":"x","result":"` + strings.Repeat("a", 200_000) + `"}` + "\n"),
			want:    &RawResult{IsError: true, Subtype: "x", Result: strings.Repeat("a", 200_000)},
		},
		{
			name: "oversized line skipped",
			content: ptr(`{"type":"result","is_error":false,"result":"` + strings.Repeat("a", maxRawLineBytes) + `"}` + "\n" +
				`{"type":"result","is_error":true,"subtype":"y","result":"Overloaded"}`),
			want: &RawResult{IsError: true, Subtype: "y", Result: "Overloaded"},
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "raw.jsonl")
			if tc.content != nil {
				if err := os.WriteFile(path, []byte(*tc.content), 0644); err != nil {
					t.Fatal(err)
				}
			}
			got := readRawResult(path)
			if (got == nil) != (tc.want == nil) || (got != nil && *got != *tc.want) {
				t.Errorf("readRawResult = %+v, want %+v", got, tc.want)
			}
		})
	}
}

func TestExitZeroErrorResult(t *testing.T) {
	cases := []struct {
		name string
		text string
		raw  *RawResult
		want bool
	}{
		{"api error", `API Error: 529 {"type":"error","error":{"type":"overloaded_error"}}`, nil, true},
		{"usage limit", "Claude AI usage limit reached|1767225600", nil, true},
		{"five hour limit", "5-hour limit reached ∙ resets 3pm", nil, true},
		{"hit your limit", "You've hit your limit · resets 3pm (Europe/Berlin)", nil, true},
		{"overloaded", "Overloaded", nil, true},
		{"raw is_error", "all done", &RawResult{IsError: true}, true},
		{"raw success", "all done", &RawResult{}, false},
		{"plain result", "implemented the feature", nil, false},
		{"unanchored mention", "Fixed handling of API Error: 529 responses", nil, false},
		{"too long", "API Error: 529 " + strings.Repeat("x", 1100), nil, false},
		{"empty", "", nil, false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := exitZeroErrorResult(tc.text, tc.raw); got != tc.want {
				t.Errorf("exitZeroErrorResult(%q) = %v, want %v", tc.text, got, tc.want)
			}
		})
	}
}

func ptr(s string) *string { return &s }
