---
paths:
  - "crates/proto/**"
  - "crates/mcp/**"
  - "crates/client/**"
  - "crates/sakusen/**"
---

# JSON and serialization

These rules apply to held output: CLI `--json`, `wait`, `tasks step-context --all`, and MCP tool results. The socket is a free contract: use plain `serde_json` there; these rules do not apply.

## Encoders

Serialize held output only through the three encoders in `proto::json`, because the bytes are the held contract.

| Function | Bytes | Used for |
|---|---|---|
| `cli_json(w, v)` | two-space pretty, trailing `\n` | CLI `--json` and `wait` |
| `mcp_json(v) -> String` | two-space pretty, no trailing newline, one text content item | MCP tool results; failure text `failed to serialize result: <err>` |
| `compact_line(w, v)` | compact, trailing `\n` | `tasks step-context --all`; with `--step`, write the raw text with no newline |

Each wraps `PrettyFormatter::with_indent(b"  ")` or `CompactFormatter` in a formatter that escapes strings like this:

| Input | Output |
|---|---|
| `<`, `>`, `&` | `\u003c`, `\u003e`, `\u0026` (HTML escaping is on) |
| U+2028, U+2029 | `\u2028`, `\u2029` |
| U+0008, U+000C | `\b`, `\f` |
| other control characters | `\u00XX`, lowercase hex |
| `"`, `\`, `\n`, `\r`, `\t` | as serde_json writes them |

## Structure

- Declare fields in the order the held output shows them, and never reorder a held type's fields, because serde emits fields in declaration order.
- Put a `#[serde(flatten)]` field first when an output embeds another record: its fields come first, then the outer fields (the `create_task` result is the task's fields, then `warnings`, always present).
- Omit an optional field when it is empty:

  | Field type | Idiom |
  |---|---|
  | optional value | `Option<T>` + `skip_serializing_if = "Option::is_none"` |
  | string | `skip_serializing_if = "String::is_empty"` |
  | integer | `skip_serializing_if = "is_zero"` helper |
  | bool | `skip_serializing_if = "is_false"` helper |
  | list or map | `skip_serializing_if = "Vec::is_empty"` / `"BTreeMap::is_empty"` |

- Never omit a required timestamp: track `created_at` and `updated_at`, agent `started_at`, task `created_at`, routine `next_fire_at`.
- Emit the task list with the same `TaskInfo` type and snake_case keys whether the daemon is up or down.

## `null`, `[]` or absent

Never emit `null` for a held list.

| Case | Output | Idiom |
|---|---|---|
| always-initialized lists: `wait` `matched` and `tasks`, MCP `list_tasks`, `validate_workflow` `errors` and `warnings`, `agents` | `[]` | plain `Vec<T>` |
| task list, daemon up or down | `[]` when empty | plain `Vec<T>` |
| track lists, `get_task` `lines` | `[]` | plain `Vec<T>` |
| step contexts with no steps | `{}` | plain `BTreeMap` |

## Values

- **Maps:** use only string-keyed `BTreeMap<String, _>`, so keys sort by bytes. Integer keys become strings.
- **Integers:** use `i64` for IDs; `i32`/`u32` serialize identically.
- **Floats:** never put a float in held output. Adding one needs this file updated first, because float text formatting is not pinned.
- **Times** in JSON are RFC3339Nano: `YYYY-MM-DDTHH:MM:SS`, then `.` and the fraction with trailing zeros trimmed (omitted when zero), then `Z` for a zero offset, else `±hh:mm`. Write them with the one `rfc3339nano` helper via `#[serde(serialize_with)]`.
- Times read from the store are UTC, so they end in `Z`. The store returns `jiff::Timestamp`.
- Agent `started_at` carries the daemon's local offset and full nanoseconds: a `jiff::Zoned` in the system zone, through the same format.
- Text times are to the second: local in CLI task and track detail, UTC in retry messages, local offset in routine titles `<name> @ <time>`.
- **Durations** are never JSON fields. Write their text with `domain::duration::format`: `0s`; below one second `ns`, `µs` (U+00B5) or `ms` with a trimmed fraction; otherwise `h`, `m`, `s` with a trimmed fraction (`1m30s`, `2m0s`, `1h0m0s`, `200ms`). They appear only in human-readable text, such as timeout, idle-timeout, retry and loop exit-command messages and the running-agents list.
- **Invalid UTF-8** becomes raw U+FFFD through `String::from_utf8_lossy`; no held contract pins it.
