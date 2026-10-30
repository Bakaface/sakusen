package workflow

import (
	"fmt"
	"log"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/merge"
	"github.com/Bakaface/sakusen/internal/task"
)

type TaskVars struct {
	ID      int64
	Title   string
	Input   string
	Context string
	Slug    string
	Branch  string
	Images  []string // worktree-relative paths to attached images
	// Worktree renders as {{task.worktree}}: "true" for an isolated worktree,
	// "false" in no-worktree mode.
	Worktree bool
	// Finalize is {{task.finalize}}: what finalization will do (see
	// FinalizeDescription).
	Finalize string
}

type GitVars struct {
	BaseBranch   string
	TargetBranch string
	RepoRoot     string
	// VerifyCommand is the effective git.verify_command ("" when unset).
	VerifyCommand string
	// VerifyApplies reports whether the verify command will run before this
	// task's merge.
	VerifyApplies bool
}

type LoopVars struct {
	Iteration     int
	MaxIterations int
}

// ChildVars holds the per-child fields exposed via {{children.<id>.<field>}}.
type ChildVars struct {
	ID      int64
	Title   string
	Status  string // terminal status: "completed" or "failed"
	Context string // final task context (the child's synthesized output)
}

// ChildrenVars is the typed bag of child-task results surfaced to a parent
// task's step when it resumes from StatusAwaitingChildren. ByID is keyed by
// child task ID; an unknown ID resolves to the zero value.
type ChildrenVars struct {
	ByID map[int64]ChildVars
}

// TrackVars exposes the task's track for explicit prompt interpolation via
// {{track.id}}, {{track.name}}, {{track.context}}, and {{track.own_context}}.
// The zero value (trackless task) resolves every {{track.*}} var to "".
type TrackVars struct {
	ID         int64
	Name       string
	Context    string // full ancestor chain, root-first, "## Track: <name>" headers
	OwnContext string // leaf track's own context only
}

// BranchVars identifies the parallel branch a prompt is being resolved for,
// exposed as {{branch.name}} and {{branch.agent}}. The zero value (any
// non-branch resolution) renders both as "".
type BranchVars struct {
	Name  string
	Agent string // resolved agent slug, not the authored ref
}

// IsolatedBranchVars locates an isolated parallel branch's checkout, exposed as
// {{branches.<name>.branch}} and {{branches.<name>.worktree}}.
type IsolatedBranchVars struct {
	Branch   string
	Worktree string
}

// ItemVars is the published item a fanout child's input is being rendered
// for, exposed as {{item.input}}, {{item.slug}}, {{item.title}} and
// {{item.index}} (1-based). The zero value (any non-fanout resolution)
// renders every field as "".
type ItemVars struct {
	Input string
	Slug  string
	Title string
	Index int
}

// ConflictVars exposes the merge-conflict resolver's working set via
// {{conflict.files}}. The zero value (any non-resolver context) renders "".
type ConflictVars struct {
	Files []string // repo-relative paths of the conflicted files
}

type TemplateContext struct {
	Task     TaskVars
	Steps    map[string]string // step name -> result text from DB
	Git      GitVars
	Loop     LoopVars
	Children ChildrenVars
	Track    TrackVars
	Conflict ConflictVars
	// Branch is set only while resolving a parallel branch's prompt.
	Branch BranchVars
	// Branches maps every isolated parallel branch of the workflow to its git
	// branch and worktree. Nil for non-worktree tasks.
	Branches map[string]IsolatedBranchVars
	// Item is set only while rendering a fanout child's input.
	Item ItemVars
	// TaskLookup resolves a task by ID for {{tasks.<id>.<field>}} references.
	// When nil, such references resolve to "".
	TaskLookup func(int64) (*task.Task, error)
	// PromptDirs are the ordered search roots for {{prompt.<name>}} includes
	// (see config.PromptDirs). Nil disables includes: a template containing one
	// then fails rather than resolving it against an unintended tier.
	PromptDirs []string
}

