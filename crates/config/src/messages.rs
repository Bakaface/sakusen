//! Held strings of the `config` crate: every user-visible string it emits
//! lives here.

use domain::text::quote;

/// `sakusen validate` on a file with no YAML document.
pub const EOF: &str = "EOF";

/// The removed `{{claude_command}}` placeholder in the project
/// `tmux-setup-command`.
pub const TMUX_SETUP_CLAUDE_COMMAND: &str = "tmux-setup-command: template variable {{claude_command}} was removed — use {{agent_command}} (the resolved agent command) or {{run_agent}} (the wrapper script)";

/// The removed `git.on_complete` key. The `\n` is the two characters backslash
/// and n.
pub const GIT_ON_COMPLETE_MOVED: &str = r"git.on_complete was moved to the top level: replace `git:\n  on_complete: X` with a top-level `on_complete: X` (it is now also overridable per-workflow)";

/// The removed `{{claude_command}}` placeholder in a workflow's
/// `tmux-setup-command`.
pub fn workflow_tmux_setup_claude_command(workflow: &str) -> String {
    format!(
        "workflow {} tmux-setup-command: template variable {{{{claude_command}}}} was removed — use {{{{agent_command}}}} or {{{{run_agent}}}}",
        quote(workflow)
    )
}

/// A track directory whose name is not kebab-case.
pub fn invalid_track_dir(slug: &str) -> String {
    format!("tracks: invalid track directory name {} (must be kebab-case)", quote(slug))
}

/// A project track workflow named like a resolved workflow.
pub fn track_workflow_collision(name: &str) -> String {
    format!("tracks: workflow {} collides with an existing workflow", quote(name))
}

/// The removed step-level `allowed_summarization_models`.
pub const REMOVED_STEP_SUMMARIZATION_MODELS: &str = "step field `allowed_summarization_models` was removed: summarization now runs the top-level `summarizer:` command; pick the model inside that command";

/// The renamed step-level `require_context`.
pub const REMOVED_STEP_REQUIRE_CONTEXT: &str = "step field `require_context` was removed: use `require_output`";

/// An inline workflow entry without a name.
pub const WORKFLOW_MISSING_NAME: &str = "workflows: inline workflow is missing a name";

/// A workflow entry that is neither a ref nor a definition.
pub const WORKFLOW_EMPTY_ENTRY: &str = "workflows: empty entry";

/// Invalid `on_complete` under `sakusen validate`.
pub fn invalid_on_complete(value: &str) -> String {
    format!(
        r#"on_complete: invalid value {} (must be "commit", "merge", or "none")"#,
        quote(value)
    )
}

/// Invalid `tmux_nested_attach_behavior` under `sakusen validate`.
pub fn invalid_tmux_nested_attach_behavior(value: &str) -> String {
    format!(
        r#"tmux_nested_attach_behavior: invalid value {} (must be "switch" or "nest")"#,
        quote(value)
    )
}

/// Invalid `default_priority` under `sakusen validate`.
pub fn invalid_default_priority(value: &str) -> String {
    format!(
        r#"default_priority: invalid value {} (must be "low", "medium", "high", or "urgent")"#,
        quote(value)
    )
}

/// Two workflow entries with one name.
pub fn duplicate_workflow(name: &str) -> String {
    format!("workflows: duplicate workflow name {}", quote(name))
}

/// A string ref found in neither pool.
pub fn unresolved_workflow_ref(name: &str) -> String {
    format!(
        "workflows: referenced workflow {} has no file at .sakusen/workflows/{name}.yml and is not defined in the global config",
        quote(name)
    )
}

/// An inline workflow named like a file of the same scope.
pub fn inline_file_collision(name: &str) -> String {
    format!(
        "workflows: inline workflow {} collides with file at .sakusen/workflows/{name}.yml — define it in one place only",
        quote(name)
    )
}

/// A directory inside `.sakusen/workflows/`.
pub fn workflow_subdirectory(name: &str) -> String {
    format!("workflows: subdirectories not supported (found {})", quote(name))
}

