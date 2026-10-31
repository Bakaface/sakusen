// Package runner spawns user-configured agent commands. It is the single seam
// between sakusen's execution engine and whatever tool actually runs a step:
// every agent is a shell command (see config.AgentConfig) executed via
// `sh -c` in the task workdir with sakusen's environment contract exported
// (SAKUSEN_PROMPT_FILE, SAKUSEN_RESULT_FILE, SAKUSEN_TASK_ID, ...). The runner
// knows nothing about any specific agent CLI — output parsing, session
// discovery, and turn-end signalling are the agent pipeline's job.
package runner

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

const (
	// OutputLogFileName is the per-workdir raw output capture file for
	// headless agent spawns (stdout + stderr, verbatim). The daemon's
	// noiseFiles list and `sakusen init`'s .gitignore entry reference this
	// exact name.
	OutputLogFileName = ".sakusen-output.log"

	// stopPollInterval is how often to check whether a process has exited during graceful shutdown.
	stopPollInterval = 500 * time.Millisecond

	// stopGracePollAttempts is how many times to poll before force-killing (10 * 500ms = 5s grace period).
	stopGracePollAttempts = 10

	// stopWaitTick is the polling granularity while waiting on exit conditions.
	stopWaitTick = 50 * time.Millisecond

	// drainWaitDelay bounds how long the runner waits for an exited command's
	// output to drain before closing the pipes held by surviving descendants.
	drainWaitDelay = 5 * time.Second

	// stdoutTailLines is how many trailing stdout lines are retained in memory
	// as the crude ResultText fallback for pipelines that never write
	// $SAKUSEN_RESULT_FILE.
	stdoutTailLines = 50
)

// Process represents one headless agent command execution: `sh -c <command>`
// run in WorkDir. The process's stdout is streamed line-by-line to OutputFunc
// (timestamp-prefixed, for logs/TUI) and captured raw — together with stderr —
// into OutputFile.
//
// The agent's final result text is read from ResultFile after exit (the
// command's pipeline is expected to write $SAKUSEN_RESULT_FILE); when the file
// is absent or empty, the tail of captured stdout is used as a crude fallback.
type Process struct {
	TaskID     string
	WorkDir    string
	OutputFile string // raw stdout+stderr capture (OutputLogFileName in WorkDir)
	ResultFile string // where the agent pipeline writes the final result text
	OutputFunc func(lines []string)
	// ActivityFunc, when set, is called for every stdout line (blank ones
	// included) and every stderr write.
	ActivityFunc func()

	command string

	mu         sync.RWMutex
	cmd        *exec.Cmd
	pgid       int
	env        []string
	stdoutTail []string
	exitCode   int
	exited     bool
	exitErr    error

	// terminating is set by whichever of Stop and the exit reaper first
	// claims the group's TERM → grace → KILL sequence; the other defers.
	terminating bool
}

// NewProcess creates a Process that will run the given shell command in
// workDir. resultFile is exported to the command as SAKUSEN_RESULT_FILE by the
// caller (via SetEnv) and read back by ResultText.
func NewProcess(taskID, workDir, command, resultFile string) *Process {
	return &Process{
		TaskID:     taskID,
		WorkDir:    workDir,
		OutputFile: filepath.Join(workDir, OutputLogFileName),
		ResultFile: resultFile,
		command:    command,
		exitCode:   -1,
	}
}

// SetEnv sets environment variables for the child process.
// Must be called before Start. Each entry is "KEY=VALUE".
func (p *Process) SetEnv(env map[string]string) {
	// Start with the current process environment
	p.env = os.Environ()
	for k, v := range env {
		p.env = append(p.env, fmt.Sprintf("%s=%s", k, v))
	}
}

// buildEnv returns the environment for the child process.
func (p *Process) buildEnv() []string {
	base := p.env
	if base == nil {
		base = os.Environ()
	}
	return stripClaudeCode(base)
}

// stripClaudeCode filters CLAUDECODE out of an environment so claude-based
// agent commands spawned from within a Claude Code session don't refuse to
// launch ("cannot launch inside another session"). Harmless for every other
// tool. Shared by Process spawns and RunSync.
func stripClaudeCode(base []string) []string {
	env := make([]string, 0, len(base))
	for _, e := range base {
		if strings.HasPrefix(e, "CLAUDECODE=") {
			continue
		}
		env = append(env, e)
	}
	return env
}

