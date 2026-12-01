---
title: Summarizer
description: The summarizer keys that set the agent and prompts for task titles and slugs.
sidebar:
  order: 8
---

The `summarizer:` block picks the headless agent that writes task titles, slugs, `summarize_chat` step contexts and the final task summary, and sets its prompts.

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`agent`](#agent) | agent reference | none | daemon file, global and project `.sakusen.yml` |
| [`slug_agent`](#slug_agent) | agent reference | `agent` | daemon file, global and project `.sakusen.yml` |
| [`max_prompt_bytes`](#max_prompt_bytes) | integer | `0` (no chunking) | daemon file, global and project `.sakusen.yml` |
| [`title_prompt`](#title_prompt) | string | the built-in title prompt | daemon file, global and project `.sakusen.yml` |
| [`slug_prompt`](#slug_prompt) | string | the built-in slug prompt | daemon file, global and project `.sakusen.yml` |

```yaml sakusen-config
agents:
  claude:
    mode: headless
    command: claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --model "$ANTHROPIC_MODEL"
    env:
      ANTHROPIC_MODEL: sonnet
    variants:
      haiku:
        env:
          ANTHROPIC_MODEL: haiku

summarizer:
  agent: claude:haiku
  slug_agent: claude
  max_prompt_bytes: 380000
  title_prompt: |
    Write a task title of at most 80 characters for this request:
    {{input}}
  slug_prompt: |
    Name this request in 2-4 lowercase words joined by dashes. Answer with the name alone.
    {{input}}

workflows:
  - name: build
    steps:
      - name: implementing
        prompt: Implement the task.
```

A `summarizer:` block replaces the block of a lower tier as a whole; keys are not merged one by one. Any other key in the block, including the removed `command` and `slug_command`, is ignored on load and rejected by `sakusen validate`; see [Removed keys](/reference/config/removed-keys/). `sakusen init` scaffolds `agent: claude:haiku` and `max_prompt_bytes: 380000`.

The summarizer keys of a workflow are documented on [Workflows](/reference/config/workflows/): the workflow `summarizer_prompt` and the step `summarization_strategy` and `summarization_prompt`.

## Calls

Each call runs the agent's `command` through the file contract: the prompt is in `SAKUSEN_PROMPT_FILE` and the answer is read from `SAKUSEN_RESULT_FILE`. `SAKUSEN_PURPOSE` names the call. See [Agent environment](/reference/agent-environment/).

| `SAKUSEN_PURPOSE` | Writes | Agent | Working directory | Time limit |
|---|---|---|---|---|
| `title` | the task title | `agent` | project root | 30s, shared with `slug` |
| `slug` | the task slug | `slug_agent`, else `agent` | project root | 30s, shared with `title` |
| `summarize_chat` | a step context, for `summarization_strategy: summarize_chat` | `agent` | task worktree, else project root | the default step timeout |
| `summarize_chat_chunk` | one chunk extract when the prompt exceeds `max_prompt_bytes` | `agent` | task worktree, else project root | the default step timeout |
| `summarize` | the final task summary, unless a single-step workflow's step context becomes the task context | `agent` | task worktree, else project root | the default step timeout |

### `agent`

| Type | Default | Valid in |
|---|---|---|
| agent reference: a slug, `slug:variant` or alias from `agents:` / `agent_aliases:` | none | daemon file, global and project `.sakusen.yml` |

The headless agent that runs every summarizer call, and the slug call when `slug_agent` is unset.

Without it, no title call runs and the title is the task input's first line, cut to 80 bytes with `…`. The `summarize` and `summarize_chat` passes fail with ``no summarizer configured: set `summarizer.agent` (a slug from `agents:`) in .sakusen.yml (run `sakusen init` in a fresh project for a scaffolded default)``, which the task log records as a warning. A `summarize_chat` failure fails the step instead when the step sets `require_context: true`.

| Error | Cause |
|---|---|
| ``summarizer.agent: unknown agent "<ref>" (no such slug under `agents:`)`` | The reference resolves to no agent. |
| `summarizer.agent "<ref>": must be a headless agent (tmux-mode agents cannot run synchronous passes)` | The agent's `mode` is `tmux`. |

```yaml
summarizer:
  agent: claude:haiku
```

### `slug_agent`

| Type | Default | Valid in |
|---|---|---|
| agent reference | `agent` | daemon file, global and project `.sakusen.yml` |

The headless agent that runs the slug call alone. Set without `agent`, it turns on generated slugs and leaves titles and summaries off. It fails the load with the errors of `agent`, prefixed `summarizer.slug_agent`.

```yaml
summarizer:
  agent: claude:haiku
  slug_agent: claude
```

### `max_prompt_bytes`

| Type | Default | Valid in |
|---|---|---|
| integer, bytes; `0` or less means no limit | `0` | daemon file, global and project `.sakusen.yml` |

The largest `summarize_chat` prompt sent in one call. A larger chat log is split on line boundaries into chunks, each chunk is summarized in a `summarize_chat_chunk` call, and the joined extracts are summarized in one `summarize_chat` call.

```yaml
summarizer:
  agent: claude:haiku
  max_prompt_bytes: 380000
```

### `title_prompt`

| Type | Default | Valid in |
|---|---|---|
| string; `{{input}}` is the task input | the built-in title prompt | daemon file, global and project `.sakusen.yml` |

Replaces the prompt of the title call. `{{input}}` is replaced with the task input; a prompt without `{{input}}` gets the input appended after a blank line. A blank value uses the built-in prompt. The answer's first line becomes the title, cut to 80 bytes; an empty or failed answer keeps the provisional title.

```yaml
summarizer:
  agent: claude:haiku
  title_prompt: "Title this request in under 60 characters: {{input}}"
```

### `slug_prompt`

| Type | Default | Valid in |
|---|---|---|
| string; `{{input}}` is the task input | the built-in slug prompt | daemon file, global and project `.sakusen.yml` |

Replaces the prompt of the slug call, with the `{{input}}` rule of `title_prompt`. The trimmed answer is the slug as written. An answer that is not one token of letters, digits, `.`, `_` and `-`, starting and ending on a letter or digit and without `..`, is rejected, and the slug comes from the title.

```yaml
summarizer:
  agent: claude:haiku
  slug_prompt: "Name this request in two or three lowercase words joined by dashes: {{input}}"
```