/// A workflow file without a `.yml`/`.yaml` extension.
pub fn workflow_file_extension(file: &str) -> String {
    format!("workflows: invalid file extension {} (must be .yml or .yaml)", quote(file))
}

/// A workflow file whose base name is not kebab-case.
pub fn workflow_file_name(file: &str) -> String {
    format!("workflows: invalid filename {} (must be kebab-case: [a-z0-9-]+)", quote(file))
}

/// A workflow file setting `name:`.
pub fn workflow_file_sets_name(path: &std::path::Path) -> String {
    format!(
        "{}: file-based workflows must not set `name:` (filename is the name)",
        path.display()
    )
}

/// Two workflow files with the same base name.
pub fn duplicate_workflow_file(name: &str) -> String {
    format!("workflows: duplicate file-based workflow {}", quote(name))
}

/// A `workflows:` item that is neither a scalar nor a mapping. `kind` is the
/// YAML node kind number (2 for a sequence).
pub fn workflow_entry_kind(kind: u32) -> String {
    format!("workflow entry must be a string (ref) or mapping (inline), got {kind}")
}

/// An unparseable `poll_interval`.
pub fn invalid_poll_interval(value: &str, cause: &str) -> String {
    format!("invalid poll_interval {}: {cause}", quote(value))
}

/// A rule over one workflow, prefixed with its name.
pub fn in_workflow(workflow: &str, issue: &str) -> String {
    format!("workflow {}: {issue}", quote(workflow))
}

/// A step or branch name with `/`, rejected at load because step names become
/// file names.
pub fn step_name_slash(name: &str) -> String {
    format!("step name {} must not contain \"/\" (step names become file names)", quote(name))
}

/// A bad `git.verify_timeout`.
pub fn invalid_verify_timeout(value: &str, cause: &str) -> String {
    format!("invalid git.verify_timeout {}: {cause}", quote(value))
}

/// A bad `git.commit_message_timeout`.
pub fn invalid_commit_message_timeout(value: &str, cause: &str) -> String {
    format!("invalid git.commit_message_timeout {}: {cause}", quote(value))
}

/// A negative `git.verify_retries`.
pub fn invalid_verify_retries(n: i64) -> String {
    format!("invalid git.verify_retries {n}: must not be negative")
}

/// A bad `options.theme`.
pub fn invalid_options_theme(value: &str) -> String {
    format!(r#"options.theme: invalid value {} (must be "auto", "dark", or "light")"#, quote(value))
}

/// A bad `git.verify_on_failure`.
pub fn invalid_verify_on_failure(value: &str) -> String {
    format!(
        r#"git.verify_on_failure: invalid value {} (must be "block", "ignore", or "fix_task")"#,
        quote(value)
    )
}

/// A bad `git.verify_fix_priority`.
pub fn invalid_verify_fix_priority(value: &str) -> String {
    format!(
        r#"git.verify_fix_priority: invalid value {} (must be "low", "medium", "high", or "urgent")"#,
        quote(value)
    )
}

/// A `git.verify_fix_workflow` naming no merged workflow.
pub fn undefined_verify_fix_workflow(name: &str) -> String {
    format!("git.verify_fix_workflow {} is not defined", quote(name))
}

/// The migration error for a removed top-level key, in all three config files.
pub fn removed_key(key: &str) -> Option<&'static str> {
    Some(match key {
        "claude" => "the `claude:` block was removed: define agents under the top-level `agents:` map instead (run `sakusen init` in a fresh project for scaffolded claude agent records)",
        "yolo" => "`yolo:` was removed with the `claude:` block: put permission flags (e.g. --dangerously-skip-permissions) directly in your agent's `command`",
        "system_prompt" => "`system_prompt:` was removed: bake system-prompt flags into your agent's `command` (e.g. claude --append-system-prompt \"...\") or fold the text into step prompts",
        "allowed_summarization_models" => "`allowed_summarization_models` was removed: summarization now runs the top-level `summarizer:` command; pick the model inside that command",
        "periodic" => "`periodic:` was removed: declare the steps under `workflows:` and bind them with a `routines:` entry (`- name: <name>` + `workflow: <workflow>`), which also carries the cadence, pins and priority",
        "merge_conflict_agent" => "`merge_conflict_agent:` was removed: set `agent:` inside the top-level `merge_conflicts:` block instead (it also holds the resolver's `timeout:` and `prompt:`)",
        _ => return None,
    })
}