// Start launches the agent command in its own process group, so Stop and
// the exit reaper reach everything it spawns. The process exits when the
// command's pipeline completes.
func (p *Process) Start() error {
	p.cmd = exec.Command("sh", "-c", p.command)
	p.cmd.Dir = p.WorkDir
	p.cmd.Env = p.buildEnv()
	p.cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}

	// Raw output capture for debugging (stdout verbatim + stderr).
	outFile, err := os.Create(p.OutputFile)
	if err != nil {
		return fmt.Errorf("failed to create output file: %w", err)
	}

	// With *os.File pipe ends as Stdout and Stderr, cmd.Wait returns when the
	// leader exits even if a surviving descendant still holds a write end.
	r, w, err := os.Pipe()
	if err != nil {
		_ = outFile.Close()
		return fmt.Errorf("failed to create stdout pipe: %w", err)
	}
	er, ew, err := os.Pipe()
	if err != nil {
		_ = r.Close()
		_ = w.Close()
		_ = outFile.Close()
		return fmt.Errorf("failed to create stderr pipe: %w", err)
	}
	p.cmd.Stdout = w
	p.cmd.Stderr = ew

	if err := p.cmd.Start(); err != nil {
		for _, f := range []*os.File{r, w, er, ew, outFile} {
			_ = f.Close()
		}
		return fmt.Errorf("failed to start agent command: %w", err)
	}
	_ = w.Close()
	_ = ew.Close()

	pid := p.cmd.Process.Pid
	pgid, err := syscall.Getpgid(pid)
	if err != nil {
		pgid = pid
	}
	p.mu.Lock()
	p.pgid = pgid
	p.mu.Unlock()

	readerDone := make(chan struct{})
	go func() {
		defer close(readerDone)
		p.streamOutput(r, outFile)
		_ = r.Close()
	}()
	// Stderr goes to the raw output file for diagnostics.
	stderrDone := make(chan struct{})
	go func() {
		defer close(stderrDone)
		_, _ = io.Copy(activityWriter{w: outFile, activity: p.ActivityFunc}, er)
		_ = er.Close()
	}()
	go p.waitForExit([]*os.File{r, er}, outFile, readerDone, stderrDone)

	return nil
}

// streamOutput reads stdout lines, writes them raw to the output file, keeps a
// bounded tail for the result fallback, and forwards timestamp-prefixed lines
// to OutputFunc.
func (p *Process) streamOutput(stdout io.Reader, rawFile *os.File) {
	scanner := bufio.NewScanner(stdout)
	scanner.Buffer(make([]byte, 0, 1024*1024), 1024*1024) // 1MB buffer for long lines

	linesRead := 0
	rawWriteFailed := false
	for scanner.Scan() {
		line := scanner.Text()
		linesRead++
		if p.ActivityFunc != nil {
			p.ActivityFunc()
		}

		if _, err := rawFile.WriteString(line + "\n"); err != nil && !rawWriteFailed {
			rawWriteFailed = true
			log.Printf("[task %s] failed to write raw output file: %v", p.TaskID, err)
		}

		p.mu.Lock()
		p.stdoutTail = append(p.stdoutTail, line)
		if len(p.stdoutTail) > stdoutTailLines {
			p.stdoutTail = p.stdoutTail[len(p.stdoutTail)-stdoutTailLines:]
		}
		p.mu.Unlock()

		if trimmed := strings.TrimRight(line, " \t"); trimmed != "" && p.OutputFunc != nil {
			p.OutputFunc([]string{fmt.Sprintf("[%s] %s", time.Now().Format("15:04:05"), trimmed)})
		}
	}

	if err := scanner.Err(); err != nil {
		log.Printf("[task %s] stdout scanner error after %d lines: %v", p.TaskID, linesRead, err)
	}
	if linesRead == 0 {
		log.Printf("[task %s] warning: no stdout lines read from agent command", p.TaskID)
	}
}

// activityWriter forwards writes to w and reports each one as activity.
type activityWriter struct {
	w        io.Writer
	activity func()
}

func (a activityWriter) Write(b []byte) (int, error) {
	n, err := a.w.Write(b)
	if a.activity != nil {
		a.activity()
	}
	return n, err
}

