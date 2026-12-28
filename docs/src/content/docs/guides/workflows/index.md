---
title: Workflows
description: Recipes for building workflows with loops, human gates, step output, fanout and more.
sidebar:
  order: 0
---

Recipes for building workflows that loop, pause for you, pass output between steps and split work across tasks.

- [Loops](/guides/workflows/loops/): repeat a range of steps until a review approves the work or a check passes.
- [Human gates](/guides/workflows/human-gates/): pause a workflow for your approval, then approve or send back the work.
- [Step output](/guides/workflows/step-output/): pass a step's results to later steps, choose what they contain, and read or edit them.
- [Fanout](/guides/workflows/fanout/): split a job into child tasks, from a list an agent publishes or from a graph you declare.
- [Dynamic workflows](/guides/workflows/dynamic-workflows/): let an agent write the workflow for one task, check it, and reshape it while the task runs.
- [Best-of-N](/guides/workflows/best-of-n/): run several agents on the same task in isolated worktrees, then keep the best attempt.

## Build in the TUI

To review or build a workflow without opening its YAML file, press `W` in the TUI's task list and pick a workflow. On its screen you can edit prompts and fields, add, remove and reorder steps, and press `a` to create a workflow. See [Workflow screen](/reference/tui-keys/#workflow-screen) for every key.