/// A removed key found while loading, prefixed with the file.
pub fn removed_key_in(path: &std::path::Path, message: &str) -> String {
    format!("{}: {message}", path.display())
}

/// One unknown key under `sakusen validate`.
pub fn field_not_found(line: u64, key: &str, type_name: &str) -> String {
    format!("line {line}: field {key} not found in type {type_name}")
}

/// The strict-decode error over its collected lines.
pub fn unmarshal_errors(lines: &[String]) -> String {
    format!("yaml: unmarshal errors:\n  {}", lines.join("\n  "))
}

/// A workflow's `worktree: false` pin meeting an effective `on_complete:
/// merge`.
pub fn no_worktree_merge_workflow(workflow: &str) -> String {
    format!(
        "workflow {}: on_complete: merge never runs because the workflow pins worktree: false — no-worktree tasks are left uncommitted and nothing is merged",
        quote(workflow)
    )
}

/// A routine's `worktree: false` pin on a workflow whose effective
/// `on_complete` is `merge`.
pub fn no_worktree_merge_routine(routine: &str, workflow: &str) -> String {
    format!(
        "routine {}: workflow {} has on_complete: merge but the routine pins worktree: false — the merge is skipped and changes are left uncommitted",
        quote(routine),
        quote(workflow)
    )
}

/// An overlay with no same-named global workflow.
pub fn overlay_no_base(name: &str) -> String {
    format!(
        "workflow {}: overlay has no global workflow {} to extend",
        quote(name),
        quote(name)
    )
}

/// `overlay:` beside `steps:`.
pub fn overlay_with_steps(name: &str) -> String {
    format!(
        "workflow {}: overlay cannot be combined with steps (list step changes under overlay)",
        quote(name)
    )
}

/// An `overlay:` value that is not a mapping.
pub fn overlay_not_mapping(name: &str) -> String {
    format!("workflow {}: overlay must be a mapping", quote(name))
}

/// An unknown key under `overlay:`.
pub fn overlay_unknown_key(name: &str, key: &str) -> String {
    format!(
        "workflow {}: overlay: unknown key {} (want patch, remove or insert)",
        quote(name),
        quote(key)
    )
}

/// A patch of a step the base lacks.
pub fn overlay_patch_unknown(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay patches step {}, which is not in global workflow {}",
        quote(name),
        quote(step),
        quote(name)
    )
}

/// A patch that sets `name`.
pub fn overlay_patch_name(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay patch for step {} cannot set name",
        quote(name),
        quote(step)
    )
}

/// A patch that sets both `prompt` and `prompt_append`.
pub fn overlay_patch_prompt_and_append(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay patch for step {} sets both prompt and prompt_append",
        quote(name),
        quote(step)
    )
}

/// A removal of a step the base lacks.
pub fn overlay_remove_unknown(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay removes step {}, which is not in global workflow {}",
        quote(name),
        quote(step),
        quote(name)
    )
}

/// One step both patched and removed.
pub fn overlay_patch_and_remove(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay both patches and removes step {}",
        quote(name),
        quote(step)
    )
}

/// An insert with both or neither anchor.
pub fn overlay_insert_anchor_count(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay insert {} must set exactly one of after or before",
        quote(name),
        quote(step)
    )
}

/// An insert anchored to a step that is not kept.
pub fn overlay_insert_bad_anchor(name: &str, step: &str, anchor: &str) -> String {
    format!(
        "workflow {}: overlay insert {} is anchored to step {}, which is not a kept step of global workflow {}",
        quote(name),
        quote(step),
        quote(anchor),
        quote(name)
    )
}

/// An insert whose step has no name.
pub fn overlay_insert_missing_name(name: &str) -> String {
    format!("workflow {}: overlay insert is missing a step name", quote(name))
}

/// An insert of a name the base has.
pub fn overlay_insert_base_name(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay inserts step {}, which global workflow {} already has (patch it instead)",
        quote(name),
        quote(step),
        quote(name)
    )
}

