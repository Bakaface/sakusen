---
paths:
  - "crates/tui/**"
---

# TUI

- Views build their screens as `Vec<Line<'static>>` (`App::render`, `list`, `logs`, `form`, `task_info`). Verify a layout change in a unit test first: render at a fixed width and assert every line's width, then run `tests/conformance/run.sh --tui-layout` against the goldens in `tests/conformance/goldens/tui/`.
- Count width in display cells (`Span::width`, `Line::width`, `chrome::char_width`, `chrome::str_width`). Never use `chars().count()` or `{:<N}` format padding to lay out text that can hold user content, because a CJK or emoji glyph takes two cells. Test layouts with CJK and emoji text.
- Never judge a layout by eye from a screenshot alone.
- Writing a TUI conformance test: read "Writing TUI tests" in `tests/conformance/README.md` first.
