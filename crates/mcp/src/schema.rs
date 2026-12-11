//! Advertised tools: names, descriptions and input schemas. Description wording is free; each
//! parameter's meaning is held.

use rmcp::model::Tool;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// A parameter: name, JSON type and description.
type Param = (&'static str, Value, &'static str);

fn string() -> Value {
    json!("string")
}

fn integer() -> Value {
    json!("integer")
}

fn boolean() -> Value {
    json!("boolean")
}

fn string_map() -> Value {
    json!({"type": "object", "additionalProperties": {"type": "string"}})
}

fn integers() -> Value {
    json!({"type": "array", "items": {"type": "integer"}})
}

fn strings() -> Value {
    json!({"type": "array", "items": {"type": "string"}})
}

/// An object schema; `required` lists the parameters with no optional marker.
fn tool(name: &'static str, description: &'static str, params: &[Param], required: &[&str]) -> Tool {
    let mut properties = Map::new();
    for (pname, ty, pdesc) in params {
        let mut prop = match ty {
            Value::String(_) => {
                let mut m = Map::new();
                m.insert("type".into(), ty.clone());
                m
            }
            Value::Object(m) => m.clone(),
            _ => Map::new(),
        };
        prop.insert("description".into(), json!(pdesc));
        properties.insert((*pname).into(), Value::Object(prop));
    }
    let mut schema = Map::new();
    schema.insert("type".into(), json!("object"));
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    Tool::new(name, description, Arc::new(schema))
}

const PROJECT_PATH: &str = "Absolute path to the project repo root. Defaults to the nearest ancestor of the MCP process's cwd containing .sakusen.yml (not crossing the git toplevel), else the git toplevel.";

fn create_task() -> Tool {
    tool(
        "create_task",
        "Create a new sakusen task. The task is queued; the daemon will assign an agent when capacity allows. Returns the created TaskInfo as JSON. Either workflow (call list_workflows first to choose one) or workflow_yaml (a workflow definition for this task alone) is required. Only tmux_direct tasks may omit both (they skip the workflow entirely); checkout_branch tasks still run their workflow, so it stays required for them. Use follow_up_of to build on a finished task.",
        &[
            ("input", string(), "The task input — what the agent should do. Seeds {{task.input}} in step prompts. Required unless checkout_branch is set or the chosen workflow's first step is tmux."),
            ("project_path", string(), PROJECT_PATH),
            ("title", string(), "Skip AI title generation and use this title verbatim."),
            ("slug", string(), "Skip AI slug generation and use this slug (short kebab-case, e.g. 'fix-login-redirect'). It is normalized to lowercase letters, digits and dashes and capped at 24 characters."),
            ("workflow", string(), "Workflow name to run — call list_workflows to see available workflows. This or workflow_yaml is required for every task except tmux_direct ones. Explicit arguments here override the workflow's pins."),
            ("workflow_yaml", string(), "Contents of a workflow YAML file for the task to run instead of a named workflow. Mutually exclusive with workflow; rejected with tmux_direct."),
            ("workflow_overlay", string(), "YAML overlay applied to the chosen named workflow for this task only, with the same shape as a workflow's overlay: in .sakusen.yml: patch (step name to the fields to replace; prompt_append appends text to that step's prompt), remove (step names) and insert (entries with after or before and a step). Applied on top of the project's own overlay of that workflow. Only patch, remove and insert are accepted; based_on is ignored. Rejected with workflow_yaml and tmux_direct. continue_task with a workflow runs that workflow without this overlay."),
            ("priority", string(), "Task priority: low, medium, high, or urgent. Defaults to the project's configured priority."),
            ("branch_name", string(), "Branch template, e.g. 'feat/{{task.slug}}'. Supports {{task.id}}, {{task.title}}, {{task.slug}}."),
            ("target_branch", string(), "Base/merge branch override (defaults to git.base_branch from .sakusen.yml)."),
            ("checkout_branch", string(), "Check out an existing branch instead of creating a new one. Mutually exclusive with branch_name."),
            ("worktree", boolean(), "Run in an isolated git worktree. Defaults to the project's preference (usually true)."),
            ("workdir", string(), "Subdirectory, relative to the checkout, where agents start. Must be a relative path inside the checkout and exist when the agent starts. Defaults to the workflow's workdir pin, else the checkout root."),
            ("tmux_direct", boolean(), "Skip the workflow and drop straight into an interactive agent session in tmux."),
            ("images", strings(), "Absolute paths to image attachments for the initial prompt."),
            ("blocked_by", integers(), "Task IDs that must complete before this task runs."),
            ("follow_up_of", integer(), "ID of the task this one follows up (its origin), which must exist in the same project. The new task waits until the origin completes (an implied blocked_by) unless the origin is already completed, failed or merge-failed. Step prompts read the origin through {{follow_up.id}}, {{follow_up.title}}, {{follow_up.input}}, {{follow_up.summary}} (the origin's summary), {{follow_up.branch}} and {{follow_up.status}}, which render empty on a task that is not a follow-up. Unless target_branch or checkout_branch is given, the follow-up branches from and merges into the origin's branch if it is not merged when the follow-up starts, else the branch the origin merged into if it still exists. The origin's branch counts when it exists only on origin (it is fetched and recreated locally). The expected target shows on the created task's target_branch and is re-checked when the follow-up starts. When the origin's branch is known on origin but cannot be resolved, the follow-up fails instead of using git.base_branch; pass target_branch to choose."),
            ("track", string(), "Track to attach (slug or numeric ID). The track's context becomes available to step prompts via {{track.context}}."),
            ("not_before", string(), "Keep the task pending until this time (RFC3339 with offset, e.g. '2026-01-02T15:04:05Z' or '2026-01-02T15:04:05+02:00'). A past time runs on the next poll. Blockers still apply."),
        ],
        &[],
    )
}

