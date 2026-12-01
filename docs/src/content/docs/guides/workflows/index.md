---
title: Workflows
description: Recipes for building workflows with loops, human gates, step context, fanout and more.
sidebar:
  order: 0
---

Recipes for building workflows that loop, pause for you, pass context between steps and split work across tasks.

- [Loops](/guides/workflows/loops/): repeat a range of steps until a review approves the work or a check passes.
- [Human gates](/guides/workflows/human-gates/): pause a workflow for your approval, then approve or send back the work.
- [Step context](/guides/workflows/step-context/): pass a step's results to later steps, choose what they contain, and read or edit them.
- [Fanout](/guides/workflows/fanout/): split a job into child tasks, from a list an agent publishes or from a graph you declare.
- [Dynamic workflows](/guides/workflows/dynamic-workflows/): let an agent write the workflow for one task, check it, and reshape it while the task runs.
- [Best-of-N](/guides/workflows/best-of-n/): run several agents on the same task in isolated worktrees, then keep the best attempt.