// waitForExit reaps the leader, then terminates any group members it left
// behind while waiting (bounded) for stdout and stderr to drain, so the tail
// and ResultText are complete and the group is gone before exited turns true.
func (p *Process) waitForExit(pipes []*os.File, outFile *os.File, readerDone, stderrDone <-chan struct{}) {
	err := p.cmd.Wait()
	reaped := make(chan struct{})
	go func() {
		p.reapGroup()
		close(reaped)
	}()

	drained := make(chan struct{})
	go func() {
		<-readerDone
		<-stderrDone
		close(drained)
	}()
	select {
	case <-drained:
	case <-time.After(drainWaitDelay):
		log.Printf("[task %s] output still open %s after agent exit; closing it", p.TaskID, drainWaitDelay)
		for _, f := range pipes {
			_ = f.Close()
		}
		<-drained
	}
	<-reaped

	if closeErr := outFile.Close(); closeErr != nil {
		log.Printf("[task %s] failed to close raw output file: %v", p.TaskID, closeErr)
	}

	p.mu.Lock()
	defer p.mu.Unlock()

	p.exited = true
	p.exitErr = err

	if err != nil {
		if exitErr, ok := err.(*exec.ExitError); ok {
			p.exitCode = exitErr.ExitCode()
		} else {
			p.exitCode = 1
		}
	} else {
		p.exitCode = 0
	}
}

// claimTermination reports whether the caller may run the group's
// TERM → grace → KILL sequence; only the first caller may.
func (p *Process) claimTermination() bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.terminating {
		return false
	}
	p.terminating = true
	return true
}

// reapGroup terminates group members still alive after the leader exited:
// SIGTERM, the stop grace, then SIGKILL. It leaves the group to Stop when
// Stop is already terminating it.
func (p *Process) reapGroup() {
	if !p.groupAlive() || !p.claimTermination() {
		return
	}
	log.Printf("[task %s] process group %d outlived its leader; terminating it", p.TaskID, p.PGID())
	_ = p.signalProcess(syscall.SIGTERM)
	if p.waitUntil(stopGracePollAttempts*stopPollInterval, func() bool { return !p.groupAlive() }) {
		return
	}
	_ = p.signalProcess(syscall.SIGKILL)
	p.waitUntil(stopPollInterval, func() bool { return !p.groupAlive() })
}

// Stop sends SIGTERM to the process group for graceful shutdown, escalating
// to SIGKILL on the group after the grace period. When the exit reaper is
// already terminating the group, Stop waits for it instead.
func (p *Process) Stop() error {
	p.mu.RLock()
	if p.exited || p.cmd == nil || p.cmd.Process == nil {
		p.mu.RUnlock()
		return nil
	}
	p.mu.RUnlock()

	if !p.claimTermination() {
		p.waitUntil(stopGracePollAttempts*stopPollInterval+drainWaitDelay+stopPollInterval, p.HasExited)
		return nil
	}

	done := func() bool { return p.HasExited() && !p.groupAlive() }
	signal := func(sig syscall.Signal) error {
		if err := p.signalProcess(sig); err != nil && !ignorableSignalErr(err) && !p.HasExited() {
			return err
		}
		return nil
	}

	if err := signal(syscall.SIGTERM); err != nil {
		if killErr := signal(syscall.SIGKILL); killErr != nil {
			return killErr
		}
	} else if p.waitUntil(stopGracePollAttempts*stopPollInterval, done) {
		return nil
	}

	// Still running — force kill
	if !done() {
		if err := signal(syscall.SIGKILL); err != nil {
			return err
		}
	}

	// Brief wait for the exit reaper to finish draining.
	p.waitUntil(drainWaitDelay+stopPollInterval, p.HasExited)
	return nil
}

// ignorableSignalErr reports whether a group signal error means there is
// nothing left to signal: ESRCH (group gone) or EPERM, which darwin returns
// when only zombies remain in the group.
func ignorableSignalErr(err error) bool {
	return errors.Is(err, syscall.ESRCH) || errors.Is(err, syscall.EPERM)
}

// waitUntil polls cond until it holds or d elapses, reporting whether it held.
func (p *Process) waitUntil(d time.Duration, cond func() bool) bool {
	deadline := time.Now().Add(d)
	for {
		if cond() {
			return true
		}
		if !time.Now().Before(deadline) {
			return false
		}
		time.Sleep(stopWaitTick)
	}
}

// GroupSignalTarget returns the kill(2) target for signalling process group
// pgid. It refuses pgid 0 and 1 and our own group, which would signal sakusen
// itself (or every process) instead of the agent.
func GroupSignalTarget(pgid, ownPgrp int) (target int, group bool) {
	if pgid > 1 && pgid != ownPgrp {
		return -pgid, true
	}
	return 0, false
}

