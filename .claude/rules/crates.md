---
paths:
  - "Cargo.toml"
  - "crates/**"
---

# Approved crates

Use only these crates, at exactly these pins. Never add a crate or raise a pin without updating this file first, and re-run the RustSec advisory check (advisory-db) for every pin that moves, because each new dependency or version weakens a guarantee the build cannot see.

| Crate | Pin | Features | Used by | Reason |
|---|---|---|---|---|
| serde-saphyr | `=2.1.1` | default | `config` | YAML with unknown-key lines and `<<` merges |
| ratatui | `=0.30.2` | default (crossterm) | `tui` | terminal UI |
| crossterm | `=0.29.0` | default | `tui` | terminal backend |
| ratatui-textarea | `=0.9.4` | default | `tui` | the composer's prompt editing model |
| rmcp | `=3.10.0` | `default-features = false`; `server`, `transport-io` | `mcp` | MCP server SDK; pinned exactly because it releases often |
| clap | `=4.6.7` | `default-features = false`; `std`, `derive`, `help`, `usage`, `error-context`, `suggestions` | `sakusen` | argument parsing; `error-context` and `suggestions` feed the CLI error renderer; no colour, no wrap |
| rusqlite | `=0.41.1` | `bundled` | `store` | single-writer SQLite; never enable `session`, `column_metadata` or `vtab` |
| tokio | `=1.54.1` | `rt-multi-thread`, `macros`, `process`, `signal`, `time`, `net`, `io-util`, `sync`, `fs` | all except `domain`, `config`, `proto` | runtime |
| tokio-util | `=0.7.20` | `rt` | `daemon`, `engine`, `exec` | `TaskTracker` needs `rt`; `CancellationToken` needs no feature |
| nix | `=0.31.3` | `signal`, `process` | `exec`, `daemon` | safe `killpg` and signals |
| sysinfo | `=0.40.3` | default | `daemon` | process start time for orphan checks |
| signal-hook | `=0.3.18` | `default-features = false` | `sakusen` | default `SIGPIPE` handling on a closed stdout or stderr |
| serde | `=1.0.229` | `derive` | all | serialization |
| serde_json | `=1.0.154` | default; never `preserve_order` | all | JSON; `Map` must stay a `BTreeMap`, which sorts keys by bytes |
| thiserror | `=2.0.21` | default | all | typed errors whose text is the held text |
| jiff | `=0.2.45` | default | all | the timezone crate and the only time crate |

Dev-dependencies: `tempfile =3.27.0`.

These are approved at these pins but no crate depends on them yet; add one only where its row says:

| Crate | Pin | Features | For | Reason |
|---|---|---|---|---|
| tracing | `=0.1.44` | default | `daemon`, `engine`, `exec`, `store` | daemon diagnostics only; never carries held text |
| tracing-subscriber | `=0.3.23` | `default-features = false`; `fmt`, `std` | `sakusen` | as tracing |
| notify | `=8.2.2` | default | `daemon` | sentinel file notifications with a poll fallback |

Approved dev-dependencies not yet used: `assert_cmd =2.2.2`, `insta =1.49.0`, `portable-pty =0.9.0`, `vt100 =0.18.1`.

Never use these:

| Crate | Reason |
|---|---|
| anyhow | an erased error chain hides held text; use thiserror enums |
| chrono, chrono-tz, time, tz-rs, tzfile | jiff is the only time crate |
| libc | nix covers it, and direct libc calls need unsafe |
| sqlx | reported write-transaction starvation on SQLite; use rusqlite on one writer thread |
| ansi-to-tui | agent output has its ANSI sequences stripped, not rendered |
| serde_yml | RUSTSEC-2025-0068, archived |
| serde_norway | fails on `<<` merges |
| croner | accepts cron syntax the held cadence rejects and lacks `@every` and `CRON_TZ`; cron parsing is our own `config::cadence` |
| cron | needs 6 or 7 fields; cron parsing is our own `config::cadence` |

Keep the toolchain floor at Rust 1.95, set by sysinfo 0.40's MSRV.
