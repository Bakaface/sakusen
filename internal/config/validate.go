package config

import (
	"bytes"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"gopkg.in/yaml.v3"
)

// Diagnostic carries a non-fatal validation warning surfaced by ValidateFile
// (e.g. file-based workflow loaded but not referenced from .sakusen.yml, which
// is legal but hides the workflow from menus).
type Diagnostic struct {
	Severity string `json:"severity"` // "warning"
	Message  string `json:"message"`
	// Path and Line locate the finding in a dynamic workflow's YAML.
	Path string `json:"path,omitempty"`
	Line int    `json:"line,omitempty"`
}

// Located renders the diagnostic with its YAML location, when it has one.
func (d Diagnostic) Located() string {
	return formatLocated(d.Path, d.Line, d.Message)
}

const noWorktreeMergeWarning = "on_complete: merge never runs because the workflow pins worktree: false — no-worktree tasks are left uncommitted and nothing is merged"

// validOnCompleteValues lists the accepted on_complete values.
var validOnCompleteValues = map[string]bool{
	"":       true, // empty falls back to default
	"commit": true,
	"merge":  true,
	"none":   true,
}

// validTmuxNestedAttachBehaviors lists the accepted tmux_nested_attach_behavior values.
var validTmuxNestedAttachBehaviors = map[string]bool{
	"":       true, // empty falls back to default
	"switch": true,
	"nest":   true,
}

// validPriorities lists the accepted default_priority values.
var validPriorities = map[string]bool{
	"":       true, // empty falls back to default
	"low":    true,
	"medium": true,
	"high":   true,
	"urgent": true,
}

// ValidateFile validates a Sakusen config file the way Diagnose does. It
// catches:
//   - YAML syntax errors
//   - Unknown top-level / nested fields (typos like `worktree_sync_paths`)
//   - Workflow loop misconfiguration (forward gotos, bad max_iterations, etc.)
//   - Invalid summarization strategies
//   - Invalid enum values (git.on_complete, default_priority, tmux_nested_attach_behavior)
//   - Duplicate workflow / step names
//   - File-based workflow errors (missing refs, inline/file collisions, bad filenames)
//   - Agent refs, alias targets and composed variant refs that don't resolve
//     against the merged global + project registry
//
// ValidateFile also surfaces non-fatal warnings (e.g. unreferenced file-based
// workflows, on_complete: merge combined with a worktree: false pin, a
// {{steps.<name>}} prompt ref naming no step or branch of its workflow, or a
// project overlay using bare step refs that drops global steps) —
// those are returned via Diagnose for callers that want to display them. ValidateFile's bool error return path only fires for fatal issues.
func ValidateFile(path string) error {
	_, err := Diagnose(path)
	return err
}

// Diagnose validates a Sakusen config file and returns any non-fatal warnings
// collected during validation. Fatal errors are returned via the error result.
// The single-file phase warns about unknown {{steps.<name>}} prompt refs and
// global steps a project overlay drops; the merged phase adds nothing to them.
//
// It runs the single-file checks of DiagnoseFileOnly first, then loads the
// file merged with the global tier (~/.config/sakusen/config.yaml,
// ~/.sakusen.yml, ~/.sakusen/workflows/, track workflows) through the same
// pipeline as LoadForProject, so cross-tier errors such as unknown agent refs
// are reported. A global config that fails to load is a fatal error.
//
// The merged phase also warns when an explicit worktree: false pin (workflow or
// routine) meets an effective on_complete: merge, which Finalize skips. Neither
// DiagnoseFileOnly nor the project's default worktree preference (stored in the
// daemon DB, invisible here) is covered.
func Diagnose(path string) ([]Diagnostic, error) {
	diagnostics, err := DiagnoseFileOnly(path)
	if err != nil {
		return nil, err
	}

	absPath, err := filepath.Abs(path)
	if err != nil {
		return nil, err
	}
	projectFile := absPath
	if isGlobalSakusenYml(absPath) {
		// loadCommon already merges this file as the global tier.
		projectFile = ""
	}
	merged, err := loadMerged(filepath.Dir(absPath), projectFile)
	if err != nil {
		var gerr *globalTierError
		if errors.As(err, &gerr) && !isSamePath(gerr.path, absPath) {
			return nil, fmt.Errorf("global config %s: %w", gerr.path, gerr.err)
		}
		return nil, err
	}
	return append(diagnostics, finalizeDiagnostics(merged, projectFile == "")...), nil
}