// templatePattern matches a {{dotted.path}} placeholder. The character class
// includes "-" because step names are kebab-case by convention, so
// {{steps.final-planning.context}} must resolve like its snake_case twin.
var templatePattern = regexp.MustCompile(`\{\{([a-zA-Z0-9_.-]+)\}\}`)

// supportedTaskRefFields lists the fields valid in {{tasks.<id>.<field>}} refs.
var supportedTaskRefFields = []string{"title", "branch", "input", "context"}

// TaskRef captures a parsed {{tasks.<id>.<field>}} reference.
type TaskRef struct {
	ID    int64
	Field string
	// Raw is the original placeholder text including braces, e.g. "{{tasks.42.title}}".
	Raw string
}

// ResolveTemplate replaces {{dotted.path}} placeholders in the template string.
//
// {{prompt.<name>}} includes are expanded FIRST, against ctx.PromptDirs, and
// the rest of the placeholders are then resolved over the combined text — so an
// included passage may itself use {{task.id}} and friends. A missing include
// file, a malformed name, or a nested include is returned as an error: unlike
// an unknown placeholder (left verbatim), a half-resolved include must never
// reach an agent, so callers fail the step instead.
func ResolveTemplate(tmpl string, ctx *TemplateContext) (string, error) {
	expanded, err := config.ExpandPromptIncludes(tmpl, ctx.PromptDirs)
	if err != nil {
		return "", err
	}
	return resolveVars(expanded, ctx), nil
}

// resolveVars performs the single placeholder-substitution pass over text whose
// {{prompt.*}} includes have already been expanded.
func resolveVars(tmpl string, ctx *TemplateContext) string {
	return templatePattern.ReplaceAllStringFunc(tmpl, func(match string) string {
		key := match[2 : len(match)-2] // strip {{ and }}

		switch {
		case key == "now":
			// Globally available; evaluated live at each resolution so step
			// retries see a fresh timestamp.
			return time.Now().Format(time.RFC3339)
		case key == "task.id":
			return fmt.Sprintf("%d", ctx.Task.ID)
		case key == "task.title":
			return ctx.Task.Title
		case key == "task.input":
			return ctx.Task.Input
		case key == "task.context":
			return ctx.Task.Context
		case key == "task.slug":
			return ctx.Task.Slug
		case key == "task.branch":
			return ctx.Task.Branch
		case key == "task.images":
			return strings.Join(ctx.Task.Images, "\n")
		case key == "task.worktree":
			return strconv.FormatBool(ctx.Task.Worktree)
		case key == "task.finalize":
			return ctx.Task.Finalize
		case key == "git.base_branch":
			return ctx.Git.BaseBranch
		case key == "git.target_branch":
			return ctx.Git.TargetBranch
		case key == "git.repo_root":
			return ctx.Git.RepoRoot
		case key == "git.verify_command":
			return ctx.Git.VerifyCommand
		case key == "git.verify_applies":
			return strconv.FormatBool(ctx.Git.VerifyApplies)
		case key == "branch.name":
			return ctx.Branch.Name
		case key == "branch.agent":
			return ctx.Branch.Agent
		case key == "item.input":
			return ctx.Item.Input
		case key == "item.slug":
			return ctx.Item.Slug
		case key == "item.title":
			return ctx.Item.Title
		case key == "item.index":
			if ctx.Item.Index == 0 {
				return ""
			}
			return strconv.Itoa(ctx.Item.Index)
		case key == "conflict.files":
			return formatConflictFiles(ctx.Conflict.Files)
		case key == "track.id":
			if ctx.Track.ID == 0 {
				return ""
			}
			return fmt.Sprintf("%d", ctx.Track.ID)
		case key == "track.name":
			return ctx.Track.Name
		case key == "track.context":
			return ctx.Track.Context
		case key == "track.own_context":
			return ctx.Track.OwnContext
		case key == "loop.iteration":
			return fmt.Sprintf("%d", ctx.Loop.Iteration)
		case key == "loop.max_iterations":
			return fmt.Sprintf("%d", ctx.Loop.MaxIterations)
		case strings.HasPrefix(key, "steps."):
			// Format: steps.<name>.context
			rest := key[len("steps."):]
			stepName := strings.TrimSuffix(rest, ".context")
			if val, ok := ctx.Steps[stepName]; ok {
				return val
			}
			return ""
		case strings.HasPrefix(key, "branches."):
			return resolveIsolatedBranchRef(key[len("branches."):], ctx.Branches)
		case strings.HasPrefix(key, "artifacts."):
			// Backward compatibility: artifacts.<name> still works
			artifactName := key[len("artifacts."):]
			if val, ok := ctx.Steps[artifactName]; ok {
				return val
			}
			return ""
		case strings.HasPrefix(key, "tasks."):
			return resolveTaskRef(key, match, ctx)
		case strings.HasPrefix(key, "children."):
			return resolveChildRef(key, match, ctx)
		default:
			return match // leave unknown placeholders as-is
		}
	})
}

