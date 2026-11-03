package task

import (
	"fmt"
	"regexp"
	"strings"
	"time"
)

type Status string

const (
	StatusPending            Status = "pending"
	StatusInit               Status = "init"
	StatusRunning            Status = "running"
	StatusAwaitingApproval   Status = "awaiting-approval"
	StatusAwaitingChildren   Status = "awaiting-children"
	StatusTmux               Status = "tmux"
	StatusFinalizing         Status = "finalizing"
	StatusSummarizing        Status = "summarizing"
	StatusSummarizingStep    Status = "summarizing_step"
	StatusMergeBlocked       Status = "merge-blocked"
	StatusResolvingConflicts Status = "resolving-conflicts"
	StatusCompleted          Status = "completed"
	StatusFailed             Status = "failed"
	// StatusMergeFailed means every workflow step succeeded but finalization
	// (merge/commit) did not land, so the task's branch is still outstanding.
	// Distinct from StatusCompleted ("the branch landed") and StatusFailed
	// ("the agent itself failed").
	StatusMergeFailed Status = "merge-failed"
)

func (s Status) String() string {
	return string(s)
}

// IsTerminal reports whether the task has reached a final status (no further
// scheduling, recovery, or state transitions are expected). This is the
// single source of truth for "is this task done?" — daemon call sites that
// need "not yet done" (e.g. checkProjectTasksDone) should use !IsTerminal()
// rather than re-enumerating the non-terminal status list.
func (s Status) IsTerminal() bool {
	return s == StatusCompleted || s == StatusFailed || s == StatusMergeFailed
}

// IsAwaitingChildren reports whether the task is suspended mid-step waiting
// for spawned child tasks (recorded in task_waits_on) to reach terminal status.
func (s Status) IsAwaitingChildren() bool {
	return s == StatusAwaitingChildren
}

// IsActive reports whether the workflow engine has actually claimed and
// started this task's step execution — i.e. every non-terminal status
// except the two "not yet claimed/started" statuses (StatusPending,
// StatusInit). This is a narrower set than !IsTerminal(): a pending or
// initializing task is not yet "done", but it also has no agent driving it.
func (s Status) IsActive() bool {
	return s == StatusRunning || s == StatusAwaitingApproval || s == StatusAwaitingChildren || s == StatusTmux || s == StatusFinalizing || s == StatusSummarizing || s == StatusSummarizingStep || s == StatusMergeBlocked || s == StatusResolvingConflicts
}

type Priority string

const (
	PriorityLow    Priority = "low"
	PriorityMedium Priority = "medium"
	PriorityHigh   Priority = "high"
	PriorityUrgent Priority = "urgent"
)

func (p Priority) String() string {
	return string(p)
}

// Value returns a numeric sort value for the priority (higher = more important).
func (p Priority) Value() int {
	switch p {
	case PriorityUrgent:
		return 4
	case PriorityHigh:
		return 3
	case PriorityMedium:
		return 2
	case PriorityLow:
		return 1
	default:
		return 2
	}
}

// ValidPriorities returns all valid priority levels in ascending order.
func ValidPriorities() []Priority {
	return []Priority{PriorityLow, PriorityMedium, PriorityHigh, PriorityUrgent}
}

// IsValidPriority checks if a string is a valid priority value.
func IsValidPriority(s string) bool {
	switch Priority(s) {
	case PriorityLow, PriorityMedium, PriorityHigh, PriorityUrgent:
		return true
	}
	return false
}

type Task struct {
	ID               int64
	ProjectID        int64
	TrackID          *int64 // nil = trackless
	Title            string
	Input            string
	Slug             string
	Workflow         string
	Status           Status
	Priority         Priority
	StepIndex        int
	CurrentStep      string
	LoopIteration    int
	BranchName       string // user-provided branch template (e.g. "feature/{{task.title}}")
	Branch           string // resolved branch name
	TargetBranch     string // per-task override for base/merge branch
	CheckoutBranch   string // use an existing branch instead of creating a new one
	Worktree         bool   // whether to use git worktree isolation (default true)
	WorktreePath     string
	WorktreeDetached bool
	Workdir          string // agent start directory relative to WorktreePath ("" = checkout root)
	ExitCode         *int
	ErrorMessage     string
	Context          string
	BlockedBy        []int64
	Images           []string
	Commits          []string
	PeriodicID       *int64 // set when this task was materialized by a periodic definition
	CreatedAt        time.Time
	StartedAt        *time.Time
	CompletedAt      *time.Time
	UpdatedAt        time.Time
	// HibernatedAt is set while a tmux task's interactive session has been
	// hibernated (killed after idling at its prompt, or to respect the live
	// session cap). The task stays in StatusTmux — attach wakes it via the
	// agent's resume_command. Cleared on any status change.
	HibernatedAt *time.Time
	// NotBefore is the earliest time a pending task may be claimed (UTC).
	NotBefore *time.Time
	// FanoutParentID, FanoutStep and FanoutItem identify the parent task,
	// fanout step and published item slug this child was spawned for. nil
	// parent = not a fanout child (or the parent was deleted).
	FanoutParentID *int64
	FanoutStep     string
	FanoutItem     string
	// FanoutAttempts is the fanout child's attempt counter (0 = never counted).
	FanoutAttempts int
	// StepAttempts counts automatic retries of the current step.
	StepAttempts int
	// LastFailureClass is the class of the most recent step failure ("" = none).
	LastFailureClass string
	// TimeoutAttempts counts wall-clock timeout retries of the current step.
	TimeoutAttempts int
	// VerifyNote is the verify failure or flaky note of the last merge.
	VerifyNote string
	// VerifyFixFor is the id of the merged task whose failed verify spawned
	// this verify fix task (0 = not a fix task).
	VerifyFixFor int64
}

