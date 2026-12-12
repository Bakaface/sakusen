---
title: Contributing
description: Build Sakusen, run its checks in order, and learn how the conformance suite and CI judge a change.
sidebar:
  order: 1
---

Sakusen is a Rust workspace: the product crates live in `crates/` and the black-box conformance suite in `tests/conformance/`. The docs site lives in `docs/`.

## Build

- Build the workspace with `cargo build --workspace`.
- Build the release binary with `cargo build --release -p sakusen`.
- `mise run b` builds the debug binary and `mise run r` the release binary, each linked as `~/.local/bin/sakusen`.

## Checks, cheapest first

Run them in this order and stop at the first failure.

1. Unit tests of the crates you touched: `cargo test -p <crate>`.
2. One lint pass: `cargo clippy --workspace --all-targets -- -D warnings`.
3. A targeted conformance run against a build of the binary:

   ```sh
   cargo build -p sakusen
   SAKUSEN_CONFORMANCE_BIN=$PWD/target/debug/sakusen tests/conformance/run.sh --run <regex>
   ```

   Use `--binaries <stem>` instead of `--run` when your change touches a whole area.
4. The full suite, which CI runs on your pull request.
5. For a change under `docs/`, or one that changes the CLI or MCP tools: `cargo build -p sakusen`, then `npm ci` and `npm run check` in `docs/`. After a CLI or MCP change, run `npm run gen` in `docs/` first, so the generated reference pages match the binary.

## How changes are judged

- The conformance suite is a black-box test of the `sakusen` binary.
- CI runs the full suite on every pull request that touches code (`crates/`, `tests/conformance/`, `Cargo.toml`, `Cargo.lock`, `mise.toml`, the workflow itself) and on every push to `main` (`.github/workflows/conformance.yml`). A pull request whose `conformance / result` check fails is not merged.
- The docs workflow (`.github/workflows/docs.yml`) runs `npm run check`.
- A held-contract behaviour gets a few conformance tests for its main paths. Edge cases and internal logic get unit tests in the crate.

## Held contracts

The CLI, the MCP tools, `.sakusen.yml` and the agent environment are held contracts. A change to one updates its page in the [Reference](/reference/) in the same change. See [Design principles](/concepts/design-principles/#stable-contracts) for why.

## Read more

- [`CLAUDE.md`](https://github.com/Bakaface/sakusen/blob/main/CLAUDE.md): the repository's rules, build commands and check order.
- [`tests/conformance/README.md`](https://github.com/Bakaface/sakusen/blob/main/tests/conformance/README.md): how to write and run conformance tests.
