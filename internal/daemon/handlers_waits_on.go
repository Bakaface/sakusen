package daemon

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"log"
	"net"
	"strconv"
	"strings"

	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// handleCreateTasksAndWait creates each child task in req.Tasks and records
// task_waits_on edges from req.ParentTaskID to each new child. The parent's
// currently-running step suspends to StatusAwaitingChildren when the engine's
// next post-Claude check observes the edges.
//
// Repeated calls from the same parent step are idempotent: each child is
// keyed by (parent, parent's current step, spawnKey) under the unique
// idx_tasks_spawn_key, so a re-run step (retry, resume, crash between create
// and edge) gets its existing children back instead of duplicates. A reused
// non-terminal child gets its edge (re)recorded; a terminal one gets none, so
// a step re-run after its children finished does not suspend again. A failed
// child's key is released and a fresh child is created, so an agent retries a
// failed child by calling again. A parent with no current step (tmux_direct,
// a paused tmux session) is not deduped: there is no step to re-run.
//
// Children MAY live in a different project than the parent: pass a per-child
// project_path. An omitted project_path defaults to the parent's project.
//
// Cross-project waits cannot deadlock. On suspend the parent's agent goroutine
// returns, so the agent manager marks it completed and frees its max_workers
// slot (canStartMore counts only agents whose state IsActive). GetClaimableTasks
// is project-blind, so startTaskAgent picks up whichever project the child lives
// in and runs it through that project's own engine. No scheduler resource is
// held while blocked — no hold-and-wait, hence no deadlock, even at
// max_workers = 1.
//
// A child that never reaches terminal status leaves the parent suspended
// indefinitely. That is a stuck wait, not a deadlock — nothing is held.
// Recovery is `sakusen delete <child_id>`, which drops the wait-on edge (see
// DeleteTask) and lets the poller resume the parent on the next tick.
//
// Every child that would be created is validated before any is, and all the
// invalid ones are reported together with nothing written. A failure after that
// is not rolled back: children created so far still need cleanup either way,
// and exposing the IDs gives the agent a chance to inspect/delete them. A
// repeated call reuses them.
func (s *Server) handleCreateTasksAndWait(conn net.Conn, req CreateTasksAndWaitRequest) {
	parent, err := s.database.GetTask(req.ParentTaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("parent task #%d not found: %v", req.ParentTaskID, err))
		return
	}
	if len(req.Tasks) == 0 {
		s.sendError(conn, "tasks array must contain at least one child task")
		return
	}

	parentProj, err := s.database.GetProject(parent.ProjectID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to resolve parent project: %v", err))
		return
	}

	spawns, invalid, err := s.preflightSpawns(parent, parentProj, req.Tasks)
	if err != nil {
		s.sendError(conn, err.Error())
		return
	}
	if len(invalid) > 0 {
		s.sendError(conn, fmt.Sprintf("%d of %d child tasks are invalid; no child task was created:\n%s", len(invalid), len(req.Tasks), strings.Join(invalid, "\n")))
		return
	}

	children := make([]TaskInfo, 0, len(req.Tasks))
	createdTasks := make([]*task.Task, 0, len(req.Tasks))
	createdReqs := make([]CreateTaskRequest, 0, len(req.Tasks))
	resolved := make([]*task.Task, 0, len(req.Tasks))
	var reused []int64
	var crossProject []int64
	var warnings []string

	// waitOn records the parent's edge to a non-terminal child.
	waitOn := func(child *task.Task) bool {
		if child.Status.IsTerminal() {
			return true
		}
		circular, cerr := s.database.HasCircularWaitsOn(parent.ID, child.ID)
		if cerr != nil {
			s.sendError(conn, fmt.Sprintf("failed to check circular waits-on: %v", cerr))
			return false
		}
		if circular {
			s.sendError(conn, fmt.Sprintf("adding wait-on edge parent #%d -> child #%d would create a cycle", parent.ID, child.ID))
			return false
		}
		if err := s.database.AddTaskWaitsOn(parent.ID, child.ID); err != nil {
			s.sendError(conn, fmt.Sprintf("failed to record waits-on edge: %v", err))
			return false
		}
		return true
	}
	reuse := func(child *task.Task) bool {
		if !waitOn(child) {
			return false
		}
		children = append(children, s.taskToInfo(child))
		resolved = append(resolved, child)
		reused = append(reused, child.ID)
		return true
	}

	for i, spawn := range spawns {
		if spawn.existing != nil && spawn.existing.Status != task.StatusFailed {
			if !reuse(spawn.existing) {
				return
			}
			continue
		}
		if spawn.existing != nil {
			if err := s.database.ReleaseSpawnKey(spawn.existing.ID); err != nil {
				s.sendError(conn, fmt.Sprintf("failed to release failed child #%d: %v", spawn.existing.ID, err))
				return
			}
		}

		child, _, diagnostics, err := s.createTaskWithWarnings(spawn.req)
		if err != nil {
			// A concurrent call may have won the unique index for this key.
			if origin := spawn.req.SpawnOrigin; origin != nil {
				if raced, rerr := s.database.GetSpawnedChild(parent.ID, origin.Step, origin.Key); rerr == nil && raced != nil {
					if !reuse(raced) {
						return
					}
					continue
				}
			}
			s.sendError(conn, fmt.Sprintf("failed to create child task %d/%d: %v", i+1, len(req.Tasks), err))
			return
		}
		if child.ProjectID != parent.ProjectID {
			crossProject = append(crossProject, child.ID)
		}
		if !waitOn(child) {
			return
		}
		for _, d := range diagnostics {
			warnings = append(warnings, fmt.Sprintf("child %d (task #%d): %s", i+1, child.ID, d.Located()))
		}
		children = append(children, s.taskToInfo(child))
		resolved = append(resolved, child)
		createdTasks = append(createdTasks, child)
		createdReqs = append(createdReqs, req.Tasks[i])
	}
	warnings = append(warnings, s.humanStepWarnings(resolved)...)

	// Broadcast and kick off async refinement AFTER all edges are recorded so
	// the engine's wait-on probe sees a coherent picture on first observation.
	for i, child := range createdTasks {
		s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(child)})
		s.kickOffPostCreate(child, createdReqs[i])
	}
	s.broadcastTaskUpdate(parent.ID)

	// Call out cross-project fan-out explicitly — the daemon log is the only
	// place an operator can see that children landed outside the parent's
	// project.
	prefix := s.projectLogPrefix(parent.ProjectID)
	if len(crossProject) > 0 {
		log.Printf("%sParent task #%d spawned %d children: %v, reused %v (cross-project: %v)", prefix, parent.ID, len(createdTasks), childIDsOf(createdTasks), reused, crossProject)
	} else {
		log.Printf("%sParent task #%d spawned %d children: %v, reused %v", prefix, parent.ID, len(createdTasks), childIDsOf(createdTasks), reused)
	}

	_ = s.sendMessage(conn, MsgCreateTasksAndWait, CreateTasksAndWaitResponse{
		ParentTaskID: parent.ID,
		Children:     children,
		Reused:       reused,
		Warnings:     warnings,
	})
}

