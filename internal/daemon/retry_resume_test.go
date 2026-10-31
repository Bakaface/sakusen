package daemon

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"testing"

	"github.com/google/uuid"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// resumeWorkflowSteps are the steps of resumeWorkflow, in order.
var resumeWorkflowSteps = []string{"plan", "implement", "review", "review-a", "review-b", "split", "wrap"}

// resumeWorkflow has plain steps around a parallel group and a fanout step;
// the last step runs a tmux-mode agent.
func resumeWorkflow() config.WorkflowConfig {
	return config.WorkflowConfig{
		Name: "resumable",
		Steps: []config.StepConfig{
			{Name: "plan", Prompt: "p"},
			{Name: "implement", Prompt: "i"},
			{
				Name: "review",
				Parallel: &config.ParallelConfig{
					Branches: []config.StepConfig{
						{Name: "review-a", Prompt: "a"},
						{Name: "review-b", Prompt: "b"},
					},
				},
			},
			{Name: "split", Fanout: &config.FanoutConfig{From: "implement", Workflow: "child"}},
			{Name: "wrap", Prompt: "w", Agent: "pair"},
		},
	}
}

// newResumeTask primes the resumable workflow and creates a failed task
// stopped at stepIdx with a task_steps row and an open headless chat row
// (resume_count 1) for every step and branch.
func newResumeTask(t *testing.T, stepIdx int) (*Server, *task.Task) {
	t.Helper()
	s, projID := setupServerWithProject(t)
	cfg := &config.Config{
		Workflows: []config.WorkflowConfig{resumeWorkflow()},
		Agents: map[string]config.AgentConfig{
			"claude": {Command: "claude -p"},
			"pair":   {Mode: config.AgentModeTmux, Command: "run-pair"},
		},
	}
	repoRoot := "/tmp/sakusen-test"
	s.projectsMu.Lock()
	s.projects[projID] = &projectContext{
		cfg:                     cfg,
		engine:                  workflow.NewEngine(cfg, s.database, s.notifier, repoRoot),
		repoRoot:                repoRoot,
		tracksFingerprint:       tracksFingerprint(repoRoot),
		globalConfigFingerprint: globalConfigFingerprint(),
		workflowsFingerprint:    workflowsFingerprint(repoRoot),
	}
	s.projectsMu.Unlock()

	tk, err := s.database.CreateTask(projID, "resumable task", "desc", "slug", "resumable", "main", task.StatusFailed, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.database.UpdateTaskStep(tk.ID, stepIdx, cfg.Workflows[0].Steps[stepIdx].Name); err != nil {
		t.Fatal(err)
	}
	for _, name := range resumeWorkflowSteps {
		if err := s.database.CreateTaskStep(tk.ID, name); err != nil {
			t.Fatal(err)
		}
		if err := s.database.RecordHeadlessSession(tk.ID, name, "sess-"+name); err != nil {
			t.Fatal(err)
		}
		if err := s.database.IncrementChatResumeCount(tk.ID, name); err != nil {
			t.Fatal(err)
		}
	}
	return s, tk
}

type retrySnapshot struct {
	status    task.Status
	stepIndex int
	steps     map[string]bool
	chats     []*db.Chat
}

func takeRetrySnapshot(t *testing.T, s *Server, id int64) retrySnapshot {
	t.Helper()
	tk, err := s.database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	rows, err := s.database.GetTaskStepRows(id)
	if err != nil {
		t.Fatal(err)
	}
	steps := make(map[string]bool, len(rows))
	for name := range rows {
		steps[name] = true
	}
	var chats []*db.Chat
	for _, name := range resumeWorkflowSteps {
		chat, err := s.database.GetHeadlessChat(id, name)
		if err != nil {
			t.Fatal(err)
		}
		chats = append(chats, chat)
	}
	return retrySnapshot{status: tk.Status, stepIndex: tk.StepIndex, steps: steps, chats: chats}
}

func retry(t *testing.T, s *Server, req RetryTaskRequest) *Message {
	t.Helper()
	clientConn, serverConn := pipeForHandler(t)
	go s.handleRetryTask(serverConn, req)
	return readOneMessage(t, clientConn)
}

func requireRetryError(t *testing.T, msg *Message, want string) {
	t.Helper()
	if msg.Type != MsgError {
		t.Fatalf("expected MsgError, got %s: %s", msg.Type, string(msg.Payload))
	}
	var resp ErrorResponse
	if err := msg.DecodePayload(&resp); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(resp.Message, want) {
		t.Errorf("error = %q, want it to contain %q", resp.Message, want)
	}
}

func requireRetryOK(t *testing.T, msg *Message) {
	t.Helper()
	if msg.Type != MsgRetryTask {
		t.Fatalf("expected MsgRetryTask, got %s: %s", msg.Type, string(msg.Payload))
	}
}

// requireChatKept asserts the step's headless row still resumes: same
// session, same resume count, not completed.
func requireChatKept(t *testing.T, s *Server, id int64, step string) {
	t.Helper()
	chat, err := s.database.GetHeadlessChat(id, step)
	if err != nil {
		t.Fatal(err)
	}
	if chat == nil {
		t.Fatalf("headless row for %q was deleted, want it kept for resume", step)
	}
	if chat.SessionID != "sess-"+step || chat.ResumeCount != 1 || chat.CompletedAt != nil {
		t.Errorf("headless row for %q = {session %q, resume_count %d, completed %v}, want {sess-%s, 1, nil}",
			step, chat.SessionID, chat.ResumeCount, chat.CompletedAt, step)
	}
}

func requireChatsGone(t *testing.T, s *Server, id int64, steps ...string) {
	t.Helper()
	for _, step := range steps {
		chat, err := s.database.GetHeadlessChat(id, step)
		if err != nil {
			t.Fatal(err)
		}
		if chat != nil {
			t.Errorf("headless row for %q survived, want it deleted so the step starts fresh", step)
		}
	}
}

func requirePendingAt(t *testing.T, s *Server, id int64, stepIdx int) {
	t.Helper()
	tk, err := s.database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	if tk.Status != task.StatusPending || tk.StepIndex != stepIdx {
		t.Errorf("task = {%s, step_index %d}, want {pending, %d}", tk.Status, tk.StepIndex, stepIdx)
	}
}

func TestRetryResumeKeepsStoppedStepSession(t *testing.T) {
	s, tk := newResumeTask(t, 1)

	requireRetryOK(t, retry(t, s, RetryTaskRequest{TaskID: tk.ID, Resume: true}))

	requirePendingAt(t, s, tk.ID, 1)
	requireChatKept(t, s, tk.ID, "implement")
	requireChatKept(t, s, tk.ID, "plan")
	requireChatsGone(t, s, tk.ID, "review", "review-a", "review-b", "split", "wrap")
}

func TestRetryResumeNamingStoppedStep(t *testing.T) {
	s, tk := newResumeTask(t, 1)

	requireRetryOK(t, retry(t, s, RetryTaskRequest{TaskID: tk.ID, StepName: "implement", Resume: true}))

	requirePendingAt(t, s, tk.ID, 1)
	requireChatKept(t, s, tk.ID, "implement")
	requireChatsGone(t, s, tk.ID, "wrap")
}

func TestRetryResumeAtFirstStepKeepsSession(t *testing.T) {
	s, tk := newResumeTask(t, 0)

	requireRetryOK(t, retry(t, s, RetryTaskRequest{TaskID: tk.ID, Resume: true}))

	requirePendingAt(t, s, tk.ID, 0)
	requireChatKept(t, s, tk.ID, "plan")
	requireChatsGone(t, s, tk.ID, "implement", "wrap")
}

func TestRetryResumeRejectedWithoutSideEffects(t *testing.T) {
	tests := []struct {
		name     string
		stepIdx  int
		stepName string
		want     string
	}{
		{"other step", 1, "wrap", `resume retry must target the step the task stopped at ("implement"), got "wrap"`},
		{"earlier step", 1, "plan", `resume retry must target the step the task stopped at ("implement"), got "plan"`},
		{"branch name", 1, "review-a", `resume retry must target the step the task stopped at ("implement"), got "review-a"`},
		{"parallel group", 2, "", `step "review" is a parallel group; resume is not supported for groups`},
		{"fanout step", 3, "", `step "split" is a fanout step; resume is not supported for fanouts`},
		{"tmux step", 4, "", `step "wrap" runs a tmux-mode agent; resume is only supported for headless steps`},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			s, tk := newResumeTask(t, tt.stepIdx)
			before := takeRetrySnapshot(t, s, tk.ID)

			requireRetryError(t, retry(t, s, RetryTaskRequest{TaskID: tk.ID, StepName: tt.stepName, Resume: true}), tt.want)

			if after := takeRetrySnapshot(t, s, tk.ID); !reflect.DeepEqual(before, after) {
				t.Errorf("rejected resume retry changed the task:\nbefore %+v\nafter  %+v", before, after)
			}
		})
	}
}

