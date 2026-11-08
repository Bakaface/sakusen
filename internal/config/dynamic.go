package config

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strconv"
	"strings"

	"gopkg.in/yaml.v3"
)

// DynamicWorkflowPrefix starts the name of every task-owned dynamic workflow.
const DynamicWorkflowPrefix = "dynamic:"

// DynamicWorkflowName returns the workflow name of task id's dynamic workflow.
func DynamicWorkflowName(id int64) string {
	return DynamicWorkflowPrefix + strconv.FormatInt(id, 10)
}

// IsDynamicWorkflowName reports whether name is in the dynamic namespace.
func IsDynamicWorkflowName(name string) bool {
	return strings.HasPrefix(name, DynamicWorkflowPrefix)
}

// DynamicWorkflowResult is the outcome of validating a throwaway workflow.
type DynamicWorkflowResult struct {
	// Workflow is nil whenever Errors is non-empty. Its Name is empty: the
	// daemon assigns one.
	Workflow *WorkflowConfig
	// Errors holds every fatal problem, sorted by line then path.
	Errors      []WorkflowError
	Diagnostics []Diagnostic
	// ComposedAgents holds, by canonical key, the stacked-modifier refs that
	// appear only in this document; the base registry lacks them.
	ComposedAgents map[string]AgentConfig
}

// WorkflowError is one fatal problem in a dynamic workflow. Message is the
// finished text, suggestions included; Valid and DidYouMean restate them.
type WorkflowError struct {
	Path       string   `json:"path"`
	Line       int      `json:"line"`
	Kind       string   `json:"kind"`
	Message    string   `json:"message"`
	Value      string   `json:"value,omitempty"`
	DidYouMean string   `json:"did_you_mean,omitempty"`
	Valid      []string `json:"valid_values,omitempty"`
}

func (e WorkflowError) Error() string {
	return formatLocated(e.Path, e.Line, e.Message)
}

// formatLocated renders "<path> (line N): <message>", leaving out the parts of
// the location that are unset.
func formatLocated(path string, line int, message string) string {
	switch {
	case path != "" && line > 0:
		return fmt.Sprintf("%s (line %d): %s", path, line, message)
	case path != "":
		return path + ": " + message
	case line > 0:
		return fmt.Sprintf("line %d: %s", line, message)
	}
	return message
}

// ParseDynamicWorkflow validates a workflow YAML document against a project's
// merged config, reporting every problem in one pass. base must be non-nil and
// is never mutated.
func ParseDynamicWorkflow(data []byte, base *Config) *DynamicWorkflowResult {
	res := &DynamicWorkflowResult{}
	root, syntaxErr := decodeSingleDocument(data)
	if syntaxErr != nil {
		res.Errors = []WorkflowError{*syntaxErr}
		return res
	}
	// Lines are resolved against an untouched copy: the walker deletes keys.
	located, _ := decodeSingleDocument(data)

	var fatal []WorkflowError
	if assertNoNameField(data) != nil {
		fatal = append(fatal, nameForbiddenError())
		deleteMappingKey(root, "name")
	}
	walker := newSchemaWalker()
	walker.mapping(root, workflowConfigType, "")
	fatal = append(fatal, walker.errs...)

	if aliasErr := aliasProblem(root); aliasErr != nil {
		res.Errors = finishErrors(append(fatal, *aliasErr), located)
		return res
	}

	var wf WorkflowConfig
	if err := root.Decode(&wf); err != nil {
		fatal = append(fatal, WorkflowError{Kind: issueSyntax, Line: yamlErrorLine(err), Message: err.Error()})
		res.Errors = finishErrors(fatal, located)
		return res
	}
	wf.Name = ""

	// Agent checks need composed refs in the registry, but only in a scratch
	// copy: base must stay as loaded.
	scratch := *base
	scratch.Agents = maps.Clone(base.Agents)
	if scratch.Agents == nil {
		scratch.Agents = make(map[string]AgentConfig)
	}
	composed, expandIssues := expandDynamicAgentRefs(&scratch, &wf)
	if len(composed) > 0 {
		res.ComposedAgents = composed
	}

	issues := dynamicStructureIssues(&wf)
	issues = append(issues, wf.pinIssues()...)
	issues = append(issues, wf.loopIssues()...)
	issues = append(issues, wf.stepIssues()...)
	issues = append(issues, wf.onCompleteIssues()...)
	issues = append(issues, wf.notificationIssues()...)
	issues = append(issues, resolvedRetryIssues(&scratch, &wf)...)
	issues = append(issues, expandIssues...)
	issues = append(issues, dropShadowedUnknownAgents(workflowAgentIssues(&scratch, &wf), expandIssues)...)
	issues = append(issues, dynamicFanoutTargetIssues(&scratch, &wf)...)
	dirs := PromptDirs(base.ProjectDir)
	issues = append(issues, dynamicPromptIssues(&wf, dirs)...)

	for _, iss := range issues {
		if !underRemovedPath(iss.path, walker.removed) {
			fatal = append(fatal, iss.toError())
		}
	}
	res.Errors = finishErrors(fatal, located)
	res.Diagnostics = dynamicDiagnostics(&wf, base, dirs, located)
	if len(res.Errors) == 0 {
		res.Workflow = &wf
	}
	return res
}