/// One name inserted twice.
pub fn overlay_insert_twice(name: &str, step: &str) -> String {
    format!(
        "workflow {}: overlay inserts step {} more than once",
        quote(name),
        quote(step)
    )
}

/// A patched step without `based_on`.
pub fn overlay_no_based_on(name: &str, step: &str, fingerprint: &str) -> String {
    format!(
        "workflow {}: patched step {} has no based_on; its global base is {fingerprint}",
        quote(name),
        quote(step)
    )
}

/// A patched step whose base changed since `based_on`.
pub fn overlay_stale_based_on(name: &str, step: &str, old: &str, new: &str) -> String {
    format!(
        "workflow {}: patched step {} was based on {old}, but its global base is now {new}; review the patch, then set based_on: {new}",
        quote(name),
        quote(step)
    )
}

/// A task `workflow_overlay` that does not parse.
pub fn task_overlay_yaml(cause: &str) -> String {
    format!("workflow_overlay is not valid YAML: {cause}")
}

/// A task `workflow_overlay` that is not a mapping.
pub const TASK_OVERLAY_NOT_MAPPING: &str = "workflow_overlay must be a mapping with patch, remove or insert";

/// An unknown top-level key in a task `workflow_overlay`.
pub fn task_overlay_unknown_key(key: &str) -> String {
    format!("workflow_overlay: unknown key {} (want patch, remove or insert)", quote(key))
}

/// A task overlay patch of a step the workflow lacks.
pub fn task_overlay_patch_unknown(workflow: &str, step: &str) -> String {
    format!(
        "workflow_overlay: patch names step {}, which workflow {} does not have",
        quote(step),
        quote(workflow)
    )
}

/// A task overlay patch that sets `name`.
pub fn task_overlay_patch_name(step: &str) -> String {
    format!("workflow_overlay: patch for step {} cannot set name", quote(step))
}

/// A task overlay patch that sets both `prompt` and `prompt_append`.
pub fn task_overlay_prompt_and_append(step: &str) -> String {
    format!(
        "workflow_overlay: patch for step {} sets both prompt and prompt_append",
        quote(step)
    )
}

/// A task overlay removal of a step the workflow lacks.
pub fn task_overlay_remove_unknown(workflow: &str, step: &str) -> String {
    format!(
        "workflow_overlay: remove names step {}, which workflow {} does not have",
        quote(step),
        quote(workflow)
    )
}

/// One step both patched and removed by a task overlay.
pub fn task_overlay_patch_and_remove(step: &str) -> String {
    format!("workflow_overlay: step {} is both patched and removed", quote(step))
}

/// A task overlay insert whose step has no name.
pub const TASK_OVERLAY_INSERT_MISSING_NAME: &str = "workflow_overlay: insert is missing a step name";

/// A task overlay insert with both or neither anchor.
pub fn task_overlay_insert_anchor_count(step: &str) -> String {
    format!(
        "workflow_overlay: insert {} must set exactly one of after or before",
        quote(step)
    )
}

/// A task overlay insert of a name the workflow has.
pub fn task_overlay_insert_base_name(workflow: &str, step: &str) -> String {
    format!(
        "workflow_overlay: insert {} names a step workflow {} already has (patch it instead)",
        quote(step),
        quote(workflow)
    )
}

/// One name inserted twice by a task overlay.
pub fn task_overlay_insert_twice(step: &str) -> String {
    format!("workflow_overlay: insert {} is listed more than once", quote(step))
}

/// A task overlay insert anchored to a step that is not kept.
pub fn task_overlay_insert_bad_anchor(workflow: &str, step: &str, anchor: &str) -> String {
    format!(
        "workflow_overlay: insert {} is anchored to step {}, which is not a kept step of workflow {}",
        quote(step),
        quote(anchor),
        quote(workflow)
    )
}

/// A task overlay whose result fails the workflow checks.
pub fn task_overlay_invalid(workflow: &str, issue: &str) -> String {
    format!("workflow_overlay makes workflow {} invalid: {issue}", quote(workflow))
}