func TestRetryWithoutResumeStartsFresh(t *testing.T) {
	t.Run("full", func(t *testing.T) {
		s, tk := newResumeTask(t, 1)

		requireRetryOK(t, retry(t, s, RetryTaskRequest{TaskID: tk.ID}))

		requirePendingAt(t, s, tk.ID, 0)
		requireChatsGone(t, s, tk.ID, resumeWorkflowSteps...)
	})
	t.Run("from step", func(t *testing.T) {
		s, tk := newResumeTask(t, 1)

		requireRetryOK(t, retry(t, s, RetryTaskRequest{TaskID: tk.ID, StepName: "implement"}))

		requirePendingAt(t, s, tk.ID, 1)
		requireChatKept(t, s, tk.ID, "plan")
		requireChatsGone(t, s, tk.ID, "implement", "review", "review-a", "review-b", "split", "wrap")
	})
}

// runThroughTask is a failed task on a two-step workflow whose steps run a
// real headless script, stopped at "implement" with an open headless row.
type runThroughTask struct {
	s         *Server
	task      *task.Task
	sessionID string
	callsFile string
	promptDir string
	repoRoot  string
}

// newRunThroughTask records each launch of the agent script as a
// `mode=<fresh|resume> session=<id>` line in callsFile and the prompt it got
// as promptDir/<call number>.
func newRunThroughTask(t *testing.T) *runThroughTask {
	t.Helper()
	if _, err := exec.LookPath("bash"); err != nil {
		t.Skip("bash not available")
	}
	s, projID := setupServerWithProject(t)
	dir := t.TempDir()
	rt := &runThroughTask{
		s:         s,
		sessionID: uuid.NewString(),
		callsFile: filepath.Join(dir, "calls"),
		promptDir: filepath.Join(dir, "prompts"),
	}
	if err := os.Mkdir(rt.promptDir, 0755); err != nil {
		t.Fatal(err)
	}
	script := filepath.Join(dir, "agent.sh")
	body := fmt.Sprintf(`#!/usr/bin/env bash
set -euo pipefail
mode=fresh
if [[ "${1:-}" == "--resume" ]]; then mode=resume; fi
echo "mode=$mode session=${SAKUSEN_SESSION_ID:-}" >> %[1]q
n=$(wc -l < %[1]q | tr -d ' ')
cp "$SAKUSEN_PROMPT_FILE" %[2]q/"$n"
printf ok > "$SAKUSEN_RESULT_FILE"
`, rt.callsFile, rt.promptDir)
	if err := os.WriteFile(script, []byte(body), 0755); err != nil {
		t.Fatal(err)
	}

	cfg := &config.Config{
		OnComplete: "none",
		Workflows: []config.WorkflowConfig{{
			Name: "resumable",
			Steps: []config.StepConfig{
				{Name: "plan", Prompt: "plan the thing"},
				{Name: "implement", Prompt: "implement the thing"},
			},
		}},
		Agents: map[string]config.AgentConfig{"claude": {
			Mode:          "headless",
			Command:       fmt.Sprintf("%q", script),
			ResumeCommand: fmt.Sprintf("%q --resume", script),
		}},
	}
	repoRoot := t.TempDir()
	rt.repoRoot = repoRoot
	s.projectsMu.Lock()
	s.projects[projID] = &projectContext{
		cfg:                     cfg,
		engine:                  workflow.NewEngine(cfg, s.database, s.notifier, repoRoot),
		repoRoot:                repoRoot,
		tracksFingerprint:       tracksFingerprint(repoRoot),
		globalConfigFingerprint: globalConfigFingerprint(),
		workflowsFingerprint:    workflowsFingerprint(repoRoot),
	}
	s.projectsMu.Unlock()

	tk, err := s.database.CreateTask(projID, "resumable task", "desc", "slug", "resumable", "main", task.StatusFailed, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.database.UpdateTaskStep(tk.ID, 1, "implement"); err != nil {
		t.Fatal(err)
	}
	ctx := "planned"
	if err := s.database.CreateTaskStep(tk.ID, "plan"); err != nil {
		t.Fatal(err)
	}
	if err := s.database.CompleteTaskStep(tk.ID, "plan", &ctx, 0); err != nil {
		t.Fatal(err)
	}
	if err := s.database.CreateTaskStep(tk.ID, "implement"); err != nil {
		t.Fatal(err)
	}
	if err := s.database.RecordHeadlessSession(tk.ID, "implement", rt.sessionID); err != nil {
		t.Fatal(err)
	}
	if err := s.database.IncrementChatResumeCount(tk.ID, "implement"); err != nil {
		t.Fatal(err)
	}
	rt.task = tk
	return rt
}

// run executes the task from its current step the way the scheduler does,
// in a scratch working directory.
func (rt *runThroughTask) run(t *testing.T) {
	t.Helper()
	tk, err := rt.s.database.GetTask(rt.task.ID)
	if err != nil {
		t.Fatal(err)
	}
	tk.Worktree = false
	tk.WorktreePath = t.TempDir()
	rt.s.projectsMu.Lock()
	engine := rt.s.projects[tk.ProjectID].engine
	rt.s.projectsMu.Unlock()
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
}

type agentCall struct {
	mode, session, prompt string
}

func (rt *runThroughTask) calls(t *testing.T) []agentCall {
	t.Helper()
	data, err := os.ReadFile(rt.callsFile)
	if err != nil {
		t.Fatal(err)
	}
	var calls []agentCall
	for i, line := range strings.Split(strings.TrimSpace(string(data)), "\n") {
		var c agentCall
		if _, err := fmt.Sscanf(line, "mode=%s session=%s", &c.mode, &c.session); err != nil {
			t.Fatalf("calls line %q: %v", line, err)
		}
		prompt, err := os.ReadFile(filepath.Join(rt.promptDir, strconv.Itoa(i+1)))
		if err != nil {
			t.Fatal(err)
		}
		c.prompt = string(prompt)
		calls = append(calls, c)
	}
	return calls
}

func TestRetryResumeNextRunResumes(t *testing.T) {
	rt := newRunThroughTask(t)

	requireRetryOK(t, retry(t, rt.s, RetryTaskRequest{TaskID: rt.task.ID, Resume: true}))
	requirePendingAt(t, rt.s, rt.task.ID, 1)
	rt.run(t)

	calls := rt.calls(t)
	if len(calls) != 1 {
		t.Fatalf("calls = %+v, want one launch of the stopped-at step", calls)
	}
	c := calls[0]
	if c.mode != "resume" || c.session != rt.sessionID {
		t.Errorf("launch = {mode %s, session %s}, want {resume, %s}", c.mode, c.session, rt.sessionID)
	}
	if !strings.Contains(c.prompt, "Continue the step from where you left off.") || strings.Contains(c.prompt, "implement the thing") {
		t.Errorf("resume prompt = %q, want the continuation prompt", c.prompt)
	}
	chat, err := rt.s.database.GetHeadlessChat(rt.task.ID, "implement")
	if err != nil {
		t.Fatal(err)
	}
	if chat == nil || chat.SessionID != rt.sessionID || chat.ResumeCount != 2 || chat.CompletedAt == nil {
		t.Errorf("headless row = %+v, want session %s, resume_count 2, completed", chat, rt.sessionID)
	}
}

func TestRetryWithoutResumeNextRunStartsFresh(t *testing.T) {
	rt := newRunThroughTask(t)

	requireRetryOK(t, retry(t, rt.s, RetryTaskRequest{TaskID: rt.task.ID, StepName: "implement"}))
	requirePendingAt(t, rt.s, rt.task.ID, 1)
	rt.run(t)

	calls := rt.calls(t)
	if len(calls) != 1 {
		t.Fatalf("calls = %+v, want one launch of the retried step", calls)
	}
	c := calls[0]
	if c.mode != "fresh" || c.session == rt.sessionID {
		t.Errorf("launch = {mode %s, session %s}, want a fresh launch with a new session (old %s)", c.mode, c.session, rt.sessionID)
	}
	if _, err := uuid.Parse(c.session); err != nil {
		t.Errorf("session = %q, want a UUID", c.session)
	}
	if c.prompt != "implement the thing" {
		t.Errorf("fresh prompt = %q, want the full step prompt", c.prompt)
	}
	logPath := workflow.ProjectLogPath(filepath.Join(rt.repoRoot, ".sakusen"), rt.task.ID)
	log, err := os.ReadFile(logPath)
	if err != nil {
		t.Fatal(err)
	}
	if want := "=== Step implement: starting fresh agent session (explicit restart) ==="; !strings.Contains(string(log), want) {
		t.Errorf("task log missing %q:\n%s", want, log)
	}
}
