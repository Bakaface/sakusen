<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/src/assets/logo-dark.svg">
    <img src="docs/src/assets/logo-light.svg" alt="Sakusen" width="96">
  </picture>
</p>

# Sakusen

A local workflow runner for coding agents that merges their work into your branch.

Each task runs in its own git worktree with Claude Code, Codex or any other CLI agent, through the steps you define.

<p align="center"><img src="docs/public/demo/tour.gif" alt="A tour of the Sakusen TUI: the task list with live activity sparklines, task info following a parallel review, creating a task from the composer, and the radar view" width="800"></p>

- **Local fast-forward merge:** finished work lands on your local branch as one fast-forward commit after your checks pass, with no PR queue, and Sakusen never stashes, resets or switches your checkout. [Merging](https://sakusen.cc/guides/merging/)
- **Any CLI agent:** [Claude Code](https://docs.claude.com/en/docs/claude-code), [Codex](https://github.com/openai/codex), [opencode](https://opencode.ai), [aider](https://aider.chat), [Gemini CLI](https://github.com/google-gemini/gemini-cli), Pi or a raw model CLI, or any command that reads a prompt file, picked per step. [Agents and sessions](https://sakusen.cc/concepts/agents-and-sessions/)
- **Agents start tasks over MCP:** an agent that loads `sakusen mcp` can create, watch and steer tasks. [Agents spawning tasks](https://sakusen.cc/guides/agents-spawning-tasks/)
- **Best-of-N and parallel runs:** several agents attempt one task in isolated worktrees and a later step keeps the best one. [Best-of-N](https://sakusen.cc/guides/workflows/best-of-n/)
- **The TUI:** watch every task live, approve human gates and attach to interactive sessions from the terminal. [TUI keys](https://sakusen.cc/reference/tui-keys/)

> ⚠️ **Early days:** Sakusen is pre-1.0 and its CLI, MCP tools, `.sakusen.yml` format and agent environment may still change between versions.

## Install

You need a Rust toolchain ([rustup](https://rustup.rs)), `git`, `tmux`, `jq` and, for the scaffolded agents, [Claude Code](https://docs.claude.com/en/docs/claude-code) signed in as the `claude` command.

From source with Cargo:

```bash
cargo install --git https://github.com/Bakaface/sakusen sakusen --locked
```

To pin a build, add `--rev <commit>`. See [Install Sakusen](https://sakusen.cc/start/install/) for shell completion and more.

## Quick start

In a git repository on `main` with a clean checkout (set `git.base_branch` for another branch):

```bash
sakusen daemon install      # run the daemon as a user service, from a shell with claude, tmux and jq on PATH
sakusen init                # writes .sakusen.yml and agent scripts in .sakusen/agents/
cat >> .sakusen.yml <<'EOF'
workflows:
  - name: default
    on_complete: merge
    steps:
      - name: implement
        prompt: "{{task.input}}"
EOF
git add .sakusen.yml .gitignore && git commit -m "Add Sakusen config"
sakusen create "Add a hello.sh script that prints Hello, Sakusen"
sakusen tui                 # watch it run; it shows done once the work lands on main
```

Run `sakusen daemon start` in another terminal instead to keep the daemon in the foreground. In the TUI, `enter` shows a task's info, `c` continues a gated task and `ctrl+h` lists every key.

Next: [Your first task](https://sakusen.cc/start/first-task/) and [Your first workflow](https://sakusen.cc/start/first-workflow/) (a plan, implement and review loop).

## Documentation

[sakusen.cc](https://sakusen.cc) is the source of truth for tutorials, guides, concepts and the full reference:

- [Overview](https://sakusen.cc/concepts/overview/)
- [Tasks and lifecycle](https://sakusen.cc/concepts/tasks-and-lifecycle/)
- [Workflows and steps](https://sakusen.cc/concepts/workflows-and-steps/)
- [Workflow guides](https://sakusen.cc/guides/workflows/): human gates, loops, fanout, dynamic workflows
- Agents: [Claude Code](https://sakusen.cc/guides/agents/claude-code/) (plugins included) and [Codex and Pi](https://sakusen.cc/guides/agents/codex-and-pi/)
- [Merging](https://sakusen.cc/guides/merging/)
- [Tracks](https://sakusen.cc/guides/tracks/) and [Routines](https://sakusen.cc/guides/routines/)
- [Configuration](https://sakusen.cc/reference/config/)
- [CLI](https://sakusen.cc/reference/cli/)
- [MCP tools](https://sakusen.cc/reference/mcp-tools/)
- [Agent environment](https://sakusen.cc/reference/agent-environment/)
- [Files and paths](https://sakusen.cc/reference/files-and-paths/)

## Running supervised (launchd / systemd)

`sakusen daemon start` runs in the foreground. To have the daemon start at login and restart whenever it exits, install it as a user service:

```bash
sakusen daemon install     # write and load the service, then start it
sakusen daemon status      # daemon state plus a "Service:" line
sakusen daemon uninstall   # stop the service and remove it
```

- **macOS:** a LaunchAgent at `~/Library/LaunchAgents/com.bakaface.sakusen.daemon.plist` (`RunAtLoad` and `KeepAlive` true, `ThrottleInterval` 10s, `ExitTimeOut` 60s), loaded with `launchctl bootstrap`.
- **Linux:** a systemd user unit at `~/.config/systemd/user/sakusen.service` (or under `$XDG_CONFIG_HOME`) with `Restart=always`, `RestartSec=10` and `TimeoutStopSec=60`. To keep it running without a login session, run `loginctl enable-linger $USER` yourself; Sakusen never does.

The service's stdout and stderr go to `daemon.log` in the data directory (`~/.config/sakusen/daemon.log`, or under `$XDG_CONFIG_HOME/sakusen/`).

`install` captures `PATH`, `HOME` and, when set, `XDG_CONFIG_HOME` from the invoking shell, so agents find the same tools you have and the CLI and daemon agree on the socket. Re-run `install` after changing `PATH`; reinstalling is safe. The service runs from `$HOME`, so it never sees a project's `.sakusen.yml`. Daemon-wide settings (`max_workers`, `poll_interval`, `tmux:`) belong in the global config (`~/.sakusen.yml`) or the daemon file (`~/.config/sakusen/config.yaml`), and take effect after a daemon restart. While the service is installed, the service manager starts the daemon again after `sakusen daemon stop`; use `sakusen daemon uninstall` to stop it for good.

**The service does not capture secrets.** The service file is plaintext, so API keys and tokens have to come from your environment at run time:

- the agent's `env:` in `.sakusen.yml`, or an agent command or script that reads them (macOS keychain, 1Password CLI, a sourced file);
- macOS: `launchctl setenv NAME value` (per login session);
- Linux: `systemctl --user edit sakusen.service` with an `Environment=` drop-in.

## Contributing

```bash
cargo build --workspace
cargo test -p <crate>                                   # unit tests of the crates you touched
cargo clippy --workspace --all-targets -- -D warnings   # lint
```

`mise run check` runs lint then the unit tests, and `mise run ds` serves the docs site locally. The conformance suite is black-box and CI runs it in full on every pull request that touches code and on every push to `main`; locally run only a targeted selection with `tests/conformance/run.sh --run '<regex>'` against `SAKUSEN_CONFORMANCE_BIN=$PWD/target/debug/sakusen`. See [Contributing](https://sakusen.cc/project/contributing/), [`CLAUDE.md`](CLAUDE.md) and [`tests/conformance/README.md`](tests/conformance/README.md).

To build the binary from a checkout, run `cargo build --release -p sakusen` (binary at `target/release/sakusen`); with [mise](https://mise.jdx.dev), `mise run r` (release) or `mise run b` (debug) builds it and links it as `~/.local/bin/sakusen`.

To load the Claude Code plugins live from a checkout, run `claude --plugin-dir ./claude-code-plugin --plugin-dir ./claude-code-skills-plugin` (`mise run c` does the same with `--dangerously-skip-permissions`).

### Project layout

A Rust workspace (edition 2024):

| Path | Contents |
|---|---|
| `crates/sakusen` | The `sakusen` binary: CLI and composition root |
| `crates/daemon` | Daemon RPC, handlers and actors; the launchd/systemd service |
| `crates/engine` | Workflow engine, merge and notifications |
| `crates/exec` | Agent, runner, git and tmux processes |
| `crates/config` | YAML loading, configuration tiers and the workflow compiler |
| `crates/store` | SQLite storage |
| `crates/client` | Transport, waiter and actions shared by the CLI, TUI and MCP server |
| `crates/tui` | Terminal UI |
| `crates/mcp` | MCP stdio bridge over the shared client |
| `crates/proto` | Wire types for the socket protocol |
| `crates/domain` | Task model, statuses, slugs, and the product name with every path derived from it |
| `tests/conformance/` | Black-box conformance suite run against the built binary |
| `docs/` | The docs site (Astro Starlight) |
| `claude-code-plugin/`, `claude-code-skills-plugin/` | The `sakusen` and `sakusen-skills` Claude Code plugins |

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
