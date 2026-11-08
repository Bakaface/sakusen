//go:build e2e

package e2e

import (
	"bufio"
	"database/sql"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/client"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/daemon"
	_ "modernc.org/sqlite"
)

// CreateDynamicTask creates a task running the workflow YAML in req through the
// daemon socket; the CLI has no flag for it.
func (e *Env) CreateDynamicTask(req daemon.CreateTaskRequest) *daemon.TaskInfo {
	e.t.Helper()
	c := e.connectDaemon()
	defer c.Close()
	if req.ProjectPath == "" {
		req.ProjectPath = e.ProjectDir
	}
	info, err := c.CreateTaskWithOptions(req)
	if err != nil {
		e.t.Fatalf("create dynamic task: %v", err)
	}
	return info
}

// UpdateDynamicWorkflow replaces a not-started task's workflow YAML through the
// daemon socket.
func (e *Env) UpdateDynamicWorkflow(id int64, yaml string) {
	e.t.Helper()
	c := e.connectDaemon()
	defer c.Close()
	if _, err := c.UpdateTaskWorkflow(id, yaml); err != nil {
		e.t.Fatalf("update dynamic workflow: %v", err)
	}
}

// TryUpdateDynamicWorkflow submits a workflow edit and returns the daemon's error.
func (e *Env) TryUpdateDynamicWorkflow(id int64, yaml string) error {
	e.t.Helper()
	c := e.connectDaemon()
	defer c.Close()
	_, err := c.UpdateTaskWorkflow(id, yaml)
	return err
}

// StoredDynamicWorkflow reads a task's workflow YAML through the daemon socket.
func (e *Env) StoredDynamicWorkflow(id int64) string {
	e.t.Helper()
	c := e.connectDaemon()
	defer c.Close()
	yaml, err := c.GetDynamicWorkflow(id)
	if err != nil {
		e.t.Fatalf("get dynamic workflow: %v", err)
	}
	return yaml
}

// ClearNotBefore lets a pending task start on the next poll.
func (e *Env) ClearNotBefore(id int64) {
	e.t.Helper()
	c := e.connectDaemon()
	defer c.Close()
	if _, err := c.UpdateTaskNotBefore(id, nil); err != nil {
		e.t.Fatalf("clear not_before: %v", err)
	}
}

func (e *Env) connectDaemon() *client.Client {
	e.t.Helper()
	cfg := &config.Config{}
	cfg.SocketPath = filepath.Join(e.XDGDir, "sakusen", "daemon.sock")
	c := client.New(cfg)
	if err := c.Connect(); err != nil {
		e.t.Fatalf("connect to daemon: %v", err)
	}
	return c
}

