package config

import (
	"fmt"
	"maps"
	"sort"
	"strings"
	"time"

	"gopkg.in/yaml.v3"
)

// Agent execution modes. Mode lives on the agent record, not the step (per the
// agents PRD): a step selects an agent, and the agent's mode decides whether it
// runs headless (spawned subprocess, synchronous result) or inside a detached
// tmux session (interactive, pauses the workflow at an approval gate).
const (
	AgentModeHeadless = "headless"
	AgentModeTmux     = "tmux"
)

// DefaultAgentSlug is the implicit fallback agent slug used when neither the
// step, the workflow, nor the top-level `default_agent:` names one. It is NOT
// synthesized by sakusen — `sakusen init` scaffolds an agent record under this
// slug, but a config that never defines it simply fails at step-run time with
// an instructive error (everything that doesn't spawn an agent keeps working).
const DefaultAgentSlug = "claude"

// AgentConfig defines a user-configured agent: the shell command sakusen runs
// to execute a workflow step. Agents are declared under the top-level
// `agents:` map (slug → record) in .sakusen.yml / ~/.sakusen.yml and referenced
// from workflows and steps via `agent: <slug>`.
//
// Commands are executed via `sh -c` in the task's working directory (worktree
// or repo root) with sakusen's environment contract exported:
//
//	SAKUSEN_TASK_ID       task id
//	SAKUSEN_STEP          step name
//	SAKUSEN_WORKTREE      absolute path of the task workdir
//	SAKUSEN_PROJECT_PATH  absolute path of the project repo root
//	SAKUSEN_PURPOSE       "step" (or "merge_conflict" for the conflict resolver)
//	SAKUSEN_TRACK_ID      task's track id (only when the task is on a track)
//	SAKUSEN_PROMPT_FILE   file containing the fully-resolved step prompt
//
// Headless mode additionally exports:
//
//	SAKUSEN_RESULT_FILE   file the command (pipeline) should write the agent's
//	                     final result text to; when absent after exit, sakusen
//	                     falls back to the tail of captured stdout (crude —
//	                     write the file)
//	SAKUSEN_SESSION_ID    only for agents that declare resume_command; the
//	                     pre-assigned session id (fresh or resumed)
//
// Tmux mode additionally exports (inside the session wrapper script):
//
//	SAKUSEN_DONE_DIR      directory sentinel files must be written to
//	SAKUSEN_DONE_PREFIX   filename prefix a sentinel for this step must use
//
// Turn-end signalling for tmux agents is the generic sentinel convention: when
// the agent finishes a unit of work, something (a hook, the agent itself, a
// userland idle-watcher) writes a file named
// "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s%N).json". The file's
// content MAY be a JSON object carrying "session_id" (an opaque, agent-native
// session identifier recorded for resume + chat-log lookup) and
// "transcript_path" (a chat transcript file). Agents that never write a
// sentinel are manual-advance: the task pauses until the user advances it.
type AgentConfig struct {
	// Mode is "headless" (default when empty) or "tmux".
	Mode string `yaml:"mode,omitempty"`

	// Command is the shell command that runs the agent (required).
	Command string `yaml:"command"`

	// ResumeCommand, when non-empty, marks the agent resumable.
	//
	// Tmux: after a daemon restart, sakusen runs this instead of Command with
	// SAKUSEN_SESSION_ID set to the recorded session id (captured from a
	// sentinel payload's session_id). Empty → restored sessions start fresh.
	//
	// Headless: declaring it opts the agent into session recording. Sakusen
	// pre-assigns a UUIDv4, records it before launch and exports it to Command
	// as SAKUSEN_SESSION_ID. When an interrupted or failed run of the same step
	// is re-entered, sakusen runs this with the same id and a fixed
	// continuation prompt in SAKUSEN_PROMPT_FILE, at most retry.max_resumes
	// times per session. A session-not-found failure falls back to a fresh run
	// of Command.
	ResumeCommand string `yaml:"resume_command,omitempty"`

	// ChatLogCommand (tmux only), when non-empty, is run to obtain the step's
	// chat log for the summarize_chat strategy: it must print the
	// conversation log on stdout. Env: SAKUSEN_SESSION_ID (recorded session id,
	// may be empty), SAKUSEN_TRANSCRIPT_PATH and SAKUSEN_SENTINEL_FILE (from the
	// step's most recent sentinel, when present). Empty → tmux steps of this
	// agent cannot capture summarize_chat context (they degrade to no context,
	// or fail when the step sets require_context: true).
	ChatLogCommand string `yaml:"chat_log_command,omitempty"`

	// Env holds extra environment variables exported to every spawn of this
	// agent (Command, ResumeCommand, and ChatLogCommand alike).
	Env map[string]string `yaml:"env,omitempty"`

	// Variants declares named child configs (variant name → partial record)
	// that inherit every field from this agent and override only what they
	// redefine; `env` merges per-key (variant wins, parent-only keys survive).
	// Each variant is expanded at load time into an ordinary registry entry
	// under the slug "<parent>:<variant>", referenceable anywhere an agent
	// slug is accepted. A ref may also stack several variants as modifiers in
	// any order ("<parent>:<mod>:<mod>"); such composed refs are expanded only
	// when they appear in the config, and two modifiers that set the same
	// field or env key to different values are a load-time error. Variants are
	// one level deep (no nesting), and a variant cannot unset a parent field —
	// a field left empty inherits; use a separate agent record when a field
	// must go away. Records in the resolved registry never carry Variants
	// (cleared during expansion).
	Variants map[string]AgentConfig `yaml:"variants,omitempty"`
}

// EffectiveMode returns the agent's mode, defaulting to headless when unset.
func (a *AgentConfig) EffectiveMode() string {
	if a.Mode == "" {
		return AgentModeHeadless
	}
	return a.Mode
}

// IsTmux reports whether the agent runs in tmux mode.
func (a *AgentConfig) IsTmux() bool {
	return a.EffectiveMode() == AgentModeTmux
}

// DefaultMergeConflictTimeout bounds a merge-conflict resolver pass when
// `merge_conflicts.timeout:` is unset.
const DefaultMergeConflictTimeout = "10m"