// finalizeDiagnostics warns about every workflow and routine whose explicit
// worktree: false pin meets an effective on_complete: merge: no-worktree tasks
// skip on_complete entirely, so the merge never happens. Global-tier workflows
// are reported only when the global file itself is being validated, so a
// project's diagnostics never blame it for a pin it does not contain.
func finalizeDiagnostics(cfg *Config, validatingGlobal bool) []Diagnostic {
	var out []Diagnostic
	pinsNoWorktree := func(p *bool) bool { return p != nil && !*p }
	reported := func(wf *WorkflowConfig) bool {
		return pinsNoWorktree(wf.Worktree) && (validatingGlobal || !wf.FromGlobal)
	}
	for i := range cfg.Workflows {
		wf := &cfg.Workflows[i]
		if reported(wf) && cfg.EffectiveOnComplete(wf.Name) == "merge" {
			out = append(out, Diagnostic{
				Severity: "warning",
				Message:  fmt.Sprintf("workflow %q: %s", wf.Name, noWorktreeMergeWarning),
			})
		}
	}
	for i := range cfg.Routines {
		r := &cfg.Routines[i]
		wf := findWorkflowByName(cfg, r.Workflow)
		// A workflow that pins false itself was already reported above.
		if wf == nil || !pinsNoWorktree(r.Worktree) || reported(wf) {
			continue
		}
		if cfg.EffectiveOnComplete(r.Workflow) == "merge" {
			out = append(out, Diagnostic{
				Severity: "warning",
				Message:  fmt.Sprintf("routine %q: workflow %q has on_complete: merge but the routine pins worktree: false — the merge is skipped and changes are left uncommitted", r.Name, r.Workflow),
			})
		}
	}
	return out
}

// DiagnoseFileOnly validates a single config file without merging the global
// tier. The global ~/.sakusen.yml is consulted only as a workflow pool for
// string refs; agent refs, alias targets and role-agent slugs are not
// resolved, since they may point at agents defined in another tier.
func DiagnoseFileOnly(path string) ([]Diagnostic, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, fmt.Errorf("read config: %w", err)
	}

	// Surface removed keys (claude:, yolo:, system_prompt:, ...) with their
	// migration messages before the strict decode turns them into generic
	// "field not found" errors.
	if err := checkRemovedProjectKeys(data); err != nil {
		return nil, err
	}

	var proj ProjectConfig
	dec := yaml.NewDecoder(bytes.NewReader(data))
	dec.KnownFields(true)
	if err := dec.Decode(&proj); err != nil {
		return nil, fmt.Errorf("parse yaml: %w", err)
	}

	baseDir := filepath.Dir(path)
	filePool, err := loadWorkflowFilePool(baseDir)
	if err != nil {
		return nil, err
	}

	// Build the global workflow pool (resolved workflows from ~/.sakusen.yml
	// and ~/.sakusen/workflows/) so project configs that reference global
	// workflows by string ref validate cleanly. Skipped when the file under
	// validation IS the global config itself.
	globalPool, err := loadGlobalPoolForValidation(path)
	if err != nil {
		return nil, fmt.Errorf("load global config: %w", err)
	}

	return validateProject(&proj, filePool, globalPool, baseDir)
}