// decodeSingleDocument parses data into its one root mapping.
func decodeSingleDocument(data []byte) (*yaml.Node, *WorkflowError) {
	dec := yaml.NewDecoder(bytes.NewReader(data))
	var doc yaml.Node
	if err := dec.Decode(&doc); err != nil {
		if errors.Is(err, io.EOF) {
			return nil, &WorkflowError{Kind: issueSyntax, Line: 1, Message: "workflow document is empty"}
		}
		return nil, &WorkflowError{Kind: issueSyntax, Line: yamlErrorLine(err), Message: err.Error()}
	}
	var extra yaml.Node
	switch err := dec.Decode(&extra); {
	case errors.Is(err, io.EOF):
	case err != nil:
		return nil, &WorkflowError{Kind: issueSyntax, Line: yamlErrorLine(err), Message: err.Error()}
	default:
		return nil, &WorkflowError{Kind: issueSyntax, Line: extra.Line, Message: "expected a single YAML document, found more than one"}
	}
	root := doc.Content[0]
	if root.Kind != yaml.MappingNode {
		return nil, &WorkflowError{Kind: issueSyntax, Line: root.Line, Message: "workflow document must be a mapping with a `steps:` list"}
	}
	return root, nil
}

var yamlLineRe = regexp.MustCompile(`line (\d+)`)

func yamlErrorLine(err error) int {
	if m := yamlLineRe.FindStringSubmatch(err.Error()); m != nil {
		if n, convErr := strconv.Atoi(m[1]); convErr == nil && n > 0 {
			return n
		}
	}
	return 1
}

func nameForbiddenError() WorkflowError {
	return WorkflowError{Kind: issueNameForbidden, Path: "name", Message: "dynamic workflows must not set `name:` (the daemon assigns the name)"}
}

func deleteMappingKey(node *yaml.Node, key string) {
	for i := 0; i+1 < len(node.Content); i += 2 {
		if node.Content[i].Kind == yaml.ScalarNode && node.Content[i].Value == key {
			node.Content = slices.Delete(node.Content, i, i+2)
			return
		}
	}
}

// dynamicStructureIssues reports what a dynamic workflow may not be: empty, or
// built on bare step refs, which resolve against a same-named global workflow.
func dynamicStructureIssues(wf *WorkflowConfig) []workflowIssue {
	if len(wf.Steps) == 0 {
		return []workflowIssue{newIssue(issueMissingSteps, "steps", "a dynamic workflow must define at least one step under `steps:`")}
	}
	var out []workflowIssue
	for i := range wf.Steps {
		if wf.Steps[i].ref {
			out = append(out, newIssue(issueStepRef, fmt.Sprintf("steps[%d]", i),
				"bare step reference %q is not allowed: a dynamic workflow has no base workflow to merge from, so define the step inline", wf.Steps[i].Name))
		}
	}
	return out
}

// resolvedRetryIssues applies the cross-field retry rule to the workflow and
// to every step or branch with its own block. Blocks with an invalid field are
// skipped: retryIssues already reports them.
func resolvedRetryIssues(cfg *Config, wf *WorkflowConfig) []workflowIssue {
	var out []workflowIssue
	check := func(from RetryPolicy, r *RetryConfig, path string) RetryPolicy {
		p, err := from.overlay(r)
		if err != nil {
			return from
		}
		if err := p.validate(); err != nil {
			out = append(out, newIssue(issueRetry, path, "%v", err))
		}
		return p
	}
	wfPolicy := check(cfg.baseRetryPolicy(), wf.Retry, "retry")
	for i := range wf.Steps {
		step := &wf.Steps[i]
		path := fmt.Sprintf("steps[%d]", i)
		if step.Retry != nil {
			check(wfPolicy, step.Retry, path+".retry")
		}
		if !step.IsParallel() {
			continue
		}
		// A branch's own block replaces its group's rather than layering on it.
		for j := range step.Parallel.Branches {
			if b := &step.Parallel.Branches[j]; b.Retry != nil {
				check(wfPolicy, b.Retry, fmt.Sprintf("%s.parallel.branches[%d].retry", path, j))
			}
		}
	}
	return out
}