// MergeConflictsConfig configures the merge-conflict resolver system role:
// which registry agent runs it, how long a pass may take, and the prompt it
// receives. The agent only says HOW the resolver runs — the role-specific
// knobs live here.
//
// Merged wholesale across tiers: a `merge_conflicts:` block in .sakusen.yml
// replaces the global one entirely rather than being field-merged.
type MergeConflictsConfig struct {
	// Agent names the registry agent slug that resolves conflicts. The pass is
	// synchronous, so the agent must be headless (rejected at load otherwise).
	// Empty → the workflow's agent, with the implicit "claude" fallback when
	// that agent is tmux-mode. See Config.MergeConflictAgentFor.
	Agent string `yaml:"agent,omitempty"`

	// Timeout bounds one resolver pass (duration string). Empty →
	// DefaultMergeConflictTimeout.
	Timeout string `yaml:"timeout,omitempty"`

	// Prompt replaces the entire built-in resolver prompt body — it is not a
	// preamble or wrapper. Task and git template variables resolve as usual,
	// plus {{conflict.files}} (the conflicted-file list); step, loop, children
	// and track variables resolve empty (no step ran).
	Prompt string `yaml:"prompt,omitempty"`
}

// EffectiveTimeout returns the configured resolver timeout, or the default
// when unset. Parseability is validated at load.
func (m *MergeConflictsConfig) EffectiveTimeout() string {
	if strings.TrimSpace(m.Timeout) != "" {
		return m.Timeout
	}
	return DefaultMergeConflictTimeout
}

// SummarizerConfig configures the utility LLM sakusen shells out to for
// text-in/text-out work: chat/step summarization, the final task summarizer,
// AI title and slug generation, and `sakusen backfill-context`.
// SAKUSEN_PURPOSE identifies the call site ("summarize", "summarize_chat",
// "summarize_chat_chunk", "title", "slug", "backfill_context").
//
// Two ways to pick the runner, mutually exclusive:
//
//	agent:   a slug from the `agents:` registry (must be headless). The call
//	         runs the agent's command through the file contract — the prompt is
//	         written to SAKUSEN_PROMPT_FILE in a scratch directory and the
//	         answer is read back from SAKUSEN_RESULT_FILE (stdout-tail
//	         fallback), with SAKUSEN_PROJECT_PATH and the agent's env exported.
//	command: a bare shell command run via `sh -c` with the prompt piped on
//	         STDIN and the response printed on stdout.
//
// When no summarizer is configured, everything degrades gracefully: titles
// fall back to a truncated task input, slugs to a slugified title, summarize
// passes are skipped with a warning (or fail the task when a step sets
// require_context: true), and backfill-context errors out with an instructive
// message.
type SummarizerConfig struct {
	// Agent names the registry agent slug that runs summarizer calls.
	// Mutually exclusive with Command.
	Agent string `yaml:"agent,omitempty"`

	Command string `yaml:"command,omitempty"`

	// SlugAgent overrides Agent for slug generation (SAKUSEN_PURPOSE=slug)
	// only. Mutually exclusive with SlugCommand; falls back to the main
	// setting when unset.
	SlugAgent string `yaml:"slug_agent,omitempty"`

	// SlugCommand overrides Command for slug generation
	// (SAKUSEN_PURPOSE=slug) only, so slugs can run on a different model or
	// tool than the rest of the summarizer work. Falls back to Command when
	// unset.
	SlugCommand string `yaml:"slug_command,omitempty"`

	// MaxPromptBytes, when > 0, bounds the prompt size for a single
	// invocation: larger chat logs are summarized map-reduce style (split on
	// line boundaries into chunks below the ceiling, each chunk summarized,
	// then the chunk summaries reduced). 0 disables chunking.
	MaxPromptBytes int `yaml:"max_prompt_bytes,omitempty"`

	// TitlePrompt overrides the built-in AI title prompt (SAKUSEN_PURPOSE=title).
	// The task input is substituted for {{input}}; a prompt without the
	// placeholder gets the input appended.
	TitlePrompt string `yaml:"title_prompt,omitempty"`

	// SlugPrompt overrides the built-in AI slug prompt (SAKUSEN_PURPOSE=slug),
	// following the same {{input}} rule as TitlePrompt. The command's answer
	// becomes the slug verbatim — nothing shortens or re-shapes it.
	SlugPrompt string `yaml:"slug_prompt,omitempty"`
}

// Configured reports whether a summarizer runner (agent or command) is set.
func (s *SummarizerConfig) Configured() bool {
	return strings.TrimSpace(s.Agent) != "" || strings.TrimSpace(s.Command) != ""
}

// EffectiveSlugAgent returns the agent slug slug generation runs on:
// `slug_agent:` when set, otherwise the shared `agent:` — but only when the
// slug side hasn't been redirected to its own `slug_command:`.
func (s *SummarizerConfig) EffectiveSlugAgent() string {
	if strings.TrimSpace(s.SlugAgent) != "" {
		return s.SlugAgent
	}
	if strings.TrimSpace(s.SlugCommand) != "" {
		return ""
	}
	return s.Agent
}

// EffectiveSlugCommand returns the command slug generation runs: `slug_command:`
// when set, otherwise the shared `command:` — but only when the slug side
// hasn't been redirected to its own `slug_agent:`.
func (s *SummarizerConfig) EffectiveSlugCommand() string {
	if strings.TrimSpace(s.SlugCommand) != "" {
		return s.SlugCommand
	}
	if strings.TrimSpace(s.SlugAgent) != "" {
		return ""
	}
	return s.Command
}

// SlugConfigured reports whether AI slug generation has a runner to invoke.
func (s *SummarizerConfig) SlugConfigured() bool {
	return strings.TrimSpace(s.EffectiveSlugAgent()) != "" || strings.TrimSpace(s.EffectiveSlugCommand()) != ""
}

// ResolveAgent looks up an agent record by slug in the merged registry. The
// slug is canonicalized first, so every modifier ordering of a composed ref
// finds the single entry expansion stored under the canonical key; a malformed
// ref (duplicate modifier) resolves to nothing.
func (c *Config) ResolveAgent(slug string) (AgentConfig, bool) {
	key, err := canonicalAgentRef(slug)
	if err != nil {
		return AgentConfig{}, false
	}
	a, ok := c.Agents[key]
	return a, ok
}

