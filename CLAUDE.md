# Sakusen

Sakusen, the agentic coding orchestrator.

## Status
A Rust workspace: the product crates live in `crates/` and the black-box conformance suite in `tests/conformance/`. Path-scoped rules in `.claude/rules/` load with the files they cover.

## Rules
- **Held contracts:** CLI, MCP tools, `.sakusen.yml`, agent environment. The socket protocol and DB schema may be redesigned.
- **Docs site:** `docs/` (Astro Starlight) is the source of truth for user documentation; its rules are in `.claude/rules/docs.md`.
- **Contract changes update the docs:** a change to a held contract (CLI, MCP tools, `.sakusen.yml`, agent environment) updates its reference page in `docs/` in the same change.
- **Done means tested, at the right layer:** a feature is done only when passing tests cover it. A held-contract behaviour (CLI, MCP tools, `.sakusen.yml`, agent environment) gets a few conformance tests for its main paths; edge cases and internal logic (parsing, validation, computation, formatting) get unit tests in the crate. Never add a conformance test for something a unit test can check.
- **The conformance suite is the judge, and CI runs it.** It is black-box and must pass on a build of the `sakusen` binary. The full suite runs only in CI (`.github/workflows/conformance.yml`), on every pull request that touches code (`crates/`, `tests/conformance/`, `Cargo.toml`, `Cargo.lock`, `mise.toml`, the workflow itself) and on every push to `main`, and a pull request whose `conformance / result` check fails is not merged. Writing or fixing a conformance test: read `tests/conformance/README.md` first.
- **No test seams in the product:** no test-only flags, env vars or clock. A read path a test needs is added to the held CLI or MCP surface.
- **Conformance trigger discipline.** Agents run targeted conformance tests locally; the full suite is CI's job.
  - **When:** the implementer runs conformance tests when it adds or changes a conformance test, or changes held-contract behaviour (CLI, MCP tools, `.sakusen.yml`, agent environment). The reviewer re-runs the same selection once after its fixes. A change that touches no held contract and no conformance test runs none.
  - **What:** only `tests/conformance/run.sh --run '<regex>'` or `--binaries <stems>`, selecting the tests the change touches or that cover the touched surface; prefer a narrow `--run` regex, since most binaries hold more than the 40-test cap below; `run.sh --tui-layout` counts as a targeted selection for a TUI layout change. Never the full suite, `--shard`, `stress.sh`, or `cargo test`/`cargo nextest` aimed at `tests/conformance` directly: that bypasses run.sh's limits. Never generate artificial CPU load (`yes`, burner loops).
  - **Enforced:** inside a Sakusen step (`$SAKUSEN_TASK_ID` set) run.sh refuses anything else and caps a selection at 40 tests, and `stress.sh` refuses to run. One conformance run runs at a time on the machine; a second waits. The project hook `.claude/hooks/guard-conformance.py` applies the same rules to Claude sessions, and a Sakusen step cannot bypass it.
  - **CI:** the full suite runs on every pull request that touches code and on every push to `main` (`.github/workflows/conformance.yml`, 8 shards); a pull request touching no code skips it and `conformance / result` still passes. The shipping step reads CI and gets failures fixed.
- **Bugs ledger:** a product bug found and not fixed in the same change goes in `.docs/bugs.md` (git-ignored, in the main checkout).

## Building
- **Build:** `cargo build --workspace` (release: `cargo build --release -p sakusen`). `mise run b` builds the debug binary and `mise run r` the release binary, each linked as `~/.local/bin/sakusen`; `mise run d` starts the daemon in the foreground. Every name and path derived from the binary name (MCP name, socket, config and state paths, service unit, tmux prefix, default branch names) lives only in `domain::instance`.
- **Conformance target:** `SAKUSEN_CONFORMANCE_BIN` points at a build of the binary, for example `cargo build -p sakusen` and `SAKUSEN_CONFORMANCE_BIN=$PWD/target/debug/sakusen`. The tests write `~/.sakusen.yml` and expect the standard paths inside their sandbox HOME.

## Checks
Cheapest first; stop and fix at the first failure. The commands are cargo and, for `docs/`, npm; `mise.toml` holds day-to-day shortcuts and the Node pin.
1. **Unit tests of the crates you touched:** `cargo test -p <crate>`.
2. **One lint pass:** `cargo clippy --workspace --all-targets -- -D warnings` (`.claude/rules/lints.md`).
3. **Conformance, targeted:** when the trigger discipline above calls for it, run the selection with `tests/conformance/run.sh --run '<regex>'` or `--binaries <stems>` and report the selection and its result. Never the full suite; CI runs it on the pull request.
4. **CI:** read a failing shard's results on the pull request and fix from those; never reproduce one locally.

- **"The full test suite"** in a workflow prompt means the crates' unit tests (`cargo test --workspace`) and clippy, never the conformance suite.
- **Conformance guards:** for a change to `.claude/hooks/guard-conformance.py`, run it with `--self-test`; for a change to `tests/conformance/run.sh` or `stress.sh`, run `tests/conformance/guard-selftest.sh`.
- **Docs:** for a change under `docs/`, or one that changes the CLI or MCP tools: `cargo build -p sakusen`, then `npm ci` and `npm run check` in `docs/`.

Never silently skip a layer: a check you could not run, or one that hangs or fails, is reported as such, never as passed.
