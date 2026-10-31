package workflow

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// fakeAgentResult is one scripted return value for a fakeAgentRunner call.
type fakeAgentResult struct {
	exitCode   int
	resultText string
	outputTail string
	err        error

	// delay holds the call open for this long before returning, so parallel
	// tests can force branches to overlap.
	delay time.Duration
	// block holds the call open until the context is cancelled, then returns
	// ctx.Err(). Used to prove `require: all` cancels the surviving siblings.
	block bool
	// chatOutput, when non-empty, is written to the spawn's log path in the
	// exact region layout runHeadlessAgent produces, so summarize_chat tests
	// have something for stepAgentOutput to slice.
	chatOutput string
	// onRun, when set, is called with the task the engine handed the runner,
	// so tests can make an agent write into the worktree it was given.
	onRun func(t *task.Task)
}

// fakeAgentCall records the inputs a single runHeadlessStep invocation was
// made with, so tests can assert on what the engine actually handed the
// runner (e.g. that a later step's resolved prompt contains an earlier
// step's captured context).
type fakeAgentCall struct {
	stepName string
	prompt   string
	agent    config.AgentConfig
	env      map[string]string
	spawn    headlessSpawn
	// startedAt/finishedAt bracket the call so concurrency tests can assert
	// that two branches actually overlapped rather than ran back to back.
	startedAt  time.Time
	finishedAt time.Time
	// worktreePath is the t.WorktreePath the call was made with.
	worktreePath string
}

// fakeAgentRunner is the AGENT-RUNNER seam's test double (see agentRunner in
// step.go): it satisfies the agentRunner interface without spawning a real
// claude subprocess. Results are scripted per step name as a FIFO queue —
// each call to runHeadlessStep for a given step pops the next queued result
// for that step name (falling back to a zero-value success result once the
// queue is exhausted, so tests that don't care about a step's exact call
// count don't need to over-script it).
type fakeAgentRunner struct {
	mu      sync.Mutex
	results map[string][]fakeAgentResult
	calls   []fakeAgentCall
}

func newFakeAgentRunner() *fakeAgentRunner {
	return &fakeAgentRunner{results: make(map[string][]fakeAgentResult)}
}

// script queues a result to be returned by the next runHeadlessStep call for
// stepName.
func (f *fakeAgentRunner) script(stepName string, r fakeAgentResult) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.results[stepName] = append(f.results[stepName], r)
}

// runHeadlessStep records the call, then honours the scripted delay/blocking
// OUTSIDE the mutex — parallel branches must be able to run concurrently, so
// the lock only ever covers bookkeeping.
func (f *fakeAgentRunner) runHeadlessStep(ctx context.Context, e *Engine, t *task.Task, step config.StepConfig, agent config.AgentConfig, prompt string, envVars map[string]string, outputFn func([]string), spawn headlessSpawn) (int, string, string, error) {
	envCopy := make(map[string]string, len(envVars))
	for k, v := range envVars {
		envCopy[k] = v
	}

	f.mu.Lock()
	idx := len(f.calls)
	f.calls = append(f.calls, fakeAgentCall{
		stepName: step.Name, prompt: prompt, agent: agent, env: envCopy,
		spawn: spawn, startedAt: time.Now(),
	})
	f.calls[idx].worktreePath = t.WorktreePath
	var res fakeAgentResult
	if queue := f.results[step.Name]; len(queue) > 0 {
		res = queue[0]
		f.results[step.Name] = queue[1:]
	} else {
		res = fakeAgentResult{resultText: "ok"}
	}
	f.mu.Unlock()

	finish := func() {
		f.mu.Lock()
		f.calls[idx].finishedAt = time.Now()
		f.mu.Unlock()
	}

	if res.chatOutput != "" && spawn.LogPath != "" {
		f.writeFakeRegion(spawn.LogPath, step.Name, t.ID, prompt, res.chatOutput, res.exitCode)
	}

	if res.onRun != nil {
		res.onRun(t)
	}

	switch {
	case res.block:
		<-ctx.Done()
		finish()
		return 1, "", "", ctx.Err()
	case res.delay > 0:
		select {
		case <-ctx.Done():
			finish()
			return 1, "", "", ctx.Err()
		case <-time.After(res.delay):
		}
	}

	finish()
	return res.exitCode, res.resultText, res.outputTail, res.err
}