// loadGlobalPoolForValidation resolves the global ~/.sakusen.yml into a
// globalWorkflowPool. Returns nil (no global pool) when no global config
// exists or when skipPath matches the global path (avoiding self-recursion
// when the validation target IS the global config).
//
//nolint:nilnil,nilerr // a nil pool with nil error means "no global pool"
func loadGlobalPoolForValidation(skipPath string) (*globalWorkflowPool, error) {
	globalYml := getGlobalSakusenYmlPath()
	if globalYml == "" {
		return nil, nil
	}
	// Resolve to absolute paths to avoid false negatives when skipPath was
	// passed as a relative path.
	absGlobal, err := filepath.Abs(globalYml)
	if err == nil {
		globalYml = absGlobal
	}
	absSkip, err := filepath.Abs(skipPath)
	if err == nil {
		skipPath = absSkip
	}
	if globalYml == skipPath {
		return nil, nil
	}

	tmpCfg := defaultConfig()
	if err := loadProjectConfig(globalYml, tmpCfg); err != nil {
		// A malformed or unresolvable global config must not break diagnosis of
		// the project file. Fall back to no global pool: project refs to global
		// workflows will then surface as ordinary "unresolved ref" findings
		// rather than a fatal load error unrelated to the file under validation.
		return nil, nil
	}
	return snapshotGlobalPool(tmpCfg), nil
}

// isGlobalSakusenYml reports whether absPath is the global ~/.sakusen.yml.
func isGlobalSakusenYml(absPath string) bool {
	globalYml := getGlobalSakusenYmlPath()
	return globalYml != "" && isSamePath(globalYml, absPath)
}

func isSamePath(a, b string) bool {
	absA, errA := filepath.Abs(a)
	absB, errB := filepath.Abs(b)
	return errA == nil && errB == nil && absA == absB
}

