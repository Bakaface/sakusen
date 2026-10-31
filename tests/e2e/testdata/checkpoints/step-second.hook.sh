#!/usr/bin/env bash
# Records the history the second step starts on, then adds its own file.
git -C "$SAKUSEN_WORKTREE" log --format=%s > "$E2E_PROMPT_CAPTURE_DIR/second-log.txt"
echo b > "$SAKUSEN_WORKTREE/b.txt"
