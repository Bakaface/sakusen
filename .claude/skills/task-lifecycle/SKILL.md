---
name: task-lifecycle
description: >
  Sakusen's task model: status state machine, priority system, dependency blocking,
  title sanitization, and the Task struct. Use when editing files in internal/task/,
  working on task status transitions, priority management, or any code that changes
  task status or creates tasks.
---

# Task Lifecycle

## File Map

| File | Purpose |
|------|---------|
| `task.go` | Task struct, Status/Priority enums, title sanitization, slugification |

## Task Struct

```go
type Task struct {
    ID, ProjectID             int64
    Title, Input, Slug        string
    Workflow                   string
    Status                     Status    // typed string enum
    Priority                   Priority  // typed string enum
    StepIndex                  int
    CurrentStep                string
    LoopIteration              int
    BranchName                 string    // User template (e.g. "feature/{{task.title}}")
    Branch                     string    // Resolved name
    TargetBranch               string    // Per-task override for base/merge branch
    CheckoutBranch             string    // Use an existing branch instead of creating a new one
    Worktree                   bool      // Default true; false = run in project root
    WorktreePath               string
    WorktreeDetached           bool
    ExitCode                   *int
    ErrorMessage, Context      string
    BlockedBy                  []int64
    Images                     []string
    Commits                    []string
    CreatedAt                  time.Time
    StartedAt, CompletedAt     *time.Time
    UpdatedAt                  time.Time
    HibernatedAt               *time.Time // tmux session hibernated
    NotBefore                  *time.Time // earliest claim time for a pending task (UTC)
}
```

## Status State Machine

```
init -> pending -> running -+-> summarizing_step -> running (next step)
                            +-> summarizing -> completed
                            +-> awaiting-approval -> running (resumed)
                            +-> tmux -> finalizing -> summarizing -> completed
                            +-> merge-blocked -> completed
                            +-> failed
```

**Title/slug refinement**: During `init`, an async goroutine generates an AI title via the configured `summarizer:` runner (`SAKUSEN_PURPOSE=title`, 30s timeout; with no summarizer, a sanitized truncated input is used) and, as a separate parallel call under the same timeout, an AI slug (`SAKUSEN_PURPOSE=slug`, resolved via `Config.SummarizerSlugInvocation()` — the `slug_agent:`/`slug_command:` override when set, else the shared `agent:`/`command:`). A caller-supplied title or slug skips the corresponding call; an empty input skips both. A failed slug call — including an answer that isn't a single usable token — falls back to `Slugify(title)` and never stalls the task. `ClaimTaskIdentity()` writes title/slug/branch before transitioning to `pending`, adding a numeric suffix to the slug when another task holds the slug or its branch's worktree directory; a failed title call keeps the sanitized input as title but still finalizes the generated slug.

**Terminal:** `completed`, `failed`
**Active:** `running`, `awaiting-approval`, `tmux`, `finalizing`, `summarizing`, `summarizing_step`, `merge-blocked`

```go
func (s Status) IsTerminal() bool  // completed, failed
func (s Status) IsActive() bool    // running, awaiting-approval, tmux, finalizing, summarizing, summarizing_step, merge-blocked
```

`StatusSummarizingStep` is a transient between-step state used when the workflow engine is running `summarize_chat` against the just-completed step before advancing to the next one.

## Priority

| Priority | Value | Sort |
|----------|-------|------|
| urgent   | 4     | First |
| high     | 3     | Second |
| medium   | 2     | Default |
| low      | 1     | Last |

```go
func (p Priority) Value() int          // Returns numeric value (1-4, default 2)
func ValidPriorities() []Priority      // [low, medium, high, urgent]
func IsValidPriority(s string) bool    // Checks against valid list
```

`GetClaimableTasks(now)` returns pending tasks whose blockers all completed and whose `not_before` is NULL or `<= now`, ordered by priority desc, then `created_at` asc. `not_before` is RFC3339-only on input (`ParseNotBefore`), stored in UTC so the DATETIME comparison is consistent, and editable only while pending (`SetPendingTaskNotBefore`, guarded in the UPDATE itself).

## Title Handling

- `SanitizeTitle()`: first line, collapse whitespace, strip control chars, max 80 chars (`MaxTitleLength`)
- `Slugify()`: lowercase, non-alphanumeric -> hyphens, trim, max 24 chars (`MaxSlugLength`) with word-boundary truncation (trims back to the last dash when the cut lands mid-word and that dash is past half the cap). It guards user-supplied and title-derived slugs. **AI-generated slugs never pass through it** — `generateSlug` (internal/daemon/handlers_task.go) uses the summarizer's answer verbatim (whitespace-trimmed, validated as a single letters/digits/`._-` token), so `MaxSlugLength` does not bound them.

## Patterns

- Status transitions via `db.UpdateTaskStatus()`, not direct field assignment
- The full allowed-transition table (and its rationale) is `transitions` in `internal/task/transitions.go`; the diagram above is the happy path only
- `Worktree` defaults to `true`; when `false`, task runs in project root
- `Context` stores summarizer output after workflow completion
- `Images` is `[]string` stored as JSON in the database
- `BlockedBy` computed from `task_dependencies` table at query time
