---
paths:
  - "Cargo.toml"
  - "crates/*/Cargo.toml"
---

# Crate layering

Crate boundaries enforce the layering mechanically, so keep every workspace dependency pointing downward.

- `domain` depends on no workspace crate; `exec` and `proto` depend on none either.
- `config` depends only on `domain`; `store` only on `domain`; `client` only on `domain` and `proto`.
- `engine` links `config`, `domain`, `exec` and `store`; `daemon` adds `engine` and `proto`.
- `tui` and `mcp` link only `client`, `config`, `domain` and `proto`: never `engine`, `store`, `exec` or `daemon`. Clients get wire types from `proto`, and the workflow helpers the TUI needs live in `config` or `domain`.
- Only the `sakusen` binary links `daemon`; it is the composition root.
- Name sanitising and slugs live in `domain`, so `config` and `exec` never import each other.
- Each crate's responsibility is stated in its `lib.rs` doc comment; update that comment when the responsibility moves.
