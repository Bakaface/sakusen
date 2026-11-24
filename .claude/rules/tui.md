---
paths:
  - "crates/tui/**"
---

# TUI

- Views build their screens as `Vec<Line<'static>>` (`App::render`, `list`, `logs`, `form`, `task_info`). Verify a layout change in a unit test first: render at a fixed width and assert every line's width (`wrap.rs` counts width in characters), then run `tests/conformance/run.sh --tui-layout` against the goldens in `tests/conformance/goldens/tui/`.
- Never judge a layout by eye from a screenshot alone.
- Writing a TUI conformance test: read "Writing TUI tests" in `tests/conformance/README.md` first.
