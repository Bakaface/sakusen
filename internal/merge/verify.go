package merge

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"syscall"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

// ErrVerifyFailed is returned (wrapped) when Config.VerifyCommand exits
// non-zero or times out, unless Config.MergeOnVerifyFailure. The merge is not
// attempted.
var ErrVerifyFailed = errors.New("verify command failed")

const (
	// maxVerifyLogBytes caps the output tail written to the task log.
	maxVerifyLogBytes = 16 << 10
	// maxVerifyDetailBytes caps the output tail carried in the returned error,
	// which becomes the task's failure reason.
	maxVerifyDetailBytes = 2 << 10
	// maxVerifySalientBytes caps the salient-lines block that leads the
	// returned error.
	maxVerifySalientBytes = 2 << 10
	// maxVerifyOutputBytes caps the output kept in memory and in verify.log
	// for one run.
	maxVerifyOutputBytes = 50 << 20
	// verifyWaitDelay bounds how long Wait blocks on inherited pipes after the
	// process group was killed.
	verifyWaitDelay = 5 * time.Second

	failContextLines   = 5
	failPrecedingLines = 3
	panicContextLines  = 4
	raceContextLines   = 4
)

// verifyOutcome is the result of one verify of the current task tip.
type verifyOutcome struct {
	command  string
	failed   bool // failed or timed out on every attempt
	reason   string
	attempts int
	salient  string // salient lines of the last failed run
	logPath  string
}

// verify runs Config.VerifyCommand in the task worktree, re-running a failed
// (not timed-out) run up to Config.VerifyRetries more times on the same tip.
// It returns a nil outcome when no command is configured. A final failure is
// an error unless Config.MergeOnVerifyFailure, in which case it is reported
// in the outcome; an interruption is always an error.
func (c *Coordinator) verify(ctx context.Context, t *task.Task, logf LogFunc) (*verifyOutcome, error) {
	command := c.cfg.VerifyCommand
	if command == "" {
		return nil, nil //nolint:nilnil // nil outcome means verify did not run
	}
	total := 1 + max(c.cfg.VerifyRetries, 0)
	attemptSuffix := func(attempt int) string {
		if total == 1 {
			return ""
		}
		return fmt.Sprintf(" (attempt %d/%d)", attempt, total)
	}

	var output, reason, logPath, lastFailedOutput, lastFailedLog string
	attempts := 0
	for attempt := 1; attempt <= total; attempt++ {
		attempts = attempt
		logf("Running verify command: %s%s", command, attemptSuffix(attempt))

		var err error
		var timedOut bool
		output, timedOut, err = c.runVerifyAttempt(ctx, t.WorktreePath, command)
		if err == nil {
			c.writeVerifyLog(t, attempt, total, command, output, "passed", logf)
			if attempt > 1 {
				logf("Verify command passed on attempt %d/%d", attempt, total)
			} else {
				logf("Verify command passed")
			}
			return &verifyOutcome{
				command:  command,
				reason:   reason,
				attempts: attempt,
				salient:  salientVerifyLines(lastFailedOutput),
				logPath:  lastFailedLog,
			}, nil
		}
		if ctx.Err() != nil {
			c.writeVerifyLog(t, attempt, total, command, output, "interrupted", logf)
			return nil, fmt.Errorf("verify command interrupted: %w", ctx.Err())
		}

		var exitErr *exec.ExitError
		switch {
		case timedOut:
			reason = fmt.Sprintf("timed out after %s", c.cfg.VerifyTimeout)
		case errors.As(err, &exitErr):
			reason = fmt.Sprintf("exited with code %d", exitErr.ExitCode())
		default:
			reason = err.Error()
		}
		logPath = c.writeVerifyLog(t, attempt, total, command, output, reason, logf)
		lastFailedOutput, lastFailedLog = output, logPath
		if timedOut || attempt == total {
			break
		}
		logf("Verify command %s%s; retrying on the same tip", reason, attemptSuffix(attempt))
		if logPath != "" {
			logf("Full verify output: %s", logPath)
		}
	}

	if tail := outputTail(output, maxVerifyLogBytes); tail != "" {
		logf("Verify command output (tail):\n%s", tail)
	}
	if logPath != "" {
		logf("Full verify output: %s", logPath)
	}
	logf("Verify command %s%s", reason, attemptsSuffix(attempts))

	if c.cfg.MergeOnVerifyFailure {
		logf("Verify command failed; merging anyway (non-blocking verify)")
		return &verifyOutcome{
			command:  command,
			failed:   true,
			reason:   reason,
			attempts: attempts,
			salient:  salientVerifyLines(output),
			logPath:  logPath,
		}, nil
	}
	return nil, fmt.Errorf("%w: %s", ErrVerifyFailed, verifyFailureDetail(command, reason, attempts, output, logPath))
}

