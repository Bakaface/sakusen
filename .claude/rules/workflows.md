---
paths:
  - "crates/config/**"
  - "crates/engine/**"
  - "crates/daemon/**"
  - "crates/store/**"
---

# Workflows

- **Snapshot at create.** A task runs the definition stored when it was created (`workflow_versions`, `Task.workflow_version`), with prompt includes expanded and creation pins recorded. Editing `.sakusen.yml` or a prompt file reaches only tasks created afterwards. A task with no stored version falls back to a live lookup by name (`engine::run::task_workflow`); keep that fallback the exception.
- **Agents resolve live.** Agent records are looked up by name in the configuration loaded for each run, never snapshotted, because they carry `env` (possibly secrets) and a fix to an agent command must reach running tasks.
- **Track context is read at each step launch**, so track updates made during a run reach later steps; it is not part of the workflow definition.
- **Submitted YAML follows the named-workflow rules.** A definition submitted with a task (`workflow_yaml`, `config::submitted`) gets every check a named workflow gets, and the same shell keys (`exit_condition.command`, setup commands) are accepted, because the submitting agent can already run shell.
- Merge, hooks and conditions are not workflow constructs: merging is finalization, driven by `on_complete` (`engine::finalize`).
- Strictness on unknown keys follows the held `.sakusen.yml` contract (`config::strict`), not the parser's defaults.
