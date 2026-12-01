---
title: Removed keys
description: Every removed key or placeholder that makes the config fail to load.
sidebar:
  order: 9
---

Removed keys and placeholders that fail the load with a migration message, and removed keys that only `sakusen validate` rejects. For why removed keys fail the load while unknown keys do not, see [Config resolution](/concepts/config-resolution/).

A config without any of them loads:

```yaml sakusen-config
on_complete: merge

agents:
  claude:
    mode: headless
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --dangerously-skip-permissions

merge_conflicts:
  agent: claude

summarizer:
  agent: claude

worktree-sync-paths:
  copy: [.env]

tmux-setup-command: tmux split-window -h -t {{session_name}} -c {{worktree_path}}

workflows:
  - name: build
    agent: claude
    steps:
      - name: implementing
        prompt: Implement the task.

routines:
  - name: nightly
    workflow: build
    cadence: "@daily"
```

## Top-level keys

A removed top-level key fails the load in the project `.sakusen.yml`, `~/.sakusen.yml` and `~/.config/sakusen/config.yaml`. The error is `<file>: <message>`; the first removed key in document order is reported, before any unknown-key error of `sakusen validate`. A file that is not valid YAML, or whose root is not a mapping, reports its own parse error instead.

| Key | Message | Replacement |
|---|---|---|
| `claude` | ``the `claude:` block was removed: define agents under the top-level `agents:` map instead (run `sakusen init` in a fresh project for scaffolded claude agent records)`` | records under `agents:`; see [Agents](/reference/config/agents/) |
| `yolo` | ``` `yolo:` was removed with the `claude:` block: put permission flags (e.g. --dangerously-skip-permissions) directly in your agent's `command` ``` | permission flags in the agent's `command` |
| `system_prompt` | ``` `system_prompt:` was removed: bake system-prompt flags into your agent's `command` (e.g. claude --append-system-prompt "...") or fold the text into step prompts ``` | system-prompt flags in the agent's `command`, or the text in step prompts |
| `allowed_summarization_models` | ``` `allowed_summarization_models` was removed: summarization now runs the top-level `summarizer:` command; pick the model inside that command ``` | the model in the agent of `summarizer.agent`; see [Summarizer](/reference/config/summarizer/) |
| `periodic` | ``` `periodic:` was removed: declare the steps under `workflows:` and bind them with a `routines:` entry (`- name: <name>` + `workflow: <workflow>`), which also carries the cadence, pins and priority ``` | a workflow under `workflows:` and a `routines:` entry; see [Routines](/reference/config/routines/) |
| `merge_conflict_agent` | ``` `merge_conflict_agent:` was removed: set `agent:` inside the top-level `merge_conflicts:` block instead (it also holds the resolver's `timeout:` and `prompt:`) ``` | `merge_conflicts.agent`; see [Git and merging](/reference/config/git/) |

## Nested keys

These fail the load in any file that holds the enclosing block. The error is `<file>: <message>`; a key caught while decoding is prefixed `parse yaml: ` and followed by its line and column.

| Key | Scope | Message | Replacement |
|---|---|---|---|
| `on_complete` | `git:` | ``git.on_complete was moved to the top level: replace `git:\n  on_complete: X` with a top-level `on_complete: X` (it is now also overridable per-workflow)`` | top-level or workflow `on_complete`; see [Configuration](/reference/config/) |
| `tmux` | workflow | ``workflow field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "tmux" or "headless"`` | `agent:` naming an agent whose `mode` is `tmux` |
| `print` | workflow | ``workflow field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "headless" (print) or "tmux"`` | `agent:` naming an agent whose `mode` is `headless` |
| `tmux` | step | ``step field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "tmux" or "headless"`` | step `agent:` naming a `tmux` agent |
| `print` | step | ``step field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "headless" (print) or "tmux"`` | step `agent:` naming a `headless` agent |
| `allowed_summarization_models` | step | ``step field `allowed_summarization_models` was removed: summarization now runs the top-level `summarizer:` command; pick the model inside that command`` | the model in the agent of `summarizer.agent` |
| `tmux` | routine | ``routine field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "tmux" or "headless"`` | `agent:` on the routine's workflow |
| `print` | routine | ``routine field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "headless" (print) or "tmux"`` | `agent:` on the routine's workflow |

The workflow and step `tmux` and `print` keys fail in a workflow file and in a workflow submitted with a task too. The `git.on_complete` message holds the two characters `\n`, not a line break.

```yaml
# Before: fails the load
workflows:
  - name: build
    steps:
      - name: implementing
        print: true
        prompt: Implement the task.
```

```yaml
# After
agents:
  claude:
    mode: headless
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")"

workflows:
  - name: build
    steps:
      - name: implementing
        agent: claude
        prompt: Implement the task.
```

## Placeholders

| Placeholder | Scope | Message | Replacement |
|---|---|---|---|
| `{{claude_command}}` | top-level `tmux-setup-command` | `tmux-setup-command: template variable {{claude_command}} was removed — use {{agent_command}} (the resolved agent command) or {{run_agent}} (the wrapper script)` | `{{agent_command}}` or `{{run_agent}}`; see [Template variables](/reference/template-variables/) |
| `{{claude_command}}` | workflow `tmux-setup-command` | `workflow "<name>" tmux-setup-command: template variable {{claude_command}} was removed — use {{agent_command}} or {{run_agent}}` | `{{agent_command}}` or `{{run_agent}}` |

The check runs on the merged config, so the placeholder fails from any tier. `sakusen validate --file-only` does not run it, nor the routine `tmux` and `print` check.

## Removed forms rejected only by `sakusen validate`

These are ignored on load, or fail only as a parse error, with no migration message. `sakusen validate` rejects each one.

| Key or form | Scope | `sakusen validate` error | Replacement |
|---|---|---|---|
| `command` | `summarizer:` | `parse yaml: yaml: unmarshal errors:` then `line <n>: field command not found in type config.SummarizerConfig` | `summarizer.agent` |
| `slug_command` | `summarizer:` | `parse yaml: yaml: unmarshal errors:` then `line <n>: field slug_command not found in type config.SummarizerConfig` | `summarizer.slug_agent` |
| `verification` | top level | `parse yaml: yaml: unmarshal errors:` then `line <n>: field verification not found in type config.ProjectConfig` | none |
| `animation` | `options:` | `parse yaml: yaml: unmarshal errors:` then `line <n>: field animation not found in type config.OptionsConfig` | none |
| list form, `worktree-sync-paths: [a, b]` | top level, workflow | `parse yaml: expected mapping start at line <n>, column <c>` | the `copy` / `link` mapping; see [Configuration](/reference/config/) |

The list form of `worktree-sync-paths` fails the load too, with the same parse error.