// resolveIsolatedBranchRef resolves "<name>.branch" / "<name>.worktree".
// Branch names may contain dots, so the field is split off the end. Unknown
// names and fields resolve to "".
func resolveIsolatedBranchRef(ref string, branches map[string]IsolatedBranchVars) string {
	dot := strings.LastIndex(ref, ".")
	if dot < 0 {
		return ""
	}
	vars, ok := branches[ref[:dot]]
	if !ok {
		return ""
	}
	switch ref[dot+1:] {
	case "branch":
		return vars.Branch
	case "worktree":
		return vars.Worktree
	default:
		return ""
	}
}

// formatConflictFiles renders the conflicted-file list as one markdown bullet
// per file, newline-joined. An empty list renders "".
func formatConflictFiles(files []string) string {
	lines := make([]string, 0, len(files))
	for _, f := range files {
		lines = append(lines, fmt.Sprintf("- `%s`", f))
	}
	return strings.Join(lines, "\n")
}

// FinalizeDescription renders {{task.finalize}}: a short description of what
// finalization will do under plan p.
func FinalizeDescription(p merge.Plan, taskBranch, targetBranch string) string {
	if p.Action == merge.ActionNone || p.Action == "" {
		return "nothing (on_complete: none)"
	}
	if p.NoWorktree {
		return "nothing (no-worktree mode: changes are left uncommitted in the working tree)"
	}
	switch p.Action {
	case merge.ActionCommit:
		if taskBranch == "" {
			return "commit to the task branch (no merge)"
		}
		return fmt.Sprintf("commit to the task branch %s (no merge)", taskBranch)
	case merge.ActionMerge:
		if p.ParentMerge {
			return "commit and merge into the parent task's branch " + targetBranch
		}
		return "commit and merge into " + targetBranch
	default:
		return fmt.Sprintf("nothing (unknown on_complete: %s)", p.Action)
	}
}

// FormatTrackChain renders a root-first track chain for {{track.context}}.
// Each track whose trimmed context is non-empty contributes a
// "## Track: <name>" header followed by its context; empty-context tracks are
// skipped entirely so ancestors used purely for grouping add no noise.
// Segments are joined with blank lines. An empty chain renders as "".
func FormatTrackChain(chain []*task.Track) string {
	var segments []string
	for _, tr := range chain {
		ctx := strings.TrimSpace(tr.Context)
		if ctx == "" {
			continue
		}
		segments = append(segments, "## Track: "+tr.Name+"\n\n"+ctx)
	}
	return strings.Join(segments, "\n\n")
}

// childRefFields lists the per-child fields exposed via {{children.<id>.<field>}}.
var childRefFields = []string{"id", "title", "status", "context"}