// EffectiveDefaultAgentSlug returns the top-level `default_agent:` slug, or
// DefaultAgentSlug when unset.
func (c *Config) EffectiveDefaultAgentSlug() string {
	if c.DefaultAgent != "" {
		return c.DefaultAgent
	}
	return DefaultAgentSlug
}

// StepAgentSlug resolves the agent slug for a step following the cascade:
// step.agent → workflow.agent → top-level default_agent → "claude".
func (c *Config) StepAgentSlug(wf *WorkflowConfig, step *StepConfig) string {
	if step != nil && step.Agent != "" {
		return step.Agent
	}
	return c.WorkflowAgentSlug(wf)
}

// WorkflowAgentSlug resolves the workflow-level agent slug (workflow.agent →
// top-level default_agent → "claude"). This is the slug a step inherits when
// it doesn't set its own.
func (c *Config) WorkflowAgentSlug(wf *WorkflowConfig) string {
	if wf != nil && wf.Agent != "" {
		return wf.Agent
	}
	return c.EffectiveDefaultAgentSlug()
}

// StepAgent resolves the agent record that runs a step. Returns the resolved
// slug and record, or an error when the slug has no record in the registry —
// explicit refs are rejected at config load, so in practice this error means
// "nothing configured at all" and carries the `sakusen init` hint.
func (c *Config) StepAgent(wf *WorkflowConfig, step *StepConfig) (string, AgentConfig, error) {
	slug := c.StepAgentSlug(wf, step)
	agent, ok := c.ResolveAgent(slug)
	if !ok {
		return slug, AgentConfig{}, fmt.Errorf(
			"no agent %q configured: define it under `agents:` in .sakusen.yml (or set `agent:`/`default_agent:` to an existing slug); run `sakusen init` in a fresh project to scaffold defaults", slug)
	}
	return slug, agent, nil
}

// MergeConflictAgentFor resolves the agent that runs the merge-conflict
// resolver for a workflow, following the cascade: `merge_conflicts.agent:` →
// workflow.agent → default_agent → "claude". The resolver runs a synchronous
// pass, so the agent must be headless: an explicit `merge_conflicts.agent:` is
// rejected at config load when it is tmux-mode, while the lower cascade tiers
// fall back to the implicit "claude" record when it exists and is headless.
func (c *Config) MergeConflictAgentFor(wf *WorkflowConfig) (string, AgentConfig, error) {
	if slug := c.MergeConflicts.Agent; slug != "" {
		agent, ok := c.ResolveAgent(slug)
		if !ok {
			return slug, AgentConfig{}, fmt.Errorf("merge_conflicts.agent: unknown agent %q (no such slug under `agents:`)", slug)
		}
		if agent.IsTmux() {
			return slug, AgentConfig{}, fmt.Errorf("merge_conflicts.agent %q is tmux-mode: conflict resolution requires a headless agent", slug)
		}
		return slug, agent, nil
	}
	slug, agent, err := c.StepAgent(wf, nil)
	if err != nil {
		return slug, AgentConfig{}, err
	}
	if agent.IsTmux() {
		fallback, ok := c.ResolveAgent(DefaultAgentSlug)
		if !ok || fallback.IsTmux() {
			return slug, AgentConfig{}, fmt.Errorf("workflow agent %q is tmux-mode and no headless %q agent is configured", slug, DefaultAgentSlug)
		}
		return DefaultAgentSlug, fallback, nil
	}
	return slug, agent, nil
}

// SummarizerInvocation describes one resolved summarizer call: the shell
// command to run plus, when the runner came from the agents registry, its slug
// and env. A non-empty AgentSlug selects the file contract
// (SAKUSEN_PROMPT_FILE / SAKUSEN_RESULT_FILE); otherwise the prompt is piped
// on stdin.
type SummarizerInvocation struct {
	AgentSlug string
	Command   string
	Env       map[string]string
}

// UsesAgent reports whether the call runs a registry agent (file contract).
func (i SummarizerInvocation) UsesAgent() bool {
	return i.AgentSlug != ""
}

// SummarizerInvocation resolves the runner for every summarizer call except
// slug generation. ok is false when no summarizer is configured.
func (c *Config) SummarizerInvocation() (SummarizerInvocation, bool) {
	return c.SummarizerInvocationFor(&c.Summarizer)
}

// SummarizerInvocationFor resolves an explicitly supplied summarizer block
// against this config's agent registry, for callers that hold their own copy
// of the block (the workflow engine snapshots one).
func (c *Config) SummarizerInvocationFor(s *SummarizerConfig) (SummarizerInvocation, bool) {
	return c.summarizerInvocation(s.Agent, s.Command)
}

// SummarizerSlugInvocation resolves the runner for slug generation
// (`slug_agent:`/`slug_command:`, falling back to the shared setting).
func (c *Config) SummarizerSlugInvocation() (SummarizerInvocation, bool) {
	return c.summarizerInvocation(c.Summarizer.EffectiveSlugAgent(), c.Summarizer.EffectiveSlugCommand())
}

// summarizerInvocation prefers the agent slug over the bare command; the two
// are mutually exclusive at load time, so the preference only matters for
// configs assembled in code. An unresolvable slug reports "not configured" —
// load-time validation rejects it long before this.
func (c *Config) summarizerInvocation(agentSlug, command string) (SummarizerInvocation, bool) {
	if slug := strings.TrimSpace(agentSlug); slug != "" {
		agent, ok := c.ResolveAgent(slug)
		if !ok {
			return SummarizerInvocation{}, false
		}
		return SummarizerInvocation{AgentSlug: slug, Command: agent.Command, Env: agent.Env}, true
	}
	if strings.TrimSpace(command) == "" {
		return SummarizerInvocation{}, false
	}
	return SummarizerInvocation{Command: command}, true
}

