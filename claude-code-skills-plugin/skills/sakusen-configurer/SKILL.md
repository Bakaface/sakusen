---
name: sakusen-configurer
description: >
  Generate and edit .sakusen.yml project configuration files for the Sakusen daemon.
  Sakusen orchestrates user-configured coding agents (Claude Code, opencode, aider, any
  CLI) working on tasks in parallel using isolated git worktrees. Use when (1) creating
  a new .sakusen.yml config, (2) building, adding, or modifying workflows, workflow steps,
  step prompts, loops, or agents, (3) configuring git, tmux, summarizer, notifications,
  tracks, or retry settings, (4) user mentions "sakusen config", ".sakusen.yml",
  or asks about sakusen workflow/task/agent/track configuration, (5) troubleshooting
  sakusen config issues.
---

# Sakusen Configuration Skill

Generate correct `.sakusen.yml` project configuration files for the Sakusen daemon.

## What is Sakusen?

Sakusen is a daemon that orchestrates multiple user-configured coding agents working on tasks in parallel. Each task runs in an isolated git worktree. An **agent** is just a shell command declared under the top-level `agents:` map — Sakusen is agent-agnostic and talks to it through environment variables. Configuration lives in `.sakusen.yml` at the project root.

## Reference Files

| File | Load when |
|---|---|
| `references/workflow-building.md` | **Creating or editing any workflow, routine, step, prompt, loop, parallel group, or template variable.** Complete authoring reference: entry shapes, pins, routines (invocation bindings), file-based/hidden/global/track workflows, step references, every workflow and step field, summarization, loops, parallel groups, prompt wrapping, the full template-variable catalog, tracks in prompts, cross-task refs, and MCP orchestration patterns. |
| `references/config-reference.md` | Working on non-workflow config: agents, summarizer, git, worktree sync/setup, tmux setup, notifications, options, task states/priorities, legacy formats, and a complete example config. |

## Config Loading Order (later overrides earlier)

1. Built-in defaults (hardcoded)
2. Global daemon config: `~/.config/sakusen/config.yaml` (subset of fields, no workflows)
3. Global sakusen config: `$XDG_CONFIG_HOME/sakusen/config.yml` if present, else `~/.sakusen.yml`
4. **Project config: `.sakusen.yml`** (this is what you generate)

## Quick Start

The easiest start is `sakusen init`, which scaffolds a `.sakusen.yml` with working `claude` / `claude-tmux` agent records plus user-owned agent scripts under `.sakusen/agents/` (those scripts require `claude` and `jq` on PATH — edit or replace them freely; sakusen never overwrites them).

Minimal hand-written config:

```yaml
default_agent: claude
agents:
  claude:
    mode: headless
    command: 'claude --dangerously-skip-permissions -p "$(cat "$SAKUSEN_PROMPT_FILE")" | tee "$SAKUSEN_RESULT_FILE"'

workflows:
  - name: default
    steps:
      - name: implementing
        prompt: |
          Implement task #{{task.id}}: {{task.title}}

          <task-input>
          {{task.input}}
          </task-input>
```

Steps run whichever agent the cascade resolves (step `agent:` → workflow `agent:` → `default_agent:` → the `"claude"` slug). A config with no `agents:` map still loads — but running a step fails with an instructive error.

## Top-Level Fields