// writeFakeRegion reproduces runHeadlessAgent's on-disk region layout (header,
// "Prompt:" block, the single empty terminator line, streamed output, footer)
// so stepAgentOutput parses the fake's log exactly as it parses a real one.
func (f *fakeAgentRunner) writeFakeRegion(path, stepName string, taskID int64, prompt, output string, exitCode int) {
	if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		return
	}
	var b strings.Builder
	fmt.Fprintf(&b, "[00:00:00] === Step: %s (task #%d) ===\n", stepName, taskID)
	b.WriteString("[00:00:00] Prompt:\n")
	for _, line := range strings.Split(prompt, "\n") {
		fmt.Fprintf(&b, "[00:00:00]   %s\n", line)
	}
	b.WriteString("\n")
	for _, line := range strings.Split(output, "\n") {
		fmt.Fprintf(&b, "[00:00:00] %s\n", line)
	}
	fmt.Fprintf(&b, "[00:00:00] === Step %s finished (exit=%d) ===\n", stepName, exitCode)
	fh, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0644)
	if err != nil {
		return
	}
	defer fh.Close()
	fh.WriteString(b.String())
}

// callsFor returns the recorded calls for stepName, in invocation order.
func (f *fakeAgentRunner) callsFor(stepName string) []fakeAgentCall {
	f.mu.Lock()
	defer f.mu.Unlock()
	var out []fakeAgentCall
	for _, c := range f.calls {
		if c.stepName == stepName {
			out = append(out, c)
		}
	}
	return out
}

// newFakeRunnerTestEngine wires a real (in-memory) DB-backed Engine, a
// non-worktree task (so no git repo is needed unless a scenario explicitly
// wants one), and a fakeAgentRunner installed in place of the production
// agentRunner. Direct field assignment after NewEngine mirrors the pattern
// already used for e.repo in fasttrack_test.go — Engine.runner's doc comment
// documents this as the sanctioned test seam.
func newFakeRunnerTestEngine(t *testing.T, wf config.WorkflowConfig) (*Engine, *task.Task, *fakeAgentRunner, *db.DB) {
	t.Helper()
	dir := t.TempDir()

	database, err := db.Open(":memory:")
	if err != nil {
		t.Fatalf("db.Open: %v", err)
	}
	t.Cleanup(func() { database.Close() })

	proj, err := database.GetOrCreateProject(dir)
	if err != nil {
		t.Fatalf("GetOrCreateProject: %v", err)
	}
	tk, err := database.CreateTask(proj.ID, "fake-runner task", "desc", "slug", wf.Name, "", task.StatusRunning, nil)
	if err != nil {
		t.Fatalf("CreateTask: %v", err)
	}
	tk.Worktree = false
	tk.WorktreePath = dir

	cfg := &config.Config{
		OnComplete: "none",
		Workflows:  []config.WorkflowConfig{wf},
		// The implicit "claude" fallback agent must resolve (headless) so
		// runStep routes through the agentRunner seam instead of failing with
		// "no agent configured". The command is never spawned — the fake
		// runner intercepts the call.
		Agents: map[string]config.AgentConfig{"claude": {Command: "true"}},
	}
	engine := NewEngine(cfg, database, nil, dir)

	runner := newFakeAgentRunner()
	engine.runner = runner

	return engine, tk, runner, database
}

// TestRunTaskFakeRunner_MultiStepHappyPath proves the AGENT-RUNNER seam end
// to end: a two-step workflow runs entirely through the fake runner (no real
// claude subprocess), the first step's captured context is templated into
// the second step's resolved prompt, and both steps' contexts land in the
// store. Previously only tests/e2e exercised this multi-step flow.
func TestRunTaskFakeRunner_MultiStepHappyPath(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default", // resolves to the headless "claude" agent: routes through the agentRunner seam, not tmux
		Steps: []config.StepConfig{
			{Name: "implement", Prompt: "implement the thing"},
			{Name: "review", Prompt: "review this: {{steps.implement.context}}"},
		},
	}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)

	runner.script("implement", fakeAgentResult{exitCode: 0, resultText: "IMPLEMENTATION SUMMARY"})
	runner.script("review", fakeAgentResult{exitCode: 0, resultText: "REVIEW SUMMARY"})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask failed: %v", err)
	}

	// The review step's resolved prompt must have seen implement's captured
	// context — this is what proves step contexts flow into later prompts
	// through the real template-resolution path, not just through the fake's
	// bookkeeping.
	reviewCalls := runner.callsFor("review")
	if len(reviewCalls) != 1 {
		t.Fatalf("expected exactly 1 call to the review step, got %d", len(reviewCalls))
	}
	if !strings.Contains(reviewCalls[0].prompt, "IMPLEMENTATION SUMMARY") {
		t.Errorf("review step prompt = %q, expected it to contain implement's captured context", reviewCalls[0].prompt)
	}

	// Assert through the store: both steps' contexts were persisted.
	implCtx, err := database.GetTaskStepContext(tk.ID, "implement")
	if err != nil {
		t.Fatalf("GetTaskStepContext(implement): %v", err)
	}
	if implCtx != "IMPLEMENTATION SUMMARY" {
		t.Errorf("implement step context = %q, want %q", implCtx, "IMPLEMENTATION SUMMARY")
	}
	reviewCtx, err := database.GetTaskStepContext(tk.ID, "review")
	if err != nil {
		t.Fatalf("GetTaskStepContext(review): %v", err)
	}
	if reviewCtx != "REVIEW SUMMARY" {
		t.Errorf("review step context = %q, want %q", reviewCtx, "REVIEW SUMMARY")
	}

	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	// RunTask never writes StepIndex back to the DB after a step that falls
	// straight through (no loop-back, no approval/tmux pause) — only the
	// pause branch advances it to i+1. So after the last step completes
	// normally it's left pointing at that step's own index; finalization
	// (the daemon's job) is what actually closes the task out.
	if refreshed.StepIndex != len(wf.Steps)-1 {
		t.Errorf("StepIndex = %d, want %d (index of the last executed step)", refreshed.StepIndex, len(wf.Steps)-1)
	}
	// RunTask itself must not touch status — finalization is the daemon's job
	// (see TestRunTaskDoesNotSetSummarizingStatus for the equivalent
	// assertion on the real-subprocess path).
	if refreshed.Status != task.StatusRunning {
		t.Errorf("Status = %q, want unchanged %q", refreshed.Status, task.StatusRunning)
	}
}