// validateProject runs structural validation on a parsed ProjectConfig.
// Returns any non-fatal warnings (e.g. unreferenced file-based workflows).
//
// globalPool, when non-nil, supplies workflows defined in the global
// ~/.sakusen.yml so that project-level string refs to global workflows
// validate without surfacing "missing file" errors.
//
// baseDir is the directory holding the file under validation; it anchors the
// project tier of the {{prompt.<name>}} include search.
func validateProject(proj *ProjectConfig, filePool *workflowFilePool, globalPool *globalWorkflowPool, baseDir string) ([]Diagnostic, error) {
	// Enum sanity
	if !validOnCompleteValues[proj.OnComplete] {
		return nil, fmt.Errorf(`on_complete: invalid value %q (must be "commit", "merge", or "none")`, proj.OnComplete)
	}
	if !validTmuxNestedAttachBehaviors[proj.TmuxNestedAttachBehavior] {
		return nil, fmt.Errorf(`tmux_nested_attach_behavior: invalid value %q (must be "switch" or "nest")`, proj.TmuxNestedAttachBehavior)
	}
	if !validPriorities[proj.DefaultPriority] {
		return nil, fmt.Errorf(`default_priority: invalid value %q (must be "low", "medium", "high", or "urgent")`, proj.DefaultPriority)
	}

	// tmux: is read daemon-level (like max_workers), but an unparseable
	// duration or a negative cap is a load error wherever it is written, so
	// surface it here with the same rules the merge path applies.
	if err := applyTmuxConfig(defaultConfig(), proj.Tmux); err != nil {
		return nil, err
	}
	if err := applyMergeConfig(defaultConfig(), proj.Merge); err != nil {
		return nil, err
	}
	if err := applyGitVerifyTimeout(defaultConfig(), proj.Git.VerifyTimeout); err != nil {
		return nil, err
	}
	if err := applyGitVerifyRetries(defaultConfig(), proj.Git.VerifyRetries); err != nil {
		return nil, err
	}
	if err := validateGitVerifyFailureKeys(proj.Git); err != nil {
		return nil, err
	}
	if err := applyGitCommitMessageTimeout(defaultConfig(), proj.Git.CommitMessageTimeout); err != nil {
		return nil, err
	}
	if err := applyRetryConfig(defaultConfig(), proj.Retry); err != nil {
		return nil, err
	}
	if err := applyIdleTimeout(defaultConfig(), "project", proj.IdleTimeout); err != nil {
		return nil, err
	}

	// Agent record shapes are checkable from the file alone. Refs (step/
	// workflow `agent:`, default_agent) may point at agents defined in the
	// global tier, so they are resolved by Diagnose's merged phase instead.
	if err := validateAgentRecords(proj.Agents); err != nil {
		return nil, err
	}
	// Alias names are checkable from the file alone; targets are resolved in
	// the merged phase for the same cross-tier reason as agent refs.
	if err := validateAgentAliasNames(proj.AgentAliases); err != nil {
		return nil, err
	}
	// System-role blocks: only the file-local rules (agent/command exclusivity,
	// timeout syntax). Whether a referenced slug exists and is headless is
	// cross-tier, so it is checked in the merged phase.
	var mergeConflicts MergeConflictsConfig
	if proj.MergeConflicts != nil {
		mergeConflicts = *proj.MergeConflicts
	}
	var summarizer SummarizerConfig
	if proj.Summarizer != nil {
		summarizer = *proj.Summarizer
	}
	if err := validateRoleBlocks(mergeConflicts, summarizer); err != nil {
		return nil, err
	}

	// Capture whether any on-disk files exist before resolution mutates the
	// pool, so we can warn when files exist but .sakusen.yml has no listing.
	hadFiles := filePool != nil && len(filePool.byName) > 0

	// Reuse the production assembly path to apply identical validation rules
	// (loops, steps, summarization strategies, pins) the daemon enforces at
	// load time.
	cfg := defaultConfig()
	cfg.globalPool = globalPool
	if err := resolveWorkflows(cfg, proj, filePool); err != nil {
		return nil, err
	}

	if err := validateUniqueNames(cfg); err != nil {
		return nil, err
	}

	// Routines may bind "<slug>:<name>" track workflows, which the full load
	// appends after project resolution. They are assembled on a scratch copy
	// so the hidden-workflow warning below keeps ignoring them.
	routineCfg := *cfg
	routineCfg.Workflows = append([]WorkflowConfig(nil), cfg.Workflows...)
	if err := appendTrackWorkflows(&routineCfg, baseDir); err != nil {
		return nil, err
	}
	if err := validateRoutines(&routineCfg); err != nil {
		return nil, err
	}
	// The needed-node on_complete rule cascades through this file's top-level
	// value; unset is left "" because only the merged load knows the global tier.
	routineCfg.OnComplete = proj.OnComplete
	if err := validateFanoutTargets(&routineCfg); err != nil {
		return nil, err
	}

	// Every {{prompt.<name>}} include must resolve to a file on disk — an
	// unresolved include would reach an agent as literal placeholder text.
	// merge_conflicts is carried over by hand: cfg here is a bare
	// defaultConfig() that resolveWorkflows never populates from proj.
	cfg.MergeConflicts = mergeConflicts
	if err := validatePromptIncludes(cfg, PromptDirs(baseDir)); err != nil {
		return nil, err
	}

	var diagnostics []Diagnostic

	// Sub-minute @every cadences parse fine but the scheduler polls on a 30s
	// tick, so they are observed at tick resolution — surface that as a
	// warning rather than silently under-delivering.
	for i := range cfg.Routines {
		r := &cfg.Routines[i]
		if rest, ok := strings.CutPrefix(r.Cadence, "@every "); ok {
			if d, err := time.ParseDuration(strings.TrimSpace(rest)); err == nil && d < time.Minute {
				diagnostics = append(diagnostics, Diagnostic{
					Severity: "warning",
					Message: fmt.Sprintf(
						"routine %q: sub-minute cadence %q is observed at the scheduler's ~30s tick resolution, not to the second",
						r.Name, r.Cadence),
				})
			}
		}
	}

	// When on-disk files exist but .sakusen.yml has no workflows listing, every
	// file becomes hidden — surface a single aggregate warning rather than one
	// per file (which would all describe the same oversight).
	if hadFiles && len(proj.Workflows) == 0 {
		diagnostics = append(diagnostics, Diagnostic{
			Severity: "warning",
			Message:  "workflows: file(s) under .sakusen/workflows/ are hidden because there is no workflows listing in .sakusen.yml",
		})
	} else {
		// Otherwise surface a warning for each unreferenced file-based workflow.
		// A workflow a routine binds or a fanout step spawns is reachable by
		// design, so it is never "unreferenced", and telling the user to list
		// it (which would put a child-only workflow in the picker) would be
		// wrong advice.
		referenced := make(map[string]bool, len(cfg.Routines))
		for i := range cfg.Routines {
			referenced[cfg.Routines[i].Workflow] = true
		}
		for i := range routineCfg.Workflows {
			for _, name := range routineCfg.Workflows[i].FanoutTargets() {
				referenced[name] = true
			}
		}
		for _, wf := range cfg.Workflows {
			if wf.Hidden && !referenced[wf.Name] {
				diagnostics = append(diagnostics, Diagnostic{
					Severity: "warning",
					Message: fmt.Sprintf(
						"workflow %q from %s is hidden — add it to the .sakusen.yml workflows listing to make it active",
						wf.Name, wf.Source),
				})
			}
		}
	}

	return append(diagnostics, workflowRefDiagnostics(cfg, PromptDirs(baseDir))...), nil
}