// runVerifyAttempt runs one verify attempt under its own VerifyTimeout and
// reports whether that timeout fired.
func (c *Coordinator) runVerifyAttempt(ctx context.Context, dir, command string) (string, bool, error) {
	runCtx := ctx
	if c.cfg.VerifyTimeout > 0 {
		var cancel context.CancelFunc
		runCtx, cancel = context.WithTimeout(ctx, c.cfg.VerifyTimeout)
		defer cancel()
	}
	output, err := runVerifyCommand(runCtx, dir, command)
	return output, err != nil && errors.Is(runCtx.Err(), context.DeadlineExceeded), err
}

func attemptsSuffix(attempts int) string {
	if attempts > 1 {
		return fmt.Sprintf(" after %d attempts", attempts)
	}
	return ""
}

// writeVerifyLog appends one attempt's full output to the task's verify.log
// and returns its path, or "" when no log dir is configured or the write
// failed. It never fails the verify.
func (c *Coordinator) writeVerifyLog(t *task.Task, attempt, total int, command, output, outcome string, logf LogFunc) string {
	if c.cfg.TaskLogsDir == nil {
		return ""
	}
	dir := c.cfg.TaskLogsDir(t.ID)
	if dir == "" {
		return ""
	}
	path := filepath.Join(dir, "verify.log")

	tip := "unknown"
	if hash, err := c.repo.GetLastCommitHash(t.WorktreePath); err == nil && hash != "" {
		tip = hash[:min(len(hash), 12)]
	}
	var b strings.Builder
	fmt.Fprintf(&b, "=== verify attempt %d/%d %s tip %s : %s ===\n",
		attempt, total, time.Now().Format(time.RFC3339), tip, command)
	b.WriteString(output)
	if output != "" && !strings.HasSuffix(output, "\n") {
		b.WriteByte('\n')
	}
	fmt.Fprintf(&b, "=== verify attempt %d/%d: %s ===\n", attempt, total, outcome)

	err := os.MkdirAll(dir, 0755)
	if err == nil {
		var f *os.File
		f, err = os.OpenFile(path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0644)
		if err == nil {
			_, err = f.WriteString(b.String())
			if cerr := f.Close(); err == nil {
				err = cerr
			}
		}
	}
	if err != nil {
		logf("Warning: could not write verify log: %v", err)
		return ""
	}
	return path
}

// verifyFailureDetail builds the failure reason: the command and outcome,
// the verify.log path, the salient failure lines, then the output tail.
func verifyFailureDetail(command, reason string, attempts int, output, logPath string) string {
	detail := fmt.Sprintf("`%s` %s%s", command, reason, attemptsSuffix(attempts))
	if logPath != "" {
		detail += "\nFull output: " + logPath
	}
	if salient := salientVerifyLines(output); salient != "" {
		detail += "\nFailures:\n" + salient
	}
	if tail := outputTail(output, maxVerifyDetailBytes); tail != "" {
		detail += "\nOutput tail:\n" + tail
	}
	return detail
}

var (
	testFileLineRe = regexp.MustCompile(`_test\.go:\d+:`)
	// taskPrefixRe matches the "[<task>] " prefix that mise and similar task
	// runners put on every line when running several tasks at once.
	taskPrefixRe = regexp.MustCompile(`^\[[^\]\s]+\] `)
)

