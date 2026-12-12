# TUI demo recordings

[vhs](https://github.com/charmbracelet/vhs) tapes that record the Sakusen TUI for the README and the docs site. Each clip runs against a throwaway sandbox whose agents are fake shell scripts, so no model is called and nothing touches the network.

| Tape | Output |
|---|---|
| `tapes/tour.tape` | `docs/public/demo/tour.gif` (the README hero clip) |
| `tapes/radar.tape` | `docs/public/demo/radar.gif` |
| `tapes/task-list.tape` | `docs/public/demo/task-list.gif` |
| `tapes/task-info.tape` | `docs/public/demo/task-info.gif` |
| `tapes/submit.tape` | `docs/public/demo/submit.gif` |

## Prerequisites

- `vhs` (`brew install vhs`), which brings `ttyd` and `ffmpeg`.
- Optional: `gifsicle` (`brew install gifsicle`) to shrink the GIFs.

## Run

```sh
mise run demo-gifs
```

This builds the release binary and renders every clip. To render a subset, name the tapes:

```sh
mise run demo-gifs radar
```

## Sandbox

`setup.sh` builds a fresh sandbox at `/tmp/sakusen-demo` for every clip: its own `HOME`, tmux directory and git repo with the config from `sakusen.yml`. It starts a demo daemon there and seeds five tasks: two `feature` tasks (a parallel review group), one `gated` task that stops at a human step, one `split` task that fans out three child tasks, and one task that fails. `agents/fake-agent.sh` is the agent for every step.

The real `~/.sakusen.yml`, `~/.config/sakusen` and daemon are never read or touched. `run.sh` stops the demo daemon after each clip and on exit; `demo/setup.sh --teardown` does the same by hand.