fn list_workflows() -> Tool {
    tool(
        "list_workflows",
        "List the workflows configured for a sakusen project. Returns a flat 'workflows' list; pass any name to create_task's workflow argument. Each entry includes name, description (human-readable metadata), any pinned New Task fields (input/worktree/branch/checkout/target \u{2014} a non-empty 'input' means the workflow supplies the task input itself), fully_spec, first_step_is_tmux, and a per-step summary (each step carries its own name and description). A step carrying a 'parallel' object is a parallel GROUP: it runs its 'parallel.branches' concurrently and succeeds per 'parallel.require' (\"all\" | \"any\" | \"<N>\"); each branch lists its own name and resolved agent. A step carrying a 'fanout' object spawns child tasks instead of running an agent; its summary carries either 'from' (the step whose published items become children) or 'nodes' (a static graph, each node with name, workflow, needs and retries), plus workflow, merge, require and retries.",
        &[("project_path", string(), PROJECT_PATH)],
        &[],
    )
}

fn list_routines() -> Tool {
    tool(
        "list_routines",
        "List the routines configured for a sakusen project. A routine binds a workflow to a way of invoking it: it fixes the workflow, its pins (input/worktree/branch/checkout/target/workdir) and its priority, so running one takes nothing but its name. Pass any name to run_routine. A routine with a 'cadence' also fires on that schedule; one with 'after' also fires each time a run of the named routine completes; one with neither is on-demand only. 'requires_input' true means run_routine's input argument is mandatory for that routine.",
        &[("project_path", string(), PROJECT_PATH)],
        &[],
    )
}

fn run_routine() -> Tool {
    tool(
        "run_routine",
        "Run a sakusen routine now, creating one task from its binding. Returns the created TaskInfo as JSON. Everything but the input is fixed by the routine: workflow, pins and priority. Scheduled routines are unaffected \u{2014} a run now does not advance or consume their cadence.",
        &[
            ("name", string(), "Routine name as declared under routines: in .sakusen.yml \u{2014} call list_routines to see them."),
            ("project_path", string(), PROJECT_PATH),
            ("input", string(), "Task input for this run, overriding the routine's own input:. Required when the routine's requires_input is true."),
        ],
        &["name"],
    )
}

