package main

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"text/tabwriter"
	"time"

	"github.com/Bakaface/sakusen/internal/action"
	"github.com/Bakaface/sakusen/internal/client"
	"github.com/Bakaface/sakusen/internal/daemon"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/spf13/cobra"
)

var tasksCmd = &cobra.Command{
	Use:               "tasks [task_id]",
	Short:             "List all tasks or show task detail",
	Args:              cobra.MaximumNArgs(1),
	ValidArgsFunction: completeTaskIDs(),
	RunE: func(cmd *cobra.Command, args []string) error {
		jsonOut, _ := cmd.Flags().GetBool("json")
		routineID, _ := cmd.Flags().GetInt64("routine-id")
		if len(args) == 1 {
			return showTaskDetail(args[0], jsonOut)
		}

		c := client.New(cfg)
		if err := c.Connect(); err != nil {
			return listTasksFromDB(jsonOut, routineID)
		}
		defer c.Close()

		tasks, err := c.ListTasks()
		if err != nil {
			return fmt.Errorf("failed to list tasks: %w", err)
		}

		if routineID != 0 {
			filtered := tasks[:0]
			for _, t := range tasks {
				if t.PeriodicID != nil && *t.PeriodicID == routineID {
					filtered = append(filtered, t)
				}
			}
			tasks = filtered
		}

		if jsonOut {
			return writeJSON(os.Stdout, tasks)
		}

		if len(tasks) == 0 {
			fmt.Println("No tasks found. Create tasks with 'sakusen create' or via the TUI.")
			return nil
		}

		rows := make([]taskTableRow, len(tasks))
		for i, t := range tasks {
			title := t.Title
			if title == "" {
				title = truncateStr(t.Input, 50)
			}
			step := t.CurrentStep
			if step == "" {
				step = "-"
			}
			rows[i] = taskTableRow{id: t.ID, status: t.Status, step: step, title: title}
		}
		printTaskTable(rows)

		return nil
	},
}

func writeJSON(w *os.File, v any) error {
	enc := json.NewEncoder(w)
	enc.SetIndent("", "  ")
	return enc.Encode(v)
}

func listTasksFromDB(jsonOut bool, routineID int64) error {
	dbPath := cfg.GetDatabasePath("")
	database, err := db.Open(dbPath)
	if err != nil {
		return fmt.Errorf("failed to open database: %w", err)
	}
	defer func() { _ = database.Close() }()

	tasks, err := database.GetAllTasks()
	if err != nil {
		return fmt.Errorf("failed to get tasks: %w", err)
	}

	if routineID != 0 {
		filtered := tasks[:0]
		for _, t := range tasks {
			if t.PeriodicID != nil && *t.PeriodicID == routineID {
				filtered = append(filtered, t)
			}
		}
		tasks = filtered
	}

	if jsonOut {
		return writeJSON(os.Stdout, tasks)
	}

	if len(tasks) == 0 {
		fmt.Println("No tasks found. Create tasks with 'sakusen create' or via the TUI.")
		return nil
	}

	rows := make([]taskTableRow, len(tasks))
	for i, t := range tasks {
		title := t.Title
		if title == "" {
			title = truncateStr(t.Input, 50)
		}
		step := t.CurrentStep
		if step == "" {
			step = "-"
		}
		rows[i] = taskTableRow{id: t.ID, status: string(t.Status), step: step, title: title}
	}
	printTaskTable(rows)
	return nil
}

func showTaskDetail(idStr string, jsonOut bool) error {
	taskID, err := strconv.ParseInt(idStr, 10, 64)
	if err != nil {
		return fmt.Errorf("invalid task ID: %s", idStr)
	}

	c := client.New(cfg)
	if err := c.Connect(); err != nil {
		return showTaskDetailFromDB(taskID, jsonOut)
	}
	defer c.Close()

	t, err := c.GetTask(taskID)
	if err != nil {
		return fmt.Errorf("failed to get task: %w", err)
	}

	if jsonOut {
		return writeJSON(os.Stdout, t)
	}
	printTaskDetail(t)
	return nil
}

