# Sakusen

Sakusen, the agentic coding orchestrator.

## Status
A Rust workspace: the product crates live in `crates/` and the black-box conformance suite in `tests/conformance/`. Path-scoped rules in `.claude/rules/` load with the files they cover.

## Rules
- **Held contracts:** CLI, MCP tools, `.sakusen.yml`, agent environment. The socket protocol and DB schema may be redesigned.
- **Docs site:** `docs/` (Astro Starlight) is the source of truth for user documentation; its rules are in `.claude/rules/docs.md`.
- **Contract changes update the docs:** a change to a held contract (CLI, MCP tools, `.sakusen.yml`, agent environment) updates its reference page in `docs/` in the same change.
- **Done means tested, at the right layer:** a feature is done only when passing tests cover it. A held-contract behaviour (CLI, MCP tools, `.sakusen.yml`, agent environment) gets a few conformance tests for its main paths; edge cases and internal logic (parsing, validation, computation, formatting) get unit tests in the crate. Never add a conformance test for something a unit test can check.
- **The conformance suite is the judge, and CI runs it.** It is black-box and must pass on a build of the `sakusen` binary. The full suite runs in CI (`.github/workflows/conformance.yml`) on every pull request, and a pull request whose `conformance / result` check fails is not merged. Writing or fixing a conformance test: read `tests/conformance/README.md` first.
- **No test seams in the product:** no test-only flags, env vars or clock. A read path a test needs is added to the held CLI or MCP surface.
- **Running the suite locally:** only targeted runs (`--run` or `--binaries` covering the tests the change touches) at the default `CONF_JOBS` of 4. Never run `--shard` or the full suite locally, since CI does that, and run `stress.sh` only when asked. A Sakusen step dies after 30 minutes without agent output, so no single command may run that long. Never run two conformance runs at once. Never generate artificial CPU load (`yes`, burner loops); prove a timing fix by repeated runs on the machine as it is.
- **Bugs ledger:** a product bug found and not fixed in the same change goes in `.docs/bugs.md` (git-ignored, in the main checkout).

## Building
- **Build:** `cargo build --workspace` (release: `cargo build --release -p sakusen`). `mise run b` builds the debug binary and `mise run r` the release binary, each linked as `~/.local/bin/sakusen`; `mise run d` starts the daemon in the foreground. Every name and path derived from the binary name (MCP name, socket, config and state paths, service unit, tmux prefix, default branch names) lives only in `domain::instance`.
- **Conformance target:** `SAKUSEN_CONFORMANCE_BIN` points at a build of the binary, for example `cargo build -p sakusen` and `SAKUSEN_CONFORMANCE_BIN=$PWD/target/debug/sakusen`. The tests write `~/.sakusen.yml` and expect the standard paths inside their sandbox HOME.

## Checks
Cheapest first; stop and fix at the first failure. The commands are cargo, `tests/conformance/run.sh` and, for `docs/`, npm; `mise.toml` holds day-to-day shortcuts and the Node pin.
1. **Unit tests of the crates you touched:** `cargo test -p <crate>`.
2. **One lint pass:** `cargo clippy --workspace --all-targets -- -D warnings` (`.claude/rules/lints.md`).
3. **Targeted conformance:** build the binary, then `tests/conformance/run.sh --run <regex>` for the tests the change adds or touches, or `--binaries <test_file_stem>` when the change touches a whole area; `--tui-layout` for a TUI change.
4. **Full suite:** CI runs it on the pull request. Read the failing shard's results there; reproduce a failure locally with `--run` on that test.

- **Docs:** for a change under `docs/`, or one that changes the CLI or MCP tools: `cargo build -p sakusen`, then `npm ci` and `npm run check` in `docs/`.

Never silently skip a layer: a check you could not run, or one that hangs or fails, is reported as such, never as passed.
