---
title: Install Sakusen
description: Install the sakusen binary, run its daemon as a user service and turn on shell completion.
sidebar:
  order: 1
---

You install the `sakusen` command, start its daemon as a service that runs whenever you are logged in, and turn on tab completion in your shell.

## Before you start

You need these on your `PATH`:

- A Rust toolchain from [rustup](https://rustup.rs), for `cargo`.
- `git`.
- `tmux`.
- `jq`.
- [Claude Code](https://docs.claude.com/en/docs/claude-code), signed in, as the `claude` command.

## 1. Install the binary

Build and install `sakusen` from its repository:

```sh
cargo install --git https://github.com/Bakaface/sakusen sakusen --locked
```

The release build takes a few minutes and ends with:

```text
    Finished `release` profile [optimized] target(s) in 1m 25s
  Installing /Users/you/.cargo/bin/sakusen
   Installed package `sakusen v0.0.0 (https://github.com/Bakaface/sakusen#2cfcbd83)` (executable `sakusen`)
```

## 2. Check the installed version

Run the binary you just installed:

```sh
sakusen version
```

It prints the version stamped into the build, which is `dev` for a build from the repository:

```text
dev
```

## 3. Install the daemon service

Install the daemon as a user service, from the shell whose `PATH` has `claude`, `tmux` and `jq`:

```sh
sakusen daemon install
```

The service starts the daemon when you log in and restarts it whenever it stops; see [Overview](/concepts/overview/) for the daemon's role. It records your current `PATH` for the agents the daemon runs. On macOS it prints:

```text
Installed /Users/you/Library/LaunchAgents/com.bakaface.sakusen.daemon.plist
Logs: /Users/you/.config/sakusen/daemon.log
Secrets are not captured; agents must get them from your environment (see "Running supervised" in the README).
```

[Files and paths](/reference/files-and-paths/#service-definition) lists the service file on Linux.

## 4. Check the daemon

Ask the daemon for its status:

```sh
sakusen daemon status
```

It reports the daemon's PID and the service:

```text
Daemon is running (PID: 48213)
Service: launchd /Users/you/Library/LaunchAgents/com.bakaface.sakusen.daemon.plist (installed, loaded)
```

## 5. Turn on shell completion

Add the completion script to your shell's startup file. Run the line for your shell.

bash:

```sh
echo 'eval "$(sakusen completion bash)"' >> ~/.bashrc
```

zsh:

```sh
echo 'autoload -Uz compinit && compinit && eval "$(sakusen completion zsh)"' >> ~/.zshrc
```

fish:

```sh
echo 'sakusen completion fish | source' >> ~/.config/fish/config.fish
```

Open a new terminal, type `sakusen ` and press Tab: your shell lists the commands. [`sakusen completion`](/reference/cli/completion/) has the syntax.

Next: [Your first task](/start/first-task/).