// StepIsTmux reports whether a step resolves to a tmux-mode agent. An
// unresolvable slug reports false (the step will fail with a clear error at
// run time anyway).
func (c *Config) StepIsTmux(wf *WorkflowConfig, step *StepConfig) bool {
	// A parallel group runs no agent of its own, and its branches are
	// validated headless — so it is never a tmux step, even when the cascade
	// the group itself would fall back to (workflow / default_agent) is
	// tmux-mode.
	if step.IsParallel() || step.IsFanout() {
		return false
	}
	_, agent, err := c.StepAgent(wf, step)
	if err != nil {
		return false
	}
	return agent.IsTmux()
}

// FirstStepIsTmux returns true when the workflow has at least one step and
// that step resolves to a tmux-mode agent. Tmux-first workflows may be started
// without an input since the user drives the session interactively.
func (c *Config) FirstStepIsTmux(wf *WorkflowConfig) bool {
	if wf == nil || len(wf.Steps) == 0 {
		return false
	}
	return c.StepIsTmux(wf, &wf.Steps[0])
}

// resolveAndValidateAgents finalizes the merged agent registry: validates
// user-authored records (slug format, record shape, variant declarations),
// expands `variants:` into flat `parent:variant` entries, expands every
// composed ref the config actually mentions into its canonical entry, resolves
// `agent_aliases:` into ordinary registry entries, then validates every agent
// reference reachable from the resolved config (explicit refs, loop-step mode
// constraints, and the removed {{claude_command}} tmux-setup-command
// variable). Called by Load / LoadForProject after workflows and tiers are
// fully merged. Record validation runs BEFORE expansion so the strict
// kebab-case slug rule applies to user-authored keys only — a colon-shaped
// registry key can then only be expansion-made.
func resolveAndValidateAgents(cfg *Config) error {
	if err := validateAgentRecords(cfg.Agents); err != nil {
		return err
	}
	declared, err := expandAgentVariants(cfg)
	if err != nil {
		return err
	}
	cfg.agentVariants = declared
	if err := expandComposedAgentRefs(cfg, declared); err != nil {
		return err
	}
	if err := resolveAgentAliases(cfg); err != nil {
		return err
	}
	return validateAgentRefs(cfg)
}

// validateAgentRecords checks every user-authored agent record: slug format,
// record shape, and variant declarations (kebab-case names, no nesting).
// Shared by the full load-time validation (resolveAndValidateAgents, which
// runs it pre-expansion) and single-file diagnosis (validateProject).
func validateAgentRecords(agents map[string]AgentConfig) error {
	for slug, a := range agents {
		if !validKebabCaseName.MatchString(slug) {
			return fmt.Errorf("agents: invalid agent slug %q (must be kebab-case: [a-z0-9-]+)", slug)
		}
		for name, v := range a.Variants {
			if !validKebabCaseName.MatchString(name) {
				return fmt.Errorf("agent %q: invalid variant name %q (must be kebab-case: [a-z0-9-]+)", slug, name)
			}
			if len(v.Variants) > 0 {
				return fmt.Errorf("agent %q variant %q: nested variants are not supported — declare each combination as its own variant of %q", slug, name, slug)
			}
		}
		if err := validateAgentRecordShape(slug, &a); err != nil {
			return err
		}
	}
	return nil
}

// validateAgentRecordShape checks a single record's shape: mode, required
// command, and tmux-only fields. Applied to user-authored records and to
// resolved variant records after inheritance.
func validateAgentRecordShape(slug string, a *AgentConfig) error {
	switch a.EffectiveMode() {
	case AgentModeHeadless, AgentModeTmux:
	default:
		return fmt.Errorf("agent %q: invalid mode %q (must be %q or %q)", slug, a.Mode, AgentModeHeadless, AgentModeTmux)
	}
	if strings.TrimSpace(a.Command) == "" {
		return fmt.Errorf("agent %q: command is required", slug)
	}
	if a.ResumeCommand != "" && strings.TrimSpace(a.ResumeCommand) == "" {
		return fmt.Errorf("agent %q: resume_command must not be blank", slug)
	}
	if !a.IsTmux() && a.ChatLogCommand != "" {
		return fmt.Errorf("agent %q: chat_log_command is only valid for tmux-mode agents", slug)
	}
	return nil
}

// expandAgentVariants inserts each declared variant into the registry as an
// ordinary entry under "<parent>:<variant>" and clears the Variants field on
// stored records so nothing downstream sees it. Resolved variant records are
// shape-checked against their effective (post-inheritance) field set, so e.g.
// a variant that switches a tmux parent to headless while inheriting
// chat_log_command fails here. Assumes validateAgentRecords already vetted the
// declarations. Returns the per-parent variant declarations (parent slug →
// variant name → partial record) so composed-ref expansion can still reach
// them after Variants is cleared on stored records.
func expandAgentVariants(cfg *Config) (map[string]map[string]AgentConfig, error) {
	var parents []string
	for slug, a := range cfg.Agents {
		if len(a.Variants) > 0 {
			parents = append(parents, slug)
		}
	}
	sort.Strings(parents)
	declared := make(map[string]map[string]AgentConfig, len(parents))
	for _, slug := range parents {
		parent := cfg.Agents[slug]
		declared[slug] = parent.Variants
		names := make([]string, 0, len(parent.Variants))
		for name := range parent.Variants {
			names = append(names, name)
		}
		sort.Strings(names)
		for _, name := range names {
			key := slug + ":" + name
			resolved := resolveVariant(parent, parent.Variants[name])
			if err := validateAgentRecordShape(key, &resolved); err != nil {
				return nil, err
			}
			cfg.Agents[key] = resolved
		}
		parent.Variants = nil
		cfg.Agents[slug] = parent
	}
	return declared, nil
}

// resolveVariant builds a variant's effective record: a field left unset
// inherits the parent's value, a set field overrides it wholesale, and env
// merges per-key (variant wins, parent-only keys survive).
func resolveVariant(parent, v AgentConfig) AgentConfig {
	out := parent
	out.Variants = nil
	if v.Mode != "" {
		out.Mode = v.Mode
	}
	if v.Command != "" {
		out.Command = v.Command
	}
	if v.ResumeCommand != "" {
		out.ResumeCommand = v.ResumeCommand
	}
	if v.ChatLogCommand != "" {
		out.ChatLogCommand = v.ChatLogCommand
	}
	if len(v.Env) > 0 {
		env := make(map[string]string, len(parent.Env)+len(v.Env))
		for k, val := range parent.Env {
			env[k] = val
		}
		for k, val := range v.Env {
			env[k] = val
		}
		out.Env = env
	}
	return out
}

