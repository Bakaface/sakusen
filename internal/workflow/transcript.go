package workflow

import (
	"bufio"
	"encoding/json"
	"os"
	"strings"
	"time"
)

// maxTranscriptLineBytes bounds one JSONL transcript entry; a single turn can
// carry large tool results.
const maxTranscriptLineBytes = 16 * 1024 * 1024

type transcriptEntry struct {
	Type              string `json:"type"`
	IsAPIErrorMessage bool   `json:"isApiErrorMessage"`
	Message           struct {
		Content json.RawMessage `json:"content"`
	} `json:"message"`
}

// InspectTranscriptErrorTurn reports whether the last assistant turn of a
// Claude Code JSONL transcript is an API error or usage-limit message rather
// than a real reply. A missing or unreadable transcript, or one with no
// assistant turn, reports false.
func InspectTranscriptErrorTurn(path string, now time.Time) (Failure, bool) {
	f, err := os.Open(path)
	if err != nil {
		return Failure{}, false
	}
	defer func() { _ = f.Close() }()

	var last *transcriptEntry
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 0, 64*1024), maxTranscriptLineBytes)
	for sc.Scan() {
		var e transcriptEntry
		if err := json.Unmarshal(sc.Bytes(), &e); err != nil || e.Type != "assistant" {
			continue
		}
		last = &e
	}
	if last == nil {
		return Failure{}, false
	}

	// Only a turn flagged as an API error, or one that IS a short error
	// message, counts: a real reply may well quote overloaded_error or
	// ECONNRESET, and blocking its advance would stall the task.
	text := assistantText(last.Message.Content)
	if !last.IsAPIErrorMessage && !exitZeroErrorResult(text, nil) {
		return Failure{}, false
	}
	fl := ClassifyFailure(FailureInput{ResultText: text, Now: now})
	if fl.Class == FailureTransient || fl.Class == FailureQuota {
		return fl, true
	}
	if last.IsAPIErrorMessage {
		reason := FirstLine(text)
		if reason == "" {
			reason = "API error message"
		}
		return Failure{Class: FailureTransient, Reason: reason}, true
	}
	return Failure{}, false
}

// assistantText joins the text parts of an assistant message's content, which
// is either a plain string or an array of typed parts.
func assistantText(content json.RawMessage) string {
	var s string
	if err := json.Unmarshal(content, &s); err == nil {
		return s
	}
	var parts []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	if err := json.Unmarshal(content, &parts); err != nil {
		return ""
	}
	var texts []string
	for _, p := range parts {
		if p.Type == "text" && p.Text != "" {
			texts = append(texts, p.Text)
		}
	}
	return strings.Join(texts, "\n")
}
