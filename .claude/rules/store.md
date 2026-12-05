---
paths:
  - "crates/store/**"
---

# Store

- Keep one embedded baseline schema (`schema.rs`), checked with `PRAGMA user_version`. There is no migration ladder: extend the baseline in place, and bump `VERSION` only when the build must refuse an older file. A version that differs only by tables the baseline creates `IF NOT EXISTS`, by nullable columns `apply` adds, or by columns and tables `apply` renames, may be upgraded; any other version is refused.
- The DB schema is not a held contract, so it may be redesigned; never read it from outside `store`.
- Store every time as UTC text through `time_text`.
- Nothing moves between the DB and files: logs stay files, prompt, result and sentinel files belong to the agent-environment contract, step outputs stay in the DB.
- All SQLite work runs on the store thread (`concurrency.md`).