// dropShadowedUnknownAgents removes the unknown-agent issue at a location whose
// ref already has a more specific composition error.
func dropShadowedUnknownAgents(issues, expandIssues []workflowIssue) []workflowIssue {
	failed := make(map[string]bool, len(expandIssues))
	for _, iss := range expandIssues {
		failed[iss.path] = true
	}
	return slices.DeleteFunc(issues, func(iss workflowIssue) bool {
		return iss.kind == issueUnknownAgent && failed[iss.path]
	})
}

func dynamicFanoutTargetIssues(cfg *Config, wf *WorkflowConfig) []workflowIssue {
	var out []workflowIssue
	for i := range wf.Steps {
		step := &wf.Steps[i]
		if !step.IsFanout() {
			continue
		}
		// A missing workflow on a from-fanout is already a step issue.
		if !step.Fanout.IsNodes() && step.Fanout.Workflow == "" {
			continue
		}
		out = append(out, fanoutTargetIssues(cfg, wf, step, i)...)
	}
	return out
}

// dynamicPromptIssues resolves each {{prompt.<name>}} separately so every
// failure in a string is reported.
func dynamicPromptIssues(wf *WorkflowConfig, dirs []string) []workflowIssue {
	known := promptFileNames(dirs)
	var out []workflowIssue
	forEachPromptField(wf, func(text, _, path string) {
		if !strings.Contains(text, promptIncludeOpen) {
			return
		}
		for _, m := range promptIncludePattern.FindAllStringSubmatch(text, -1) {
			if _, err := ExpandPromptIncludes(m[0], dirs); err != nil {
				iss := newIssue(issuePromptInclude, path, "%v", err)
				if strings.Contains(err.Error(), "not found") {
					iss = iss.suggest(m[1], known)
				}
				out = append(out, iss)
			}
		}
		if rest := promptIncludePattern.ReplaceAllString(text, ""); strings.Contains(rest, promptIncludeOpen) {
			if _, err := ExpandPromptIncludes(rest, dirs); err != nil {
				out = append(out, newIssue(issuePromptInclude, path, "%v", err))
			}
		}
	})
	return out
}

// promptFileNames lists the includable passage names in dirs.
func promptFileNames(dirs []string) []string {
	var names []string
	for _, dir := range dirs {
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, e := range entries {
			if !e.IsDir() && filepath.Ext(e.Name()) == ".md" {
				names = append(names, strings.TrimSuffix(e.Name(), ".md"))
			}
		}
	}
	slices.Sort(names)
	return slices.Compact(names)
}

func dynamicDiagnostics(wf *WorkflowConfig, base *Config, dirs []string, located *yaml.Node) []Diagnostic {
	var out []Diagnostic
	add := func(path, message string) {
		out = append(out, Diagnostic{Severity: "warning", Message: message, Path: path, Line: lineForPath(located, path)})
	}
	names := wf.AllStepNames()
	for _, f := range stepRefFindings(wf, dirs) {
		msg := fmt.Sprintf("references %s, which names no step or branch of this workflow and resolves to an empty string", f.placeholder)
		if closest := closestMatch(f.name, names); closest != "" {
			msg += fmt.Sprintf("; did you mean %q?", closest)
		}
		add(f.path, msg)
	}
	if wf.Worktree != nil && !*wf.Worktree {
		onComplete := wf.OnComplete
		if onComplete == "" {
			onComplete = base.OnComplete
		}
		if onComplete == "merge" {
			add("worktree", noWorktreeMergeWarning)
		}
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Line != out[j].Line {
			return out[i].Line < out[j].Line
		}
		return out[i].Path < out[j].Path
	})
	return out
}

func (i workflowIssue) toError() WorkflowError {
	msg := i.msg
	if i.brief != "" {
		msg = i.brief
	}
	closest := closestMatch(i.value, i.candidates)
	switch {
	case i.listValid && len(i.candidates) > 0:
		msg += "; known: " + strings.Join(i.candidates, ", ")
	case closest != "":
		msg += fmt.Sprintf("; did you mean %q?", closest)
	}
	return WorkflowError{Kind: i.kind, Path: i.path, Message: msg, Value: i.value, DidYouMean: closest, Valid: i.candidates}
}