| Field | Type | Default | Description |
|---|---|---|---|
| `max_workers` | int | `3` | Max concurrent agents |
| `default_priority` | string | `"medium"` | `low`, `medium`, `high`, `urgent` |
| `poll_interval` | string | `"5s"` | Daemon task-polling cadence (duration string: `30m`, `1h30m`, `200ms`). Rarely overridden per-project. |
| `agents` | map | — | **Agent registry** — slug → agent record (`mode`, `command`, `resume_command`, `chat_log_command`, `env`). See [Agents](#agents). |
| `default_agent` | string | `"claude"` | Agent slug steps fall back to when neither the step nor the workflow sets `agent:`. |
| `summarizer` | object | — | Utility LLM for summaries and AI titles/slugs (`agent`, `slug_agent`, `max_prompt_bytes`, `title_prompt`, `slug_prompt`). See [Summarizer](#summarizer). |
| `merge_conflicts` | object | — | Merge-conflict resolver role (`agent`, `timeout`, `prompt`). See [Merge conflicts](#merge-conflicts). |
| `git` | object | — | Branch naming, base branch, pre-merge verify: `verify_command` (shell command run in the worktree before an `on_complete: merge`; failure → `merge-failed`), `verify_timeout` (duration, default `15m`, `0` = no limit), `verify_parent_merges` (bool, default `true`; `false` skips verify for merges into a parent task's branch), `verify_retries` (int, default `0`; extra runs on the same tip after a failure, never a timeout), `verify_on_failure` (`block` default; `ignore` merges anyway and records a verify note; `fix_task` also spawns one fix task per project), `verify_fix_workflow` (workflow of fix tasks, default the project default), `verify_fix_priority` (default `high`), `checkpoint_commits` (bool, default `true`; `wip(sakusen): <id> <step>` commits after successful headless steps and before a dirty retry/resume, squashed before a tmux step starts and at commit/merge finalize), `push_after_merge` (bool, default `true`; after a merge into the project checkout, or a follow-up's merge into its origin's branch already on `origin`, push the target branch to `origin` when that remote exists; never forced; a failed push is a log warning, never a failure); `commit_message_command` (shell command fed the staged diff on stdin whose first stdout line becomes the daemon's commit message; failure → title-derived message), `commit_message_timeout` (duration, default `2m`). See [Verify Command](references/config-reference.md#verify-command) and [Commit Message Command](references/config-reference.md#commit-message-command). |
| `retry` | object | — | Retries of failed steps: `max_attempts` (int, default `2`, retries; `0` disables, except the uncounted quota wait), `backoff_min` (`30s`), `backoff_max` (`15m`), `quota_wait` (`30m`; `0` = quota failures retry with backoff and count), `max_resumes` (int, default `3`; `0` = never resume a headless session). Also valid on workflows and steps; resolved per field step > workflow > project > global. See [Retry Section](references/config-reference.md#retry-section). |
| `idle_timeout` | duration | `15m` | Stops an agent that produced no output for this long (`0` disables); the headless step is retried as a transient failure, an autonomous tmux session is restarted only when it has a resumable chat. Also valid on workflows and steps; resolved step > workflow > project > global. See [Idle Timeout](references/config-reference.md#idle-timeout). |
| `on_complete` | string | `"commit"` | Finalization action (`commit`/`merge`/`none`); per-workflow overridable |
| `merge` | object | — | Clean-target wait before a merge: `clean_target_timeout` (duration; empty/`0` waits forever), `ignore_paths` (git glob pathspecs that do not count as dirty). See [Merge Section](references/config-reference.md#merge-section-clean-target-wait). |
| `workflows` | list | — | **Primary config block** — flat list of workflow pipelines |
| `notifications` | object | — | Desktop notification toggles (all off by default) |
| `options` | object | — | TUI display settings: toggles such as `number`, `branch`, `target`, `branchview` (bools), and `theme` (`auto`/`dark`/`light`, default `auto`). |
| `tmux_nested_attach_behavior` | string | `"switch"` | `"switch"` or `"nest"` for tmux-in-tmux |
| `worktree-sync-paths` | object | — | Hard-link or copy paths from main checkout into each worktree (e.g., `.docs`, `.env`). Also settable per-workflow. See [Sharing files into worktrees](#sharing-files-into-worktrees). |
| `worktree-setup-command` | string | — | Single shell command run after worktree creation (`{{worktree_path}}` available). Also settable per-workflow. |
| `worktree-setup-commands` | list[string] | — | Multiple setup commands run in order; preferred over the singular form when more than one step is needed. Also settable per-workflow. |
| `tmux-setup-command` | string | — | Shell command run when launching a tmux step. Variables: `{{session_name}}`, `{{worktree_path}}` (the checkout root), `{{run_agent}}`, `{{agent_command}}`. Runs in the task's start directory (the checkout root, or its `workdir` subdirectory). Also settable per-workflow. |
| `tmux` | object | — | Hibernation of idle interactive sessions: `hibernate_after` (duration, default `4h`), `max_live_sessions` (int, default `12`); either `0` disables. Read daemon-level like `max_workers`. See [Tmux Session Hibernation](references/config-reference.md#tmux-session-hibernation). |

### Removed keys (hard load errors — never emit these)

| Removed key | Replacement |
|---|---|
| `claude:` | Define agents under the `agents:` map (`sakusen init` scaffolds claude records) |
| `yolo:` | Put permission flags (e.g. `--dangerously-skip-permissions`) directly in the agent's `command` |
| `system_prompt:` | Bake system-prompt flags into the agent's `command` (e.g. `claude --append-system-prompt "..."`) or fold the text into step prompts |
| `allowed_summarization_models:` (top-level and step-level) | The `summarizer:` block; pick the model inside its agent |
| `merge_conflict_agent:` | `agent:` inside the top-level `merge_conflicts:` block |
| `print:` (workflow and step level) | `agent: <slug>` where the agent's `mode` is `headless` (was `print: true`) or `tmux` (was `print: false`) |
| `tmux:` (workflow and step level) | Same — the agent record's `mode` |
| `{{claude_command}}` in `tmux-setup-command` | `{{agent_command}}` (or `{{run_agent}}`) |
| `git.on_complete` | Top-level `on_complete:` |

> **Per-workflow overrides:** `worktree-sync-paths`, `worktree-setup-command`, `worktree-setup-commands`, and `tmux-setup-command` may be set on an individual workflow (an entry in the flat `workflows:` list). A non-empty workflow-level value fully overrides the project-level one for tasks running that workflow.

### Field-name convention

Top-level field names mix two casing styles — **don't guess, copy exactly**:

- **kebab-case:** `worktree-sync-paths`, `worktree-setup-command`, `worktree-setup-commands`, `tmux-setup-command`
- **snake_case:** `max_workers`, `default_priority`, `default_agent`, `poll_interval`, `tmux_nested_attach_behavior`, `hibernate_after`, `max_live_sessions`, `clean_target_timeout`, `ignore_paths`, `base_branch`, `branch_template`, `verify_command`, `verify_timeout`, `verify_parent_merges`, `verify_retries`, `checkpoint_commits`, `push_after_merge`, `commit_message_command`, `commit_message_timeout`, `on_complete`, `max_attempts`, `backoff_min`, `backoff_max`, `quota_wait`, `max_resumes`, `idle_timeout`, `max_prompt_bytes`, `title_prompt`, `slug_prompt`, `slug_agent`, `resume_command`, `chat_log_command`

If you author an unrecognized variant (`worktree_sync_paths`, `tmux_setup_command`, etc.), the daemon silently ignores it; `sakusen validate` reports it as an unknown key with its line.

## Agents

Every workflow step runs one of the shell commands declared under `agents:`. Sakusen is agent-agnostic — commands run via `sh -c` in the task workdir with an env-var contract; Claude Code, opencode, aider, or a raw model CLI all work.

```yaml
default_agent: claude

agents:
  claude:                       # slug: kebab-case ([a-z0-9][a-z0-9-]*)
    mode: headless              # "headless" (default when omitted) or "tmux"
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
  claude-tmux:
    mode: tmux
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh"'
    resume_command: 'claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"'
    chat_log_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-chat-log.sh"'
    env:                        # extra env exported to every spawn of this agent
      MY_VAR: value
```

Agent record fields:

| Field | Modes | Description |
|---|---|---|
| `mode` | — | `headless` (spawned subprocess, synchronous result) or `tmux` (detached interactive session that pauses the workflow). Default: `headless`. |
| `command` | both | **Required.** The shell command that runs the agent. |
| `resume_command` | both | tmux: restored sessions after a daemon restart run this with `SAKUSEN_SESSION_ID` set to the recorded session id instead of starting fresh. headless: opts the agent into sessions — every fresh run gets a pre-assigned UUID `SAKUSEN_SESSION_ID` (pass it as e.g. `--session-id`), and an interrupted step (crash, shutdown, automatic retry, `retry_task resume`) re-runs through this command with the same id and a fixed continuation prompt, up to `retry.max_resumes`. |
| `chat_log_command` | tmux only | When set, run to obtain the step's conversation log (printed on stdout) for the `summarize_chat` strategy. Env: `SAKUSEN_SESSION_ID`, plus `SAKUSEN_SENTINEL_FILE` / `SAKUSEN_TRANSCRIPT_PATH` from the latest turn-end sentinel. |
| `env` | both | Extra environment variables for every spawn (command, resume, chat-log alike). Cannot override `SAKUSEN_*` contract vars. |
| `variants` | both | Named child configs (variant name → partial record) inheriting every parent field. See Variants below. |

**Selection cascade:** step `agent:` → workflow `agent:` → top-level `default_agent:` → the `"claude"` slug. Explicit references to unknown slugs are load errors; the implicit `"claude"` fallback may be missing at load time (steps then fail at run time with a pointer to `sakusen init`).

### Variants

A variant inherits every field from its parent agent and overrides only what it redefines (`env` merges per-key — variant wins, parent-only keys survive; all other fields override wholesale). Each variant becomes an ordinary agent named `<parent>:<variant>`, usable anywhere a slug is accepted (`agent:`, `default_agent:`, alias targets). The parent stays usable as-is.

The canonical pattern is **env-override**: the parent command reads a shell variable, variants set it via `env:` (commands run via `sh -c` with the agent's env exported, so `"$VAR"` expands). Keep each variant to one dimension — a ref can stack several of them:

```yaml
agents:
  claude:
    command: >-
      claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --model "$SAKUSEN_MODEL"
      $([ "$SAKUSEN_PLUGINS" = true ] && echo --plugin-dir=./plugins)
      --verbose --output-format stream-json
      | "$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-stream-format.sh"
    env:
      SAKUSEN_MODEL: default
      SAKUSEN_PLUGINS: "false"
    variants:
      opus:         { env: { SAKUSEN_MODEL: claude-opus-4-1 } }
      sonnet:       { env: { SAKUSEN_MODEL: claude-sonnet-5 } }
      with-plugins: { env: { SAKUSEN_PLUGINS: "true" } }
```

#### Composing variants

A ref is a parent slug followed by any number of that parent's variants, used as **modifiers**:

```yaml
    agent: claude:opus:with-plugins
```

- **Any order.** `claude:with-plugins:opus` and `claude:opus:with-plugins` are the same agent: modifiers are sorted alphabetically into a canonical form, and that canonical form is the record's registry key.
- **Only referenced combinations exist.** A combination becomes a registry entry when some `agent:`, `default_agent:`, or alias target mentions it — the parent's cross product is never materialized.
- **Conflict rule.** Two modifiers in one ref that set the same env key, or the same whole field, to *different* values is a load error naming both modifiers. Identical values are fine. This gives mutually-exclusive dimensions for free: `opus` and `sonnet` both write `SAKUSEN_MODEL`, so `claude:opus:sonnet` fails.
- Every field a single variant may set is allowed on a modifier (`command`, `mode`, `resume_command`, `chat_log_command`, `env`); the composed record is shape-checked like any other.
- A modifier must be a variant declared by *that* parent — `claude:with-plugins` fails when `claude` doesn't declare `with-plugins`, listing the declared names. Repeating a modifier (`claude:opus:opus`) is also an error.

Rules and limitations:

- Variant names are kebab-case; the `<parent>:<variant>` slug is created by expansion only — authoring a literal colon key under `agents:` is a load error.
- **No nesting** — a variant declaring its own `variants:` is a load error. Cross-product dimensions are expressed by stacking modifiers in a ref, not by pre-multiplying variant names.
- A variant **cannot unset** a parent field (empty = inherit). E.g. a `mode: headless` variant of a tmux parent with `chat_log_command` fails validation (tmux-only field on the resolved record) — use a separate agent record instead.
- Cross-tier: a slug redefined in a more-local tier replaces the record wholesale, variants included — a project cannot add a variant to a global agent without redefining the whole record.

#### Sharing variants across agents

Variants are declared per-parent — there is no shared modifier namespace in Sakusen. When two agents need the same dimension, share the block with a YAML anchor and the `<<:` merge key:

```yaml
agents:
  claude:
    command: ...
    variants: &models
      opus:   { env: { SAKUSEN_MODEL: claude-opus-4-1 } }
      sonnet: { env: { SAKUSEN_MODEL: claude-sonnet-5 } }
  claude-tmux:
    mode: tmux
    command: ...
    variants:
      <<: *models
      with-plugins: { env: { SAKUSEN_PLUGINS: "true" } }
```

Define the anchor on the first agent that uses it: a separate top-level block (such as `x-models:`) is ignored by the daemon but reported as an unknown key by `sakusen validate`.

### Agent aliases

The top-level `agent_aliases:` map (alias → target) gives roles stable semantic names so workflows reference the role while the underlying agent is swapped in one place:

```yaml
agent_aliases:
  headless-implementer: claude:opus                    # target may be an agent or a variant
  conversationist: claude-tmux:sonnet:with-plugins      # ...or a composed ref
  reviewer: claude
```

An alias resolves into an ordinary registry entry, usable anywhere a slug is. Alias names are plain kebab-case (no colons); collisions with existing agent/variant slugs, unknown targets, and alias→alias chains are load errors. Aliases merge per-key across tiers (more-local wins), so a project can re-point a globally-defined alias.

### Environment contract

Every agent spawn gets:

| Variable | Description |
|---|---|
| `SAKUSEN_TASK_ID` | Task id |
| `SAKUSEN_STEP` | Step name |
| `SAKUSEN_WORKTREE` | Absolute path of the task's checkout root (the worktree, or the main checkout when `worktree: false`). The agent's cwd is this joined with the task's `workdir`, when set |
| `SAKUSEN_PROJECT_PATH` | Absolute path of the project repo root |
| `SAKUSEN_PURPOSE` | `step` (or `merge_conflict` for the conflict resolver) |
| `SAKUSEN_AGENT` | Resolved agent slug |
| `SAKUSEN_TRACK_ID` | Task's track id (only when the task is on a track). A **track** is a named, hierarchical context container tasks attach to at create time — see `references/workflow-building.md` → Tracks in Workflows. |
| `SAKUSEN_PROMPT_FILE` | File containing the fully-resolved step prompt |

Headless mode additionally:

| Variable | Description |
|---|---|
| `SAKUSEN_RESULT_FILE` | File the command pipeline should write the agent's final result text to. When absent after exit, Sakusen falls back to the tail of captured stdout (crude — write the file). |
| `SAKUSEN_RAW_STREAM` | Absolute path of a per-step `raw-<step>.jsonl`. Optional: an agent pipeline may `tee` its stream-json there; Sakusen reads the last `"type":"result"` line (`is_error`, `subtype`, `result`) to classify failures, including an exit-0 run whose result is an error. A missing or malformed file is ignored. |

Tmux mode additionally (inside the session wrapper script):

| Variable | Description |
|---|---|
| `SAKUSEN_DONE_DIR` | Directory turn-end sentinel files must be written to |
| `SAKUSEN_DONE_PREFIX` | Filename prefix a sentinel for this step must use |

**Turn-end signalling (tmux):** when the agent finishes a turn, something (a hook, the agent itself, an idle-watcher) writes `"$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s%N).json"`. The file MAY contain a JSON object with `session_id` (recorded for `resume_command` and `chat_log_command`) and `transcript_path`. The scaffolded claude-tmux agent does this via a Claude Code Stop hook (`.sakusen/agents/claude-settings.json`).

### v1 limitations

- **Hookless tmux agents are manual-advance** — no sentinel means the task pauses at `tmux` status until the user advances it.
- **Agents without `chat_log_command`** cannot capture `summarize_chat` output for tmux steps (output degrades to empty, or the task fails when the step sets `require_output: true`).
- **No `summarizer:` configured** → no AI titles (falls back to truncated input) and no chat/step/task summaries (skipped with a warning).
- **Loop steps cannot use tmux-mode agents** (a tmux step pauses the engine, so a loop over it could never iterate).
- The merge-conflict resolver needs a **headless** agent: `merge_conflicts.agent` when set, else the workflow's agent, with the `"claude"` slug as fallback when the workflow agent is tmux-mode.

## System roles

The summarizer and the merge-conflict resolver are not workflow steps, but each still needs something to run. Each has its own top-level block: the block holds the role's own knobs, and picks its runner from the `agents:` registry via `agent: <slug>` (the registry only says HOW something runs). Role agents must be **headless** — both roles are synchronous passes — and must honor the file contract (`$SAKUSEN_PROMPT_FILE` in, `$SAKUSEN_RESULT_FILE` out, stdout tail as fallback). Variants (`parent:variant`) and `agent_aliases:` names are valid targets. Both blocks merge **wholesale** across tiers: a project block replaces the global one entirely.

## Summarizer

```yaml
summarizer:
  agent: claude:haiku       # headless slug from `agents:`
  max_prompt_bytes: 380000
  title_prompt: "..."       # optional; overrides the built-in AI title prompt
  slug_prompt: "..."        # optional; overrides the built-in AI slug prompt
  slug_agent: "..."         # optional; runs the slug call on its own agent
```

The utility LLM Sakusen shells out to for text-in/text-out work: chat/step summaries (`summarize_chat`), the final task summary, and AI task titles and slugs. `SAKUSEN_PURPOSE` identifies the call site (`summarize`, `summarize_chat`, `summarize_chat_chunk`, `title`, `slug`).

`agent:` runs a registry agent through the file contract. `slug_agent:` runs the slug call on its own agent and falls back to `agent:` when unset; setting it alone enables AI slugs without AI titles or summaries. There is no bare-command runner (`summarizer.command` / `slug_command` are not keys).

`title_prompt` / `slug_prompt` (optional) replace the built-in prompts for those two calls; `{{input}}` is substituted with the task input (a prompt without the placeholder gets the input appended). The slug answer is used verbatim — never shortened or re-shaped — so it reaches the branch name in full.

`max_prompt_bytes` (optional, > 0) bounds a single invocation: larger chat logs are summarized map-reduce style (chunked on line boundaries, each chunk summarized, then reduced). `0`/omitted disables chunking. Omit the whole block to disable summarization (everything degrades gracefully — see v1 limitations).

## Merge conflicts

```yaml
merge_conflicts:
  agent: codex              # optional; omit → workflow agent → default_agent → "claude"
  timeout: 10m              # optional; 10m is the default
  prompt: |                 # optional; replaces the built-in prompt body entirely
    Resolve the conflict markers left by merging `{{git.base_branch}}` into `{{task.branch}}`:

    {{conflict.files}}

    Stage each resolved file with `git add`. Do not commit.
```

Configures the agent-driven conflict resolver used when a task branch is merged. An explicit `agent:` must resolve and be headless (load error otherwise); without one, the cascade falls back to the workflow's agent and then to the `"claude"` slug when that agent is tmux-mode. `timeout` is a duration string (`30m`, `1h30m`, `200ms`), validated at load.

`prompt` replaces the built-in body — it is not a preamble or wrapper. `{{conflict.files}}` renders the conflicted files as one `` - `path` `` line each; task and git variables resolve as usual, while step, loop and track variables resolve empty (no step ran). The resolver spawn exports the usual step contract with `SAKUSEN_PURPOSE=merge_conflict`.

## Sharing files into worktrees

`worktree-sync-paths` shape:

```yaml
worktree-sync-paths:
  link:                 # hard-linked (NOT symlinked — see caveat below)
    - .docs
    - .env.local
  copy:                 # copied (independent per worktree)
    - some/template.tpl
```

**Important:** `link:` performs **hard-links**, not symbolic links: a linked directory is recreated with each file hard-linked. Implications:

- For source/text trees (markdown, configs), hard-links behave like the symlinks users typically expect — files appear in the worktree, edits sync via shared inodes.
- Hard-links cannot cross filesystems. If `.sakusen/worktrees/` lives on a different filesystem from the main checkout, `link:` will fail; use `copy:` instead.
- For files you want **isolated per worktree** (build output, generated code, per-task `.env` overrides), use `copy:` not `link:`.
- Symbolic links are **not supported** as a `worktree-sync-paths` mode. If you genuinely need symlinks, create them in `worktree-setup-command` (e.g., `ln -s ...`).

## Workflows

> **Read `references/workflow-building.md` before creating or editing any workflow, step, prompt, loop, or template variable.** What follows is only the shape of the block; every field, rule, and pattern lives in that reference.

`workflows:` is a flat YAML sequence — there are no `tasks:`, `one-off:`, or `init:` sub-categories. Each entry is a string ref, an inline `- name: X` mapping, or the named-body sugar `- X:` with a nested body:

```yaml
workflows:
  - implement            # → .sakusen/workflows/implement.yml, else the global pool
  - name: quick-fix      # inline, no pins → always shows the New Task screen
    steps:
      - name: do
        prompt: "fix it"
  - name: housekeeping   # all fields pinned → skips the New Task screen immediately
    description: "Run standard maintenance"   # metadata (picker / MCP); NOT a pin
    input: "Audit and clean the codebase."    # pins the task input
    worktree: true
    branch: sakusen/housekeeping-{{task.id}}
    target: main
    steps:
      - name: cleaning
        prompt: "Audit and clean the codebase."
```

"Kind" is an emergent property of pinning and of binding: a workflow that pins every New Task field (`input` + `worktree` + `branch`/`checkout` + `target`) creates its task immediately instead of showing the form, and a workflow named by a `routines:` entry additionally becomes runnable by that routine's name.

The sibling top-level `routines:` key holds INVOCATION BINDINGS — a name, the workflow it runs, pins that override the workflow's own, and an optional `cadence`. A routine never defines steps; with a cadence it is scheduled, without one it is on-demand (`:RunRoutine`, `sakusen routines run <name>`, MCP `run_routine`):

```yaml
routines:
  - name: compose-wiki
    description: Rebuild the wiki
    workflow: wiki-compose               # required; may name a hidden pool file
    branch: sakusen/wiki-{{task.id}}     # pins beat the workflow's, branch/checkout as a pair
  - name: nightly-sweep                  # same workflow, scheduled binding
    workflow: wiki-compose
    cadence: "0 3 * * *"
```

A workflow body holds `name`, `description`, the pins (`input`, `worktree`, `branch`, `checkout`, `target`, `workdir`), `agent`, `on_complete`, `exclusive_workdir` (a `worktree: false` task waits while another active `worktree: false` task of the project holds the project root), `summarizer_prompt`, the per-workflow worktree/tmux overrides, `notifications` (per-event overrides and `notify_if`, also accepted on `routines:` entries; see the reference's Notifications section), and `steps:`. A step holds `name`, `description`, `prompt`, `agent`, `timeout`, `idle_timeout`, `human`, `advance`, `summarization_strategy`, `summarization_prompt`, `require_output`, and `loop` — or, instead of `prompt`, a `parallel:` block that fans out to concurrent headless branches — on the same worktree by default, or each in its own throwaway worktree with `isolation: worktree` (see the reference's Parallel Groups section). **Execution mode comes from the resolved agent record, never from the step.**

Prompts interpolate `{{task.*}}`, `{{git.*}}`, `{{steps.<name>.output}}`, `{{loop.*}}`, `{{track.*}}`, `{{tasks.<id>.<field>}}`, `{{follow_up.*}}`, and `{{prompt.<name>}}` (inlines `<project>/.sakusen/prompts/<name>.md`, falling back to `~/.sakusen/prompts/<name>.md`, for passages shared across workflows). **Every multi-line variable must be wrapped in a semantic XML-style tag** (`<task-input>`, `<step-output name="...">`, `<track-context>`, `<chat>`, …) so the receiving agent can tell fixed prompt text from interpolated content. Do not hard-wrap prompt prose — see the reference for the canonical tag table, the full variable catalog, and prompt-formatting rules.

### Dynamic workflows

Use a named workflow for a process that repeats; add it to `.sakusen.yml`. Use a dynamic workflow when an agent needs a one-off shape for a single task.

- Pass the YAML as `workflow_yaml` on `create_task`. It is mutually exclusive with `workflow`. The task's workflow is named `dynamic:<task-id>`.
- `validate_workflow` (or `sakusen validate --workflow <file>`) is the dry run, and its description is the format source. Never invent fields: unknown fields are rejected.
- `update_task` with `workflow_yaml` replaces the whole definition, only before the task has started (`pending`, first step, no step history). It cannot change pins (`input`, `branch`, `checkout`, `target`, `worktree`, `workdir`) or convert a named task.
- After the task has started, the same call reshapes only the steps after the current one. Every step through the current one (and the end of its loop) must stay identical and in place, all workflow-level fields are frozen, and a later name may not reuse one that already ran. An edit that races a finishing step is rejected: re-read the task and resubmit.

```yaml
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
```

`child` is a placeholder for a named headless workflow with no human step. In the TUI, `ow` shows a task's stored YAML.

## Decision Tree

When the user describes what they want, follow this:

1. **"Just implement tasks"** → Single workflow with an `implementing` step (no pins)
2. **"Review before completing"** → Add a step with `human: true`
3. **"Interactive tmux session"** → Point the step (or workflow) at a tmux-mode agent, e.g. `agent: claude-tmux`. Headless steps just use a headless agent (the scaffolded default).
4. **"Multi-step pipeline"** → Multiple steps with step output passing results between steps
5. **"Iterative review loop"** → Use `loop` config on a fix step pointing back to review; prefer an affirmative exit: `step_output_contains` + `marker`, or a `command` whose exit status decides (0 exit, 1 continue, anything else retried up to 3 times, then fail); add `on_max_iterations: fail` when the workflow auto-merges, so hitting the cap fails the task instead of merging unfinished work
6. **"Predefined maintenance job (no user prompt)"** → Pin all fields (`input`, `worktree`, `branch`, `target`) so the New Task screen is skipped
7. **"Bootstrap from PRD (run immediately)"** → Same as above — pin all fields so the task is created immediately
8. **"Share files/dirs across worktrees"** ("symlink X into worktrees", ".env should be available", "docs/configs visible to agents") → Use `worktree-sync-paths` (`link:` for shared/synced files, `copy:` for per-worktree isolated copies). Note this is hard-link, not symlink.
9. **"Run something after worktree creation"** (install deps, generate files, create symlinks) → Use `worktree-setup-command` (single) or `worktree-setup-commands` (multiple)
10. **"Summarize a tmux/conversational step"** → Set `summarization_strategy: summarize_chat` and provide a `summarization_prompt` using `{{chat}}`
11. **"Fan out subtasks / orchestrate child tasks from a step"** → A `fanout:` step: an earlier step publishes items with the MCP tool `publish_items` (or declare `nodes:`), the engine spawns one child task per item, the parent sits at `awaiting-children`, and the next step reads every result through `{{steps.<fanout>.output}}`. `merge: parent` lands children on the parent's branch so nothing reaches main before the parent's own review — see `references/workflow-building.md` → Fan-out Steps. To wait on tasks an agent created itself, it long-polls with `wait_for_task_status` (or `sakusen wait`), holding its worker slot
12. **"Later steps depend on this step's output"** (grilling/planning feeding implementation) → Set `require_output: true` on the producing step so a failed output capture fails the task loudly
13. **"Reference another task's output"** ("build on task 42", "after #17 merges") → Use `{{tasks.<id>.<field>}}` in the task input — active refs auto-block until the referenced task completes
14. **"Talk to me first, then run unattended"** (interview / plan approval / human gate) → A tmux step with `advance: explicit` that publishes a decision record via `update_step_output` and self-advances via `advance_task`, followed by headless steps templating that step's output — see `references/workflow-building.md` → The human-gated step
15. **"Carry standing context across a stream of related tasks"** (sprint/epic/feature-area context) → Interpolate `{{track.context}}` in step prompts (explicit opt-in, empty for trackless tasks) and optionally write back with `update_track` (`context`) — see `references/workflow-building.md` → Tracks in Workflows
16. **"Several workflows repeat the same block of prompt text"** (craft guidance, review rules, commit hygiene) → Put the passage in `.sakusen/prompts/<name>.md` (or `~/.sakusen/prompts/` to share across projects) and reference it as `{{prompt.<name>}}`. Keep step-output wiring and scope-policy sentences inline — see `references/workflow-building.md` → Prompt Includes
17. **"Run the same review with two different models"** / "redundant checks in parallel" / "several agents look at the same diff at once" → A `parallel:` group step: branches run concurrently on the one worktree, `require:` sets the join policy, and the group publishes one aggregated `{{steps.<group>.output}}` for a following synthesis step. In a shared group branches must be read-only; for concurrent work that WRITES, set `isolation: worktree` (each branch gets its own worktree and git branch, see the best-of-N example below) or use a `fanout:` step when each unit needs its own workflow and merge. See `references/workflow-building.md` → Parallel Groups
18. **"Run this workflow on a schedule"** / **"give this predefined job a name I can invoke"** ("compose the wiki", "nightly digest", "weekly dependency bump") → A `routines:` entry naming the workflow, with pins and an optional `cadence`. One workflow can back several routines with different pins — see `references/workflow-building.md` → Routines — Invocation Bindings
19. **"Reuse one workflow across projects / customize a shared workflow"** → Author it in `~/.sakusen.yml` or `~/.sakusen/workflows/`, reference it by name from the project, and override individual steps with bare-string step refs — see `references/workflow-building.md` → Global Workflows, Overrides, and Step References
20. **"Follow up on a finished task"** (the user tested a result and found a gap) → `create_task` with `follow_up_of: <id>` and a reusable follow-up workflow whose prompt wraps the origin's summary as `<follow-up-summary>{{follow_up.summary}}</follow-up-summary>` (no hard-coded ID; the `follow_up.*` names render empty on a task that is not a follow-up). The follow-up waits for a still-running origin, and builds on the origin's branch when that branch was never merged — see `references/workflow-building.md` → Follow-up Tasks

## Best-of-N with isolated parallel branches

`isolation: worktree` lets several agents attempt the same WRITING task at once, then a later step picks the winner:

```yaml
workflows:
  - name: best-of-n
    steps:
      - name: prepare
        prompt: "Read <task-input>{{task.input}}</task-input> and commit any scaffolding the attempts should share."
      - name: attempts
        parallel:
          isolation: worktree
          require: 1                 # one successful attempt is enough; failures do not cancel the others
          branches:
            - name: attempt-opus
              agent: claude:opus
              prompt: "Implement: <task-input>{{task.input}}</task-input>"
            - name: attempt-codex
              agent: codex
              prompt: "Implement: <task-input>{{task.input}}</task-input>"
      - name: pick
        prompt: |
          Two independent attempts at the same task live on separate git branches. Failed attempts may be missing or incomplete.
          - attempt-opus: branch `{{branches.attempt-opus.branch}}`, worktree `{{branches.attempt-opus.worktree}}`
          - attempt-codex: branch `{{branches.attempt-codex.branch}}`, worktree `{{branches.attempt-codex.worktree}}`
          <attempt-summaries>
          {{steps.attempts.output}}
          </attempt-summaries>
          Compare the branches (`git diff HEAD...<branch>`), choose the better one, and merge it into the current worktree with `git merge <branch>`.
```

- Each branch gets worktree `<task worktree>-<name>` on git branch `<task branch>-<name>`, and a successful branch's changes are committed for you (`sakusen: task #N branch <name>`).
- **Branches start from the task branch's HEAD, so uncommitted changes in the task worktree are NOT carried over.** With `git.checkpoint_commits` on (the default) every earlier successful headless step's work is already committed; otherwise commit in an earlier step (like `prepare` above) anything the branches need.
- `{{branches.<name>.branch}}` / `{{branches.<name>.worktree}}` resolve in any step's prompt; they are `""` for unknown names and for branches of a shared group.
- Branch worktrees are removed together with the task worktree (after merge, on delete or cleanup); their git branches are deleted too unless the task checked out a user-provided branch.
- Isolated branches count against `max_workers`: a task's first running branch reuses the task's own slot, and each further one takes another slot (waiting if none is free).
- Every branch must resolve to a headless agent; `require: all` still cancels the siblings on the first failure.

## Discovering undocumented fields

If you encounter a field used in an existing config that this skill doesn't document, or if the user asks about a feature not covered here, run `sakusen validate`: it reports every unknown key with its line. The schema source is `crates/config/src/` in the Sakusen repo (https://github.com/Bakaface/sakusen). Update this skill when you confirm new fields work.

## Important Rules

- Step `name` values must be unique within a workflow
- Agent slugs must be kebab-case; `command` is required; `chat_log_command` is only valid on tmux-mode agents; a blank (whitespace-only) `resume_command` is an error
- Explicit `agent:` / `default_agent:` references must name a slug that exists under `agents:`
- Loop `goto` must reference an earlier step or the loop step itself (no forward jumps); a self-loop repeats one step until its exit condition holds
- Loop steps cannot have `human: true`, and cannot resolve to a tmux-mode agent — use a headless agent on the loop step (or its workflow)
- Loop ranges cannot overlap
- `advance: explicit` (tmux step advances only via `advance_task` or the user; not an approval gate) needs a step that resolves to a tmux-mode agent, cannot be combined with `human: true`, and is not allowed on a parallel group or branch
- A `parallel:` group step sets no `prompt`/`loop`/`human`/`advance`/`summarization_strategy`/`summarization_prompt`/`require_output`; its branches set no `parallel`/`loop`/`human`/`advance` and must be inline mappings. `require:` is `all` (default), `any`, or an integer in `1..len(branches)`. Only `all` is fail-fast (the first failure cancels the siblings); in a shared group `any`/`N` never cancel, so every branch runs to completion and `N` only sets how many failures are tolerated (an isolated group cancels once N becomes unreachable)
- `parallel.isolation:` is `shared` (default) or `worktree`; `isolation: worktree` is a load error under a workflow, or a routine, that pins `worktree: false`
- Parallel branch names share the step namespace — unique across the whole workflow — and every branch must resolve to a headless agent. A loop `goto` may target a group but not a branch; retry-from-step takes the group name, not a branch name
- `on_complete` (top-level, or per-workflow override) values: `"commit"`, `"merge"`, `"none"` — moved out of `git:`; `git.on_complete` is now an error
- Never emit the removed keys (`claude:`, `yolo:`, `system_prompt:`, `allowed_summarization_models:`, `print:`, `tmux:`) — all are hard load errors. See [Removed keys](#removed-keys-hard-load-errors--never-emit-these).
- `git.branch_template` supports: `{{task_id}}`, `{{task_slug}}`, `{{task.id}}`, `{{task.title}}`, `{{task.slug}}` — `{{prompt.<name>}}` does NOT work here (prompt fields only)
- Every `{{prompt.<name>}}` must have a matching `.md` file under `.sakusen/prompts/` or `~/.sakusen/prompts/`; a missing file, a bad name (`[A-Za-z0-9_-]+` only), or an included file that itself contains `{{prompt.*}}` is a hard load error — except `{{prompt.global:<name>}}` inside a project-tier `<name>.md`, which inlines the same-named global passage so a project shadow can extend it
- The file goes at the project root as `.sakusen.yml`
- The `input` pin supplies the task input when the New Task screen is skipped; `description` is separate metadata
- If both `worktree-setup-command` and `worktree-setup-commands` are set, **both run** (singular first, then the list, in order); any non-zero exit fails the task. `worktree-sync-paths` failures, by contrast, only log a warning.

## Validating a config

After **every** write or edit to a `.sakusen.yml`, validate it with the built-in CLI:

```bash
sakusen validate           # validates ./.sakusen.yml
sakusen validate path/to/.sakusen.yml   # validates an explicit file
```

`sakusen validate` runs the same checks the daemon performs at load time, plus a few that the runtime silently tolerates:

- YAML syntax errors
- **Unknown keys**, each with its line, at the top level and inside agent records, `summarizer`, `merge_conflicts`, `notifications`, `options`, `tmux` and `merge` (catches typos like `worktree_sync_paths` for `worktree-sync-paths`)
- **Removed keys** (`claude:`, `yolo:`, `system_prompt:`, `allowed_summarization_models:`, and `tmux:`/`print:` on a workflow or step) — migration errors pointing at the `agents:`/`summarizer:` replacements
- **Agent record shapes** (invalid slug, missing `command`, invalid `mode`, `resume_command`/`chat_log_command` on a headless agent). By default the file is merged with the global tier (`~/.sakusen.yml`, `~/.sakusen/workflows/`, track workflows) like the daemon does, so unknown `agent:`/`default_agent:` refs, alias targets and stacked variant compositions are reported; `sakusen validate --file-only` checks the single file without resolving them.
- Workflow loop validity (forward `goto`, missing target step, `max_iterations < 1`, bad `on_max_iterations` or `fail` without `exit_condition`, overlapping ranges, `human: true` on a loop step)
- Invalid `summarization_strategy` values
- Invalid `on_complete` — top-level or per-workflow (must be `commit`, `merge`, or `none`); the removed `git.on_complete` location produces a migration error
- Invalid `default_priority` (must be `low`, `medium`, `high`, or `urgent`)
- Invalid `tmux_nested_attach_behavior` (must be `switch` or `nest`)
- Duplicate workflow names within the flat list and duplicate step names within a workflow
- File-based workflow errors: missing string ref, inline+file collision, invalid filename, `name:` field in file
- File-based workflow warnings: unreferenced files (hidden)
- Step-ref warnings: a `{{steps.<name>}}` / `{{steps.<name>.output}}` in a step or branch `prompt`/`summarization_prompt` or workflow `summarizer_prompt` (after `{{prompt.<name>}}` includes are expanded) that names no step, branch or fanout node of its workflow — it would render as an empty string
- Overlay-drop warnings: a project workflow shadowing a same-name global workflow with at least one bare step ref, which neither references nor redefines some global steps (`overlay drops global steps: <names>`)

Exit code is `0` on success and non-zero on the first error. Run it before reporting completion — never declare a config "done" until `sakusen validate` exits cleanly.

## Output Instructions

When generating a `.sakusen.yml`:
1. Ask what kind of workflows the user needs (or infer from context)
2. Load `references/workflow-building.md` before authoring the `workflows:` block
3. Generate a complete, valid YAML file
4. Write it to `.sakusen.yml` in the project root
5. **Run `sakusen validate`** and fix any reported errors before finishing
6. Explain the key choices made
</content>