// plannedSpawn is one child of a create_tasks_and_wait call after preflight.
// A nil existing, or a failed one whose key must be released, means req is
// created.
type plannedSpawn struct {
	existing *task.Task
	req      CreateTaskRequest
}

// preflightSpawns resolves each child to a reuse or a validated create, without
// creating anything. It returns one entry per invalid child, or an error when a
// lookup itself failed.
func (s *Server) preflightSpawns(parent *task.Task, parentProj *db.Project, reqs []CreateTaskRequest) (spawns []plannedSpawn, invalid []string, err error) {
	step := parent.CurrentStep
	occurrences := make(map[string]int, len(reqs))
	spawns = make([]plannedSpawn, len(reqs))
	for i, childReq := range reqs {
		// Keyed on the request as received, before the defaulting below.
		material := spawnKeyMaterial(childReq)
		occurrences[material]++
		key := spawnKey(parent.LoopIteration, material, occurrences[material])

		// Outside a workflow step (tmux_direct, a paused tmux session) there
		// is no step to re-run, so every call spawns new children.
		dedupe := step != ""
		if dedupe {
			existing, err := s.database.GetSpawnedChild(parent.ID, step, key)
			if err != nil {
				return nil, nil, fmt.Errorf("failed to look up child task %d/%d: %v", i+1, len(reqs), err)
			}
			spawns[i].existing = existing
			if existing != nil && existing.Status != task.StatusFailed {
				continue
			}
		}

		prepared, err := s.prepareChildRequest(parent, parentProj, childReq)
		if err == nil {
			_, err = s.planCreateTask(prepared)
		}
		if err != nil {
			label := fmt.Sprintf("child task %d/%d", i+1, len(reqs))
			if childReq.Title != "" {
				label += fmt.Sprintf(" %q", childReq.Title)
			}
			invalid = append(invalid, fmt.Sprintf("%s: %v", label, err))
			continue
		}
		if dedupe {
			prepared.SpawnOrigin = &task.SpawnOrigin{ParentID: parent.ID, Step: step, Key: key}
		}
		spawns[i].req = prepared
	}
	return spawns, invalid, nil
}

