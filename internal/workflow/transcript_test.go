package workflow

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func transcriptUserLine() string {
	return `{"type":"user","message":{"role":"user","content":"do the thing"}}`
}

func transcriptAssistantLine(t *testing.T, text string, apiError bool) string {
	t.Helper()
	e := map[string]any{
		"type": "assistant",
		"message": map[string]any{
			"role":    "assistant",
			"content": []map[string]any{{"type": "text", "text": text}},
		},
	}
	if apiError {
		e["isApiErrorMessage"] = true
	}
	b, err := json.Marshal(e)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

func TestInspectTranscriptErrorTurn(t *testing.T) {
	overloaded := `API Error: 529 {"type":"error","error":{"type":"overloaded_error"}}`
	tests := []struct {
		name      string
		lines     func(t *testing.T) []string
		noFile    bool
		wantOK    bool
		wantClass FailureClass
	}{
		{
			name: "api error message",
			lines: func(t *testing.T) []string {
				return []string{transcriptUserLine(), transcriptAssistantLine(t, overloaded, true)}
			},
			wantOK:    true,
			wantClass: FailureTransient,
		},
		{
			name: "usage limit",
			lines: func(t *testing.T) []string {
				return []string{transcriptUserLine(), transcriptAssistantLine(t, "5-hour limit reached ∙ resets 3pm", false)}
			},
			wantOK:    true,
			wantClass: FailureQuota,
		},
		{
			name: "normal reply",
			lines: func(t *testing.T) []string {
				return []string{transcriptUserLine(), transcriptAssistantLine(t, "Done: implemented the feature.", false)}
			},
		},
		{
			name: "earlier error then normal final turn",
			lines: func(t *testing.T) []string {
				return []string{
					transcriptUserLine(),
					transcriptAssistantLine(t, overloaded, true),
					transcriptUserLine(),
					transcriptAssistantLine(t, "Recovered and finished.", false),
				}
			},
		},
		{
			name: "prose mentioning rate limit",
			lines: func(t *testing.T) []string {
				return []string{transcriptUserLine(), transcriptAssistantLine(t, "I added a rate limit of 429 requests to the handler.", false)}
			},
		},
		{
			name: "reply quoting error tokens",
			lines: func(t *testing.T) []string {
				return []string{transcriptUserLine(), transcriptAssistantLine(t, "Added retry handling for `overloaded_error` and `rate_limit_error`; also covered ECONNRESET.", false)}
			},
		},
		{
			name:   "missing file",
			noFile: true,
		},
		{
			name: "garbage lines",
			lines: func(t *testing.T) []string {
				return []string{"not json", `{"type":`, "API Error: 529 overloaded_error"}
			},
		},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "t.jsonl")
			if !tt.noFile {
				if err := os.WriteFile(path, []byte(strings.Join(tt.lines(t), "\n")+"\n"), 0644); err != nil {
					t.Fatal(err)
				}
			}
			f, ok := InspectTranscriptErrorTurn(path, time.Now())
			if ok != tt.wantOK {
				t.Fatalf("ok = %v, want %v (failure %+v)", ok, tt.wantOK, f)
			}
			if ok && f.Class != tt.wantClass {
				t.Errorf("class = %q, want %q", f.Class, tt.wantClass)
			}
			if ok && f.Reason == "" {
				t.Error("expected a reason")
			}
		})
	}
}