func showTaskDetailFromDB(taskID int64, jsonOut bool) error {
	dbPath := cfg.GetDatabasePath("")
	database, err := db.Open(dbPath)
	if err != nil {
		return fmt.Errorf("failed to open database: %w", err)
	}
	defer func() { _ = database.Close() }()

	t, err := database.GetTask(taskID)
	if err != nil {
		return fmt.Errorf("failed to get task: %w", err)
	}

	info := daemon.TaskInfoFromTask(t)
	if proj, err := database.GetProject(t.ProjectID); err == nil {
		info.ProjectName = proj.Name
		info.ProjectPath = proj.Path
	}
	if jsonOut {
		return writeJSON(os.Stdout, &info)
	}
	printTaskDetail(&info)
	return nil
}

func printTaskDetail(t *daemon.TaskInfo) {
	fmt.Printf("Task #%d\n", t.ID)
	fmt.Printf("  Title:       %s\n", t.Title)
	fmt.Printf("  Status:      %s\n", t.Status)
	fmt.Printf("  Slug:        %s\n", t.Slug)
	if t.ProjectName != "" {
		fmt.Printf("  Project:     %s\n", t.ProjectName)
	}
	if t.Branch != "" {
		fmt.Printf("  Branch:      %s\n", t.Branch)
	}
	if t.BranchName != "" {
		fmt.Printf("  Branch tmpl: %s\n", t.BranchName)
	}
	if t.CurrentStep != "" {
		fmt.Printf("  Step:        %s (index %d)\n", t.CurrentStep, t.StepIndex)
	}
	if t.Track != "" {
		fmt.Printf("  Track:       %s\n", t.Track)
	} else if t.TrackID != nil {
		// DB-only fallback path (TaskInfoFromTask) carries the ID only.
		fmt.Printf("  Track:       #%d\n", *t.TrackID)
	}
	if !t.Worktree {
		fmt.Printf("  Worktree:    off (runs in current directory)\n")
	} else if t.WorktreePath != "" {
		fmt.Printf("  Worktree:    %s\n", t.WorktreePath)
	}
	if t.Workdir != "" {
		fmt.Printf("  Workdir:     %s\n", t.Workdir)
	}
	if len(t.BlockedBy) > 0 {
		fmt.Printf("  Blocked by:  %v\n", t.BlockedBy)
	}
	if t.NotBefore != nil {
		fmt.Printf("  Not before:  %s\n", t.NotBefore.Local().Format(time.RFC3339))
	}
	if len(t.Commits) > 0 {
		fmt.Printf("  Commits:     %v\n", t.Commits)
	}
	if t.ErrorMessage != "" {
		fmt.Printf("  Error:       %s\n", t.ErrorMessage)
	}
	if t.VerifyNote != "" {
		lines := strings.Split(t.VerifyNote, "\n")
		fmt.Printf("  Verify:      %s\n", lines[0])
		for _, l := range lines[1:] {
			fmt.Printf("               %s\n", l)
		}
	}
	fmt.Printf("  Created:     %s\n", t.CreatedAt.Local().Format(time.RFC3339))
	if t.StartedAt != nil {
		fmt.Printf("  Started:     %s\n", t.StartedAt.Local().Format(time.RFC3339))
	}
	if t.CompletedAt != nil {
		fmt.Printf("  Completed:   %s\n", t.CompletedAt.Local().Format(time.RFC3339))
	}
	fmt.Printf("\n  Input:\n    %s\n", t.Input)
}

var startCmd = &cobra.Command{
	Use:               "start <task_id>",
	Short:             "Manually start an agent for a task",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusPending),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}

		c := client.New(cfg)
		if err := c.Connect(); err != nil {
			return fmt.Errorf("failed to connect to daemon: %w", err)
		}
		defer c.Close()

		if err := c.StartAgent(taskID); err != nil {
			return fmt.Errorf("failed to start agent: %w", err)
		}

		fmt.Printf("Agent started for task #%d\n", taskID)
		return nil
	},
}