// TestRunTaskFakeRunner_FailedStepFailsTask verifies that a step exiting
// with a non-zero code (as reported by the agentRunner) fails the task: the
// exit code and error message are persisted, and RunTask returns an error
// without running any further steps.
func TestRunTaskFakeRunner_FailedStepFailsTask(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default",
		Steps: []config.StepConfig{
			{Name: "implement", Prompt: "implement the thing"},
			{Name: "review", Prompt: "review the thing"},
		},
	}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)

	runner.script("implement", fakeAgentResult{exitCode: 3, resultText: "", outputTail: "boom: something broke"})

	err := engine.RunTask(context.Background(), tk, nil)
	if err == nil {
		t.Fatal("expected RunTask to return an error for a non-zero step exit code")
	}
	if !strings.Contains(err.Error(), `step "implement" exited with code 3`) {
		t.Errorf("error = %q, expected it to mention the failing step and exit code", err.Error())
	}

	if calls := runner.callsFor("review"); len(calls) != 0 {
		t.Errorf("expected the review step never to run after implement failed, got %d calls", len(calls))
	}

	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.ExitCode == nil || *refreshed.ExitCode != 3 {
		t.Errorf("persisted ExitCode = %v, want 3", refreshed.ExitCode)
	}
	if !strings.Contains(refreshed.ErrorMessage, "boom: something broke") {
		t.Errorf("persisted ErrorMessage = %q, expected it to include the output tail", refreshed.ErrorMessage)
	}
}

// TestRunTaskFakeRunner_LoopExitsAtMaxIterations verifies the loop-evaluation
// stage: a step configured with `loop.goto` back to an earlier step runs
// repeatedly until max_iterations is reached, then falls through (loop
// counter reset, no further looping) instead of pausing or failing.
func TestRunTaskFakeRunner_LoopExitsAtMaxIterations(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default",
		Steps: []config.StepConfig{
			{Name: "plan", Prompt: "plan iteration {{loop.iteration}}"},
			{
				Name:   "work",
				Prompt: "do the work",
				Loop:   &config.LoopConfig{Goto: "plan", MaxIterations: 1},
			},
		},
	}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)

	// Both steps run twice: the loop body executes once (iteration 0 -> 1,
	// still under max_iterations), then a second time where the iteration
	// counter (1) has reached max_iterations and the loop falls through.
	runner.script("plan", fakeAgentResult{exitCode: 0, resultText: "plan v1"})
	runner.script("work", fakeAgentResult{exitCode: 0, resultText: "work v1"})
	runner.script("plan", fakeAgentResult{exitCode: 0, resultText: "plan v2"})
	runner.script("work", fakeAgentResult{exitCode: 0, resultText: "work v2"})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask failed: %v", err)
	}

	planCalls := runner.callsFor("plan")
	workCalls := runner.callsFor("work")
	if len(planCalls) != 2 {
		t.Fatalf("expected plan to run twice (initial + one loop-back), got %d", len(planCalls))
	}
	if len(workCalls) != 2 {
		t.Fatalf("expected work to run twice (initial + one loop-back), got %d", len(workCalls))
	}
	// The loop-back re-resolved plan's prompt with the bumped iteration
	// number — proves the loop actually went through applyStepResult's
	// stepOutcomeGoto path and back through runStep, not just called twice
	// by coincidence.
	if !strings.Contains(planCalls[1].prompt, "iteration 1") {
		t.Errorf("second plan call prompt = %q, expected it to reflect loop.iteration=1", planCalls[1].prompt)
	}

	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.LoopIteration != 0 {
		t.Errorf("LoopIteration = %d, want 0 (reset after the loop exits)", refreshed.LoopIteration)
	}
	// See the equivalent comment in TestRunTaskFakeRunner_MultiStepHappyPath:
	// a step that falls through normally (here, the loop exiting rather than
	// looping back again) leaves StepIndex at its own index.
	if refreshed.StepIndex != len(wf.Steps)-1 {
		t.Errorf("StepIndex = %d, want %d (index of the last executed step, no pause)", refreshed.StepIndex, len(wf.Steps)-1)
	}
	if refreshed.Status != task.StatusRunning {
		t.Errorf("Status = %q, want unchanged %q (no approval/tmux pause on this path)", refreshed.Status, task.StatusRunning)
	}

	workCtx, err := database.GetTaskStepContext(tk.ID, "work")
	if err != nil {
		t.Fatalf("GetTaskStepContext(work): %v", err)
	}
	if workCtx != "work v2" {
		t.Errorf("work step context = %q, want %q (the final iteration's value)", workCtx, "work v2")
	}
}