// splitAgentRef parses an agent ref ("parent[:modifier]*") into its parent slug
// and its modifier set sorted alphabetically. Sorting is what makes modifier
// order irrelevant: every permutation of one set yields the same registry key.
func splitAgentRef(ref string) (string, []string, error) {
	parts := strings.Split(ref, ":")
	mods := append([]string(nil), parts[1:]...)
	seen := make(map[string]bool, len(mods))
	for _, m := range mods {
		if seen[m] {
			return "", nil, fmt.Errorf("agent ref %q: duplicate modifier %q", ref, m)
		}
		seen[m] = true
	}
	sort.Strings(mods)
	return parts[0], mods, nil
}

// joinAgentRef builds a registry key from a parent slug and its sorted
// modifiers — the one place the canonical key shape is defined.
func joinAgentRef(parent string, mods []string) string {
	if len(mods) == 0 {
		return parent
	}
	return parent + ":" + strings.Join(mods, ":")
}

// canonicalAgentRef returns the registry key for an agent ref: the parent slug
// followed by its modifiers in sorted order. Refs with zero or one modifier
// canonicalize to themselves.
func canonicalAgentRef(ref string) (string, error) {
	parent, mods, err := splitAgentRef(ref)
	if err != nil {
		return "", err
	}
	return joinAgentRef(parent, mods), nil
}

// agentRef is an agent ref exactly as authored plus the config location it came
// from, which prefixes any error about it.
type agentRef struct {
	ref   string
	where string
}

// collectAgentRefs returns every agent ref reachable from the resolved config
// (default_agent, workflow and step `agent:`, alias targets), deduplicated by
// ref string and sorted so errors are deterministic.
func collectAgentRefs(cfg *Config) []agentRef {
	where := make(map[string]string)
	add := func(ref, loc string) {
		if ref == "" {
			return
		}
		if _, dup := where[ref]; !dup {
			where[ref] = loc
		}
	}
	add(cfg.DefaultAgent, "default_agent")
	for i := range cfg.Workflows {
		wf := &cfg.Workflows[i]
		add(wf.Agent, fmt.Sprintf("workflow %q", wf.Name))
		for j := range wf.Steps {
			step := &wf.Steps[j]
			add(step.Agent, fmt.Sprintf("workflow %q step %q", wf.Name, step.Name))
			if !step.IsParallel() {
				continue
			}
			// Branch refs count too, so a composed ref used ONLY inside a
			// branch still gets its registry entry materialized.
			for _, b := range step.Parallel.Branches {
				add(b.Agent, fmt.Sprintf("workflow %q step %q branch %q", wf.Name, step.Name, b.Name))
			}
		}
	}
	aliases := make([]string, 0, len(cfg.AgentAliases))
	for name := range cfg.AgentAliases {
		aliases = append(aliases, name)
	}
	sort.Strings(aliases)
	for _, name := range aliases {
		add(cfg.AgentAliases[name], fmt.Sprintf("agent_aliases: alias %q", name))
	}
	refs := make([]agentRef, 0, len(where))
	for ref, loc := range where {
		refs = append(refs, agentRef{ref: ref, where: loc})
	}
	sort.Slice(refs, func(i, j int) bool { return refs[i].ref < refs[j].ref })
	return refs
}

// expandComposedAgentRefs inserts a registry entry for every composed ref (two
// or more modifiers) that actually appears in the config, keyed by its
// canonical form — only referenced combinations are materialized, never a
// parent's whole cross product. Runs after expandAgentVariants, which supplies
// the variant declarations since stored records no longer carry them, and
// before alias resolution so an alias may target a composed ref. Unknown
// parents are left to validateAgentRefs / alias resolution, which already
// report them as unknown agents.
func expandComposedAgentRefs(cfg *Config, declared map[string]map[string]AgentConfig) error {
	for _, r := range collectAgentRefs(cfg) {
		parent, mods, err := splitAgentRef(r.ref)
		if err != nil {
			return fmt.Errorf("%s: %w", r.where, err)
		}
		if len(mods) < 2 {
			continue
		}
		key := joinAgentRef(parent, mods)
		if _, exists := cfg.Agents[key]; exists {
			continue
		}
		parentRec, ok := cfg.Agents[parent]
		if !ok {
			continue
		}
		rec, err := composeAgentRecord(parent, key, parentRec, declared[parent], mods, r)
		if err != nil {
			return err
		}
		if err := validateAgentRecordShape(key, &rec); err != nil {
			return err
		}
		cfg.Agents[key] = rec
	}
	return nil
}

// composeAgentRecord applies a ref's modifiers onto the parent record with the
// same semantics as a single variant. Every modifier must be a declared
// variant of that parent, and two modifiers that set the same field or env key
// to different values are rejected; with conflicts out of the way, application
// order cannot change the result.
func composeAgentRecord(parentSlug, canonical string, parent AgentConfig, variants map[string]AgentConfig, mods []string, r agentRef) (AgentConfig, error) {
	fields := []struct {
		name string
		get  func(*AgentConfig) string
	}{
		{"mode", func(a *AgentConfig) string { return a.Mode }},
		{"command", func(a *AgentConfig) string { return a.Command }},
		{"resume_command", func(a *AgentConfig) string { return a.ResumeCommand }},
		{"chat_log_command", func(a *AgentConfig) string { return a.ChatLogCommand }},
	}
	type setter struct{ modifier, value string }
	setFields := make(map[string]setter, len(fields))
	setEnv := make(map[string]setter)

	out := parent
	out.Variants = nil
	for _, m := range mods {
		v, ok := variants[m]
		if !ok {
			return AgentConfig{}, fmt.Errorf("%s: agent ref %q: unknown modifier %q for agent %q (declared variants: %s)",
				r.where, r.ref, m, parentSlug, declaredVariantNames(variants))
		}
		for _, f := range fields {
			val := f.get(&v)
			if val == "" {
				continue
			}
			if prev, dup := setFields[f.name]; dup && prev.value != val {
				return AgentConfig{}, fmt.Errorf("%s: agent ref %q: modifiers %q and %q both set %s to different values",
					r.where, canonical, prev.modifier, m, f.name)
			}
			setFields[f.name] = setter{modifier: m, value: val}
		}
		envKeys := make([]string, 0, len(v.Env))
		for k := range v.Env {
			envKeys = append(envKeys, k)
		}
		sort.Strings(envKeys)
		for _, k := range envKeys {
			if prev, dup := setEnv[k]; dup && prev.value != v.Env[k] {
				return AgentConfig{}, fmt.Errorf("%s: agent ref %q: modifiers %q and %q both set env %s to different values",
					r.where, canonical, prev.modifier, m, k)
			}
			setEnv[k] = setter{modifier: m, value: v.Env[k]}
		}
		out = resolveVariant(out, v)
	}
	return out, nil
}