var listCmd = &cobra.Command{
	Use:     "agents",
	Aliases: []string{"list"},
	Short:   "List all running agents",
	RunE: func(cmd *cobra.Command, args []string) error {
		c := client.New(cfg)
		if err := c.Connect(); err != nil {
			return fmt.Errorf("failed to connect to daemon: %w", err)
		}
		defer c.Close()

		agents, err := c.ListAgents()
		if err != nil {
			return fmt.Errorf("failed to list agents: %w", err)
		}

		jsonOut, _ := cmd.Flags().GetBool("json")
		if jsonOut {
			return writeJSON(os.Stdout, agents)
		}

		if len(agents) == 0 {
			fmt.Println("No agents running")
			return nil
		}

		w := tabwriter.NewWriter(os.Stdout, 0, 0, 2, ' ', 0)
		fmt.Fprintln(w, "ID\tTASK\tDESCRIPTION\tSTATE\tDURATION")
		fmt.Fprintln(w, "--\t----\t-----------\t-----\t--------")

		for _, agent := range agents {
			duration := time.Since(agent.StartedAt).Round(time.Second)
			fmt.Fprintf(w, "%s\t#%d\t%s\t%s\t%s\n",
				agent.ID,
				agent.TaskID,
				truncateStr(agent.Input, 40),
				agent.State,
				duration,
			)
		}
		w.Flush()

		return nil
	},
}

var stopCmd = &cobra.Command{
	Use:               "stop <task_id>",
	Short:             "Stop a running task",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusRunning),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunStop(actx, action.StopArgs{ID: taskID})
		})
	},
}

var retryCmd = &cobra.Command{
	Use:               "retry <task_id>",
	Short:             "Retry a failed task",
	Long:              "Retry a task. By default the workflow restarts from the first step. Pass --from-step <name> to restart at a specific step while preserving completed work from earlier steps. Pass --resume to re-run the step the task stopped at by resuming its recorded headless agent session (--from-step must then be empty or that step; parallel groups, fanout steps and tmux steps are rejected).",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusFailed, task.StatusMergeFailed),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		fromStep, _ := cmd.Flags().GetString("from-step")
		resume, _ := cmd.Flags().GetBool("resume")
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunRetry(actx, action.RetryArgs{ID: taskID, FromStep: fromStep, Resume: resume})
		})
	},
}

var retryMergeCmd = &cobra.Command{
	Use:               "retry-merge <task_id>",
	Short:             "Retry only the merge of a merge-failed task",
	Long:              "Re-run finalization (verify, merge, summarize, cleanup) for a merge-failed task without re-running any workflow step. A repeat failure leaves the task merge-failed with the new error.",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusMergeFailed),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunRetryMerge(actx, action.RetryMergeArgs{ID: taskID})
		})
	},
}

var revertCmd = &cobra.Command{
	Use:               "revert <task_id>",
	Short:             "Revert all commits made by a task",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusCompleted),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunRevert(actx, action.RevertArgs{ID: taskID})
		})
	},
}

var continueCmd = &cobra.Command{
	Use:               "continue <task_id>",
	Short:             "Continue a task (awaiting-approval, completed, failed, or merge-failed)",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusAwaitingApproval, task.StatusTmux, task.StatusCompleted, task.StatusFailed, task.StatusMergeFailed),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		workflow, _ := cmd.Flags().GetString("workflow")
		prompt, _ := cmd.Flags().GetString("prompt")
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunContinue(actx, action.ContinueArgs{ID: taskID, Workflow: workflow, Prompt: prompt})
		})
	},
}

var logsCmd = &cobra.Command{
	Use:               "logs <task_id>",
	Short:             "Show logs for a task",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		tail, _ := cmd.Flags().GetInt("tail")
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunLogs(actx, action.LogsArgs{ID: taskID, Tail: tail})
		})
	},
}

