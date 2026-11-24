---
paths:
  - "Cargo.toml"
  - "clippy.toml"
  - "crates/**"
---

# Lints

The lint bans live in `[workspace.lints]` in the workspace `Cargo.toml`, and the test exemptions, `disallowed-types`, `disallowed-methods` and `await-holding-invalid-types` in `clippy.toml`. Those files own the values; read them, never restate them here.

## Rules

- Give every member crate `[lints] workspace = true`, so the workspace bans apply to it.
- Write CLI and TUI output with `write!`/`writeln!` to a passed `&mut dyn Write`, because `print_stdout` bans only the macros and a passed writer is testable.
- Call `std::process::exit` only in `main`, where `clippy::exit` does not fire, so exit codes are decided in one place.
- Write an exception as `#[expect(lint, reason = "…")]` on the narrowest item. Never use `#[allow]`, because `expect` fails once the exception becomes unnecessary.
- There are no standing exceptions to `disallowed_types` or `disallowed_methods` today: no unbounded channel and no `std::process::Command` (the TUI runs `$EDITOR` and tmux through `tokio::process::Command`). Never add an exception class without updating this file first.
- Never relax `unsafe_code = "forbid"`; `forbid` cannot be overridden. It applies to our crates, not dependencies.

## Check

One command lints every target, tests included, and it passes clean:

```sh
cargo clippy --workspace --all-targets -- -D warnings
```

Keep it passing. The `allow-*-in-tests` keys in `clippy.toml` cover test code; when a ban still fires in test support code, fix the call or add a narrow `#[expect]`, never a `-A` flag on the command line.
