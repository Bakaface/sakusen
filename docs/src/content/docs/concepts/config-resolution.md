---
title: Config resolution
description: How Sakusen layers its config files into one configuration, finds your project, and decides which errors stop a load.
sidebar:
  order: 6
---

Sakusen never reads one config file on its own. Each command and each task run asks for the configuration of one project, and Sakusen builds it by layering up to three YAML files over its built-in defaults. This page explains why the layers exist, how a value travels through them, and why some mistakes stop everything while others only show up in `sakusen validate`.

## Why three files

Each file answers a different question:

- The **daemon file** (`~/.config/sakusen/config.yaml`) holds settings about your machine rather than any repository: worker count, agent records, tmux hibernation, notifications. It accepts only those keys and ignores the rest, so it cannot carry workflows or git settings.
- The **global `.sakusen.yml`** has the same shape as a project file. It holds what you want in every project: your usual workflows, agents and defaults.
- The **project `.sakusen.yml`** lives in the repository and is reviewed with the code. It holds what this project needs and anyone who clones it should get.

Splitting them this way lets you share a project file with your team without sharing your personal agents or machine limits, and lets you set up a workflow once for every repository you work in.

## How a value is resolved

Sakusen starts from the built-in defaults, then applies the daemon file, then the global `.sakusen.yml`, then the project `.sakusen.yml`. Each later tier overrides the one before it, and a missing file is simply skipped.

<figure>
<svg class="sakusen-diagram" role="img" aria-labelledby="cr-tiers-title" viewBox="0 0 720 150" width="100%" xmlns="http://www.w3.org/2000/svg" font-family="inherit" font-size="15">
<title id="cr-tiers-title">Built-in defaults, then the daemon file, then the global .sakusen.yml, then the project .sakusen.yml, each overriding the one before</title>
<defs><marker id="cr-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="currentColor"/></marker></defs>
<rect x="10" y="30" width="140" height="56" rx="6" fill="none" stroke="currentColor"/>
<text x="80" y="63" text-anchor="middle" fill="currentColor">built-in defaults</text>
<line x1="150" y1="58" x2="190" y2="58" stroke="currentColor" marker-end="url(#cr-arrow)"/>
<rect x="190" y="30" width="150" height="56" rx="6" fill="none" stroke="currentColor"/>
<text x="265" y="54" text-anchor="middle" fill="currentColor">daemon file</text>
<text x="265" y="74" text-anchor="middle" fill="currentColor" font-size="14">config.yaml</text>
<line x1="340" y1="58" x2="380" y2="58" stroke="currentColor" marker-end="url(#cr-arrow)"/>
<rect x="380" y="30" width="150" height="56" rx="6" fill="none" stroke="currentColor"/>
<text x="455" y="54" text-anchor="middle" fill="currentColor">global</text>
<text x="455" y="74" text-anchor="middle" fill="currentColor" font-size="14">.sakusen.yml</text>
<line x1="530" y1="58" x2="570" y2="58" stroke="currentColor" marker-end="url(#cr-arrow)"/>
<rect x="570" y="30" width="140" height="56" rx="6" style="fill: var(--sl-color-accent-low); stroke: var(--sl-color-accent)"/>
<text x="640" y="54" text-anchor="middle" style="fill: var(--sl-color-text)">project</text>
<text x="640" y="74" text-anchor="middle" style="fill: var(--sl-color-text)" font-size="14">.sakusen.yml</text>
<text x="360" y="122" text-anchor="middle" style="fill: var(--sl-color-gray-2)">a later tier overrides only what it sets</text>
</svg>
<figcaption>The tiers apply left to right; the project file has the last word.</figcaption>
</figure>

A tier overrides a key only when it actually sets it. Leaving a key out, or setting a string to `""`, inherits the lower tier's value, and a zero or negative worker count or poll interval is ignored. That makes every file a delta: you write only what differs from the layer below.

What "override" means depends on the shape of the key, and it follows what the key is for:

- **Per field.** Blocks of independent settings, such as `git`, `retry` or `tmux`, merge field by field. A project that sets only one git field keeps every other git field from the global tier.
- **Per entry.** Maps of named things, such as `agents` and `agent_aliases`, merge by name. A project can add one agent or repoint one alias and keep the rest. A same-named agent record is replaced whole, never blended, so a record is always one coherent definition.
- **Whole block.** Blocks whose fields only make sense together, such as `notifications`, `merge_conflicts` and `summarizer`, are replaced whole. Fields the new block leaves out return to their defaults rather than leaking in from a lower tier.
- **Whole list.** Lists such as `worktree-setup-commands` replace the lower list when they are non-empty. Order matters in a list, so Sakusen never splices two of them together.

Two lists have their own rules because they are collections of definitions. `workflows` is covered under [Workflows across tiers](#workflows-across-tiers). `routines` come from the last project-shaped file loaded and never merge, so a project with its own `.sakusen.yml` runs only its own routines.

The full table of which key merges which way is in [Load order and precedence](/reference/config/#load-order-and-precedence).

## How the project is found

The project tier depends on which directory counts as the project root. When you run a command inside a git repository, Sakusen walks up from your working directory to the nearest directory holding a `.sakusen.yml`, but never past the repository's top level. If no such file exists below the top level, the top level is the root and no project file is loaded. Outside a repository, only the directory you are in counts, and only if it holds a `.sakusen.yml`.

Stopping at the repository boundary keeps a project from silently picking up a file from a parent directory that belongs to something else. For the same reason, working below your home directory does not by itself make `~/.sakusen.yml` a project file; it is the global tier. It is the project file as well only when the search reaches your home directory itself: when you run a command there outside a repository, or when your home directory is the top level of a git repository. The start directory is resolved through symlinks first, so a linked path reaches the same project as the real one. A command that needs a project fails with `no .sakusen.yml found` when the search ends without a project file. The exact cases are in [Project root](/reference/config/#project-root).

## Files beside the config

Workflows and prompt passages can live in their own files, in directories beside the config files of each tier. The project tier reads `.sakusen/workflows/` and `.sakusen/prompts/` under the project root. The global tier reads `.sakusen/workflows/` beside whichever global `.sakusen.yml` is in use, and `~/.sakusen/prompts/` for prompts. [Files and paths](/reference/files-and-paths/) lists the exact locations.

A `{{prompt.<name>}}` include looks in the project's prompts directory first and falls back to the global one, so a project can replace a shared passage by adding a file with the same name. A project passage can still pull in the global one it replaces with `{{prompt.global:<name>}}`, which lets you extend a shared passage instead of copying it. See [Prompt includes](/reference/template-variables/#prompt-includes).

## Workflows across tiers

Workflows resolve as a list, not key by key. A project that lists any workflows, or has any file in its `.sakusen/workflows/`, replaces the inherited list. A project that has neither keeps the global list as it is. This gives each project a deliberate, complete menu: a global workflow is offered in a project only when the project names it.

Naming it is how a project adopts a global workflow. A bare name in the project's `workflows:` list resolves to a project workflow file of that name first and to the global definition otherwise, and an adopted global workflow keeps its own settings. A workflow file that the list does not name is still loaded but hidden: you can run it by name, but it is never the default workflow. With no `workflows:` list at all, every project workflow file is hidden, and `sakusen validate` warns about it.

An inline project definition with the same name as a global workflow replaces it whole. Nothing from the global definition carries over, which is what you want when a project needs something different, but it freezes a copy: later improvements to the global workflow never reach that project.

## Overlays

An overlay solves the frozen-copy problem. A project workflow that sets `overlay:` is not a definition, it is a delta on the same-named global workflow. Sakusen compiles it over the global base each time the configuration loads: steps the overlay does not mention keep their base definition and position, `patch` replaces only the step fields it lists, `remove` drops steps, and `insert` adds new steps before or after a named base step. Workflow-level fields the overlay sets replace the base's, and the rest are inherited.

Because the base is read fresh on every load, a step added to the global workflow, or an edit to a step the project did not patch, reaches the project without any change on the project side. An overlay needs a global base to sit on and cannot also list its own `steps`, so a misplaced overlay fails the load rather than quietly becoming a different workflow.

The risk of a delta is that the step you patched changes underneath you. Each patch can record `based_on`, a short fingerprint of the base step it was written against. When the base step changes, its fingerprint changes too, and `sakusen validate` warns that the patch was based on an older version and prints the new fingerprint. A missing `based_on` gets a warning as well. These are warnings only: loading never fails over a fingerprint, so a global edit cannot break your project's tasks, but validation tells you which patches to review. See [`overlay`](/reference/config/workflows/#overlay) and [`based_on`](/reference/config/workflows/#based_on).

A patch's `prompt` replaces the base prompt whole, so it freezes a copy of the global wording. A patch's `prompt_append` adds text after the base prompt instead, so later global edits to the wording still reach the project, and an append-only patch needs no `based_on`. See [`prompt_append`](/reference/config/workflows/#prompt_append).

A task can carry its own overlay through `create_task`'s [`workflow_overlay`](/reference/mcp-tools/#create_task). It is applied once, when the task is created, on top of the resolved workflow, project overlay included, and the result is stored with the task's snapshot of the workflow.

## Workflow-level overrides

Below the tiers sits one more layer: the workflow a task runs. A workflow can set its own `on_complete`, `retry`, `idle_timeout`, `notifications`, `tmux-setup-command` and `worktree-*` keys, and a step can set its own `agent`, `retry` and `idle_timeout`. When the workflow or step sets one of these, it wins over the merged tiers for that workflow's tasks only.

This keeps the setting next to the work it shapes. A review workflow can end with `on_complete: none` while your project default merges, and a long build step can have a longer idle timeout without loosening it for every other step. [Workflows](/reference/config/workflows/) lists which fields each level accepts.

## When a change takes effect

Sakusen loads the configuration again for each command and each task run, so most edits take effect without restarting anything. A new workflow file, an edited project file or a change to the global file shows up in the next command.

The exceptions are `max_workers`, `poll_interval` and the `tmux` block. They shape the daemon itself, its worker pool, its scheduler and its hibernation passes, so the daemon reads them once when it starts, from the configuration of the directory it starts in. Changing them takes effect after a daemon restart.

A task created earlier is also unaffected by later edits to its workflow. When you create a task, Sakusen stores the workflow definition with its prompt includes already expanded, and the task runs that stored copy even if you edit or delete the workflow afterwards. [Workflows and steps](/concepts/workflows-and-steps/) explains what that stored copy holds. Agent records are the opposite: they are looked up by name on each run, so a fix to an agent's command reaches tasks that are already running.

## Strict where it matters

Sakusen treats config mistakes in two ways, because a load failure is expensive: when the merged configuration fails to load, every command you run in that project fails until you fix it, except `sakusen validate`.

A **removed key** always fails the load, in any of the three files. These are keys whose meaning moved somewhere else, such as an old `claude:` block or a workflow `print:` flag. Ignoring one would quietly change what your tasks do, so the error names the key and says what replaces it. See [Removed keys](/reference/config/removed-keys/).

An **unknown key** does not fail the load. A typo or a key from a newer Sakusen is ignored, so it cannot take down every command for the project. [`sakusen validate`](/reference/cli/validate/) is the strict side: it rejects unknown keys in a project-shaped file, so you catch typos before committing the file. The `git`, `workflows`, `routines`, `retry` and `worktree-sync-paths` blocks are exempt from that check because they are decoded by their own rules. An unknown key inside `retry:` still fails the load in any file.

`sakusen validate` checks a file merged with the global tier, the way the daemon would load it. With `--file-only` it checks the file on its own, using the global `.sakusen.yml` only as a pool for workflow references. It also reports the warnings that loading never shows: hidden workflow files, a workflow built from step references that leaves out some of the global workflow's steps, and stale or missing `based_on` fingerprints.

## Reference

- [Configuration](/reference/config/): the files, the load order, the merge rule of every key, and the top-level keys.
- [Workflows](/reference/config/workflows/): workflow entries, files, overlays and workflow-level fields.
- [Removed keys](/reference/config/removed-keys/): every key that fails the load, and its replacement.
- [Files and paths](/reference/files-and-paths/): where each config file and directory lives.
- [Multiple projects](/guides/multiple-projects/): a guide to running Sakusen across several repositories and splitting config between global and project files.