fn get_task() -> Tool {
    tool(
        "get_task",
        "Get detailed information about a sakusen task: its TaskInfo (status, branch, current step, step_context, etc.), and optionally per-step state, captured step outputs, and recent agent output. Use include_* flags to opt into extra sections.",
        &[
            ("task_id", integer(), "Task ID to look up. Required."),
            ("include_steps", boolean(), "Include per-step status (pending/running/completed) in workflow order."),
            ("include_step_outputs", boolean(), "Include captured step outputs (the structured output between workflow steps). Only populated for completed steps."),
            ("include_step_passes", boolean(), "Include every pass record of each step (status, times, output and a loop's exit gate verdict), so a loop's history can be read per pass."),
            ("tail_output", integer(), "Return the last N lines of agent output. 0 omits output entirely."),
        ],
        &["task_id"],
    )
}

fn list_tasks() -> Tool {
    tool(
        "list_tasks",
        "List sakusen tasks as compact summaries — for the current project by default, or across all projects with all_projects=true. Optionally filter by status and/or track. Results are newest-first and capped at 50 by default; compare count against total_matched to see whether the cap truncated the listing, and raise or lift it with limit. Use get_task for full details on a specific task.",
        &[
            ("all_projects", boolean(), "List tasks across every project known to the daemon. Default false lists only the resolved project's tasks."),
            ("project_path", string(), "Absolute path to the project repo root. Defaults to the nearest ancestor of the MCP process's cwd containing .sakusen.yml (not crossing the git toplevel), else the git toplevel. Ignored when all_projects is true."),
            ("status", string(), "Filter to tasks whose status (raw or effective) equals this value, e.g. pending, running, awaiting-approval, completed, failed, merge-failed."),
            ("track", string(), "Filter to tasks attached to this track (slug or numeric ID). Tasks with no track are excluded."),
            ("limit", integer(), "Maximum number of tasks to return, newest first. Defaults to 50; pass 0 for no limit."),
        ],
        &[],
    )
}

fn update_task() -> Tool {
    tool(
        "update_task",
        "Edit an existing sakusen task: its workflow_yaml, input, title, priority, track, not-before time (pending tasks only), per-step contexts, and/or blocked_by dependencies. At least one field must be supplied; omitted fields are left untouched. Changes are applied one at a time in the order workflow_yaml, input, title, priority, track, not-before, step_context, dependency removals, dependency additions, and a failure part-way through leaves the earlier changes applied (the error says so). Returns the updated TaskInfo as JSON.",
        &[
            ("task_id", integer(), "Task ID to edit. Required."),
            ("workflow_yaml", string(), "New workflow YAML for a task created with workflow_yaml. Applied first, so a rejected definition changes nothing."),
            ("input", string(), "New task input, replacing the existing one entirely. Seeds {{task.input}} in step prompts."),
            ("title", string(), "New task title, replacing the existing one entirely."),
            ("priority", string(), "New scheduling priority: low, medium, high, or urgent."),
            ("track", string(), "Track to attach (slug or numeric ID), replacing any current track. Pass 'none' to detach the task from its track."),
            ("not_before", string(), "Keep the task pending until this time (RFC3339 with offset, e.g. '2026-01-02T15:04:05Z'). Only allowed while the task is pending. Mutually exclusive with clear_not_before."),
            ("clear_not_before", boolean(), "Remove the task's not-before time so it can start on the next poll. Only allowed while the task is pending."),
            ("step_context", string_map(), "Per-step context: text appended to named steps' prompts when they next launch, as an object of step or parallel branch name to text. Each entry replaces that step's stored text; an empty string clears it; steps not named are untouched. To add to existing text, read it from get_task's step_context and send the combined text. Setting text is rejected for an unknown step, a parallel group's own name and a fanout step; any entry, a clear included, is rejected for the task's active step (or a branch of its active group). The text is appended verbatim after the rendered prompt, placeholders are not expanded, and it persists across retry_task and continue_task."),
            ("add_blocked_by", integers(), "Task IDs to add as blockers — this task will not start until they complete. Adding an already-present blocker is a no-op; the daemon rejects edges that would create a cycle."),
            ("remove_blocked_by", integers(), "Task IDs to remove from this task's blockers. Removing the last incomplete blocker can make the task immediately eligible to run."),
        ],
        &["task_id"],
    )
}