// TestRunTaskFakeRunner_UnresolvableAgentFailsStep verifies the engine-level
// agent-resolution failure path (runStep, engine.go): a step whose `agent:`
// slug has no record fails the step with an instructive error BEFORE anything
// is spawned. An in-memory Config literal skips load-time validation, so the
// unresolvable slug is only caught here.
func TestRunTaskFakeRunner_UnresolvableAgentFailsStep(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default",
		Steps: []config.StepConfig{
			{Name: "implement", Prompt: "implement the thing", Agent: "no-such-agent"},
		},
	}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)

	err := engine.RunTask(context.Background(), tk, nil)
	if err == nil {
		t.Fatal("expected RunTask to fail for an unresolvable step agent")
	}
	if !strings.Contains(err.Error(), `step "implement" failed`) {
		t.Errorf("error = %q, expected it to name the failing step", err.Error())
	}
	if !strings.Contains(err.Error(), `no agent "no-such-agent" configured`) {
		t.Errorf("error = %q, expected the instructive no-agent message", err.Error())
	}

	// The failure happens before the spawn: the fake runner must never be called.
	if calls := runner.callsFor("implement"); len(calls) != 0 {
		t.Errorf("expected the runner never to be called, got %d calls", len(calls))
	}

	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.ExitCode == nil || *refreshed.ExitCode != 1 {
		t.Errorf("persisted ExitCode = %v, want 1", refreshed.ExitCode)
	}
	if !strings.Contains(refreshed.ErrorMessage, `no agent "no-such-agent" configured`) {
		t.Errorf("persisted ErrorMessage = %q, expected the no-agent message", refreshed.ErrorMessage)
	}
}

// TestRunTaskFakeRunner_AgentEnvAndRecord verifies that runStep hands the
// runner the RESOLVED agent record and exports the resolved slug as
// SAKUSEN_AGENT: a step-level `agent:` override wins over the workflow default,
// and a step without one falls back to the implicit "claude" record.
func TestRunTaskFakeRunner_AgentEnvAndRecord(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default",
		Steps: []config.StepConfig{
			{Name: "implement", Prompt: "implement the thing"},
			{Name: "review", Prompt: "review the thing", Agent: "alt"},
		},
	}
	engine, tk, runner, _ := newFakeRunnerTestEngine(t, wf)
	// newFakeRunnerTestEngine only injects the "claude" record; add the
	// override target to the shared registry.
	engine.cfg.full.Agents["alt"] = config.AgentConfig{Command: "alt-agent-cmd"}

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask failed: %v", err)
	}

	implCalls := runner.callsFor("implement")
	if len(implCalls) != 1 {
		t.Fatalf("expected 1 implement call, got %d", len(implCalls))
	}
	if got := implCalls[0].env["SAKUSEN_AGENT"]; got != "claude" {
		t.Errorf("implement SAKUSEN_AGENT = %q, want %q (the implicit default)", got, "claude")
	}
	if got := implCalls[0].agent.Command; got != "true" {
		t.Errorf("implement resolved agent command = %q, want %q", got, "true")
	}

	reviewCalls := runner.callsFor("review")
	if len(reviewCalls) != 1 {
		t.Fatalf("expected 1 review call, got %d", len(reviewCalls))
	}
	if got := reviewCalls[0].env["SAKUSEN_AGENT"]; got != "alt" {
		t.Errorf("review SAKUSEN_AGENT = %q, want %q (the step-level override)", got, "alt")
	}
	if got := reviewCalls[0].agent.Command; got != "alt-agent-cmd" {
		t.Errorf("review resolved agent command = %q, want %q", got, "alt-agent-cmd")
	}
}

