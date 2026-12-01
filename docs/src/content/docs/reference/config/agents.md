---
title: Agents
description: The agents, agent_aliases and default_agent keys, and the agent-reference syntax.
sidebar:
  order: 1
---

Every step runs the shell command of an agent record. These keys define the records, name them and pick the fallback.

For how headless and tmux agents run and how their sessions are resumed and hibernated, see [Agents and sessions](/concepts/agents-and-sessions/).

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`agents`](#agents) | mapping: slug → agent record | none | daemon file, global and project `.sakusen.yml` |
| [`mode`](#mode) | `headless` or `tmux` | `headless` | agent record, variant |
| [`command`](#command) | shell command | none; required | agent record, variant |
| [`resume_command`](#resume_command) | shell command | none | agent record, variant |
| [`chat_log_command`](#chat_log_command) | shell command | none | agent record, variant (tmux mode only) |
| [`env`](#env) | mapping: name → string | none | agent record, variant |
| [`variants`](#variants) | mapping: variant name → partial agent record | none | agent record |
| [`agent_aliases`](#agent_aliases) | mapping: alias → agent reference | none | daemon file, global and project `.sakusen.yml` |
| [`default_agent`](#default_agent) | agent reference | unset; the fallback is `claude` | daemon file, global and project `.sakusen.yml` |

## Complete example

```yaml sakusen-config
default_agent: claude

agents:
  claude:
    mode: headless
    command: >-
      claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --model "$ANTHROPIC_MODEL"
      --session-id "$SAKUSEN_SESSION_ID"
    resume_command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --resume "$SAKUSEN_SESSION_ID"
    env:
      ANTHROPIC_MODEL: sonnet
      USE_PLUGINS: "false"
    variants:
      opus:
        env:
          ANTHROPIC_MODEL: opus
      with-plugins:
        env:
          USE_PLUGINS: "true"
  claude-tmux:
    mode: tmux
    command: claude --dangerously-skip-permissions
    resume_command: claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"
    chat_log_command: cat "$SAKUSEN_TRANSCRIPT_PATH"

agent_aliases:
  implementer: claude:opus
  reviewer: claude:opus:with-plugins

workflows:
  - name: build
    agent: implementer
    steps:
      - name: implement
        prompt: Implement the task.
      - name: review
        agent: reviewer
        prompt: Review the change.
      - name: polish
        agent: claude-tmux
        prompt: Polish the change with me.
```

## Agent records

### `agents`

| Type | Default | Valid in |
|---|---|---|
| mapping: slug → agent record | none | daemon file, global and project `.sakusen.yml` |

The registry of agents steps can run. A slug is kebab-case: lowercase letters, digits and dashes, not starting with a dash. A config without `agents` loads; a step that resolves to a missing agent fails when it runs.

Each tier replaces a record **per slug, wholesale**: a slug redefined in a more local file drops every field of the less local record, `variants` included. The tiers load in this order, later ones winning: the daemon file, the global `.sakusen.yml`, the project `.sakusen.yml`.

```yaml
agents:
  claude:
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")"
```

### `mode`

| Type | Default | Valid in |
|---|---|---|
| `headless` or `tmux`; empty means `headless` | `headless` | agent record, variant |

How the agent's steps run.

- `headless`: `sh -c <command>` as a subprocess, in the task's workdir (the checkout root when unset), stdin closed. `CLAUDECODE` is removed from the inherited environment. The step ends when the command exits.
- `tmux`: a detached tmux session runs a bash script that exports the environment, runs the command, then `exec bash`. The step advances on the agent's turn-end sentinel.

Loop steps, parallel branches, fanout child workflows, `merge_conflicts.agent`, `summarizer.agent` and `summarizer.slug_agent` must resolve to a headless agent. `advance: explicit` requires a tmux agent.

```yaml
agents:
  claude-tmux:
    mode: tmux
    command: claude --dangerously-skip-permissions
```

### `command`

| Type | Default | Valid in |
|---|---|---|
| shell command; must not be blank | none; required | agent record, variant |

The command a step runs. It receives the step prompt only through `$SAKUSEN_PROMPT_FILE` and reads the rest of its contract from `SAKUSEN_*` variables; see the [agent environment](/reference/agent-environment/). The command is passed to the shell as written: no `{{…}}` placeholders are expanded in it.

```yaml
agents:
  claude:
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --output-format text
```

### `resume_command`

| Type | Default | Valid in |
|---|---|---|
| shell command; if set, must not be blank | none | agent record, variant |

The command that continues a recorded agent session, with `SAKUSEN_SESSION_ID` set to that session.

- Headless: setting it opts the agent into sessions. Each fresh run gets a new UUID in `SAKUSEN_SESSION_ID`. An interrupted step (daemon crash or shutdown, automatic retry, resuming retry) re-runs through `resume_command` with the same ID and a fixed continuation prompt, up to `retry.max_resumes` times. See [Retry and idle timeout](/reference/config/retry/).
- Tmux: a restored tmux session that has a recorded session ID runs `resume_command` instead of `command`.

```yaml
agents:
  claude:
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --session-id "$SAKUSEN_SESSION_ID"
    resume_command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --resume "$SAKUSEN_SESSION_ID"
```

### `chat_log_command`

| Type | Default | Valid in |
|---|---|---|
| shell command | none | agent record, variant; tmux mode only |

The command that prints a tmux step's conversation on stdout, for the `summarize_chat` summarization strategy. It runs through `sh -c` in the task's workdir with a 30 second limit and `CLAUDECODE` removed. Its environment is the record's `env` plus `SAKUSEN_TASK_ID`, `SAKUSEN_STEP`, `SAKUSEN_WORKTREE`, `SAKUSEN_SESSION_ID` and, from the step's latest turn-end sentinel, `SAKUSEN_SENTINEL_FILE` and `SAKUSEN_TRANSCRIPT_PATH`. Without it, a tmux step has no chat to summarize.

Setting it on a record whose effective mode is headless fails the load.

```yaml
agents:
  claude-tmux:
    mode: tmux
    command: claude
    chat_log_command: cat "$SAKUSEN_TRANSCRIPT_PATH"
```

### `env`

| Type | Default | Valid in |
|---|---|---|
| mapping: variable name → string | none | agent record, variant |

Variables added to every spawn of the agent, on top of the daemon's environment. Values are literal: no shell or `{{…}}` expansion. A Sakusen contract variable of the same name wins over the record's value.

```yaml
agents:
  claude:
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --model "$ANTHROPIC_MODEL"
    env:
      ANTHROPIC_MODEL: sonnet
```

### `variants`

| Type | Default | Valid in |
|---|---|---|
| mapping: variant name → partial agent record | none | agent record |

Named partial records of the parent. Each becomes an agent named `<parent>:<variant>`.

- A variant inherits every parent field. A field it sets replaces the parent's; `env` merges per key, the variant winning.
- A variant cannot unset a parent field: an empty value inherits.
- The resolved variant is checked like a record. A `mode: headless` variant of a tmux parent that sets `chat_log_command` fails the load.
- Variant names are kebab-case. A variant cannot declare its own `variants`.
- A more local tier that redefines the parent drops its variants.

```yaml
agents:
  claude:
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --model "$ANTHROPIC_MODEL"
    env:
      ANTHROPIC_MODEL: sonnet
    variants:
      opus:
        env:
          ANTHROPIC_MODEL: opus
```

## Selection

### `agent_aliases`

| Type | Default | Valid in |
|---|---|---|
| mapping: alias → agent reference | none | daemon file, global and project `.sakusen.yml` |

Names that stand for an agent reference and can be used wherever one is accepted. The map merges **per alias** across tiers, so a more local file can re-point one global alias and keep the others.

- An alias name is kebab-case and must not equal an agent or variant slug.
- The target is an agent, a variant or a composed reference. It must not be another alias.

```yaml
agent_aliases:
  implementer: claude:opus
```

### `default_agent`

| Type | Default | Valid in |
|---|---|---|
| agent reference | unset; the fallback is `claude` | daemon file, global and project `.sakusen.yml` |

The agent a step runs when neither the step nor its workflow sets `agent`. The more local tier wins. An explicit value must resolve at load; the implicit `claude` fallback is checked only when a step runs.

```yaml
default_agent: claude
```

## Agent references

An agent reference names an agent wherever a key takes one: `default_agent`, `agent_aliases` targets, workflow `agent`, step `agent`, parallel branch `agent`, `merge_conflicts.agent`, `summarizer.agent` and `summarizer.slug_agent`. `merge_conflicts.agent`, `summarizer.agent` and `summarizer.slug_agent` take a slug, a single `<slug>:<variant>` or an alias; a reference with two or more modifiers there must go through `agent_aliases`.

| Form | Example | Resolves to |
|---|---|---|
| `<slug>` | `claude` | the record under `agents` |
| `<slug>:<variant>` | `claude:opus` | the declared variant |
| `<slug>:<variant>:<variant>…` | `claude:opus:with-plugins` | the parent with each variant applied in turn; not directly in `merge_conflicts` or `summarizer` |
| `<alias>` | `implementer` | the alias target |

- Modifiers in a composed reference can come in any order: `claude:opus:with-plugins` and `claude:with-plugins:opus` are the same agent.
- Each modifier must be a variant the parent declares, and appears once.
- Two modifiers that set the same field or `env` key to different values fail the load.
- A composed reference exists only where the configuration mentions it; the parent's cross product is not built.
- `SAKUSEN_AGENT` holds the reference as written, alias or composed form included.

### Selection order

A step runs the first reference set among:

1. the step's (or parallel branch's) `agent`;
2. the workflow's `agent`;
3. [`default_agent`](#default_agent);
4. `claude`.

An explicit reference that resolves to no agent fails the load: ``unknown agent "<ref>" (no such slug under `agents:`)``. A step that falls back to a missing `claude` fails at run time with `no agent "claude" configured`.

## Related

- [Agent environment](/reference/agent-environment/): the `SAKUSEN_*` variables every spawn receives.
- [Template variables](/reference/template-variables/): placeholders in prompts and setup commands, including the `tmux-setup-command` placeholders `{{agent_command}}` and `{{run_agent}}`.
- [Workflows](/reference/config/workflows/): the workflow, step and branch `agent` keys.
- [Configuration](/reference/config/): config files and tier precedence.