/// A step reference with no matching base step.
pub fn unresolved_step_ref(workflow: &str, step: &str) -> String {
    format!(
        "workflows: workflow {} references step {}, which is not defined in the base workflow (define it inline or add it to the same-named global workflow)",
        quote(workflow),
        quote(step)
    )
}

/// A repeated step or branch name in a workflow using step references.
pub fn duplicate_step_after_refs(workflow: &str, step: &str) -> String {
    format!(
        "workflows: workflow {} has a duplicate step {}",
        quote(workflow),
        quote(step)
    )
}

/// A removed execution-mode key (`tmux` or `print`) on a workflow, step or
/// routine.
pub fn removed_mode_field(scope: &str, key: &str) -> String {
    if key == "print" {
        format!("{scope} field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"headless\" (print) or \"tmux\"")
    } else {
        format!("{scope} field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is \"tmux\" or \"headless\"")
    }
}

/// An `@every` cadence below one minute.
pub fn sub_minute_cadence(routine: &str, cadence: &str) -> String {
    format!(
        "routine {}: sub-minute cadence {} is observed at the scheduler's ~30s tick resolution, not to the second",
        quote(routine),
        quote(cadence)
    )
}

/// `validate`: workflow files exist but nothing lists workflows.
pub const HIDDEN_WITHOUT_LISTING: &str =
    "workflows: file(s) under .sakusen/workflows/ are hidden because there is no workflows listing in .sakusen.yml";

/// `validate`: a hidden workflow nothing reaches.
pub fn hidden_workflow(name: &str, source: &str) -> String {
    format!(
        "workflow {} from {source} is hidden — add it to the .sakusen.yml workflows listing to make it active",
        quote(name)
    )
}

/// `validate`: global steps a step-ref overlay leaves out.
pub fn overlay_drops_steps(name: &str, steps: &[String]) -> String {
    format!(
        "workflow {}: overlay drops global steps: {} (neither referenced nor redefined; list them as bare step refs to keep them, or ignore if the omission is intended)",
        quote(name),
        steps.join(", ")
    )
}

/// `validate`: a `{{steps.<name>}}` placeholder naming nothing.
pub fn unknown_step_ref(place: &str, placeholder: &str, workflow: &str) -> String {
    format!(
        "{place} references {placeholder}, which names no step or branch of workflow {} and resolves to an empty string",
        quote(workflow)
    )
}

/// A submitted definition that sets `name:`.
pub const DYN_NAME_FORBIDDEN: &str = "dynamic workflows must not set `name:` (the daemon assigns the name)";

/// A `worktree: false` pin under an effective `on_complete: merge`, as a
/// submitted definition's warning.
pub const DYN_NO_WORKTREE_MERGE: &str = "on_complete: merge never runs because the workflow pins worktree: false — no-worktree tasks are left uncommitted and nothing is merged";

/// A `{{steps.<name>}}` placeholder of a submitted definition naming nothing.
pub fn dyn_unknown_step_ref(placeholder: &str) -> String {
    format!("references {placeholder}, which names no step or branch of this workflow and resolves to an empty string")
}

/// An empty submitted document.
pub const DYN_EMPTY: &str = "workflow document is empty";

/// A submitted definition with no steps.
pub const DYN_MISSING_STEPS: &str = "a dynamic workflow must define at least one step under `steps:`";

/// A prompt edit in a multi-document file.
pub const EDIT_MULTIPLE_DOCUMENTS: &str = "the file holds more than one YAML document";

/// A node whose place in the file the parser does not report.
pub const EDIT_NO_POSITION: &str = "the file cannot be mapped to its text";

/// A prompt the file does not hold where the loader says it is.
pub const EDIT_NOT_FOUND: &str = "the prompt cannot be found in the file";

/// A prompt written through a YAML alias or merge key.
pub const EDIT_ALIAS: &str = "the prompt comes from a YAML alias or merge key";

/// A prompt key holding a list or a mapping.
pub const EDIT_NOT_SCALAR: &str = "the prompt is not a plain string in the file";