// TestRunTaskFakeRunner_AttachedImagesAppendedToPrompt verifies that attached
// images surface as an "## Attached Images" section appended to the step
// prompt itself — the prompt is the only agent-agnostic channel to point an
// agent at them.
func TestRunTaskFakeRunner_AttachedImagesAppendedToPrompt(t *testing.T) {
	wf := config.WorkflowConfig{
		Name:  "default",
		Steps: []config.StepConfig{{Name: "implement", Prompt: "implement the thing"}},
	}
	engine, tk, runner, _ := newFakeRunnerTestEngine(t, wf)

	img := filepath.Join(t.TempDir(), "screenshot.png")
	if err := os.WriteFile(img, []byte("fake png data"), 0644); err != nil {
		t.Fatal(err)
	}
	tk.Images = []string{img}

	runner.script("implement", fakeAgentResult{exitCode: 0, resultText: "done"})
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask failed: %v", err)
	}

	calls := runner.callsFor("implement")
	if len(calls) != 1 {
		t.Fatalf("expected 1 call, got %d", len(calls))
	}
	prompt := calls[0].prompt
	if !strings.Contains(prompt, "## Attached Images") {
		t.Errorf("expected prompt to contain the Attached Images section, got:\n%s", prompt)
	}
	if !strings.Contains(prompt, "screenshot.png") {
		t.Errorf("expected prompt to reference the copied image, got:\n%s", prompt)
	}
}

// TestRunTaskFakeRunner_ExitZeroErrorResult: an exit-0 step whose result is
// an API error fails and is classified; a long result merely mentioning rate
// limits completes.
func TestRunTaskFakeRunner_ExitZeroErrorResult(t *testing.T) {
	wf := config.WorkflowConfig{
		Name:  "default",
		Steps: []config.StepConfig{{Name: "implement", Prompt: "implement", SummarizationStrategy: config.SummarizationStrategyLastMessage}},
	}

	t.Run("api error result fails", func(t *testing.T) {
		engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
		runner.script("implement", fakeAgentResult{resultText: `API Error: 529 {"type":"error","error":{"type":"overloaded_error"}}`})

		err := engine.RunTask(context.Background(), tk, nil)
		if err == nil || !strings.Contains(err.Error(), `step "implement" returned an error result: API Error: 529`) {
			t.Fatalf("RunTask error = %v, want an error-result failure", err)
		}
		refreshed, err := database.GetTask(tk.ID)
		if err != nil {
			t.Fatalf("GetTask: %v", err)
		}
		if refreshed.LastFailureClass != string(FailureTransient) {
			t.Errorf("LastFailureClass = %q, want transient", refreshed.LastFailureClass)
		}
		if refreshed.ExitCode == nil || *refreshed.ExitCode != 1 {
			t.Errorf("ExitCode = %v, want 1", refreshed.ExitCode)
		}
		rows, err := database.GetTaskStepRows(tk.ID)
		if err != nil {
			t.Fatalf("GetTaskStepRows: %v", err)
		}
		if row := rows["implement"]; row.Status == "completed" || row.Context != "" {
			t.Errorf("implement row = %+v, want not completed and no context", row)
		}
	})

	t.Run("long prose result completes", func(t *testing.T) {
		engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
		prose := "Handled the 429 rate limit case in the client.\n" + strings.Repeat("Added retries with backoff. ", 60)
		runner.script("implement", fakeAgentResult{resultText: prose})

		if err := engine.RunTask(context.Background(), tk, nil); err != nil {
			t.Fatalf("RunTask: %v", err)
		}
		ctxText, err := database.GetTaskStepContext(tk.ID, "implement")
		if err != nil {
			t.Fatalf("GetTaskStepContext: %v", err)
		}
		if ctxText != prose {
			t.Errorf("step context was not the result text")
		}
	})
}

// TestRunTaskFakeRunner_ExitZeroErrorResult_RawStream: an is_error result
// event in the raw stream fails an exit-0 step with an otherwise fine result.
func TestRunTaskFakeRunner_ExitZeroErrorResult_RawStream(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement"}}}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
	runner.script("implement", fakeAgentResult{
		resultText: "all done",
		onRun: func(tt *task.Task) {
			path := stepRawStreamFile(engine.dataDir, tt.ID, "implement")
			if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
				t.Errorf("mkdir: %v", err)
			}
			line := `{"type":"result","is_error":true,"subtype":"error_during_execution","result":"Overloaded"}` + "\n"
			if err := os.WriteFile(path, []byte(line), 0644); err != nil {
				t.Errorf("write raw stream: %v", err)
			}
		},
	})

	err := engine.RunTask(context.Background(), tk, nil)
	if err == nil || !strings.Contains(err.Error(), "returned an error result") {
		t.Fatalf("RunTask error = %v, want an error-result failure", err)
	}
	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.LastFailureClass != string(FailureTransient) {
		t.Errorf("LastFailureClass = %q, want transient", refreshed.LastFailureClass)
	}
}

