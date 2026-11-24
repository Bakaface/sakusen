---
paths:
  - "crates/**"
---

# Deliberately not offered

These are product choices, not gaps. Never add or "restore" one without the user's decision, even when an older Sakusen install still exposes it. Tests pin most absences.

- **Agent suspend tools** `create_tasks_and_wait`, `wait_for_tasks` and `sakusen wait-for-tasks`: an agent waits with `sakusen wait` or `wait_for_task_status`, and a fanout step creates and waits on children.
- **Fanout children with a submitted definition, or in another project**: children run a named workflow in the parent's project.
- **`{{children.*}}` placeholders.**
- **`backfill-context`** command.
- **Bare summarizer commands** `summarizer.command` and `summarizer.slug_command`: use `summarizer.agent` and `summarizer.slug_agent`.
- **The `verification` config block** and the **submission animation** (`options.animation`): rejected as unknown keys.
- **The plain-list `worktree-sync-paths`** form: only the `copy`/`link` mapping.
- **In-place upgrades of older DB schemas** beyond the baseline's own (`store.md`).
- **Socket requests** `ping`, stop-an-agent-by-ID (`stop_task` stops a task's agent) and send-input-to-a-running-agent.
- **Mouse capture in the TUI**: the terminal keeps its own text selection.
- **Destructive MCP tools** (`mcp.md`).