// ParseNotBefore parses a not-before time. Only RFC3339 (with an explicit
// offset) is accepted; the result is normalized to UTC.
func ParseNotBefore(s string) (time.Time, error) {
	t, err := time.Parse(time.RFC3339, strings.TrimSpace(s))
	if err != nil {
		return time.Time{}, fmt.Errorf("invalid not-before time %q: expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00", s)
	}
	return t.UTC(), nil
}

// MaxTitleLength is the maximum allowed length for a task title.
const MaxTitleLength = 80

// SanitizeTitle cleans a title string by taking only the first line,
// collapsing whitespace, removing control characters, and truncating
// to MaxTitleLength.
func SanitizeTitle(title string) string {
	// Take only the first line (split on any line break)
	if idx := strings.IndexAny(title, "\n\r"); idx != -1 {
		title = title[:idx]
	}

	// Replace control characters: tabs become spaces, others are removed
	var b strings.Builder
	for _, r := range title {
		if r == '\t' {
			b.WriteByte(' ')
		} else if r >= ' ' {
			b.WriteRune(r)
		}
	}
	title = b.String()

	// Collapse multiple spaces and trim
	title = strings.Join(strings.Fields(title), " ")

	// Truncate to max length
	if len(title) > MaxTitleLength {
		title = title[:MaxTitleLength]
		// Avoid cutting in the middle of a word — trim back to last space
		if idx := strings.LastIndexByte(title, ' '); idx > MaxTitleLength/2 {
			title = title[:idx]
		}
	}

	return title
}

var slugRe = regexp.MustCompile(`[^a-z0-9]+`)

// MaxSlugLength is the maximum length of a task slug. Slugs end up in branch
// names and worktree directory paths, so they are kept much shorter than
// titles.
const MaxSlugLength = 24

// Slugify converts arbitrary text into a kebab-case slug bounded by
// MaxSlugLength. It is the guardrail every slug passes through, whether it was
// generated by the summarizer, supplied by the user, or derived from a title.
func Slugify(title string) string {
	s := strings.ToLower(title)
	s = slugRe.ReplaceAllString(s, "-")
	s = strings.Trim(s, "-")
	if len(s) > MaxSlugLength {
		cut := s[:MaxSlugLength]
		// Only when the cut lands mid-word: trim back to the last dash, and
		// only when enough of the slug survives to stay meaningful. A cut that
		// already falls on a word boundary keeps the whole last word.
		if s[MaxSlugLength] != '-' {
			if idx := strings.LastIndexByte(cut, '-'); idx > MaxSlugLength/2 {
				cut = cut[:idx]
			}
		}
		s = strings.TrimRight(cut, "-")
	}
	return s
}

// ParentMergeTarget returns the branch a child of parent must use as its base
// and merge target to land on the parent's branch instead of the project base
// branch. The parent must be a worktree task with a resolved branch in the
// child's project, since merges into it run in the parent's own worktree.
func ParentMergeTarget(parent *Task, childProjectID int64) (string, error) {
	switch {
	case !parent.Worktree:
		return "", fmt.Errorf("parent task #%d does not run in a worktree, so it has no branch to merge into", parent.ID)
	case parent.Branch == "":
		return "", fmt.Errorf("parent task #%d has no branch yet", parent.ID)
	case parent.ProjectID != childProjectID:
		return "", fmt.Errorf("parent task #%d is in a different project, so its branch is not reachable from the child", parent.ID)
	}
	return parent.Branch, nil
}