// TestRunTaskFakeRunner_ExitZeroErrorResult_NoRawFile: without a raw stream a
// normal result completes.
func TestRunTaskFakeRunner_ExitZeroErrorResult_NoRawFile(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement"}}}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
	runner.script("implement", fakeAgentResult{resultText: "implemented the feature"})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.LastFailureClass != "" {
		t.Errorf("LastFailureClass = %q, want empty", refreshed.LastFailureClass)
	}
}

// TestRunTaskFakeRunner_NonZeroExitRecordsClass: a non-zero exit records its
// class and keeps the error message format.
func TestRunTaskFakeRunner_NonZeroExitRecordsClass(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement"}}}
	cases := []struct {
		name      string
		tail      string
		wantClass FailureClass
	}{
		{"transient", `API Error: 529 {"type":"error","error":{"type":"overloaded_error"}}`, FailureTransient},
		{"permanent", "boom: something broke", FailurePermanent},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
			runner.script("implement", fakeAgentResult{exitCode: 1, outputTail: tc.tail})

			if err := engine.RunTask(context.Background(), tk, nil); err == nil {
				t.Fatal("expected RunTask to fail")
			}
			refreshed, err := database.GetTask(tk.ID)
			if err != nil {
				t.Fatalf("GetTask: %v", err)
			}
			if refreshed.LastFailureClass != string(tc.wantClass) {
				t.Errorf("LastFailureClass = %q, want %q", refreshed.LastFailureClass, tc.wantClass)
			}
			wantMsg := "step \"implement\" exited with code 1\n" + tc.tail
			if refreshed.ErrorMessage != wantMsg {
				t.Errorf("ErrorMessage = %q, want %q", refreshed.ErrorMessage, wantMsg)
			}
		})
	}
}

// TestRunTaskFakeRunner_StepSuccessResetsAttempts: a successful step clears
// the retry counter and last failure class.
func TestRunTaskFakeRunner_StepSuccessResetsAttempts(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement"}}}
	engine, tk, _, database := newFakeRunnerTestEngine(t, wf)

	for i := 0; i < 2; i++ {
		if _, err := database.ScheduleStepRetry(tk.ID, time.Now(), string(FailureTransient), true, "transient"); err != nil {
			t.Fatalf("ScheduleStepRetry: %v", err)
		}
		if err := database.UpdateTaskStatus(tk.ID, task.StatusRunning); err != nil {
			t.Fatalf("UpdateTaskStatus: %v", err)
		}
	}
	seeded, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if seeded.StepAttempts != 2 || seeded.LastFailureClass != string(FailureTransient) {
		t.Fatalf("seeded StepAttempts=%d LastFailureClass=%q, want 2/transient", seeded.StepAttempts, seeded.LastFailureClass)
	}
	seeded.Worktree = false
	seeded.WorktreePath = tk.WorktreePath

	if err := engine.RunTask(context.Background(), seeded, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.StepAttempts != 0 || refreshed.LastFailureClass != "" || refreshed.ErrorMessage != "" {
		t.Errorf("after success StepAttempts=%d LastFailureClass=%q ErrorMessage=%q, want 0/empty/empty",
			refreshed.StepAttempts, refreshed.LastFailureClass, refreshed.ErrorMessage)
	}
}

// TestRunTaskFakeRunner_StepSuccessResetsTimeoutAttempts: a successful step
// clears timeout_attempts even when nothing else marks a prior failure.
func TestRunTaskFakeRunner_StepSuccessResetsTimeoutAttempts(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement"}}}
	engine, tk, _, database := newFakeRunnerTestEngine(t, wf)

	if _, err := database.ScheduleTimeoutRetry(tk.ID, time.Now(), "timed out"); err != nil {
		t.Fatalf("ScheduleTimeoutRetry: %v", err)
	}
	if err := database.UpdateTaskStatus(tk.ID, task.StatusRunning); err != nil {
		t.Fatalf("UpdateTaskStatus: %v", err)
	}
	if err := database.SetTaskLastFailureClass(tk.ID, ""); err != nil {
		t.Fatalf("SetTaskLastFailureClass: %v", err)
	}
	if err := database.SetTaskErrorMessage(tk.ID, ""); err != nil {
		t.Fatalf("SetTaskErrorMessage: %v", err)
	}
	seeded, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if seeded.TimeoutAttempts != 1 || seeded.StepAttempts != 0 || seeded.LastFailureClass != "" || seeded.ErrorMessage != "" {
		t.Fatalf("seeded TimeoutAttempts=%d StepAttempts=%d LastFailureClass=%q ErrorMessage=%q, want 1/0/empty/empty",
			seeded.TimeoutAttempts, seeded.StepAttempts, seeded.LastFailureClass, seeded.ErrorMessage)
	}
	seeded.Worktree = false
	seeded.WorktreePath = tk.WorktreePath

	if err := engine.RunTask(context.Background(), seeded, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.TimeoutAttempts != 0 {
		t.Errorf("after success TimeoutAttempts=%d, want 0", refreshed.TimeoutAttempts)
	}
}

// TestRunTaskFakeRunner_StaleFailureClassCleared: a new attempt clears the
// previous attempt's class, so an unclassified failure is not read as
// retryable; step_attempts survives.
func TestRunTaskFakeRunner_StaleFailureClassCleared(t *testing.T) {
	cases := []struct {
		name      string
		agent     string
		tail      string
		wantClass FailureClass
	}{
		{"unclassified", "no-such-agent", "", ""},
		{"classified", "", "boom: something broke", FailurePermanent},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement", Agent: tc.agent}}}
			engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
			runner.script("implement", fakeAgentResult{exitCode: 1, outputTail: tc.tail})

			if _, err := database.ScheduleStepRetry(tk.ID, time.Now(), string(FailureTransient), true, "transient"); err != nil {
				t.Fatalf("ScheduleStepRetry: %v", err)
			}
			seeded, err := database.GetTask(tk.ID)
			if err != nil {
				t.Fatalf("GetTask: %v", err)
			}
			if seeded.StepAttempts != 1 || seeded.LastFailureClass != string(FailureTransient) {
				t.Fatalf("seeded StepAttempts=%d LastFailureClass=%q, want 1/transient", seeded.StepAttempts, seeded.LastFailureClass)
			}
			seeded.Worktree = false
			seeded.WorktreePath = tk.WorktreePath

			if err := engine.RunTask(context.Background(), seeded, nil); err == nil {
				t.Fatal("expected RunTask to fail")
			}
			refreshed, err := database.GetTask(tk.ID)
			if err != nil {
				t.Fatalf("GetTask: %v", err)
			}
			if refreshed.LastFailureClass != string(tc.wantClass) {
				t.Errorf("LastFailureClass = %q, want %q", refreshed.LastFailureClass, tc.wantClass)
			}
			if refreshed.StepAttempts != 1 {
				t.Errorf("StepAttempts = %d, want 1", refreshed.StepAttempts)
			}
		})
	}
}

