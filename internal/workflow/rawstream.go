package workflow

import (
	"bufio"
	"encoding/json"
	"os"
	"regexp"
	"strings"
)

// maxErrorResultBytes bounds the result text an exit-0 step may have and still
// be read as an error message; anything longer is real output.
const maxErrorResultBytes = 1024

// errorResultPatterns match a result that IS an error message, from its
// first character, unlike the classifier's patterns, which find one anywhere.
var errorResultPatterns = []*regexp.Regexp{
	regexp.MustCompile(`^API Error`),
	regexp.MustCompile(`(?i)^(?:claude(?: ai)? )?usage limit reached`),
	regexp.MustCompile(`(?i)^5-hour limit reached`),
	regexp.MustCompile(`(?i)^you['’]ve hit your limit`),
	regexp.MustCompile(`^Overloaded\b`),
}

// maxRawLineBytes bounds one raw-stream event; the file is written by a
// user-configured formatter, so a longer line is skipped, never buffered.
const maxRawLineBytes = 16 * 1024 * 1024

// readRawResult returns the last "type":"result" event of a raw JSON-lines
// stream, or nil when the file is missing, empty or holds none.
func readRawResult(path string) *RawResult {
	f, err := os.Open(path)
	if err != nil {
		return nil
	}
	defer func() { _ = f.Close() }()

	var last *RawResult
	var line []byte
	tooLong := false
	r := bufio.NewReaderSize(f, 64*1024)
	for {
		chunk, isPrefix, err := r.ReadLine()
		if !tooLong {
			if len(line)+len(chunk) > maxRawLineBytes {
				tooLong, line = true, line[:0]
			} else {
				line = append(line, chunk...)
			}
		}
		if !isPrefix {
			if !tooLong {
				if res := parseRawResultLine(line); res != nil {
					last = res
				}
			}
			line, tooLong = line[:0], false
		}
		if err != nil {
			return last
		}
	}
}

func parseRawResultLine(line []byte) *RawResult {
	var ev struct {
		Type    string `json:"type"`
		IsError bool   `json:"is_error"`
		Subtype string `json:"subtype"`
		Result  string `json:"result"`
	}
	if err := json.Unmarshal(line, &ev); err != nil || ev.Type != "result" {
		return nil
	}
	return &RawResult{IsError: ev.IsError, Subtype: ev.Subtype, Result: ev.Result}
}

// exitZeroErrorResult reports whether a step that exited 0 actually returned
// an error: the raw stream flags it, or the whole (short) result is an API or
// usage-limit error message.
func exitZeroErrorResult(resultText string, raw *RawResult) bool {
	if raw != nil && raw.IsError {
		return true
	}
	text := strings.TrimSpace(resultText)
	if text == "" || len(text) > maxErrorResultBytes {
		return false
	}
	for _, re := range errorResultPatterns {
		if re.MatchString(text) {
			return true
		}
	}
	return false
}
