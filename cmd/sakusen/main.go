package main

import (
	"fmt"
	"os"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/spf13/cobra"
)

var cfg *config.Config

var noProjectRequired = map[string]bool{
	"init":             true,
	"help":             true,
	"completion":       true,
	"__complete":       true,
	"__completeNoDesc": true,
	"status":           true,
	"validate":         true,
	"mcp":              true,
	"backfill-context": true,
	"version":          true,
	// Task-id commands: they act on a task through the daemon / global DB,
	// so they also work from a task worktree, where .sakusen.yml is absent.
	"tasks":          true,
	"edit":           true,
	"delete":         true,
	"start":          true,
	"stop":           true,
	"retry":          true,
	"retry-merge":    true,
	"revert":         true,
	"continue":       true,
	"logs":           true,
	"cleanup":        true,
	"attach":         true,
	"detach":         true,
	"attach-branch":  true,
	"step-context":   true,
	"publish-items":  true,
	"wait":           true,
	"wait-for-tasks": true,
}

var rootCmd = &cobra.Command{
	Use:   "sakusen",
	Short: "Sakusen orchestrates coding agents",
	Long: `Sakusen orchestrates user-configured coding agents (Claude Code,
opencode, or any CLI wrapped in a shell command) to work through tasks
systematically. It runs tasks through configurable multi-step workflows in
dedicated git worktrees, and provides real-time monitoring via TUI.`,
	PersistentPreRunE: func(cmd *cobra.Command, args []string) error {
		var err error
		cfg, err = config.Load()
		if err != nil {
			// The validate command surfaces config errors itself, so don't
			// bubble them up generically here.
			if cmd.Name() == "validate" {
				return nil
			}
			return fmt.Errorf("failed to load config: %w", err)
		}

		if isSubcommandOf(cmd, "daemon") || isSubcommandOf(cmd, "projects") || isSubcommandOf(cmd, "depends-on") || cmd.Name() == "tui" {
			return nil
		}

		if !noProjectRequired[cmd.Name()] && !cfg.ProjectConfigFound {
			return fmt.Errorf("no .sakusen.yml found — run 'sakusen init' first")
		}

		return nil
	},
}

// isSubcommandOf reports whether cmd is the named command or one of its
// subcommands.
func isSubcommandOf(cmd *cobra.Command, name string) bool {
	for p := cmd; p != nil; p = p.Parent() {
		if p.Name() == name {
			return true
		}
	}
	return false
}