// declaredVariantNames lists a parent's variant names for error messages.
func declaredVariantNames(variants map[string]AgentConfig) string {
	if len(variants) == 0 {
		return "none"
	}
	names := make([]string, 0, len(variants))
	for name := range variants {
		names = append(names, name)
	}
	sort.Strings(names)
	return strings.Join(names, ", ")
}

// validateAgentAliasNames checks that every alias name is a plain kebab-case
// slug (colons rejected — an alias is a stable semantic name, never a
// variant-shaped key). Shared by resolveAgentAliases and single-file
// diagnosis (validateProject), which cannot resolve targets because they may
// live in another tier.
func validateAgentAliasNames(aliases map[string]string) error {
	for name := range aliases {
		if !validKebabCaseName.MatchString(name) {
			return fmt.Errorf("agent_aliases: invalid alias name %q (must be kebab-case: [a-z0-9-]+)", name)
		}
	}
	return nil
}

// resolveAgentAliases inserts each `agent_aliases:` entry into the registry
// as a copy of its target's record, making the alias an ordinary agent name.
// Runs after variant and composed-ref expansion so targets may be plain
// agents, `parent:variant` slugs, or composed refs. Every alias is validated
// against the pre-alias registry before any is inserted, so alias→alias chains
// can never resolve through insertion order.
func resolveAgentAliases(cfg *Config) error {
	if len(cfg.AgentAliases) == 0 {
		return nil
	}
	if err := validateAgentAliasNames(cfg.AgentAliases); err != nil {
		return err
	}
	names := make([]string, 0, len(cfg.AgentAliases))
	for name := range cfg.AgentAliases {
		names = append(names, name)
	}
	sort.Strings(names)
	resolved := make(map[string]AgentConfig, len(names))
	for _, name := range names {
		target := cfg.AgentAliases[name]
		if _, exists := cfg.Agents[name]; exists {
			return fmt.Errorf("agent_aliases: alias %q collides with an existing agent or variant slug", name)
		}
		if _, chained := cfg.AgentAliases[target]; chained {
			return fmt.Errorf("agent_aliases: alias %q targets alias %q — alias chains are not supported; point it directly at an agent or variant", name, target)
		}
		rec, ok := cfg.ResolveAgent(target)
		if !ok {
			return fmt.Errorf("agent_aliases: alias %q targets unknown agent %q (no such slug under `agents:`)", name, target)
		}
		resolved[name] = rec
	}
	for name, rec := range resolved {
		cfg.Agents[name] = rec
	}
	return nil
}

// validateAgentRefs checks agent references against the merged registry.
func validateAgentRefs(cfg *Config) error {
	// Explicit refs must resolve. The implicit "claude" fallback is exempt so
	// a config with no agents at all still loads (task CRUD, TUI, etc. keep
	// working); running a step then fails with the instructive StepAgent error.
	checkRef := func(slug, where string) error {
		if slug == "" {
			return nil
		}
		if _, ok := cfg.ResolveAgent(slug); !ok {
			return fmt.Errorf("%s: unknown agent %q (no such slug under `agents:`)", where, slug)
		}
		return nil
	}
	if err := checkRef(cfg.DefaultAgent, "default_agent"); err != nil {
		return err
	}
	// System roles run synchronous passes, so an explicitly named agent must
	// resolve AND be headless. The conflict resolver's lower cascade tiers can
	// still fall back to "claude" (see MergeConflictAgentFor).
	headlessRoleRefs := []struct{ slug, where string }{
		{cfg.MergeConflicts.Agent, "merge_conflicts.agent"},
		{cfg.Summarizer.Agent, "summarizer.agent"},
		{cfg.Summarizer.SlugAgent, "summarizer.slug_agent"},
	}
	for _, ref := range headlessRoleRefs {
		if err := checkRef(ref.slug, ref.where); err != nil {
			return err
		}
		if ref.slug == "" {
			continue
		}
		if agent, ok := cfg.ResolveAgent(ref.slug); ok && agent.IsTmux() {
			return fmt.Errorf("%s %q: must be a headless agent (tmux-mode agents cannot run synchronous passes)", ref.where, ref.slug)
		}
	}
	if err := validateRoleBlocks(cfg.MergeConflicts, cfg.Summarizer); err != nil {
		return err
	}
	for i := range cfg.Workflows {
		if err := firstIssueErr(workflowAgentRefIssues(cfg, &cfg.Workflows[i])); err != nil {
			return err
		}
	}

	if strings.Contains(cfg.TmuxSetupCommand, "{{claude_command}}") {
		return fmt.Errorf("tmux-setup-command: template variable {{claude_command}} was removed — use {{agent_command}} (the resolved agent command) or {{run_agent}} (the wrapper script)")
	}
	for i := range cfg.Workflows {
		if err := firstIssueErr(workflowClaudeCommandIssues(&cfg.Workflows[i])); err != nil {
			return err
		}
	}

	return nil
}