// workflowRefDiagnostics warns, per workflow defined by the file under
// validation, about global steps its overlay drops and about {{steps.<name>}}
// placeholders that name no step, branch or node and so render as "".
// Global-pool workflows are skipped so a project is never blamed for them.
func workflowRefDiagnostics(cfg *Config, dirs []string) []Diagnostic {
	var out []Diagnostic
	for i := range cfg.Workflows {
		wf := &cfg.Workflows[i]
		if wf.FromGlobal {
			continue
		}
		if len(wf.droppedBaseSteps) > 0 {
			out = append(out, Diagnostic{
				Severity: "warning",
				Message: fmt.Sprintf(
					"workflow %q: overlay drops global steps: %s (neither referenced nor redefined; list them as bare step refs to keep them, or ignore if the omission is intended)",
					wf.Name, strings.Join(wf.droppedBaseSteps, ", ")),
			})
		}
		out = append(out, stepRefDiagnostics(wf, dirs)...)
	}
	return out
}

// stepRefDiagnostics scans the same prompt fields validatePromptIncludes does,
// after include expansion, for {{steps.<name>}} refs outside AllStepNames.
func stepRefDiagnostics(wf *WorkflowConfig, dirs []string) []Diagnostic {
	var out []Diagnostic
	for _, f := range stepRefFindings(wf, dirs) {
		out = append(out, Diagnostic{
			Severity: "warning",
			Message: fmt.Sprintf("%s references %s, which names no step or branch of workflow %q and resolves to an empty string",
				f.where, f.placeholder, wf.Name),
		})
	}
	return out
}

// stepRefFinding is one {{steps.<name>}} placeholder naming no step or branch.
type stepRefFinding struct {
	path, where, placeholder, name string
}

func stepRefFindings(wf *WorkflowConfig, dirs []string) []stepRefFinding {
	known := make(map[string]bool)
	for _, n := range wf.AllStepNames() {
		known[n] = true
	}
	var out []stepRefFinding
	forEachPromptField(wf, func(text, where, path string) {
		if strings.Contains(text, promptIncludeOpen) {
			expanded, err := ExpandPromptIncludes(text, dirs)
			if err != nil {
				return
			}
			text = expanded
		}
		reported := make(map[string]bool)
		for _, m := range stepRefRe.FindAllStringSubmatch(text, -1) {
			name := strings.TrimSuffix(m[1], ".context")
			if known[name] || reported[m[0]] {
				continue
			}
			reported[m[0]] = true
			out = append(out, stepRefFinding{path: path, where: where, placeholder: m[0], name: name})
		}
	})
	return out
}