// resolveChildRef handles {{children.summary}} and {{children.<id>.<field>}}.
// Unknown IDs or unsupported fields resolve to "" (empty string) so the
// template never crashes on a missing wait-on edge.
func resolveChildRef(key, match string, ctx *TemplateContext) string {
	rest := key[len("children."):]
	// {{children.summary}} — concatenated formatted summary of all children,
	// sorted by ID for stability. Suitable for "feed all child outputs to the
	// next iteration of this step" patterns.
	if rest == "summary" {
		return formatChildrenSummary(ctx.Children)
	}
	parts := strings.SplitN(rest, ".", 2)
	if len(parts) != 2 {
		return match
	}
	idStr, field := parts[0], parts[1]
	id, err := strconv.ParseInt(idStr, 10, 64)
	if err != nil || id <= 0 {
		return match
	}
	if !isSupportedChildRefField(field) {
		log.Printf("template: unsupported child ref field %q in %s", field, match)
		return ""
	}
	if ctx.Children.ByID == nil {
		return ""
	}
	c, ok := ctx.Children.ByID[id]
	if !ok {
		return ""
	}
	switch field {
	case "id":
		return fmt.Sprintf("%d", c.ID)
	case "title":
		return c.Title
	case "status":
		return c.Status
	case "context":
		return c.Context
	default:
		return ""
	}
}

func isSupportedChildRefField(field string) bool {
	for _, f := range childRefFields {
		if f == field {
			return true
		}
	}
	return false
}

// formatChildrenSummary builds a deterministic, human-readable digest of every
// child the parent was waiting on. Children are sorted by ID so the result is
// stable across runs.
func formatChildrenSummary(vars ChildrenVars) string {
	if len(vars.ByID) == 0 {
		return ""
	}
	ids := make([]int64, 0, len(vars.ByID))
	for id := range vars.ByID {
		ids = append(ids, id)
	}
	// Simple insertion sort — child counts are small (typically < 20).
	for i := 1; i < len(ids); i++ {
		for j := i; j > 0 && ids[j-1] > ids[j]; j-- {
			ids[j-1], ids[j] = ids[j], ids[j-1]
		}
	}
	var b strings.Builder
	for _, id := range ids {
		c := vars.ByID[id]
		fmt.Fprintf(&b, "## Child task #%d (status=%s)\n", c.ID, c.Status)
		if c.Title != "" {
			fmt.Fprintf(&b, "Title: %s\n", c.Title)
		}
		if c.Context != "" {
			b.WriteString("\n")
			b.WriteString(c.Context)
			b.WriteString("\n")
		}
		b.WriteString("\n")
	}
	return strings.TrimRight(b.String(), "\n")
}

// ParallelBranchResult is one branch's contribution to a group's aggregate
// step context. Exactly one of Context / FailReason is meaningful: a branch
// that failed has no body, only a reason.
type ParallelBranchResult struct {
	Name       string // branch name
	Agent      string // resolved agent slug
	Context    string // captured step context ("" when none was captured)
	FailReason string // non-empty when the branch did not complete
}

// FormatParallelAggregate renders a parallel group's aggregate step context —
// the value {{steps.<group>.context}} resolves to. The format is FIXED (there
// is no template knob; per-branch {{steps.<branch>.context}} refs are the
// escape hatch for custom layouts) and modeled on formatChildrenSummary:
//
//	## review-opus (claude:opus)
//
//	<branch context verbatim>
//
//	## review-codex (codex) (failed: timed out after 30m)
//
//	## review-none (claude) (no context)
//
// Branches appear in config order. A failed branch renders its header with the
// reason and NO body, so a consumer prompt sees the gap loudly instead of
// mistaking an absence for agreement. A branch that captured nothing (strategy
// "none", or an empty result) is marked "(no context)" for the same reason.
func FormatParallelAggregate(entries []ParallelBranchResult) string {
	var sections []string
	for _, e := range entries {
		header := fmt.Sprintf("## %s (%s)", e.Name, e.Agent)
		body := strings.TrimSpace(e.Context)
		switch {
		case e.FailReason != "":
			sections = append(sections, header+" (failed: "+e.FailReason+")")
		case body == "":
			sections = append(sections, header+" (no context)")
		default:
			sections = append(sections, header+"\n\n"+body)
		}
	}
	return strings.Join(sections, "\n\n")
}