// workflowAgentIssues collects every agent problem of one workflow.
func workflowAgentIssues(cfg *Config, wf *WorkflowConfig) []workflowIssue {
	return append(workflowAgentRefIssues(cfg, wf), workflowClaudeCommandIssues(wf)...)
}

// workflowClaudeCommandIssues rejects the removed {{claude_command}} variable
// in the workflow's tmux-setup-command.
func workflowClaudeCommandIssues(wf *WorkflowConfig) []workflowIssue {
	if !strings.Contains(wf.TmuxSetupCommand, "{{claude_command}}") {
		return nil
	}
	const rest = "template variable {{claude_command}} was removed — use {{agent_command}} or {{run_agent}}"
	iss := newIssue(issueAgent, "tmux-setup-command", "workflow %q tmux-setup-command: %s", wf.Name, rest)
	iss.brief = "tmux-setup-command: " + rest
	return []workflowIssue{iss}
}

// workflowAgentRefIssues checks one workflow's agent refs against the merged
// registry. The first issue is what validateAgentRefs reports for it, so the
// emission order is part of that contract.
func workflowAgentRefIssues(cfg *Config, wf *WorkflowConfig) []workflowIssue {
	var out []workflowIssue
	checkRef := func(slug, where, path string) {
		if slug == "" {
			return
		}
		if _, ok := cfg.ResolveAgent(slug); !ok {
			iss := newIssue(issueUnknownAgent, path, "%s: unknown agent %q (no such slug under `agents:`)", where, slug).
				suggest(slug, registryAgentKeys(cfg.Agents))
			iss.brief = fmt.Sprintf("unknown agent %q", slug)
			iss.listValid = true
			out = append(out, iss)
		}
	}
	// add reports an agent rule; the dynamic wording drops the workflow name.
	add := func(path, step, rest string) {
		iss := newIssue(issueAgent, path, "workflow %q step %q: %s", wf.Name, step, rest)
		iss.brief = fmt.Sprintf("step %q: %s", step, rest)
		out = append(out, iss)
	}
	checkRef(wf.Agent, fmt.Sprintf("workflow %q", wf.Name), "agent")
	for j := range wf.Steps {
		step := &wf.Steps[j]
		path := fmt.Sprintf("steps[%d]", j)
		checkRef(step.Agent, fmt.Sprintf("workflow %q step %q", wf.Name, step.Name), path+".agent")
		// Loop steps must run headless: a tmux step pauses the engine, so
		// a loop over it could never iterate. Only enforceable when the
		// slug resolves; an unresolvable implicit slug fails at run time.
		if step.Loop != nil {
			if agent, ok := cfg.ResolveAgent(cfg.StepAgentSlug(wf, step)); ok && agent.IsTmux() {
				add(path+".loop", step.Name, "loop steps cannot use a tmux-mode agent")
			}
		}
		// Explicit advance only changes how the tmux monitor treats
		// sentinels; a headless step would silently ignore it.
		if step.ExplicitAdvance() {
			if agent, ok := cfg.ResolveAgent(cfg.StepAgentSlug(wf, step)); ok && !agent.IsTmux() {
				add(path+".advance", step.Name, "advance: explicit requires a tmux-mode agent")
			}
		}
		// Fanout children run unattended; a missing child workflow is
		// reported by validateFanoutTargets.
		if step.IsFanout() && step.Fanout.IsNodes() {
			for n := range step.Fanout.Nodes {
				child := findWorkflowByName(cfg, step.Fanout.EffectiveNodeWorkflow(n))
				if child == nil {
					continue
				}
				for k := range child.Steps {
					if cfg.StepIsTmux(child, &child.Steps[k]) {
						add(fmt.Sprintf("%s.fanout.nodes[%d].workflow", path, n), step.Name,
							fmt.Sprintf("fanout node %q workflow %q step %q resolves to a tmux-mode agent (fanout children must run headless)", step.Fanout.Nodes[n].Name, child.Name, child.Steps[k].Name))
					}
				}
			}
		} else if step.IsFanout() {
			if child := findWorkflowByName(cfg, step.Fanout.Workflow); child != nil {
				for k := range child.Steps {
					if cfg.StepIsTmux(child, &child.Steps[k]) {
						add(path+".fanout.workflow", step.Name,
							fmt.Sprintf("fanout workflow %q step %q resolves to a tmux-mode agent (fanout children must run headless)", child.Name, child.Steps[k].Name))
					}
				}
			}
		}
		// Parallel branches run concurrently and are joined synchronously,
		// so they must be headless for the same reason loop steps are.
		if step.IsParallel() {
			for k := range step.Parallel.Branches {
				branchPath := fmt.Sprintf("%s.parallel.branches[%d].agent", path, k)
				declared := step.Parallel.Branches[k].Agent
				checkRef(declared, fmt.Sprintf("workflow %q step %q branch %q", wf.Name, step.Name, step.Parallel.Branches[k].Name), branchPath)
				eff := step.Parallel.EffectiveBranch(k, step)
				slug := cfg.StepAgentSlug(wf, &eff)
				if agent, ok := cfg.ResolveAgent(slug); ok && agent.IsTmux() {
					iss := newIssue(issueAgent, branchPath, "workflow %q step %q branch %q: parallel branches cannot use a tmux-mode agent %q", wf.Name, step.Name, eff.Name, slug)
					iss.brief = fmt.Sprintf("step %q branch %q: parallel branches cannot use a tmux-mode agent %q", step.Name, eff.Name, slug)
					out = append(out, iss)
				}
			}
		}
	}
	return out
}

