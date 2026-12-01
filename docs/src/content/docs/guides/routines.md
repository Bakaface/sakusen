---
title: Routines
description: Run a workflow on a schedule, after another routine, or on demand, and pause, run and inspect routines.
sidebar:
  order: 15
---

You want a workflow to run on its own: every night, every few minutes, or each time another piece of recurring work succeeds. This guide declares a routine with a `cadence` or an `after` trigger, runs one by hand, pauses it, and checks what it has done.

## Before you start

- You have a workflow that works when you start it by hand, as in [Your first workflow](/start/first-workflow/).
- You know that a routine run is an ordinary task: see [A routine run is an ordinary task](/concepts/tracks-and-routines/#a-routine-run-is-an-ordinary-task).

## Run a workflow on a schedule

1. Add an entry to the top-level `routines:` list of `.sakusen.yml`. Give it a kebab-case [`name`](/reference/config/routines/#name), the [`workflow`](/reference/config/routines/#workflow) it runs and a [`cadence`](/reference/config/routines/#cadence):

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: dependency-audit
       steps:
         - name: audit
           prompt: "Audit the dependencies and list the outdated ones."

   routines:
     - name: audit-nightly
       description: Dependency audit every weeknight.
       workflow: dependency-audit
       cadence: "0 3 * * 1-5"
       priority: low
   ```

   A routine only binds a workflow: it cannot define steps or pick an agent. It can set the run's [`input`](/reference/config/routines/#input), [`priority`](/reference/config/routines/#priority) and the workflow's pins, such as [`worktree`](/reference/config/routines/#worktree).
2. Check the file:

   ```sh
   sakusen validate
   ```

   A bad cadence fails with `routine "<name>": invalid cadence "<cadence>": <cause>`.
3. If the workflow uses `{{task.input}}`, set `input` on the routine. A routine with a `cadence` and no input fails the load when its workflow references `{{task.input}}`.
4. Run `sakusen routines list` in the project, so the daemon registers it. The daemon fires routines only for projects it has registered.
5. Wait for the slot. A new routine first fires at its next slot, not at once. Each fire creates a task titled with the routine's name and the time.

The scheduler checks for due routines about every 30 seconds. Slots missed while the daemon was down fire once, not once per slot, and a slot that falls while the previous run is still active is skipped. Each fire reads `.sakusen.yml` as it is at that moment, so edits apply to the next fire without a restart.

## Pick a cadence

1. Choose one of the three forms (see [Cadence syntax](/reference/config/routines/#cadence-syntax)):

   ```yaml
   routines:
     - name: audit-nightly
       workflow: dependency-audit
       cadence: "0 3 * * 1-5"      # five-field cron: 03:00 Monday to Friday
     - name: audit-weekly
       workflow: dependency-audit
       cadence: "@weekly"          # descriptor: 00:00 on Sunday
     - name: queue-sweep
       workflow: sweep
       cadence: "@every 15m"       # interval from the previous fire
   ```

2. To read a cron expression or descriptor in a fixed time zone instead of the daemon's local zone, prefix it with `TZ=<IANA zone>` or `CRON_TZ=<IANA zone>` and a space:

   ```yaml
   cadence: "TZ=Asia/Tokyo 0 9 * * 1-5"
   ```

3. Run `sakusen validate`. An interval below one minute passes with a warning, because the scheduler observes it only at its ~30 s resolution. A cron expression that never fires, such as `0 0 31 2 *`, fails the load.

## Run a routine after another one

1. Give the second routine an [`after`](/reference/config/routines/#after) key that names the first, instead of a `cadence`:

   ```yaml
   routines:
     - name: audit-nightly
       workflow: dependency-audit
       cadence: "@daily"
     - name: audit-summary
       workflow: summarize
       after: audit-nightly
       input: "the latest dependency audit"
   ```

2. Run `sakusen validate`. `after` must name another routine in the list, a routine cannot set both `cadence` and `after`, and `after` chains cannot form a cycle.

`audit-summary` now fires once each time a run of `audit-nightly` ends `completed`, including a run you start by hand. A failed upstream run is consumed without firing, so the chain stops at the first failure.

## Run a routine now

A routine with neither `cadence` nor `after` runs only on demand. You can also run a scheduled routine by hand; a manual run leaves its schedule alone and is not skipped while an earlier run is still active.

1. From the shell, in the project:

   ```sh
   sakusen routines run audit-nightly
   ```

   It prints `Ran routine <name> → task #<id> (<title>)`.
2. To give this run its own input, pass it after the name. It overrides the routine's `input`:

   ```sh
   sakusen routines run audit-summary "the audit of the payments service"
   ```

   A routine whose workflow references `{{task.input}}` and that sets no `input` needs this argument; without it the run fails with `routine "<name>" requires an input argument`. An empty argument counts as none.
3. From an agent, call the [`run_routine`](/reference/mcp-tools/#run_routine) MCP tool with `name` and, when needed, `input`. It returns the created task as JSON. [`list_routines`](/reference/mcp-tools/#list_routines) shows each routine's `requires_input`.
4. From the TUI, press `P` on the task list to open the routine list, select the routine and press `r`. A routine that needs input opens the routine input first. See [Routines](/reference/tui-keys/#routines) in the TUI keys.

## Pause and resume a routine

1. Pause it:

   ```sh
   sakusen routines pause audit-nightly
   ```

   It prints `Routine audit-nightly is now paused`. A paused routine stops its `cadence` and `after` fires, and you can still run it by hand.
2. Resume it:

   ```sh
   sakusen routines resume audit-nightly
   ```

   It prints `Routine audit-nightly is now active`. Pausing leaves the next fire time alone, so a routine resumed after missing slots fires once.
3. To pause it in the file instead, set [`paused: true`](/reference/config/routines/#paused) on the entry. `sakusen routines pause` and `resume` override the declared value until you change `paused` in the file.

In the TUI routine list, `space` pauses or resumes the selected routine. An on-demand routine has nothing to pause: `sakusen routines pause` fails with `routine "<name>" has no cadence or after trigger; nothing to pause`.

## Check what a routine has done

1. List the project's routines:

   ```sh
   sakusen routines list
   ```

   The table has the columns `NAME`, `CADENCE`, `WORKFLOW`, `NEXT FIRE`, `LAST FIRE` and `STATUS`. The status is `active`, `paused` or `on-demand`, and an `after` routine's next fire reads `after <name>`.
2. Show one routine, with its input, whether it requires input, and its last task:

   ```sh
   sakusen routines show audit-nightly
   ```

3. List the tasks it has created:

   ```sh
   sakusen routines runs audit-nightly
   ```

   A routine with no runs prints `No runs yet for this routine.` In the TUI routine list, `enter` shows the selected routine's runs.

Removing a routine from `.sakusen.yml` keeps its run history, and adding it back revives it. A removed routine cannot be run until you add it back.

## Related

- [Routines reference](/reference/config/routines/)
- [`sakusen routines`](/reference/cli/routines/)
- [Tracks and routines](/concepts/tracks-and-routines/)
- [MCP tools](/reference/mcp-tools/)
- [TUI keys: Routines](/reference/tui-keys/#routines)
- [Tracks guide](/guides/tracks/)
- [Notifications guide](/guides/notifications/)