// prepareChildRequest applies the parent-derived defaults to a child request.
func (s *Server) prepareChildRequest(parent *task.Task, parentProj *db.Project, childReq CreateTaskRequest) (CreateTaskRequest, error) {
	// Default project_path to the parent's project so the agent doesn't
	// have to discover it.
	if childReq.ProjectPath == "" {
		childReq.ProjectPath = parentProj.Path
	}
	// Resolve the child's project row BEFORE track inheritance.
	// GetOrCreateProject is idempotent and applies exactly the same
	// filepath.Abs normalization createTaskFromRequest will apply, so
	// comparing IDs is the honest same-project test.
	childProj, err := s.database.GetOrCreateProject(childReq.ProjectPath)
	if err != nil {
		return childReq, fmt.Errorf("failed to resolve project: %v", err)
	}
	// Children inherit the parent task's track by default, keeping sprint
	// fan-outs coherent. An explicit per-child Track overrides; the "none"
	// sentinel passes through and is normalized to trackless inside
	// createTaskFromRequest.
	//
	// Track inheritance is SAME-PROJECT ONLY. Tracks are project-scoped
	// (resolveTrackRef rejects a numeric track ID owned by another
	// project), so stamping the parent's track ID onto a child in another
	// project would hard-fail the create. Cross-project children start
	// trackless; an explicit per-child Track is still honored and resolves
	// in the CHILD's own project. The rule is uniform — it applies even
	// when the parent's track is global — so the behavior is predictable.
	if childReq.Track == "" && parent.TrackID != nil && childProj.ID == parent.ProjectID {
		childReq.Track = strconv.FormatInt(*parent.TrackID, 10)
	}
	if childReq.MergeIntoParent {
		target, err := task.ParentMergeTarget(parent, childProj.ID)
		if err != nil {
			return childReq, fmt.Errorf("merge_into_parent: %v", err)
		}
		if childReq.TargetBranch != "" && childReq.TargetBranch != target {
			return childReq, fmt.Errorf("merge_into_parent targets the parent's branch %s, but target_branch is %s", target, childReq.TargetBranch)
		}
		childReq.TargetBranch = target
	}
	return childReq, nil
}

// humanStepWarnings names every human step of the non-terminal children, each
// of which keeps the parent blocked until someone acts on it. children is in
// request order.
func (s *Server) humanStepWarnings(children []*task.Task) []string {
	var warnings []string
	for i, child := range children {
		if child.Status.IsTerminal() || child.Workflow == "" {
			continue
		}
		pc, err := s.getProjectContext(child.ProjectID)
		if err != nil {
			log.Printf("%sCannot check child task #%d for human steps: %v", s.projectLogPrefix(child.ProjectID), child.ID, err)
			continue
		}
		wf := pc.cfg.GetTaskWorkflow(child.Workflow)
		if wf == nil {
			log.Printf("%sCannot check child task #%d for human steps: workflow %q not found", s.projectLogPrefix(child.ProjectID), child.ID, child.Workflow)
			continue
		}
		for _, step := range wf.Steps {
			if step.Human {
				warnings = append(warnings, fmt.Sprintf("child %d (task #%d %q): step %q is a human step; the parent stays blocked until someone acts on it", i+1, child.ID, child.Title, step.Name))
			}
		}
	}
	return warnings
}

// spawnSpec is the caller-visible part of a child request that identifies it
// when no idempotency key is given.
type spawnSpec struct {
	Title           string   `json:"title"`
	Slug            string   `json:"slug"`
	Input           string   `json:"input"`
	Workflow        string   `json:"workflow"`
	Priority        string   `json:"priority"`
	BranchName      string   `json:"branch_name"`
	TargetBranch    string   `json:"target_branch"`
	MergeIntoParent bool     `json:"merge_into_parent"`
	CheckoutBranch  string   `json:"checkout_branch"`
	ProjectPath     string   `json:"project_path"`
	Worktree        *bool    `json:"worktree"`
	Workdir         string   `json:"workdir"`
	TmuxDirect      bool     `json:"tmux_direct"`
	Images          []string `json:"images"`
	BlockedBy       []int64  `json:"blocked_by"`
	Track           string   `json:"track"`
	WorkflowYAML    string   `json:"workflow_yaml,omitempty"`
}