// salientVerifyLines extracts the lines that identify what failed — go test
// `--- FAIL:` lines with their assertion messages, panics, data races and
// `FAIL\t<pkg>` summaries — deduplicated and capped at
// maxVerifySalientBytes. It returns "" when there are none.
func salientVerifyLines(output string) string {
	lines := strings.Split(output, "\n")
	for i, l := range lines {
		lines[i] = strings.TrimRight(l, "\r")
	}
	body := func(l string) string { return taskPrefixRe.ReplaceAllLiteralString(l, "") }
	isFail := func(l string) bool { return strings.HasPrefix(strings.TrimLeft(body(l), " \t"), "--- FAIL:") }
	isPanic := func(l string) bool { return strings.HasPrefix(strings.TrimSpace(body(l)), "panic:") }
	isRace := func(l string) bool { return strings.Contains(l, "WARNING: DATA RACE") }
	isPkgFail := func(l string) bool { return strings.HasPrefix(body(l), "FAIL\t") }
	isMarker := func(l string) bool { return isFail(l) || isPanic(l) || isRace(l) || isPkgFail(l) }

	var picked []string
	seen := map[string]bool{}
	add := func(l string) {
		if !seen[l] {
			seen[l] = true
			picked = append(picked, l)
		}
	}
	for i, l := range lines {
		switch {
		case isFail(l):
			// In -v output the assertion precedes the FAIL line.
			start := i
			for start > 0 && i-start < failPrecedingLines && testFileLineRe.MatchString(lines[start-1]) && !isMarker(lines[start-1]) {
				start--
			}
			for _, p := range lines[start:i] {
				add(p)
			}
			add(l)
			for j := i + 1; j < len(lines) && j <= i+failContextLines; j++ {
				n := lines[j]
				if b := body(n); b == "" || (b[0] != ' ' && b[0] != '\t') || isMarker(n) {
					break
				}
				add(n)
			}
		case isPanic(l), isRace(l):
			add(l)
			limit := panicContextLines
			if !isPanic(l) {
				limit = raceContextLines
			}
			for j, taken := i+1, 0; j < len(lines) && taken < limit; j++ {
				n := lines[j]
				if strings.TrimSpace(body(n)) == "" {
					continue
				}
				if isMarker(n) {
					break
				}
				add(n)
				taken++
			}
		case isPkgFail(l):
			add(l)
		}
	}
	if len(picked) == 0 {
		return ""
	}

	var b strings.Builder
	for i, l := range picked {
		if b.Len()+len(l)+1 > maxVerifySalientBytes {
			fmt.Fprintf(&b, "... (%d more salient lines)", len(picked)-i)
			break
		}
		b.WriteString(l)
		b.WriteByte('\n')
	}
	return strings.TrimRight(b.String(), "\n")
}

// runVerifyCommand runs command via `sh -c` in dir and returns its combined
// output, capped at maxVerifyOutputBytes. The command runs in its own process
// group so a timeout kills everything it spawned, not just the shell.
func runVerifyCommand(ctx context.Context, dir, command string) (string, error) {
	cmd := exec.CommandContext(ctx, "sh", "-c", command)
	cmd.Dir = dir
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.Cancel = func() error {
		return syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL)
	}
	cmd.WaitDelay = verifyWaitDelay

	out := &cappedWriter{max: maxVerifyOutputBytes}
	cmd.Stdout = out
	cmd.Stderr = out
	err := cmd.Run()
	return out.String(), err
}

// cappedWriter keeps the first max bytes written and counts the rest.
type cappedWriter struct {
	buf     []byte
	max     int
	dropped int64
}

func (w *cappedWriter) Write(p []byte) (int, error) {
	room := w.max - len(w.buf)
	if room >= len(p) {
		w.buf = append(w.buf, p...)
		return len(p), nil
	}
	if room > 0 {
		w.buf = append(w.buf, p[:room]...)
	}
	w.dropped += int64(len(p) - max(room, 0))
	return len(p), nil
}

func (w *cappedWriter) String() string {
	if w.dropped == 0 {
		return string(w.buf)
	}
	s := string(w.buf)
	if !strings.HasSuffix(s, "\n") {
		s += "\n"
	}
	return s + fmt.Sprintf("... (output truncated: %d bytes over the %d MB cap)\n", w.dropped, maxVerifyOutputBytes>>20)
}

// outputTail returns at most maxBytes from the end of s, starting at a line
// boundary when one is available.
func outputTail(s string, maxBytes int) string {
	s = strings.TrimSpace(s)
	if len(s) <= maxBytes {
		return s
	}
	s = s[len(s)-maxBytes:]
	if i := strings.IndexByte(s, '\n'); i >= 0 && i < len(s)-1 {
		s = s[i+1:]
	}
	return "... (truncated)\n" + s
}