fn retry_task() -> Tool {
    tool(
        "retry_task",
        "Retry a sakusen task. Stops any running agent for the task and resets it so the daemon re-runs it — either from the beginning (default) or from a specific workflow step (step_name), preserving earlier completed steps and their outputs. With resume: true the step the task stopped at continues its recorded headless agent session. Use get_task with include_steps to discover step names. Returns the post-reset TaskInfo as JSON.",
        &[
            ("task_id", integer(), "Task ID to retry. Required."),
            ("step_name", string(), "Workflow step to restart from. Earlier completed steps (and their captured outputs) are preserved. Empty restarts the task from the beginning. To re-run a parallel group, name the GROUP: branch names are rejected, and retrying the group re-runs only the branches that did not complete."),
            ("resume", boolean(), "Default false. When true, re-runs the step the task stopped at by continuing that step's recorded headless agent session instead of starting fresh. step_name must be empty or equal to that step; parallel groups, fanout steps and tmux steps are rejected."),
        ],
        &["task_id"],
    )
}

fn retry_merge() -> Tool {
    tool(
        "retry_merge",
        "Retry only the merge of a merge-failed sakusen task: re-runs finalization (git.verify_command, merge with rebase/conflict handling, summarize, cleanup) without re-running any agent step — no step rows or outputs change. Use it once the cause of the merge failure is fixed (a stale tool cache, a conflict resolved by hand, a dirty target). Only merge-failed tasks are accepted. The task moves to finalizing and ends completed, or merge-failed again with the new error and its worktree kept; poll get_task or wait_for_task_status for the outcome. Returns the TaskInfo as JSON.",
        &[("task_id", integer(), "ID of the merge-failed task whose merge to retry. Required.")],
        &["task_id"],
    )
}

fn advance_task() -> Tool {
    tool(
        "advance_task",
        "Advance a sakusen task paused on a tmux step. Marks the tmux step as done: the daemon kills the task's tmux session and either resumes the workflow at the next step or, when the tmux step was the last one, runs full finalization (merge + summarize + cleanup). Fails if the task is not in tmux state. Returns the daemon's outcome message.",
        &[("task_id", integer(), "Task ID to advance. The task must be in tmux state. Required.")],
        &["task_id"],
    )
}

fn continue_task() -> Tool {
    tool(
        "continue_task",
        "Re-run a finished sakusen task under a (possibly different) workflow, optionally with new input — the way to follow up on a completed task without creating a new one. The task is reset to pending under the named workflow and its step rows are cleared; the branch and worktree survive, so the new run builds on the existing work. Only terminal tasks (completed, failed, merge-failed) are accepted: the daemon rejects anything else, including tasks paused at a human approval gate. Use retry_task to re-run a step of a task that is not finished. Returns the post-reset TaskInfo as JSON.",
        &[
            ("task_id", integer(), "Task ID to continue. Required. Must be terminal: completed, failed, or merge-failed."),
            ("workflow", string(), "Workflow to re-run the task under — call list_workflows to see available workflows. Required."),
            ("prompt", string(), "New task input for the follow-up run, replacing the existing input. Omit to re-run against the current input."),
        ],
        &["task_id", "workflow"],
    )
}

fn stop_task() -> Tool {
    tool(
        "stop_task",
        "Stop the agent running a sakusen task. Only that task's own agent is stopped; its worktree, branch and captured step outputs survive. A stopped headless run ends 'failed', so the task will not progress on its own: re-queue it with retry_task (a daemon restart also recovers a stranded running task to pending). Returns the task's TaskInfo as JSON.",
        &[("task_id", integer(), "Task ID whose agent should be stopped. Required.")],
        &["task_id"],
    )
}