// resolveTaskRef handles the tasks.<id>.<field> placeholder form. Malformed
// references are left verbatim. Missing tasks or lookup errors resolve to "" and
// emit a warning log line. Unsupported field names resolve to "" (validation at
// create/edit time is the user-facing gate).
func resolveTaskRef(key, match string, ctx *TemplateContext) string {
	rest := key[len("tasks."):]
	parts := strings.SplitN(rest, ".", 2)
	if len(parts) != 2 {
		return match
	}
	idStr, field := parts[0], parts[1]
	id, err := strconv.ParseInt(idStr, 10, 64)
	if err != nil || id <= 0 {
		return match
	}
	if !isSupportedTaskRefField(field) {
		log.Printf("template: unsupported task ref field %q in %s", field, match)
		return ""
	}
	if ctx.TaskLookup == nil {
		return ""
	}
	t, err := ctx.TaskLookup(id)
	if err != nil || t == nil {
		log.Printf("template: failed to resolve %s: %v", match, err)
		return ""
	}
	switch field {
	case "title":
		return t.Title
	case "branch":
		return t.Branch
	case "input":
		return t.Input
	case "context":
		return t.Context
	default:
		// Unreachable: gated by isSupportedTaskRefField above.
		return ""
	}
}

func isSupportedTaskRefField(field string) bool {
	for _, f := range supportedTaskRefFields {
		if f == field {
			return true
		}
	}
	return false
}

// SupportedTaskRefFields returns the list of valid fields for
// {{tasks.<id>.<field>}} references (for use in error messages).
func SupportedTaskRefFields() []string {
	out := make([]string, len(supportedTaskRefFields))
	copy(out, supportedTaskRefFields)
	return out
}

// ExtractTaskRefs scans s for all {{tasks.<id>.<field>}} placeholders and
// returns them. Malformed forms (non-numeric id, missing field, extra dots) are
// skipped. The same (id, field) pair may appear multiple times in the result if
// it occurs multiple times in s.
func ExtractTaskRefs(s string) []TaskRef {
	matches := templatePattern.FindAllStringSubmatch(s, -1)
	if len(matches) == 0 {
		return nil
	}
	var refs []TaskRef
	for _, m := range matches {
		key := m[1]
		if !strings.HasPrefix(key, "tasks.") {
			continue
		}
		rest := key[len("tasks."):]
		parts := strings.SplitN(rest, ".", 2)
		if len(parts) != 2 {
			continue
		}
		idStr, field := parts[0], parts[1]
		// Reject if the field contains another dot — keep parsing strict.
		if strings.Contains(field, ".") {
			continue
		}
		id, err := strconv.ParseInt(idStr, 10, 64)
		if err != nil || id <= 0 {
			continue
		}
		refs = append(refs, TaskRef{ID: id, Field: field, Raw: m[0]})
	}
	return refs
}

// ValidateTaskRefs returns a descriptive error if any ref uses an unsupported
// field name. Other validation (existence, project match, status) is the
// daemon's responsibility because it requires DB access.
func ValidateTaskRefs(refs []TaskRef) error {
	for _, r := range refs {
		if !isSupportedTaskRefField(r.Field) {
			return fmt.Errorf("unsupported task ref field %q in %s (supported: %s)",
				r.Field, r.Raw, strings.Join(supportedTaskRefFields, ", "))
		}
	}
	return nil
}

// ResolveTaskRefs replaces every {{tasks.<id>.<field>}} reference in s with
// the field value of the looked-up task. Used to pre-expand a task's own
// input / context before they are inlined into a step prompt — keeps the
// substitution single-pass (no recursive expansion into other tasks' refs).
// Behaviour on lookup miss matches resolveTaskRef: empty string + warning.
func ResolveTaskRefs(s string, lookup func(int64) (*task.Task, error)) string {
	if s == "" || lookup == nil {
		return s
	}
	if !strings.Contains(s, "{{tasks.") {
		return s
	}
	ctx := &TemplateContext{TaskLookup: lookup}
	return templatePattern.ReplaceAllStringFunc(s, func(match string) string {
		key := match[2 : len(match)-2]
		if !strings.HasPrefix(key, "tasks.") {
			return match
		}
		return resolveTaskRef(key, match, ctx)
	})
}