// registryAgentKeys returns the registry's slugs in sorted order.
func registryAgentKeys(agents map[string]AgentConfig) []string {
	keys := make([]string, 0, len(agents))
	for k := range agents {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

// expandDynamicAgentRefs composes the refs one workflow uses but the registry
// lacks, adding them to cfg (a scratch copy) and returning them by canonical
// key. It reports one issue per failing location, each at the ref's path.
func expandDynamicAgentRefs(cfg *Config, wf *WorkflowConfig) (map[string]AgentConfig, []workflowIssue) {
	memo := make(map[string]string)
	composed := make(map[string]AgentConfig)
	var issues []workflowIssue

	expand := func(ref string) string {
		parent, mods, err := splitAgentRef(ref)
		if err != nil {
			return err.Error()
		}
		key := joinAgentRef(parent, mods)
		if _, exists := cfg.Agents[key]; exists || len(mods) == 0 {
			return ""
		}
		parentRec, ok := cfg.Agents[parent]
		if !ok {
			return "" // left to the unknown-agent check
		}
		rec, err := composeAgentRecord(parent, key, parentRec, cfg.agentVariants[parent], mods, agentRef{ref: ref})
		if err != nil {
			return strings.TrimPrefix(err.Error(), ": ")
		}
		if err := validateAgentRecordShape(key, &rec); err != nil {
			return err.Error()
		}
		// A modifier without env leaves rec sharing its parent's map.
		rec.Env = maps.Clone(rec.Env)
		cfg.Agents[key] = rec
		composed[key] = rec
		return ""
	}
	check := func(ref, path string) {
		if ref == "" {
			return
		}
		msg, done := memo[ref]
		if !done {
			msg = expand(ref)
			memo[ref] = msg
		}
		if msg != "" {
			iss := newIssue(issueAgent, path, "%s", msg)
			iss.value = ref
			issues = append(issues, iss)
		}
	}

	check(wf.Agent, "agent")
	for j := range wf.Steps {
		step := &wf.Steps[j]
		check(step.Agent, fmt.Sprintf("steps[%d].agent", j))
		if !step.IsParallel() {
			continue
		}
		for k := range step.Parallel.Branches {
			check(step.Parallel.Branches[k].Agent, fmt.Sprintf("steps[%d].parallel.branches[%d].agent", j, k))
		}
	}
	return composed, issues
}

// validateRoleBlocks checks the system-role blocks against rules decidable
// from a single file: a role picks EITHER a registry agent or a bare command,
// never both, and the conflict-resolver timeout must parse (a typo would
// otherwise be swallowed by GetStepTimeout's silent fallback). Shared by the
// full load path and single-file diagnosis; slug existence and headless-ness
// are cross-tier and checked in validateAgentRefs only.
func validateRoleBlocks(mc MergeConflictsConfig, sum SummarizerConfig) error {
	if strings.TrimSpace(sum.Agent) != "" && strings.TrimSpace(sum.Command) != "" {
		return fmt.Errorf("summarizer: `agent:` and `command:` are mutually exclusive — `agent:` runs a registry agent through the prompt/result file contract, `command:` a bare command on stdin/stdout")
	}
	if strings.TrimSpace(sum.SlugAgent) != "" && strings.TrimSpace(sum.SlugCommand) != "" {
		return fmt.Errorf("summarizer: `slug_agent:` and `slug_command:` are mutually exclusive")
	}
	if t := strings.TrimSpace(mc.Timeout); t != "" {
		if _, err := time.ParseDuration(t); err != nil {
			return fmt.Errorf("merge_conflicts.timeout: invalid duration %q: %w", mc.Timeout, err)
		}
	}
	return nil
}

// mergeAgents overlays the src agent map onto dst per slug: a slug redefined
// in a more-local tier wins wholesale (records are not field-merged).
func mergeAgents(dst map[string]AgentConfig, src map[string]AgentConfig) map[string]AgentConfig {
	if len(src) == 0 {
		return dst
	}
	if dst == nil {
		dst = make(map[string]AgentConfig, len(src))
	}
	for slug, a := range src {
		dst[slug] = a
	}
	return dst
}

// mergeAgentAliases overlays the src alias map onto dst per key: an alias
// redefined in a more-local tier re-points the target.
func mergeAgentAliases(dst map[string]string, src map[string]string) map[string]string {
	if len(src) == 0 {
		return dst
	}
	if dst == nil {
		dst = make(map[string]string, len(src))
	}
	for name, target := range src {
		dst[name] = target
	}
	return dst
}

// removedProjectKeys maps removed .sakusen.yml top-level keys to their
// migration errors. Hard load-time errors, no back-compat mapping.
var removedProjectKeys = map[string]string{
	"claude":                       "the `claude:` block was removed: define agents under the top-level `agents:` map instead (run `sakusen init` in a fresh project for scaffolded claude agent records)",
	"yolo":                         "`yolo:` was removed with the `claude:` block: put permission flags (e.g. --dangerously-skip-permissions) directly in your agent's `command`",
	"system_prompt":                "`system_prompt:` was removed: bake system-prompt flags into your agent's `command` (e.g. claude --append-system-prompt \"...\") or fold the text into step prompts",
	"allowed_summarization_models": "`allowed_summarization_models` was removed: summarization now runs the top-level `summarizer:` command; pick the model inside that command",
	"periodic":                     "`periodic:` was removed: declare the steps under `workflows:` and bind them with a `routines:` entry (`- name: <name>` + `workflow: <workflow>`), which also carries the cadence, pins and priority",
	"merge_conflict_agent":         "`merge_conflict_agent:` was removed: set `agent:` inside the top-level `merge_conflicts:` block instead (it also holds the resolver's `timeout:` and `prompt:`)",
}

// checkRemovedProjectKeys scans the top level of a config document for removed
// keys and returns their migration errors. Applied to both .sakusen.yml /
// ~/.sakusen.yml and the global ~/.config/sakusen/config.yaml (whose old shape
// also carried `claude:`/`yolo:`). Works on the raw bytes so the friendly
// message fires even though yaml decoding would silently drop the unknown key.
func checkRemovedProjectKeys(data []byte) error {
	var node yaml.Node
	if err := yaml.Unmarshal(data, &node); err != nil {
		return nil //nolint:nilerr // surface the parse error from the main decode path
	}
	root := &node
	if root.Kind == yaml.DocumentNode && len(root.Content) > 0 {
		root = root.Content[0]
	}
	if root.Kind != yaml.MappingNode {
		return nil
	}
	for i := 0; i+1 < len(root.Content); i += 2 {
		key := root.Content[i]
		if key.Kind != yaml.ScalarNode {
			continue
		}
		if msg, removed := removedProjectKeys[key.Value]; removed {
			return fmt.Errorf("%s", msg)
		}
	}
	return nil
}