// underRemovedPath reports whether path is at or beneath a key the schema
// walker already rejected, which would only restate that error.
func underRemovedPath(path string, removed []string) bool {
	for _, r := range removed {
		if path == r || strings.HasPrefix(path, r+".") || strings.HasPrefix(path, r+"[") {
			return true
		}
	}
	return false
}

func finishErrors(errs []WorkflowError, located *yaml.Node) []WorkflowError {
	seen := make(map[string]bool, len(errs))
	out := make([]WorkflowError, 0, len(errs))
	for _, e := range errs {
		key := e.Path + "\x00" + e.Message
		if seen[key] {
			continue
		}
		seen[key] = true
		if e.Line == 0 {
			e.Line = lineForPath(located, e.Path)
		}
		out = append(out, e)
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Line != out[j].Line {
			return out[i].Line < out[j].Line
		}
		return out[i].Path < out[j].Path
	})
	return out
}

var yamlPathSegmentRe = regexp.MustCompile(`[^.\[\]]+|\[\d+\]`)

// lineForPath returns the line of the key or list entry at path, or of its
// nearest existing ancestor when the key is absent. The root is line 1.
func lineForPath(root *yaml.Node, path string) int {
	line := 1
	cur := root
	for _, seg := range yamlPathSegmentRe.FindAllString(path, -1) {
		for cur.Kind == yaml.AliasNode {
			cur = cur.Alias
		}
		if strings.HasPrefix(seg, "[") {
			idx, err := strconv.Atoi(seg[1 : len(seg)-1])
			if err != nil || cur.Kind != yaml.SequenceNode || idx >= len(cur.Content) {
				return line
			}
			cur = cur.Content[idx]
			line = cur.Line
			continue
		}
		key, val := findYAMLKey(cur, seg, make(map[*yaml.Node]bool))
		if key == nil {
			return line
		}
		line = key.Line
		cur = val
	}
	return line
}

// findYAMLKey looks in a mapping, then in what its `<<` keys merge in.
func findYAMLKey(node *yaml.Node, name string, seen map[*yaml.Node]bool) (*yaml.Node, *yaml.Node) {
	for node.Kind == yaml.AliasNode {
		node = node.Alias
	}
	if seen[node] {
		return nil, nil
	}
	seen[node] = true
	switch node.Kind {
	case yaml.SequenceNode:
		for _, elem := range node.Content {
			if k, v := findYAMLKey(elem, name, seen); k != nil {
				return k, v
			}
		}
		return nil, nil
	case yaml.MappingNode:
	default:
		return nil, nil
	}
	for i := 0; i+1 < len(node.Content); i += 2 {
		if node.Content[i].Kind == yaml.ScalarNode && node.Content[i].Value == name {
			return node.Content[i], node.Content[i+1]
		}
	}
	for i := 0; i+1 < len(node.Content); i += 2 {
		if node.Content[i].Value == "<<" {
			if k, v := findYAMLKey(node.Content[i+1], name, seen); k != nil {
				return k, v
			}
		}
	}
	return nil, nil
}

// closestMatch returns the candidate nearest to value by case-insensitive edit
// distance, within max(2, len(value)/3), ties broken alphabetically. It returns
// "" when nothing is close enough or value is itself a candidate.
func closestMatch(value string, candidates []string) string {
	if value == "" || slices.Contains(candidates, value) {
		return ""
	}
	sorted := slices.Sorted(slices.Values(candidates))
	limit := max(2, len(value)/3)
	best, bestDist := "", limit+1
	for _, c := range sorted {
		if d := levenshtein(strings.ToLower(value), strings.ToLower(c)); d < bestDist {
			best, bestDist = c, d
		}
	}
	return best
}

func levenshtein(a, b string) int {
	ra, rb := []rune(a), []rune(b)
	prev := make([]int, len(rb)+1)
	for j := range prev {
		prev[j] = j
	}
	for i := 1; i <= len(ra); i++ {
		cur := make([]int, len(rb)+1)
		cur[0] = i
		for j := 1; j <= len(rb); j++ {
			cost := 1
			if ra[i-1] == rb[j-1] {
				cost = 0
			}
			cur[j] = min(prev[j]+1, cur[j-1]+1, prev[j-1]+cost)
		}
		prev = cur
	}
	return prev[len(rb)]
}