var cleanupCmd = &cobra.Command{
	Use:               "cleanup [task_id]",
	Short:             "Remove worktrees for completed/failed tasks",
	Args:              cobra.MaximumNArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusCompleted, task.StatusFailed),
	RunE: func(cmd *cobra.Command, args []string) error {
		var taskID int64
		if len(args) == 1 {
			id, err := strconv.ParseInt(args[0], 10, 64)
			if err != nil {
				return fmt.Errorf("invalid task ID: %s", args[0])
			}
			taskID = id
		}
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunCleanup(actx, action.CleanupArgs{TaskID: taskID})
		})
	},
}

var detachCmd = &cobra.Command{
	Use:   "detach <task_id>",
	Short: "Detach worktree branch so it can be checked out elsewhere",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunDetach(actx, action.DetachArgs{ID: taskID})
		})
	},
}

var attachBranchCmd = &cobra.Command{
	Use:   "attach-branch <task_id>",
	Short: "Reattach branch to worktree after detach",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID, err := strconv.ParseInt(args[0], 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", args[0])
		}
		return runAction(cmd, func(actx action.Ctx) (action.Result, error) {
			return action.RunAttachBranch(actx, action.AttachBranchArgs{ID: taskID})
		})
	},
}

var attachCmd = &cobra.Command{
	Use:               "attach <task_id>",
	Short:             "Attach to a task's tmux session",
	Args:              cobra.ExactArgs(1),
	ValidArgsFunction: completeTaskIDs(task.StatusRunning, task.StatusTmux),
	RunE: func(cmd *cobra.Command, args []string) error {
		taskID := args[0]
		id, err := strconv.ParseInt(taskID, 10, 64)
		if err != nil {
			return fmt.Errorf("invalid task ID: %s", taskID)
		}

		if !tmux.IsAvailable() {
			return fmt.Errorf("tmux is not installed or not in PATH")
		}

		// The session is named after the TASK's project, which is not
		// necessarily cwd's — a task created under a nested .sakusen.yml, or
		// attached to from a sibling project, resolves to a different project
		// row. Ask the daemon for the task's own project and fall back to cwd's
		// only when it can't answer.
		c := client.New(cfg)
		projectName := cfg.Project.Name
		taskStatus := ""
		slug := ""
		if info, err := c.GetTask(id); err == nil {
			if info.ProjectName != "" {
				projectName = info.ProjectName
			}
			taskStatus = info.Status
			slug = info.Slug
		}

		session := tmux.FindSession(projectName, taskID, slug, "")
		if !session.Exists() {
			// A tmux task with no session is hibernated (or lost its session
			// some other way): ask the daemon to bring it back rather than
			// making the user work out why attach failed. The daemon replies
			// once the session exists.
			if task.Status(taskStatus) != task.StatusTmux {
				return fmt.Errorf("no tmux session found for task #%s", taskID)
			}
			if err := c.WakeTask(id); err != nil {
				return fmt.Errorf("failed to wake tmux session for task #%s: %w", taskID, err)
			}
		}

		insideTmux := tmux.IsInsideTmux()
		attach := attachCommandFor(session.Name, insideTmux)
		attach.Stdin = os.Stdin
		attach.Stdout = os.Stdout
		attach.Stderr = os.Stderr
		err = attach.Run()
		if err != nil && insideTmux {
			return fmt.Errorf("failed to switch to tmux session for task #%s: %w", taskID, err)
		}
		return err
	},
}

// attachCommandFor picks how to reach a task's session. tmux refuses to nest
// attach-session inside a client, so a caller already in tmux switches its
// client instead.
func attachCommandFor(sessionName string, insideTmux bool) *exec.Cmd {
	if insideTmux {
		return tmux.SwitchClientCommand(sessionName)
	}
	return tmux.AttachCommand(sessionName)
}