// Eventually polls cond every 50ms until it returns true or d elapses.
// On timeout, t.Fatalf is called with a message including what and elapsed time.
func (e *Env) Eventually(d time.Duration, what string, cond func() bool) {
	e.t.Helper()
	start := time.Now()
	for {
		if cond() {
			return
		}
		if time.Since(start) >= d {
			if data, err := os.ReadFile(e.daemonLog); err == nil {
				e.t.Logf("daemon log on Eventually timeout (%s):\n%s", e.daemonLog, string(data))
			}
			if data, err := os.ReadFile(e.StubLog); err == nil {
				e.t.Logf("stub log on Eventually timeout (%s):\n%s", e.StubLog, string(data))
			}
			e.t.Fatalf("Eventually(%s): timed out after %s", what, formatElapsed(start))
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
}

// WaitStatus polls sakusen tasks <id> --json until .status == want or d elapses.
func (e *Env) WaitStatus(id int64, want string, d time.Duration) {
	e.t.Helper()
	var last string
	e.Eventually(d, fmt.Sprintf("task %d status=%s", id, want), func() bool {
		s := e.TaskStatus(id)
		last = s
		return s == want
	})
	_ = last
}

// WaitDaemonReady polls for the daemon socket file at socketPath.
func (e *Env) WaitDaemonReady(socketPath string, d time.Duration) {
	e.t.Helper()
	e.Eventually(d, "daemon socket "+socketPath, func() bool {
		_, err := os.Stat(socketPath)
		return err == nil
	})
}

// WaitStub polls StubCalls(purpose) until the count is >= n or d elapses.
func (e *Env) WaitStub(purpose string, n int, d time.Duration) {
	e.t.Helper()
	e.Eventually(d, fmt.Sprintf("stub calls purpose=%s count>=%d", purpose, n), func() bool {
		return len(e.StubCalls(purpose)) >= n
	})
}

// WaitFile polls for path to exist. If path is relative it is joined with ProjectDir.
func (e *Env) WaitFile(path string, d time.Duration) {
	e.t.Helper()
	if !filepath.IsAbs(path) {
		path = filepath.Join(e.ProjectDir, path)
	}
	e.Eventually(d, "file exists "+path, func() bool {
		_, err := os.Stat(path)
		return err == nil
	})
}

// WaitNoFile polls until path does not exist. If path is relative it is joined with ProjectDir.
func (e *Env) WaitNoFile(path string, d time.Duration) {
	e.t.Helper()
	if !filepath.IsAbs(path) {
		path = filepath.Join(e.ProjectDir, path)
	}
	e.Eventually(d, "file absent "+path, func() bool {
		_, err := os.Stat(path)
		return os.IsNotExist(err)
	})
}

// StubCall holds one parsed line from the stub log.
// Format: timestamp \t purpose \t cwd \t step \t env-pairs(|-joined SAKUSEN_*=value)
type StubCall struct {
	Timestamp time.Time
	Purpose   string
	CWD       string
	Step      string
	Env       map[string]string
}

// StubCalls parses e.StubLog and returns entries whose Purpose matches purpose.
// An empty purpose returns all entries.
func (e *Env) StubCalls(purpose string) []StubCall {
	e.t.Helper()
	data, err := os.ReadFile(e.StubLog)
	if err != nil {
		if os.IsNotExist(err) {
			return nil
		}
		e.t.Fatalf("read stub log: %v", err)
	}

	var calls []StubCall
	scanner := bufio.NewScanner(strings.NewReader(string(data)))
	for scanner.Scan() {
		line := scanner.Text()
		if line == "" {
			continue
		}
		parts := strings.SplitN(line, "\t", 5)
		if len(parts) < 4 {
			continue
		}
		ts, _ := time.Parse(time.RFC3339Nano, parts[0])
		p := parts[1]
		cwd := parts[2]
		step := parts[3]
		envMap := map[string]string{}
		if len(parts) == 5 {
			for _, kv := range strings.Split(parts[4], "|") {
				if idx := strings.IndexByte(kv, '='); idx >= 0 {
					envMap[kv[:idx]] = kv[idx+1:]
				}
			}
		}
		call := StubCall{
			Timestamp: ts,
			Purpose:   p,
			CWD:       cwd,
			Step:      step,
			Env:       envMap,
		}
		if purpose == "" || p == purpose {
			calls = append(calls, call)
		}
	}
	return calls
}

// DB opens and returns the sakusen SQLite database for direct queries.
// The caller is responsible for closing it (or rely on t.Cleanup registered here).
func (e *Env) DB() *sql.DB {
	e.t.Helper()
	dbPath := filepath.Join(e.XDGDir, "sakusen", "tasks.db")
	db, err := sql.Open("sqlite", dbPath+"?_pragma=busy_timeout(5000)&_time_format=sqlite&_timezone=UTC")
	if err != nil {
		e.t.Fatalf("open db %s: %v", dbPath, err)
	}
	e.t.Cleanup(func() { _ = db.Close() })
	return db
}

// DBQueryString runs a query that returns a single string value.
// Returns "" on no rows.
func (e *Env) DBQueryString(query string, args ...any) string {
	e.t.Helper()
	db := e.DB()
	row := db.QueryRow(query, args...)
	var val sql.NullString
	if err := row.Scan(&val); err != nil {
		if err == sql.ErrNoRows {
			return ""
		}
		e.t.Fatalf("DBQueryString(%q): %v", query, err)
	}
	return val.String
}

// DBQueryInt runs a query that returns a single integer value.
// Returns 0 on no rows.
func (e *Env) DBQueryInt(query string, args ...any) int64 {
	e.t.Helper()
	db := e.DB()
	row := db.QueryRow(query, args...)
	var val sql.NullInt64
	if err := row.Scan(&val); err != nil {
		if err == sql.ErrNoRows {
			return 0
		}
		e.t.Fatalf("DBQueryInt(%q): %v", query, err)
	}
	return val.Int64
}

// AssertMergedFor asserts that the task's worktree branch was merged into main.
// Heuristic: checks that main has at least one commit beyond the two setup
// commits (`initial` and `add .sakusen.yml`). This handles both fast-forward
// merges (linear history, no merge commit) and `--no-ff` merges (explicit
// merge commit).
func (e *Env) AssertMergedFor(taskID int64) {
	e.t.Helper()

	out := gitInDir(e.ProjectDir, "log", "main", "--oneline")
	lines := strings.Split(strings.TrimSpace(out), "\n")
	if len(lines) < 3 {
		e.t.Errorf("AssertMergedFor(%d): expected at least 3 commits on main (2 setup + 1 task), got %d:\n%s", taskID, len(lines), out)
	}
}

// AssertBranchExists asserts that branch exists in the project repo.
func (e *Env) AssertBranchExists(branch string) {
	e.t.Helper()
	cmd := exec.Command("git", "rev-parse", "--verify", branch)
	cmd.Dir = e.ProjectDir
	if err := cmd.Run(); err != nil {
		e.t.Errorf("AssertBranchExists: branch %q does not exist", branch)
	}
}

// RefuteBranchExists asserts that branch does NOT exist in the project repo.
func (e *Env) RefuteBranchExists(branch string) {
	e.t.Helper()
	cmd := exec.Command("git", "rev-parse", "--verify", branch)
	cmd.Dir = e.ProjectDir
	if cmd.Run() == nil {
		e.t.Errorf("RefuteBranchExists: branch %q exists but should not", branch)
	}
}

// gitInDir runs a git command in dir and returns combined output. Never calls t.Fatal.
func gitInDir(dir string, args ...string) string {
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	out, _ := cmd.CombinedOutput()
	return string(out)
}

// logDaemonOutput logs the daemon output for debugging failed tests.
func (e *Env) logDaemonOutput(t *testing.T) {
	t.Helper()
	data, err := os.ReadFile(e.daemonLog)
	if err != nil {
		t.Logf("daemon log not available: %v", err)
		return
	}
	t.Logf("daemon log (%s):\n%s", e.daemonLog, string(data))
}
