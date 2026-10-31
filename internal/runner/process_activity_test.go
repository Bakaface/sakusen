// Run with: go test -tags integration ./internal/runner/
//go:build integration

package runner

import (
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestProcessActivityFunc(t *testing.T) {
	tests := []struct {
		name    string
		command string
		raw     string
	}{
		{"blank stdout line", `echo`, "\n"},
		{"stderr only", `printf 'oops' >&2`, "oops"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			workDir := t.TempDir()
			proc := NewProcess("test", workDir, tt.command, filepath.Join(workDir, "result.txt"))
			var activity, output atomic.Int32
			proc.ActivityFunc = func() { activity.Add(1) }
			proc.OutputFunc = func([]string) { output.Add(1) }

			if err := proc.Start(); err != nil {
				t.Fatalf("start: %v", err)
			}
			waitExit(t, proc, 10*time.Second)

			if activity.Load() == 0 {
				t.Error("ActivityFunc never fired")
			}
			if output.Load() != 0 {
				t.Errorf("OutputFunc fired %d times, want none", output.Load())
			}
			data, err := os.ReadFile(proc.OutputFile)
			if err != nil {
				t.Fatal(err)
			}
			if !strings.Contains(string(data), tt.raw) {
				t.Errorf("raw capture = %q, want it to contain %q", data, tt.raw)
			}
		})
	}
}