fn update_step_output() -> Tool {
    tool(
        "update_step_output",
        "Publish the canonical output value for a task's currently-active workflow step. Use this when the agent is producing a long-form artifact (e.g. a refined PRD) that should be persisted verbatim rather than going through the post-session chat-log summarizer. The daemon rejects updates to non-active steps with a clear error. mode='append' is useful for incremental progress updates within a step; mode='replace' (default) is the typical end-of-step write.",
        &[
            ("task_id", integer(), "Task ID whose active step should receive the output. Defaults to $SAKUSEN_TASK_ID (set by the workflow engine for the active step). Must be a task that's currently in a running step."),
            ("step_name", string(), "Name of the workflow step receiving the output. Defaults to $SAKUSEN_STEP (the running step's name). Must match the task's currently-active step — updates to non-active steps are rejected. Inside a parallel branch, $SAKUSEN_STEP is the BRANCH name and the write targets that branch's own output; the group name itself is rejected."),
            ("output", string(), "The canonical output value to publish for the step. Required (may be empty when mode is 'replace' to clear an existing value)."),
            ("mode", string(), "'replace' (default) overwrites the existing output. 'append' concatenates the new value to the existing one with a newline separator."),
        ],
        &["output"],
    )
}

fn fail_step() -> Tool {
    tool(
        "fail_step",
        "End the currently running headless workflow step as failed with a reason. Use it when you stop without achieving the step's goal, for example when CI stays red and you will not merge. Call it, then end your turn normally: when the turn ends, the step fails with your reason instead of succeeding. The task ends 'failed' and keeps its worktree, and the failure is not retried automatically. Your result and published output are still recorded on the failed step. Inside a parallel branch, only that branch fails, and the group's require decides the group. Rejected for tmux steps, for parallel group names and for tasks with no running step. Use retry_task to re-run the step later.",
        &[
            ("task_id", integer(), "Task whose running step fails. Defaults to $SAKUSEN_TASK_ID (set by the workflow engine for the running step)."),
            ("step_name", string(), "Step that fails. Defaults to $SAKUSEN_STEP (the running step's name). Inside a parallel branch, $SAKUSEN_STEP is the BRANCH name and only that branch fails; the group name itself is rejected."),
            ("reason", string(), "Why the step failed. Required. Becomes part of the task's error_message."),
        ],
        &["reason"],
    )
}

fn publish_items() -> Tool {
    let item = json!({
        "type": "object",
        "properties": {
            "input": {"type": "string", "description": "What the child task spawned for this item should do. Required."},
            "slug": {"type": "string", "description": "Stable item identifier (letters, digits, '.', '_', '-'; max 64 chars) used by needs and by templates as {{item.slug}}. Defaults to item-<n> (1-based position)."},
            "title": {"type": "string", "description": "Short human-readable title for the item; available to templates as {{item.title}}."},
            "needs": {"type": "array", "items": {"type": "string"}, "description": "Slugs of items whose children must complete before this item's child starts. Must name other items in this list; cycles are rejected."}
        },
        "required": ["input"]
    });
    tool(
        "publish_items",
        "Publish the list of work items a later `fanout:` step in this workflow spawns child tasks from (one child per item; needs orders them). Call it from the step named in that fanout step's `from:`, while the step is still running. Each call replaces any list the step published earlier. The daemon validates the list (non-empty inputs, unique slugs, known needs, no cycles) and returns the stored items with missing slugs filled in.",
        &[
            ("task_id", integer(), "Task publishing the items. Defaults to $SAKUSEN_TASK_ID (set by the workflow engine for the running step)."),
            ("step_name", string(), "Step publishing the items. Defaults to $SAKUSEN_STEP. Must be the running step and be named in a later fanout step's from:."),
            ("items", json!({"type": "array", "items": item}), "The items to publish, in order. Required and non-empty."),
        ],
        &["items"],
    )
}