// TerminateGroups stops the process groups pgids name: SIGTERM to each, one
// shared stop grace for all of them to exit, then SIGKILL to any group with a
// live member left. A pgid GroupSignalTarget refuses is skipped.
func TerminateGroups(pgids []int) {
	own := syscall.Getpgrp()
	var targets []int
	for _, pgid := range pgids {
		if target, ok := GroupSignalTarget(pgid, own); ok {
			targets = append(targets, target)
			_ = syscall.Kill(target, syscall.SIGTERM)
		}
	}
	deadline := time.Now().Add(stopGracePollAttempts * stopPollInterval)
	for len(targets) > 0 {
		alive := targets[:0]
		for _, target := range targets {
			if syscall.Kill(target, 0) == nil {
				alive = append(alive, target)
			}
		}
		targets = alive
		if len(targets) == 0 {
			return
		}
		if !time.Now().Before(deadline) {
			for _, target := range targets {
				_ = syscall.Kill(target, syscall.SIGKILL)
			}
			return
		}
		time.Sleep(stopWaitTick)
	}
}

// signalProcess sends sig to the agent's process group, or to the leader PID
// alone when the group is not safe to signal.
func (p *Process) signalProcess(sig syscall.Signal) error {
	pid, pgid := p.PID(), p.PGID()
	if pid == 0 {
		return nil
	}
	if target, ok := GroupSignalTarget(pgid, syscall.Getpgrp()); ok {
		return syscall.Kill(target, sig)
	}
	log.Printf("[task %s] warning: not signalling process group (pid %d, pgid %d); signalling the pid only", p.TaskID, pid, pgid)
	return syscall.Kill(pid, sig)
}

// groupAlive reports whether any live member of the agent's process group
// remains. Members run as our user, so EPERM means only zombies are left
// (darwin) and counts as dead.
func (p *Process) groupAlive() bool {
	target, ok := GroupSignalTarget(p.PGID(), syscall.Getpgrp())
	if !ok {
		return false
	}
	return syscall.Kill(target, 0) == nil
}

func (p *Process) IsRunning() bool {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return !p.exited && p.cmd != nil && p.cmd.Process != nil
}

// ExitCode returns the exit code, or -1 if still running
func (p *Process) ExitCode() int {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.exitCode
}

// HasExited returns true if the process has terminated
func (p *Process) HasExited() bool {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.exited
}

// IsSuccess returns true if process exited with code 0
func (p *Process) IsSuccess() bool {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.exited && p.exitCode == 0
}

// ResultText returns the agent's final result text. Only meaningful after the
// process has exited. Reads ResultFile when present and non-empty; otherwise
// falls back to the retained tail of stdout (crude — agent pipelines should
// write $SAKUSEN_RESULT_FILE).
func (p *Process) ResultText() string {
	if p.ResultFile != "" {
		if data, err := os.ReadFile(p.ResultFile); err == nil {
			if text := strings.TrimSpace(string(data)); text != "" {
				return text
			}
		}
	}
	p.mu.RLock()
	defer p.mu.RUnlock()
	return strings.TrimSpace(strings.Join(p.stdoutTail, "\n"))
}

// PID returns the process ID, or 0 if not running
func (p *Process) PID() int {
	p.mu.RLock()
	defer p.mu.RUnlock()
	if p.cmd != nil && p.cmd.Process != nil {
		return p.cmd.Process.Pid
	}
	return 0
}

// PGID returns the process group ID, or 0 if not started.
func (p *Process) PGID() int {
	p.mu.RLock()
	defer p.mu.RUnlock()
	return p.pgid
}

// ProcessStartTime returns the start time `ps` reports for pid. A variable so
// tests can override it; callers pair it with a PID to detect PID reuse.
var ProcessStartTime = processStartTime

// processStartTimeout bounds the ps probe so a wedged ps cannot stall a step
// before its supervision starts, or daemon startup.
const processStartTimeout = 5 * time.Second

func processStartTime(pid int) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), processStartTimeout)
	defer cancel()
	out, err := exec.CommandContext(ctx, "ps", "-o", "lstart=", "-p", strconv.Itoa(pid)).Output()
	if err != nil {
		return "", fmt.Errorf("ps for pid %d: %w", pid, err)
	}
	start := strings.TrimSpace(string(out))
	if start == "" {
		return "", fmt.Errorf("ps for pid %d: empty start time", pid)
	}
	return start, nil
}
