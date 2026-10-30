package daemon

import (
	"reflect"
	"strings"
	"testing"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// resumeWorkflowSteps are the steps of resumeWorkflow, in order.
var resumeWorkflowSteps = []string{"plan", "implement", "review", "review-a", "review-b", "split", "wrap"}

// resumeWorkflow has plain steps around a parallel group and a fanout step.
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
			{Name: "wrap", Prompt: "w"},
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
		Agents:    map[string]config.AgentConfig{"claude": {Command: "claude -p"}},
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
