---
paths:
  - "crates/mcp/**"
---

# MCP tools

- **Only recoverable mutations.** The tool surface (`schema::tools`) offers create, update, retry, advance, stop, continue and publish, never delete, revert or cleanup, though the socket has those requests. A tool that destroys data or history needs an explicit user decision first.
- **An agent never approves a human gate.** `continue_task` always sends `terminal_only: true`, and the daemon refuses a non-terminal task before the approval path (`daemon::flow`). Keep that check daemon-side.
- **Caller identity is a convenience, not a guard.** A missing `task_id` or `step_name` defaults from the inherited `SAKUSEN_TASK_ID` and `SAKUSEN_STEP`; the daemon's own checks decide what a call may touch.
- **Track context is a prompt-injection surface.** It persists across tasks and reaches every later step whose prompt uses `{{track.context}}`, so treat text written through `update_track` as untrusted input to other agents.
- Return tool failures as `isError` text (`errors.md`).