// forEachPromptField visits a workflow's templated prompt strings with a
// human-readable location and their YAML path.
func forEachPromptField(wf *WorkflowConfig, visit func(text, where, path string)) {
	visit(wf.SummarizerPrompt, fmt.Sprintf("workflow %q: summarizer_prompt", wf.Name), "summarizer_prompt")
	for j := range wf.Steps {
		s := &wf.Steps[j]
		at := fmt.Sprintf("steps[%d]", j)
		visit(s.Prompt, fmt.Sprintf("workflow %q: step %q: prompt", wf.Name, s.Name), at+".prompt")
		visit(s.SummarizationPrompt, fmt.Sprintf("workflow %q: step %q: summarization_prompt", wf.Name, s.Name), at+".summarization_prompt")
		if !s.IsParallel() {
			continue
		}
		for k := range s.Parallel.Branches {
			b := &s.Parallel.Branches[k]
			bAt := fmt.Sprintf("%s.parallel.branches[%d]", at, k)
			visit(b.Prompt, fmt.Sprintf("workflow %q: step %q: branch %q: prompt", wf.Name, s.Name, b.Name), bAt+".prompt")
			visit(b.SummarizationPrompt, fmt.Sprintf("workflow %q: step %q: branch %q: summarization_prompt", wf.Name, s.Name, b.Name), bAt+".summarization_prompt")
		}
	}
}

// validateRoutines checks the resolved routines: bindings for correctness:
//  1. names are non-empty, kebab-case and unique
//  2. the referenced workflow is set and resolves
//  3. at most one of cadence / after is set; the cadence parses with the
//     routine cron parser; after names another routine, with no cycles
//  4. the priority is a known value
//  5. the effective pins (routine over workflow) are internally consistent
//  6. a TRIGGERED routine (cadence or after) whose effective input is empty
//     may not reference {{task.input}} anywhere in the workflow — an automatic
//     fire has nobody to ask. An on-demand routine in that state is legal: its
//     run surfaces require the input argument instead (see
//     Config.RoutineRequiresInput).
//  7. a notifications override is well-formed and its notify_if names a step
//     of the bound workflow
//  8. the effective worktree pin is not false when the workflow has a parallel
//     group with isolation: worktree
func validateRoutines(cfg *Config) error {
	seen := make(map[string]bool, len(cfg.Routines))
	for i := range cfg.Routines {
		r := &cfg.Routines[i]
		if r.Name == "" {
			return fmt.Errorf("routines: entry %d is missing a name", i)
		}
		if !validKebabCaseName.MatchString(r.Name) {
			return fmt.Errorf("routines: invalid name %q (must be kebab-case)", r.Name)
		}
		if seen[r.Name] {
			return fmt.Errorf("routines: duplicate name %q", r.Name)
		}
		seen[r.Name] = true

		if r.Workflow == "" {
			return fmt.Errorf("routine %q: `workflow` is required (routines are bindings: define steps under `workflows:`)", r.Name)
		}
		wf := findWorkflowByName(cfg, r.Workflow)
		if wf == nil {
			return fmt.Errorf("routine %q: referenced workflow %q does not exist", r.Name, r.Workflow)
		}

		if r.Cadence != "" && r.After != "" {
			return fmt.Errorf("routine %q: cadence and after are mutually exclusive", r.Name)
		}
		if r.Cadence != "" {
			if _, err := ParseRoutineCadence(r.Cadence); err != nil {
				return fmt.Errorf("routine %q: invalid cadence %q: %w", r.Name, r.Cadence, err)
			}
		}

		if r.Priority != "" && !validPriorities[r.Priority] {
			return fmt.Errorf("routine %q: invalid priority %q (must be \"low\", \"medium\", \"high\", or \"urgent\")", r.Name, r.Priority)
		}

		if err := r.ValidatePins(wf); err != nil {
			return err
		}
		if pins := r.EffectivePins(wf); pins.Worktree != nil && !*pins.Worktree {
			if group, ok := wf.isolatedGroup(); ok {
				return fmt.Errorf("routine %q: workflow %q parallel group %q sets isolation: worktree but the routine pins worktree: false",
					r.Name, r.Workflow, group)
			}
		}

		if r.Notifications != nil {
			if err := r.Notifications.validate(wf); err != nil {
				return fmt.Errorf("routine %q: %w", r.Name, err)
			}
		}

		if r.IsTriggered() && r.EffectivePins(wf).Input == "" {
			if ref, ok := findTaskInputRef(wf); ok {
				trigger := "a cadence"
				if r.After != "" {
					trigger = "an after trigger"
				}
				return fmt.Errorf("routine %q: %s references {{task.input}} but no input is set and the routine has %s", r.Name, ref, trigger)
			}
		}
	}
	return validateRoutineAfter(cfg)
}