func init() {
	tuiCmd.Flags().BoolP("global", "g", false, "Show tasks from all projects")
	logsCmd.Flags().IntP("tail", "n", 0, "Show only the last N lines")
	tasksCmd.Flags().BoolP("json", "j", false, "Output as JSON")
	tasksCmd.Flags().Int64("routine-id", 0, "Only show tasks created by the given routine")
	listCmd.Flags().BoolP("json", "j", false, "Output as JSON")
	validateCmd.Flags().Bool("file-only", false, "Validate the single file without merging the global tier or resolving agent references")
	validateCmd.Flags().String("workflow", "", "Dry-run a dynamic workflow file against the current project's merged config")

	daemonCmd.AddCommand(daemonStartCmd)
	daemonCmd.AddCommand(daemonStopCmd)
	daemonCmd.AddCommand(daemonStatusCmd)
	daemonCmd.AddCommand(daemonInstallCmd)
	daemonCmd.AddCommand(daemonUninstallCmd)

	rootCmd.AddCommand(daemonCmd)
	rootCmd.AddCommand(tuiCmd)
	rootCmd.AddCommand(initCmd)
	createCmd.Flags().StringP("priority", "p", "", "Task priority (low, medium, high, urgent)")
	createCmd.Flags().StringP("branch", "b", "", "Custom branch name template")
	createCmd.Flags().StringP("workflow", "w", "", "Workflow to use")
	createCmd.Flags().StringP("title", "t", "", "Skip AI title generation; use this title directly")
	createCmd.Flags().String("slug", "", "Skip AI slug generation; use this slug directly")
	createCmd.Flags().Bool("no-worktree", false, "Run task in current directory without creating a worktree")
	createCmd.Flags().String("workdir", "", "Subdirectory of the task's checkout where agents and tmux sessions start (overrides the workflow's workdir pin)")
	createCmd.Flags().String("target", "", "Target branch to branch from and merge into (overrides git.base_branch)")
	createCmd.Flags().String("checkout", "", "Check out an existing branch instead of creating a new one")
	createCmd.Flags().String("track", "", "Attach the task to a track (slug or numeric ID)")
	createCmd.Flags().String("not-before", "", "Keep the task pending until this time (RFC3339, e.g. 2026-01-02T15:04:05+02:00)")
	editCmd.Flags().StringP("title", "t", "", "New title")
	editCmd.Flags().StringP("input", "i", "", "New task input")
	editCmd.Flags().StringP("context", "c", "", "New context")
	editCmd.Flags().StringP("priority", "p", "", "New priority (low, medium, high, urgent)")
	deleteCmd.Flags().BoolP("yes", "y", false, "Skip confirmation prompt")
	continueCmd.Flags().StringP("workflow", "w", "", "Workflow to continue with (resets a terminal task)")
	continueCmd.Flags().String("prompt", "", "Optional follow-up prompt passed when continuing with a workflow")
	retryCmd.Flags().String("from-step", "", "Restart from this workflow step (preserves earlier steps' captured context)")
	retryCmd.Flags().Bool("resume", false, "Resume the stopped-at step's recorded headless agent session instead of starting fresh")
	stepContextCmd.Flags().String("step", "", "Workflow step name whose captured context should be printed")
	stepContextCmd.Flags().Bool("all", false, "Print every completed step's context as a JSON object ({step_name: context})")

	rootCmd.AddCommand(tasksCmd)
	rootCmd.AddCommand(startCmd)
	rootCmd.AddCommand(listCmd)
	rootCmd.AddCommand(stopCmd)
	rootCmd.AddCommand(retryCmd)
	rootCmd.AddCommand(retryMergeCmd)
	rootCmd.AddCommand(revertCmd)
	rootCmd.AddCommand(continueCmd)
	rootCmd.AddCommand(logsCmd)
	rootCmd.AddCommand(stepContextCmd)
	rootCmd.AddCommand(cleanupCmd)
	rootCmd.AddCommand(attachCmd)
	rootCmd.AddCommand(createCmd)
	rootCmd.AddCommand(editCmd)
	rootCmd.AddCommand(deleteCmd)
	rootCmd.AddCommand(detachCmd)
	rootCmd.AddCommand(attachBranchCmd)
	rootCmd.AddCommand(validateCmd)
	rootCmd.AddCommand(mcpCmd)
	rootCmd.AddCommand(backfillContextCmd)
	rootCmd.AddCommand(versionCmd)

	dependsOnCmd.AddCommand(dependsOnAddCmd)
	dependsOnCmd.AddCommand(dependsOnRmCmd)
	dependsOnCmd.AddCommand(dependsOnListCmd)
	rootCmd.AddCommand(dependsOnCmd)

	tracksCreateCmd.Flags().String("parent", "", "Parent track (slug or numeric ID)")
	tracksCreateCmd.Flags().Bool("global", false, "Create a global track (attachable from any project)")
	tracksCreateCmd.Flags().StringP("workflow", "w", "", "Workflow to run for tasks attached to this track")
	tracksCreateCmd.Flags().StringP("context", "c", "", "Initial context seed")
	tracksCreateCmd.Flags().String("description", "", "Stable one-liner describing the track's purpose (primes track selection)")
	tracksListCmd.Flags().BoolP("json", "j", false, "Output as JSON")
	tracksShowCmd.Flags().BoolP("json", "j", false, "Output as JSON")
	tracksSetContextCmd.Flags().Bool("append", false, "Append to the existing context instead of replacing it")
	tracksCmd.AddCommand(tracksCreateCmd)
	tracksCmd.AddCommand(tracksListCmd)
	tracksCmd.AddCommand(tracksShowCmd)
	tracksCmd.AddCommand(tracksSetContextCmd)
	tracksCmd.AddCommand(tracksSetDescriptionCmd)
	rootCmd.AddCommand(tracksCmd)
}

func main() {
	if err := rootCmd.Execute(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