/// No way of writing the text leaves the rest of the document alone.
pub const EDIT_UNSAFE: &str = "the file cannot be changed without affecting something else in it";

/// The built-in workflow, which no file defines.
pub const EDIT_BUILTIN: &str = "the built-in workflow has no file to edit";

/// A parallel group.
pub const EDIT_GROUP: &str = "a parallel group has no prompt; select a branch";

/// A fanout with static nodes.
pub const EDIT_FANOUT: &str = "this fanout has no input of its own; select a node";

/// The file was edited since the edit started.
pub const EDIT_CHANGED: &str = "the file changed on disk";

/// An edit left with nothing in it.
pub const EDIT_EMPTY: &str = "the prompt is empty";

/// The edited text did not come back from the file as written.
pub const EDIT_NOT_EFFECTIVE: &str = "the change would affect more than this prompt";

/// A reopened edit whose node now saves to another file.
pub const EDIT_MOVED: &str = "the prompt is now saved in another file";

/// An unknown workflow.
pub fn edit_no_workflow(name: &str) -> String {
    format!("workflow {} no longer exists", quote(name))
}

/// An unknown step, branch or node.
pub fn edit_no_step(name: &str) -> String {
    format!("step {} no longer exists", quote(name))
}

/// A file that cannot be read.
pub fn edit_read_failed(path: &std::path::Path, error: &str) -> String {
    format!("read {}: {error}", path.display())
}

/// A failed write.
pub fn edit_write_failed(path: &std::path::Path, error: &str) -> String {
    format!("write {}: {error}", path.display())
}

/// A file without write permission.
pub fn edit_read_only(path: &std::path::Path) -> String {
    format!("{} is read-only", path.display())
}

/// No project change: no project configuration.
pub const EDIT_NO_PROJECT_FILE: &str = "the project has no .sakusen.yml";

/// No project change: a first project workflow would hide the global ones.
pub const EDIT_NOTHING_LISTED: &str =
    "the project lists no workflows, so a project file would replace all the global ones; list them in .sakusen.yml first";

/// No project change: a bare reference takes the whole global step.
pub const EDIT_BARE_REFERENCE: &str =
    "the workflow lists its own steps, so the step can only be copied whole, which stops it following the global one";

/// No project change to part of a block a patch replaces whole.
pub const EDIT_WHOLE_BLOCK: &str = "a patch would copy the step's whole parallel or fanout block";

/// No project change: overlays do not apply to track workflows.
pub const EDIT_TRACK: &str = "a track workflow cannot be overlaid";

/// No project change: the overlay file could not have this name.
pub const EDIT_NOT_KEBAB: &str = "the workflow's name is not kebab-case, so it cannot name a file";

/// No project change: the overlay file would move or hide a workflow.
pub const EDIT_LISTING: &str = "an overlay file would change which workflows are listed or their order";

/// A workflow edit in a file that does not hold it where the loader says it is.
pub const EDIT_PLACE_NOT_FOUND: &str = "the step cannot be found in the file";

/// A workflow edit of something written through a YAML alias or merge key.
pub const EDIT_PLACE_ALIAS: &str = "this part of the file is shared through a YAML alias or merge key";

/// A field holding a list or a mapping where a value belongs.
pub const EDIT_PLACE_NOT_SCALAR: &str = "the field does not hold a plain value in the file";

/// A workflow edit with side effects.
pub const EDIT_TOO_WIDE: &str = "the change would affect more than this step";

/// A structural edit made again after its step moved to another file.
pub const EDIT_PLACE_MOVED: &str = "the step is now saved in another file";

/// Two writes that could be neither finished nor taken back.
pub fn edit_half_done(error: &str, stuck: &str) -> String {
    format!("{error}; taking back the files already written also failed: {stuck}")
}

/// The settings of a fanout node.
pub const EDIT_NODE_FIELDS: &str = "a fanout node has no form";

/// A structural edit on a parallel branch or a fanout node.
pub const EDIT_CHILD: &str = "select the whole group";

/// Adding a step after the `on_complete` row.
pub const EDIT_AFTER_END: &str = "nothing runs after on_complete";