// validateRoutineAfter checks that every after: names another routine and that
// after: chains do not loop back on themselves.
func validateRoutineAfter(cfg *Config) error {
	after := make(map[string]string, len(cfg.Routines))
	for i := range cfg.Routines {
		after[cfg.Routines[i].Name] = cfg.Routines[i].After
	}
	for i := range cfg.Routines {
		r := &cfg.Routines[i]
		if r.After == "" {
			continue
		}
		if r.After == r.Name {
			return fmt.Errorf("routine %q: after must name another routine, not itself", r.Name)
		}
		if _, ok := after[r.After]; !ok {
			return fmt.Errorf("routine %q: after references unknown routine %q", r.Name, r.After)
		}
		visited := map[string]bool{r.Name: true}
		for cur := r.After; cur != ""; cur = after[cur] {
			if visited[cur] {
				return fmt.Errorf("routine %q: after chain forms a cycle through %q", r.Name, cur)
			}
			visited[cur] = true
		}
	}
	return nil
}

// findTaskInputRef locates the first {{task.input}} reference in a workflow's step
// (or parallel-branch) prompts, describing it for error messages.
func findTaskInputRef(wf *WorkflowConfig) (string, bool) {
	for i := range wf.Steps {
		step := &wf.Steps[i]
		if strings.Contains(step.Prompt, "{{task.input}}") {
			return fmt.Sprintf("step %q", step.Name), true
		}
		if !step.IsParallel() {
			continue
		}
		for _, b := range step.Parallel.Branches {
			if strings.Contains(b.Prompt, "{{task.input}}") {
				return fmt.Sprintf("step %q branch %q", step.Name, b.Name), true
			}
		}
	}
	return "", false
}

// findWorkflowByName locates a workflow by an exact name match in the resolved
// flat engine list (cfg.Workflows — which also carries hidden entries such as
// unreferenced pool files and "<slug>:<name>" track workflows). It does NOT
// add or strip prefixes.
func findWorkflowByName(cfg *Config, name string) *WorkflowConfig {
	for i := range cfg.Workflows {
		if cfg.Workflows[i].Name == name {
			return &cfg.Workflows[i]
		}
	}
	return nil
}

// validateUniqueNames ensures workflow names are unique across the flat list and
// that step names are unique within each workflow.
func validateUniqueNames(cfg *Config) error {
	seenWf := make(map[string]bool, len(cfg.Workflows))
	for _, wf := range cfg.Workflows {
		if seenWf[wf.Name] {
			return fmt.Errorf("workflows: duplicate workflow name %q", wf.Name)
		}
		seenWf[wf.Name] = true
	}

	// Step names and parallel-branch names share one namespace (both are
	// addressable as {{steps.<name>.context}}), so uniqueness spans both.
	for _, wf := range cfg.Workflows {
		seen := make(map[string]bool, len(wf.Steps))
		claim := func(name, kind string) error {
			if name == "" {
				return fmt.Errorf("workflow %q: %s is missing a name", wf.Name, kind)
			}
			if seen[name] {
				return fmt.Errorf("workflow %q: duplicate step name %q", wf.Name, name)
			}
			seen[name] = true
			return nil
		}
		for i := range wf.Steps {
			step := &wf.Steps[i]
			if err := claim(step.Name, "step"); err != nil {
				return err
			}
			if step.IsFanout() {
				for _, n := range step.Fanout.Nodes {
					if err := claim(n.Name, fmt.Sprintf("step %q: fanout node", step.Name)); err != nil {
						return err
					}
				}
			}
			if !step.IsParallel() {
				continue
			}
			for _, b := range step.Parallel.Branches {
				if err := claim(b.Name, fmt.Sprintf("step %q: branch", step.Name)); err != nil {
					return err
				}
			}
		}
	}
	return nil
}