fn create_track() -> Tool {
    tool(
        "create_track",
        "Create a new track — a named, mutable context container that tasks attach to at create time. A track's (parent-concatenated) context is injectable into workflow step prompts via {{track.context}} / {{track.own_context}}, so agents can accumulate shared context across a stream of related tasks. Set description to a stable one-liner stating the track's purpose: it is what routing agents see in list_tracks when picking a track. Returns the created track as JSON.",
        &[
            ("name", string(), "Human-readable track name. Slugified (lowercase, kebab-case) to form the canonical track handle."),
            ("parent_track", string(), "Parent track (slug or numeric ID). The parent's context is automatically concatenated before this track's in {{track.context}}. Parent must be same-or-broader scope: a project track may have a global parent, but not vice versa."),
            ("scope", string(), "'project' (default) scopes the track to project_path's project; 'global' makes it attachable from any project."),
            ("workflow", string(), "Workflow to run for tasks attached to this track when they don't specify one explicitly. May reference a namespaced track workflow like '<slug>:<name>' from .sakusen/tracks/<slug>/workflows/."),
            ("description", string(), "A stable one-liner stating what this track is for. Routing agents read it from list_tracks to pick a track for a new task, so state the scope, not the current state of work. Distinct from context: it is never injected into agent prompts and does not accumulate."),
            ("context", string(), "Initial context seed. WARNING: track context flows verbatim into the prompts of every future task attached to this track (or its children) — treat it as a persistent cross-task prompt surface."),
            ("project_path", string(), "Project repo root. Required for scope 'project'; defaults to the nearest ancestor of the MCP process's cwd containing .sakusen.yml (not crossing the git toplevel), else the git toplevel."),
        ],
        &["name"],
    )
}

fn get_track() -> Tool {
    tool(
        "get_track",
        "Read one track in full: the track itself with its complete own context (not the truncated preview list_tracks returns), its root-first ancestor chain with each ancestor's context, and rendered_context — exactly the string {{track.context}} yields in step prompts. Use this before appending to a track so you know what is already there and don't duplicate it.",
        &[
            ("track", string(), "Track to read: slug or numeric ID. Required. A project-scoped track shadows a global one with the same slug."),
            ("project_path", string(), "Absolute path to the project repo root the slug is resolved against. Defaults to the nearest ancestor of the MCP process's cwd containing .sakusen.yml (not crossing the git toplevel), else the git toplevel."),
        ],
        &["track"],
    )
}

fn update_track() -> Tool {
    tool(
        "update_track",
        "Edit the calling task's own track: publish context (so future tasks on the same track or its children see it via {{track.context}}) and/or set the description that routing agents read in list_tracks. At least one of context or description must be supplied. Only writes to the calling task's track — task_id defaults to $SAKUSEN_TASK_ID; the daemon rejects tasks with no track or no active step. Context and description are applied as separate daemon calls, so a failure on the second leaves the first applied. WARNING: whatever you write into context flows verbatim into other agents' prompts, persistently.",
        &[
            ("task_id", integer(), "The calling task's ID. Defaults to $SAKUSEN_TASK_ID (set by the workflow engine for the active step). This tool only writes to the calling task's own track — the daemon rejects tasks with no track or no active step."),
            ("context", string(), "Context to publish to the track. WARNING: flows verbatim into the prompts of every future task attached to this track or its children."),
            ("context_mode", string(), "'append' (default) concatenates with a blank-line separator — the normal way to accumulate sprint context. 'replace' overwrites the track's entire own context and can destroy context shared with other tasks."),
            ("description", string(), "The track's new description: a stable one-liner stating what the track is for, used by routing agents to pick a track in list_tracks. Replaces the existing description entirely. Distinct from the accumulating context — keep implementation notes and progress out of it."),
        ],
        &[],
    )
}

