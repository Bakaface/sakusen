package main

import (
	"strings"
	"testing"

	"github.com/spf13/cobra"
)

// projectFreeCommands records, for EVERY command in the tree, whether it runs
// without a .sakusen.yml. A command acting on an existing task by ID must be
// true so it works from inside a task worktree; false is for commands that
// read project config (workflows, routines, tracks scoped to the project).
var projectFreeCommands = map[string]bool{
	"agents":                 false,
	"attach":                 true,
	"attach-branch":          true,
	"backfill-context":       true,
	"cleanup":                true,
	"continue":               true,
	"create":                 false,
	"daemon":                 true,
	"daemon install":         true,
	"daemon start":           true,
	"daemon status":          true,
	"daemon stop":            true,
	"daemon uninstall":       true,
	"delete":                 true,
	"depends-on":             true,
	"depends-on add":         true,
	"depends-on list":        true,
	"depends-on rm":          true,
	"detach":                 true,
	"edit":                   true,
	"init":                   true,
	"logs":                   true,
	"mcp":                    true,
	"projects":               true,
	"projects list":          true,
	"projects remove":        true,
	"publish-items":          true,
	"retry":                  true,
	"retry-merge":            true,
	"revert":                 true,
	"routines":               false,
	"routines list":          false,
	"routines pause":         false,
	"routines resume":        false,
	"routines run":           false,
	"routines runs":          false,
	"routines show":          false,
	"start":                  true,
	"step-context":           true,
	"stop":                   true,
	"tasks":                  true,
	"tracks":                 false,
	"tracks create":          false,
	"tracks list":            false,
	"tracks set-context":     false,
	"tracks set-description": false,
	"tracks show":            false,
	"tui":                    true,
	"validate":               true,
	"version":                true,
	"wait":                   true,
	"wait-for-tasks":         true,
}

// cobraGenerated are commands cobra adds itself rather than ones registered
// in this package.
var cobraGenerated = map[string]bool{
	"help":             true,
	"completion":       true,
	"__complete":       true,
	"__completeNoDesc": true,
}

func walkCommands(cmd *cobra.Command, prefix string, visit func(path string)) {
	for _, sub := range cmd.Commands() {
		if prefix == "" && cobraGenerated[sub.Name()] {
			continue
		}
		path := strings.TrimSpace(prefix + " " + sub.Name())
		visit(path)
		walkCommands(sub, path, visit)
	}
}

// TestProjectFreeCommands_EveryCommandHasDecision fails when a command is
// added without an explicit entry in projectFreeCommands.
func TestProjectFreeCommands_EveryCommandHasDecision(t *testing.T) {
	seen := map[string]bool{}
	walkCommands(rootCmd, "", func(path string) {
		seen[path] = true
		if _, ok := projectFreeCommands[path]; !ok {
			t.Errorf("command %q has no entry in projectFreeCommands: decide whether it needs a .sakusen.yml (task-id commands must not)", path)
		}
	})
	for path := range projectFreeCommands {
		if !seen[path] {
			t.Errorf("projectFreeCommands lists %q, which is not a registered command", path)
		}
	}
}

// TestPersistentPreRun_WithoutProjectConfig runs the root pre-run hook from a
// directory with no .sakusen.yml for every command and checks it matches the
// recorded decision.
func TestPersistentPreRun_WithoutProjectConfig(t *testing.T) {
	root := t.TempDir()
	t.Setenv("HOME", root)
	t.Setenv("XDG_CONFIG_HOME", root)
	t.Chdir(root)

	for path, allowed := range projectFreeCommands {
		args := strings.Fields(path)
		cmd, _, err := rootCmd.Find(args)
		if err != nil || cmd.Name() != args[len(args)-1] {
			t.Fatalf("command %q not found: %v", path, err)
		}
		err = rootCmd.PersistentPreRunE(cmd, nil)
		if allowed {
			if err != nil {
				t.Errorf("%q without .sakusen.yml: %v", path, err)
			}
			continue
		}
		if err == nil || !strings.Contains(err.Error(), "no .sakusen.yml found") {
			t.Errorf("%q without .sakusen.yml: want project-required error, got %v", path, err)
		}
	}
}
