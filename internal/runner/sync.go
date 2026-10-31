package runner

import (
	"bytes"
	"context"
	"fmt"
	"log"
	"os"
	"os/exec"
	"strings"
	"syscall"
)

// RunSync executes a shell command synchronously (`sh -c command`) with stdin
// piped and returns its stdout. Used for utility LLM calls (the configured
// `summarizer:` command: chat summarization, title generation,
// backfill-context) and agent helper commands (chat_log_command).
//
// env entries are added on top of the current process environment; CLAUDECODE
// is stripped so claude-based commands work when sakusen itself runs inside a
// Claude Code session.
func RunSync(ctx context.Context, command, workDir string, env map[string]string, stdin string) (string, error) {
	cmd := exec.CommandContext(ctx, "sh", "-c", command)
	runInOwnGroup(cmd)
	if workDir != "" {
		cmd.Dir = workDir
	}

	merged := stripClaudeCode(os.Environ())
	for k, v := range env {
		merged = append(merged, fmt.Sprintf("%s=%s", k, v))
	}
	cmd.Env = merged

	if stdin != "" {
		cmd.Stdin = strings.NewReader(stdin)
	}

	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr

	if err := cmd.Run(); err != nil {
		// Some tools print user-facing errors to stdout rather than stderr, so
		// surface both streams for diagnosis.
		return "", fmt.Errorf("command failed: %w (stdout: %s, stderr: %s)", err, truncateForError(stdout.String()), truncateForError(stderr.String()))
	}

	return stdout.String(), nil
}

// runInOwnGroup starts cmd in its own process group so cancelling its
// context SIGKILLs everything it spawned, and bounds how long Wait lingers on
// pipes a survivor still holds.
func runInOwnGroup(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.Cancel = func() error {
		if target, ok := GroupSignalTarget(cmd.Process.Pid, syscall.Getpgrp()); ok {
			return syscall.Kill(target, syscall.SIGKILL)
		}
		log.Printf("warning: not signalling process group (pid %d); signalling the pid only", cmd.Process.Pid)
		return cmd.Process.Kill()
	}
	cmd.WaitDelay = drainWaitDelay
}

// truncateForError clips a string to a sensible length for inclusion in error
// messages so a multi-megabyte dump cannot drown a log line.
func truncateForError(s string) string {
	const maxLen = 500
	s = strings.TrimSpace(s)
	if len(s) <= maxLen {
		return s
	}
	return s[:maxLen] + fmt.Sprintf("... (truncated, %d total bytes)", len(s))
}