func spawnKeyMaterial(req CreateTaskRequest) string {
	if req.IdempotencyKey != "" {
		return "key:" + req.IdempotencyKey
	}
	spec, _ := json.Marshal(spawnSpec{
		Title: req.Title, Slug: req.Slug, Input: req.Input, Workflow: req.Workflow,
		Priority: req.Priority, BranchName: req.BranchName, TargetBranch: req.TargetBranch,
		MergeIntoParent: req.MergeIntoParent, CheckoutBranch: req.CheckoutBranch,
		ProjectPath: req.ProjectPath, Worktree: req.Worktree, Workdir: req.Workdir,
		TmuxDirect: req.TmuxDirect, Images: req.Images, BlockedBy: req.BlockedBy, Track: req.Track,
		WorkflowYAML: req.WorkflowYAML,
	})
	return "spec:" + string(spec)
}

// spawnKey hashes a child's key material with the parent's loop iteration (a
// new loop pass spawns fresh children) and its occurrence number in the call
// (identical specs in one call are distinct children).
func spawnKey(loopIteration int, material string, occurrence int) string {
	sum := sha256.Sum256([]byte(fmt.Sprintf("%d\n%s#%d", loopIteration, material, occurrence)))
	return hex.EncodeToString(sum[:])
}

// handleWaitForTasks records task_waits_on edges from req.ParentTaskID to a
// pre-existing set of child task IDs. Useful for "wait on tasks I didn't
// just spawn" patterns; the bundled create_tasks_and_wait is preferred for
// fresh children because it eliminates the risk of forgetting to wait.
//
// Children may live in any project — the wait relation is purely ID-based and
// project-blind, and the same slot-release argument documented on
// handleCreateTasksAndWait means a cross-project wait cannot deadlock.
func (s *Server) handleWaitForTasks(conn net.Conn, req WaitForTasksRequest) {
	parent, err := s.database.GetTask(req.ParentTaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("parent task #%d not found: %v", req.ParentTaskID, err))
		return
	}
	if len(req.ChildTaskIDs) == 0 {
		s.sendError(conn, "child_task_ids must contain at least one task ID")
		return
	}

	// Dedupe — the agent might supply the same ID twice.
	seen := make(map[int64]bool, len(req.ChildTaskIDs))
	resolved := make([]*task.Task, 0, len(req.ChildTaskIDs))
	for _, childID := range req.ChildTaskIDs {
		if childID == parent.ID {
			s.sendError(conn, fmt.Sprintf("task cannot wait on itself (#%d)", parent.ID))
			return
		}
		if seen[childID] {
			continue
		}
		seen[childID] = true
		child, err := s.database.GetTask(childID)
		if err != nil || child == nil {
			s.sendError(conn, fmt.Sprintf("child task #%d not found", childID))
			return
		}
		// Skip already-terminal children — adding a wait edge would
		// auto-resolve on next poller tick anyway, and trapping the parent on
		// a no-op suspension is gratuitous.
		if child.Status.IsTerminal() {
			continue
		}
		circular, cerr := s.database.HasCircularWaitsOn(parent.ID, child.ID)
		if cerr != nil {
			s.sendError(conn, fmt.Sprintf("failed to check circular waits-on: %v", cerr))
			return
		}
		if circular {
			s.sendError(conn, fmt.Sprintf("adding wait-on edge parent #%d -> child #%d would create a cycle", parent.ID, child.ID))
			return
		}
		if err := s.database.AddTaskWaitsOn(parent.ID, child.ID); err != nil {
			s.sendError(conn, fmt.Sprintf("failed to record waits-on edge: %v", err))
			return
		}
		resolved = append(resolved, child)
	}

	infos := make([]TaskInfo, 0, len(resolved))
	for _, c := range resolved {
		infos = append(infos, s.taskToInfo(c))
	}
	s.broadcastTaskUpdate(parent.ID)

	_ = s.sendMessage(conn, MsgWaitForTasks, WaitForTasksResponse{
		ParentTaskID: parent.ID,
		Children:     infos,
	})
}

// childIDsOf is a logging helper.
func childIDsOf(tasks []*task.Task) []int64 {
	out := make([]int64, len(tasks))
	for i, t := range tasks {
		out[i] = t.ID
	}
	return out
}