fn list_tracks() -> Tool {
    tool(
        "list_tracks",
        "List the tracks visible from a project: its own project-scoped tracks plus all global tracks. Each entry carries id, slug, scope, parent, associated workflow, a stable description, a context preview, and context_len (bytes). Select a track by its description — a stable one-liner stating the track's purpose, set independently of the context; the context preview is a truncated slice of accumulated working notes, not a purpose statement. Use the sizes to spot tracks whose accumulated context is growing large.",
        &[(
            "project_path",
            string(),
            "Absolute path to the project repo root. Defaults to the nearest ancestor of the MCP process's cwd containing .sakusen.yml (not crossing the git toplevel), else the git toplevel.",
        )],
        &[],
    )
}

/// The tools this build serves, in their listing order.
pub fn tools() -> Vec<Tool> {
    vec![
        create_task(),
        list_workflows(),
        list_routines(),
        run_routine(),
        get_task(),
        list_tasks(),
        retry_task(),
        retry_merge(),
        advance_task(),
        stop_task(),
        continue_task(),
        update_task(),
        update_step_output(),
        fail_step(),
        publish_items(),
        create_track(),
        get_track(),
        update_track(),
        list_tracks(),
        wait_for_task_status(),
        validate_workflow(),
    ]
}

/// `validate_workflow`; the description carries the format reference and an example.
fn validate_workflow() -> Tool {
    tool(
        "validate_workflow",
        VALIDATE_WORKFLOW_DESCRIPTION,
        &[
            (
                "workflow_yaml",
                string(),
                "The workflow definition as YAML contents: top-level workflow fields and a steps list. Must not set name (the daemon assigns it).",
            ),
            (
                "project_path",
                string(),
                "Absolute path to the project repo root whose agents, workflows and prompts references resolve against. Defaults to the nearest ancestor of the MCP process's cwd containing .sakusen.yml (not crossing the git toplevel), else the git toplevel.",
            ),
        ],
        &["workflow_yaml"],
    )
}

const VALIDATE_WORKFLOW_DESCRIPTION: &str = r#"Dry-run a dynamic workflow: validate YAML contents against a project's merged config without storing or running anything. Returns {valid, errors, warnings}. Every problem is reported in one pass; each error has path, line, kind and message, plus value, did_you_mean and valid_values when known. A workflow that fails validation is a successful call with valid: false.

Format of workflow_yaml (the same fields as an entry under workflows: in .sakusen.yml):
- Omit name: the daemon assigns dynamic:<task-id>.
- Every step is written inline, with a unique name and exactly one of prompt, parallel or fanout.
- fanout.workflow must be a named headless workflow from list_workflows with no human step (the name child below is a placeholder).
- Unknown fields are rejected; the error lists valid_values.

Example:
description: Plan, implement, review, spawn follow-ups, approve
on_complete: merge
steps:
  - name: plan
    prompt: "Plan this work: {{task.input}}"
  - name: implement
    prompt: "Implement {{steps.plan.output}}. End with DONE when tests pass."
    loop:
      goto: implement
      max_iterations: 3
      on_max_iterations: fail
      exit_condition:
        step_output_contains: implement
        marker: DONE
  - name: reviews
    parallel:
      require: all
      branches:
        - name: review-code
          prompt: "Review the code. Read only."
        - name: review-tests
          prompt: "Review the tests. Read only."
  - name: split
    prompt: "Call publish_items with one item per follow-up."
  - name: followups
    fanout:
      from: split
      workflow: child
      allow_empty: true
  - name: approve
    human: true
    prompt: "Review the result."
"#;

fn wait_for_task_status() -> Tool {
    tool(
        "wait_for_task_status",
        "Block until any of the given sakusen tasks reaches one of the target statuses, or the timeout expires. Suspends no task and works from any client. Returns {matched, tasks, timed_out}: matched lists the tasks in a target status (empty on timeout), tasks the latest snapshot of every watched task in input order.",
        &[
            ("task_ids", integers(), "IDs of the tasks to watch. Required."),
            ("statuses", strings(), "Target statuses. Default: completed, failed, merge-failed, merge-blocked."),
            ("timeout_seconds", integer(), "How long to wait, 1 to 3600 seconds. Default 600."),
        ],
        &["task_ids"],
    )
}
