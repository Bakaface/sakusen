---
paths:
  - "crates/**"
---

# Error text

User-visible error text is a held contract, so keep it in one place and render it one way.

- Keep every held string in the crate's one `messages` module, as a `const` or a small format function, so each crate has one place to review its held text.
- Write library errors as thiserror enums whose `#[error("…")]` text is the held text. Write a wrapped cause into the format string as `prefix: cause`. Never rely on `{:#}` or source-chain rendering, because the rendered text is the contract.
- Carry socket error `message` text verbatim, because daemon text surfaces through held CLI and MCP output.
- **CLI:** render errors in one place in the `sakusen` binary: write `Error: <msg>` once to stderr, then the usage only for a usage error, then exit 1. `wait` exits 2 on timeout. Rebuild clap errors from their kind and context into the held CLI text.
- **MCP:** return a tool failure as an `isError` text result, never a JSON-RPC error. This covers prefixes such as `list routines failed: <err>`, `failed to serialize result: <err>` and `failed to bind arguments: <err>`.
- **`validate`:** the first error is `<abs path>: <err>`. Warnings print as `<path>: <severity>: <message>`, then `<path> is valid`. `validate --workflow` lists every warning and error, then `<file>: <n> error(s)`, joined with `\n`.
- **Cadence errors:** `routine "<name>": invalid cadence "<cadence>": <err>`.