// TestRunTaskRealRunner_RawStreamEnv: a real headless spawn exports
// SAKUSEN_RAW_STREAM as an absolute path next to the task log.
func TestRunTaskRealRunner_RawStreamEnv(t *testing.T) {
	wf := config.WorkflowConfig{
		Name:  "default",
		Steps: []config.StepConfig{{Name: "implement", Prompt: "implement", SummarizationStrategy: config.SummarizationStrategyLastMessage}},
	}
	dir := t.TempDir()
	database, err := db.Open(":memory:")
	if err != nil {
		t.Fatalf("db.Open: %v", err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject(dir)
	if err != nil {
		t.Fatalf("GetOrCreateProject: %v", err)
	}
	tk, err := database.CreateTask(proj.ID, "raw stream task", "desc", "slug", wf.Name, "", task.StatusRunning, nil)
	if err != nil {
		t.Fatalf("CreateTask: %v", err)
	}
	tk.Worktree = false
	tk.WorktreePath = dir
	cfg := &config.Config{
		OnComplete: "none",
		Workflows:  []config.WorkflowConfig{wf},
		Agents:     map[string]config.AgentConfig{"claude": {Command: `printf '%s' "$SAKUSEN_RAW_STREAM" > "$SAKUSEN_RESULT_FILE"`}},
	}
	engine := NewEngine(cfg, database, nil, dir)

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	got, err := database.GetTaskStepContext(tk.ID, "implement")
	if err != nil {
		t.Fatalf("GetTaskStepContext: %v", err)
	}
	if got == "" || !filepath.IsAbs(got) {
		t.Fatalf("SAKUSEN_RAW_STREAM = %q, want a non-empty absolute path", got)
	}
	if want := filepath.Join(ProjectLogsDir(engine.dataDir, tk.ID), "raw-implement.jsonl"); got != want {
		t.Errorf("SAKUSEN_RAW_STREAM = %q, want %q", got, want)
	}
}

// TestRunTaskRealRunner_TailExcludesEarlierAttempt: a failed attempt is
// classified from its own output only — a transient error printed by an
// earlier attempt of the step, still in the shared task log, must not make a
// later plain failure look transient.
func TestRunTaskRealRunner_TailExcludesEarlierAttempt(t *testing.T) {
	wf := config.WorkflowConfig{
		Name:  "default",
		Steps: []config.StepConfig{{Name: "implement", Prompt: "implement", SummarizationStrategy: config.SummarizationStrategyLastMessage}},
	}
	dir := t.TempDir()
	database, err := db.Open(":memory:")
	if err != nil {
		t.Fatalf("db.Open: %v", err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject(dir)
	if err != nil {
		t.Fatalf("GetOrCreateProject: %v", err)
	}
	tk, err := database.CreateTask(proj.ID, "tail task", "desc", "slug", wf.Name, "", task.StatusRunning, nil)
	if err != nil {
		t.Fatalf("CreateTask: %v", err)
	}
	tk.Worktree = false
	tk.WorktreePath = dir
	counter := filepath.Join(dir, "runs")
	cmd := `if [ -f "` + counter + `" ]; then echo "fatal: unrelated breakage"; else touch "` + counter + `"; echo 'API Error: 529 {"type":"error","error":{"type":"overloaded_error"}}'; fi; exit 1`
	cfg := &config.Config{
		OnComplete: "none",
		Workflows:  []config.WorkflowConfig{wf},
		Agents:     map[string]config.AgentConfig{"claude": {Command: cmd}},
	}
	engine := NewEngine(cfg, database, nil, dir)

	wantClass := []FailureClass{FailureTransient, FailurePermanent}
	for i, want := range wantClass {
		runErr := engine.RunTask(context.Background(), tk, nil)
		if runErr == nil {
			t.Fatalf("attempt %d: RunTask succeeded, want failure", i+1)
		}
		refreshed, err := database.GetTask(tk.ID)
		if err != nil {
			t.Fatalf("GetTask: %v", err)
		}
		if got := FailureClass(refreshed.LastFailureClass); got != want {
			t.Errorf("attempt %d: class = %q, want %q (error: %v)", i+1, got, want, runErr)
		}
		if i == 1 && strings.Contains(runErr.Error(), "API Error") {
			t.Errorf("attempt 2 error carries attempt 1 output: %v", runErr)
		}
	}
}

// TestRunTaskFakeRunner_QuotaInResultOnly: a quota message found only in the
// result (not the output tail) is carried into the error message, so the
// daemon re-reading it sees the reset time.
func TestRunTaskFakeRunner_QuotaInResultOnly(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement"}}}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
	runner.script("implement", fakeAgentResult{exitCode: 1, resultText: "Claude AI usage limit reached|1767225600", outputTail: "starting agent"})

	if err := engine.RunTask(context.Background(), tk, nil); err == nil {
		t.Fatal("expected RunTask to fail")
	}
	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.LastFailureClass != string(FailureQuota) {
		t.Errorf("LastFailureClass = %q, want quota", refreshed.LastFailureClass)
	}
	f := ClassifyFailure(FailureInput{LogTail: refreshed.ErrorMessage, Now: time.Now()})
	if f.Class != FailureQuota || f.ResetAt == nil || f.ResetAt.Unix() != 1767225600 {
		t.Errorf("re-classified error message = %+v, want quota resetting at 1767225600; message %q", f, refreshed.ErrorMessage)
	}
}

// TestRunTaskFakeRunner_StepTimeoutIsTimeout: a step timeout is classified
// timeout even when the output tail looks transient.
func TestRunTaskFakeRunner_StepTimeoutIsTimeout(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "implement"}}}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
	runner.script("implement", fakeAgentResult{exitCode: 1, outputTail: "API Error: 529 overloaded_error", err: context.DeadlineExceeded})

	if err := engine.RunTask(context.Background(), tk, nil); err == nil {
		t.Fatal("expected RunTask to fail")
	}
	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.LastFailureClass != string(FailureTimeout) {
		t.Errorf("LastFailureClass = %q, want timeout", refreshed.LastFailureClass)
	}
}

// TestRunTaskFakeRunner_ParallelGroupFailureUnclassified: a failed parallel
// group is never classified, so it is never retried, even when a branch's
// output looks transient.
func TestRunTaskFakeRunner_ParallelGroupFailureUnclassified(t *testing.T) {
	engine, tk, runner, database := newFakeRunnerTestEngine(t, twoBranchWorkflow(""))
	runner.script("review-a", fakeAgentResult{exitCode: 1, outputTail: `API Error: 529 {"type":"error","error":{"type":"overloaded_error"}}`})

	if err := engine.RunTask(context.Background(), tk, nil); err == nil {
		t.Fatal("expected RunTask to fail")
	}
	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("GetTask: %v", err)
	}
	if refreshed.LastFailureClass != "" {
		t.Errorf("LastFailureClass = %q, want empty", refreshed.LastFailureClass)
	}
}
