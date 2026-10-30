package main

import (
	"strings"
	"testing"
)

// TestPersistentPreRun_TaskIDCommandsWithoutProjectConfig runs the root
// pre-run hook from a directory with no .sakusen.yml: task-id commands that
// only touch the global DB pass, project-scoped ones are still rejected.
func TestPersistentPreRun_TaskIDCommandsWithoutProjectConfig(t *testing.T) {
	root := t.TempDir()
	t.Setenv("HOME", root)
	t.Setenv("XDG_CONFIG_HOME", root)
	t.Chdir(root)

	allowed := [][]string{
		{"step-context"},
		{"publish-items"},
		{"wait-for-tasks"},
		{"tasks"},
		{"edit"},
		{"depends-on", "add"},
		{"depends-on", "rm"},
		{"depends-on", "list"},
	}
	for _, path := range allowed {
		cmd, _, err := rootCmd.Find(path)
		if err != nil || cmd.Name() != path[len(path)-1] {
			t.Fatalf("command %v not found: %v", path, err)
		}
		if err := rootCmd.PersistentPreRunE(cmd, nil); err != nil {
			t.Errorf("%v without .sakusen.yml: %v", path, err)
		}
	}

	required := [][]string{
		{"create"},
		{"tracks", "list"},
		{"routines", "list"},
	}
	for _, path := range required {
		cmd, _, err := rootCmd.Find(path)
		if err != nil || cmd.Name() != path[len(path)-1] {
			t.Fatalf("command %v not found: %v", path, err)
		}
		err = rootCmd.PersistentPreRunE(cmd, nil)
		if err == nil || !strings.Contains(err.Error(), "no .sakusen.yml found") {
			t.Errorf("%v without .sakusen.yml: want project-required error, got %v", path, err)
		}
	}
}