/// Removing or moving the `on_complete` row.
pub const EDIT_NOT_A_STEP: &str = "on_complete is not a step";

/// Removing the only step.
pub const EDIT_ONLY_STEP: &str = "a workflow needs at least one step";

/// Moving the first step up.
pub const EDIT_FIRST: &str = "already first";

/// Moving the last step down.
pub const EDIT_LAST: &str = "already last";

/// No project change: an overlay keeps the base's order.
pub const EDIT_REORDER: &str = "an overlay cannot reorder inherited steps";

/// A patched step's name.
pub const EDIT_NAME_IN_PATCH: &str = "an inherited step cannot be renamed through an overlay";

/// A step or workflow without a name.
pub const EDIT_NAME_EMPTY: &str = "enter a name";

/// A loop setting without `goto`.
pub const EDIT_LOOP_GOTO: &str = "a loop needs a goto step; clear every loop field to remove the loop";

/// A `max_iterations` that is not an integer.
pub const EDIT_LOOP_MAX: &str = "max iterations must be a whole number";

/// A step name that is taken.
pub fn edit_name_taken(name: &str) -> String {
    format!("step {} already exists in this workflow", quote(name))
}

/// A name `{{steps.<name>}}` cannot hold.
pub fn edit_name_not_referable(name: &str) -> String {
    format!("{{{{steps.…}}}} placeholders cannot hold the name {}", quote(name))
}

/// A reference in a prompt include.
pub fn edit_include_place(name: &str) -> String {
    format!("included prompt {}", quote(name))
}

/// A reference in a routine.
pub fn edit_routine_place(name: &str) -> String {
    format!("routine {} notify_if", quote(name))
}

/// A new workflow whose tier has no global configuration file.
pub const NEW_NO_GLOBAL_FILE: &str = "there is no global .sakusen.yml";

/// A new workflow whose name cannot name a file.
pub const NEW_NOT_KEBAB: &str = "use lowercase letters, digits and dashes";

/// No global workflow is left to overlay.
pub const NEW_NO_OVERLAY: &str = "every global workflow is already defined by the project";

/// The built-in workflow's name.
pub const NEW_BUILTIN_NAME: &str = "the built-in workflow has this name";

/// A new workflow whose name is taken.
pub fn new_name_taken(name: &str) -> String {
    format!("workflow {} already exists", quote(name))
}

/// A copy that does not come out the same.
pub const NEW_COPY_DIFFERS: &str = "the copy would not be the same as the original";

/// A new workflow that would push others out.
pub fn new_hides(names: &[String]) -> String {
    format!("these workflows would no longer be listed: {}", names.join(", "))
}

/// A new workflow nothing would list.
pub const NEW_NOT_LISTED: &str = "the new workflow would not be listed";

/// Before writing: the implicit default workflow changes.
pub fn new_default_changes(scope: &str, old: Option<&str>, new: &str) -> String {
    match old {
        Some(old) => format!("{scope}the default workflow changes from {} to {}.", quote(old), quote(new)),
        None => format!("{scope}no workflow was listed, so {} becomes the default.", quote(new)),
    }
}

/// Before writing: the built-in workflow goes.
pub fn new_replaces_builtin(scope: &str, new: &str) -> String {
    format!("{scope}{} replaces the built-in default workflow.", quote(new))
}

/// Before writing: the project starts its own list.
pub fn new_lists_global(names: &[String]) -> String {
    format!(
        "The project lists no workflows of its own yet. Its .sakusen.yml will list the global ones too ({}), and workflows added globally later will not show here until they are listed.",
        names.join(", ")
    )
}

/// Before writing: hidden global workflows no longer reach the project.
pub fn new_drops_hidden(names: &[String]) -> String {
    format!("Hidden global workflows will no longer be available in this project: {}.", names.join(", "))
}

/// The start of a notice about every project.
pub const NEW_SCOPE_GLOBAL: &str = "In projects without their own list, ";

/// The start of a notice about one project.
pub const NEW_SCOPE_PROJECT: &str = "In this project, ";

/// A new workflow with side effects on the others.
pub const NEW_CHANGES_OTHERS: &str = "the new workflow would change or reorder the others";
