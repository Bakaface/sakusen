package workflow

import (
	"context"
	"fmt"
	"log"
	"path/filepath"
	"regexp"

	"github.com/google/uuid"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/runner"
	"github.com/Bakaface/sakusen/internal/task"
)

// continuationPrompt replaces the step prompt when a recorded session is
// resumed: the agent already holds the original prompt in its conversation.
const continuationPrompt = `The previous run of this step was interrupted before it finished.
Continue the step from where you left off.
First check the current state of the worktree (git status, git diff), since some of your earlier changes may already be in place.
Earlier changes may also already be committed in wip(sakusen) checkpoint commits at HEAD, so check git log and git show too.
Finish with the step's final result exactly as originally instructed.`

// Reasons a resumable agent starts a fresh session.
const (
	freshNoSession       = "no recorded session"
	freshCompleted       = "previous run completed"
	freshLimitReached    = "resume limit reached"
	freshResumeDisabled  = "resume disabled"
	freshInvalidSession  = "invalid recorded session"
	freshSessionNotFound = "session not found on resume"
	freshExplicitRestart = "explicit restart"
)

var sessionNotFoundRe = regexp.MustCompile(`(?i)no conversation found|session .*not found`)

// sessionDecision is how a headless step's agent session is launched.
type sessionDecision struct {
	// resumable is false for an agent without a resume_command: no session
	// is recorded and SAKUSEN_SESSION_ID is not exported.
	resumable bool
	resume    bool
	sessionID string
	// k is the 1-based resume number of a resume.
	k int
	// reason explains a fresh start.
	reason string
}

// decideHeadlessSession resumes the step's recorded session only when it is
// open, well-formed and under maxResumes; every other case, including a store
// error, starts fresh.
func (e *Engine) decideHeadlessSession(t *task.Task, stepName string, agent config.AgentConfig, maxResumes int) sessionDecision {
	if agent.ResumeCommand == "" {
		return sessionDecision{}
	}
	fresh := func(reason string) sessionDecision {
		return sessionDecision{resumable: true, reason: reason}
	}
	if maxResumes == 0 {
		return fresh(freshResumeDisabled)
	}
	chat, err := e.database.GetHeadlessChat(t.ID, stepName)
	if err != nil {
		log.Printf("Warning: failed to read headless session for step %q of task #%d: %v", stepName, t.ID, err)
		return fresh(freshNoSession)
	}
	if chat == nil {
		restarted, err := e.database.ConsumeHeadlessRestart(t.ID, stepName)
		if err != nil {
			log.Printf("Warning: failed to read restart marker for step %q of task #%d: %v", stepName, t.ID, err)
		}
		if restarted {
			return fresh(freshExplicitRestart)
		}
		return fresh(freshNoSession)
	}
	if reason := sessionFreshReason(chat, maxResumes); reason != "" {
		return fresh(reason)
	}
	if err := e.database.IncrementChatResumeCount(t.ID, stepName); err != nil {
		log.Printf("Warning: failed to bump resume count for step %q of task #%d: %v", stepName, t.ID, err)
		return fresh(freshNoSession)
	}
	return sessionDecision{resumable: true, resume: true, sessionID: chat.SessionID, k: chat.ResumeCount + 1}
}

// sessionFreshReason is why a recorded session cannot be resumed, or "" when
// it can.
func sessionFreshReason(chat *db.Chat, maxResumes int) string {
	switch {
	case chat == nil:
		return freshNoSession
	case chat.CompletedAt != nil:
		return freshCompleted
	}
	if _, err := uuid.Parse(chat.SessionID); err != nil {
		return freshInvalidSession
	}
	if chat.ResumeCount >= maxResumes {
		return freshLimitReached
	}
	return ""
}

// sessionResumable reports whether decideHeadlessSession would resume chat.
func sessionResumable(chat *db.Chat, agent config.AgentConfig, maxResumes int) bool {
	return agent.ResumeCommand != "" && maxResumes > 0 && sessionFreshReason(chat, maxResumes) == ""
}

// willResumeSession reports, without side effects, whether step's next run
// will resume its recorded headless session.
func (e *Engine) willResumeSession(t *task.Task, wf *config.WorkflowConfig, step config.StepConfig) bool {
	_, agent, err := e.cfg.StepAgent(wf, &step)
	if err != nil || agent.IsTmux() {
		return false
	}
	chat, err := e.database.GetHeadlessChat(t.ID, step.Name)
	if err != nil {
		log.Printf("Warning: failed to read headless session for step %q of task #%d: %v", step.Name, t.ID, err)
		return false
	}
	return sessionResumable(chat, agent, e.cfg.StepRetry(wf, &step).MaxResumes)
}

// runHeadlessSession runs a headless step through the agentRunner seam,
// resuming its recorded agent session when decideHeadlessSession allows and
// otherwise recording a new one before launch. A resume that fails because the
// agent no longer knows the session falls back to one fresh run, whose result
// is returned in its place.
func (e *Engine) runHeadlessSession(ctx context.Context, t *task.Task, step config.StepConfig, agent config.AgentConfig, prompt string, env map[string]string, outputFn func([]string), spawn headlessSpawn, maxResumes int) (int, string, string, error) {
	logPath := spawn.LogPath
	if logPath == "" {
		logPath = ProjectLogPath(e.dataDir, t.ID)
	}
	d := e.decideHeadlessSession(t, step.Name, agent, maxResumes)
	if !d.resumable {
		return e.runner.runHeadlessStep(ctx, e, t, step, agent, prompt, env, outputFn, spawn)
	}
	// One step timeout bounds the resume and its fallback together: the
	// fallback gets only what the resume left.
	timeout := spawn.Timeout
	if timeout == 0 {
		timeout = e.cfg.GetStepTimeout(step)
	}
	started := e.now().Mono

	recorded := false
	runFresh := func(reason string) (int, string, string, error) {
		// A failed record must not let the fallback's success complete the
		// resumed session's row.
		recorded = false
		delete(env, "SAKUSEN_SESSION_ID")
		id := uuid.NewString()
		if err := e.database.RecordHeadlessSession(t.ID, step.Name, id); err != nil {
			log.Printf("Warning: failed to record headless session for step %q of task #%d: %v", step.Name, t.ID, err)
		} else {
			env["SAKUSEN_SESSION_ID"] = id
			recorded = true
		}
		appendLogLine(logPath, "=== Step %s: starting fresh agent session (%s) ===", step.Name, reason)
		log.Printf("Task #%d step %q: starting fresh agent session (%s)", t.ID, step.Name, reason)
		left := timeout - (e.now().Mono - started)
		if left <= 0 {
			return 1, "", "", fmt.Errorf("step timed out after %s: %w", timeout, context.DeadlineExceeded)
		}
		fresh := spawn
		fresh.Timeout = left
		return e.runner.runHeadlessStep(ctx, e, t, step, agent, prompt, env, outputFn, fresh)
	}

	var exitCode int
	var resultText, outputTail string
	var err error
	if d.resume {
		recorded = true
		resumeAgent := agent
		resumeAgent.Command = agent.ResumeCommand
		env["SAKUSEN_SESSION_ID"] = d.sessionID
		appendLogLine(logPath, "=== Step %s: resuming agent session (resume %d/%d) ===", step.Name, d.k, maxResumes)
		log.Printf("Task #%d step %q: resuming agent session (resume %d/%d)", t.ID, step.Name, d.k, maxResumes)
		exitCode, resultText, outputTail, err = e.runner.runHeadlessStep(ctx, e, t, step, resumeAgent, continuationPrompt, env, outputFn, spawn)
		if err == nil {
			raw := readRawResult(rawStreamFileFor(e.dataDir, t.ID, step.Name, spawn))
			// The agent's stderr reaches only the raw capture file, not the
			// log region outputTail is read from.
			stderrTail := readLogTail(rawCaptureFile(t, spawn), 20)
			if (exitCode != 0 || exitZeroErrorResult(resultText, raw)) && sessionNotFound(outputTail+"\n"+stderrTail, resultText, raw) {
				exitCode, resultText, outputTail, err = runFresh(freshSessionNotFound)
			}
		}
	} else {
		exitCode, resultText, outputTail, err = runFresh(d.reason)
	}

	if recorded && err == nil && exitCode == 0 {
		raw := readRawResult(rawStreamFileFor(e.dataDir, t.ID, step.Name, spawn))
		if !exitZeroErrorResult(resultText, raw) {
			if mErr := e.database.MarkChatCompleted(t.ID, step.Name); mErr != nil {
				log.Printf("Warning: failed to mark headless session completed for step %q of task #%d: %v", step.Name, t.ID, mErr)
			}
		}
	}
	return exitCode, resultText, outputTail, err
}

// rawCaptureFile is the per-run stdout+stderr capture runHeadlessAgent points
// runner.Process at; each run truncates it on start.
func rawCaptureFile(t *task.Task, spawn headlessSpawn) string {
	if spawn.OutputFile != "" {
		return spawn.OutputFile
	}
	return filepath.Join(t.WorktreePath, runner.OutputLogFileName)
}

func sessionNotFound(outputTail, resultText string, raw *RawResult) bool {
	if sessionNotFoundRe.MatchString(outputTail) || sessionNotFoundRe.MatchString(resultText) {
		return true
	}
	return raw != nil && sessionNotFoundRe.MatchString(raw.Result)
}
