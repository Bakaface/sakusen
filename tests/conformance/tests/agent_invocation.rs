#![allow(non_snake_case)]
mod agent_invocation_support;

use agent_invocation_support::*;
use conformance::prelude::*;
use std::fs;

/// Fails a failed step at once instead of retrying it.
const NO_RETRY: &str = "retry: {max_attempts: 0}\n";
const LAST_MESSAGE_WF: &str = "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, summarization_strategy: last_message}\n";

fn stub_yaml(h: &H, workflows: &str) -> String {
    default_yaml("stub", &command_agent("stub", &h.stub_path), workflows)
}

fn probe_yaml(script: &str, workflows: &str) -> String {
    default_yaml("a", &command_agent("a", script), workflows)
}

#[test]
fn TestAGENT_Records_Validation() {
    subtests(
        &[
            Case::new("invalid_mode", ["agents:\n  a: {mode: weird, command: x}\n", AGENT_WF].concat())
                .want(r#"agent "a": invalid mode "weird" (must be "headless" or "tmux")"#),
            Case::new("blank_command", ["agents:\n  a: {command: \"   \"}\n", AGENT_WF].concat())
                .want(r#"agent "a": command is required"#),
            Case::new("resume_on_headless", ["agents:\n  a: {command: x, resume_command: y}\ndefault_agent: a\n", AGENT_WF].concat()),
            Case::new("blank_resume_headless", ["agents:\n  a: {command: x, resume_command: \"  \"}\n", AGENT_WF].concat())
                .want(r#"agent "a": resume_command must not be blank"#),
            Case::new("blank_resume_tmux", ["agents:\n  a: {mode: tmux, command: x, resume_command: \"\\t\"}\n", AGENT_WF].concat())
                .want(r#"agent "a": resume_command must not be blank"#),
            Case::new("chat_log_on_headless", ["agents:\n  a: {mode: headless, command: x, chat_log_command: y}\n", AGENT_WF].concat())
                .want(r#"agent "a": chat_log_command is only valid for tmux-mode agents"#),
            Case::new("slug_not_kebab", ["agents:\n  Bad_Slug: {command: x}\n", AGENT_WF].concat())
                .want(r#"agents: invalid agent slug "Bad_Slug" (must be kebab-case: [a-z0-9-]+)"#),
            Case::new("no_agents_loads", AGENT_WF),
            Case::new("tmux_with_resume_and_chat_log", ["agents:\n  a: {mode: tmux, command: x, resume_command: y, chat_log_command: z}\ndefault_agent: a\n", AGENT_WF].concat()),
        ],
        validate_case,
    );
}

#[test]
fn TestAGENT_Records_EmptyModeIsHeadless() {
    let h = H::new();
    h.write_config(&default_yaml(
        "a",
        &format!("  a:\n    command: {:?}\n", h.stub_path),
        AGENT_WF,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls(&h, "step");
    if calls.len() != 1 || !calls[0].var("SAKUSEN_DONE_DIR").is_empty() {
        errorf!(h, "agent without mode did not run headless: {calls:?}");
    }
    let got = h.tmux_sessions();
    if !got.is_empty() {
        errorf!(h, "headless agent created tmux sessions: {got:?}");
    }
}

#[test]
fn TestAGENT_Tiers_LocalRecordReplacesWhole() {
    let h = H::new();
    h.write_global_config(&format!(
        "agents:\n  shared:\n    command: {0:?}\n    env: {{CONF_GLOBAL_ONLY: g, CONF_BOTH: g}}\n    variants:\n      fast: {{env: {{CONF_FAST: \"1\"}}}}\n  other:\n    command: {0:?}\n    env: {{CONF_FROM: global-other}}\n",
        h.stub_path
    ));
    h.write_config(&default_yaml(
        "other",
        &format!("  shared:\n    command: {:?}\n    env: {{CONF_BOTH: local}}\n", h.stub_path),
        "workflows:\n  - name: w\n    steps:\n      - {name: a, agent: shared, prompt: p}\n      - {name: b, prompt: p}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls_by_step(&h);
    if calls.step("a").var("CONF_BOTH") != "local" {
        errorf!(
            h,
            "local record env CONF_BOTH = {:?}, want local",
            calls.step("a").var("CONF_BOTH")
        );
    }
    if calls.step("a").has("CONF_GLOBAL_ONLY") {
        errorf!(
            h,
            "global env survived a local redefinition: CONF_GLOBAL_ONLY={:?}",
            calls.step("a").var("CONF_GLOBAL_ONLY")
        );
    }
    if calls.step("b").var("CONF_FROM") != "global-other" {
        errorf!(
            h,
            "project default_agent did not resolve a global agent: CONF_FROM={:?}",
            calls.step("b").var("CONF_FROM")
        );
    }
}

#[test]
fn TestAGENT_Tiers_LocalRecordDropsVariants() {
    subtests(
        &[Case::new(
            "variant_of_replaced_parent",
            [
                "agents:\n  a: {command: z}\ndefault_agent: \"a:fast\"\n",
                AGENT_WF,
            ]
            .concat(),
        )
        .global("agents:\n  a:\n    command: x\n    variants:\n      fast: {command: y}\n")
        .want(r#"default_agent: unknown agent "a:fast""#)],
        validate_case,
    );
}

#[test]
fn TestAGENT_Tiers_AliasesMergePerName() {
    let h = H::new();
    h.write_global_config(&format!(
        "agents:\n  one: {{command: {0:?}, env: {{CONF_MARK: one}}}}\n  two: {{command: {0:?}, env: {{CONF_MARK: two}}}}\nagent_aliases:\n  repointed: one\n  kept: one\n",
        h.stub_path
    ));
    h.write_config("agent_aliases:\n  repointed: two\ndefault_agent: kept\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nworkflows:\n  - name: w\n    steps:\n      - {name: a, agent: repointed, prompt: p}\n      - {name: b, agent: kept, prompt: p}\n");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls_by_step(&h);
    if calls.step("a").var("CONF_MARK") != "two" {
        errorf!(
            h,
            "re-pointed alias ran CONF_MARK={:?}, want two",
            calls.step("a").var("CONF_MARK")
        );
    }
    if calls.step("b").var("CONF_MARK") != "one" {
        errorf!(
            h,
            "untouched alias ran CONF_MARK={:?}, want one",
            calls.step("b").var("CONF_MARK")
        );
    }
}

#[test]
fn TestAGENT_Variants_InheritAndOverride() {
    let h = H::new();
    let other = agent_script(
        &h,
        "other.sh",
        r#"echo ran > "$HOME/variant-command"
printf 'variant result\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&default_yaml(
        "\"p:env-only\"",
        &format!(
            "  p:\n    command: {:?}\n    env: {{CONF_PARENT: parent, CONF_SHARED: parent}}\n    variants:\n      env-only: {{env: {{CONF_SHARED: variant, CONF_NEW: variant}}}}\n      own-command: {{command: {other:?}}}\n",
            h.stub_path
        ),
        "workflows:\n  - name: w\n    steps:\n      - {name: a, prompt: p}\n      - {name: b, agent: \"p:own-command\", prompt: p}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let a = agent_calls_by_step(&h).step("a");
    for (k, v) in [
        ("CONF_PARENT", "parent"),
        ("CONF_SHARED", "variant"),
        ("CONF_NEW", "variant"),
        ("SAKUSEN_AGENT", "p:env-only"),
    ] {
        if a.var(k) != v {
            errorf!(h, "{k} = {:?}, want {v:?}", a.var(k));
        }
    }
    if !agent_exists(&format!("{}/variant-command", h.home)) {
        errorf!(h, "variant command override did not run");
    }
}

#[test]
fn TestAGENT_Variants_Validation() {
    subtests(
        &[
            Case::new("invalid_name", ["agents:\n  a:\n    command: x\n    variants:\n      Bad_Name: {env: {K: v}}\n", AGENT_WF].concat())
                .want(r#"agent "a": invalid variant name "Bad_Name" (must be kebab-case: [a-z0-9-]+)"#),
            Case::new("nested", ["agents:\n  a:\n    command: x\n    variants:\n      v:\n        variants:\n          w: {env: {K: v}}\n", AGENT_WF].concat())
                .want(r#"agent "a" variant "v": nested variants are not supported — declare each combination as its own variant of "a""#),
            Case::new("shape_checked_after_inheritance", ["agents:\n  a:\n    mode: tmux\n    command: x\n    chat_log_command: y\n    variants:\n      h: {mode: headless}\n", AGENT_WF].concat())
                .want(r#"agent "a:h": chat_log_command is only valid for tmux-mode agents"#),
            Case::new("inherited_mode_valid", ["agents:\n  a:\n    mode: tmux\n    command: x\n    chat_log_command: y\n    variants:\n      v: {env: {K: v}}\n", AGENT_WF].concat()),
            Case::new("headless_variant_keeps_resume", ["agents:\n  a:\n    mode: tmux\n    command: x\n    resume_command: y\n    variants:\n      h: {mode: headless}\ndefault_agent: \"a:h\"\n", AGENT_WF].concat()),
        ],
        validate_case,
    );
}

const AGENT_MODS_AGENT: &str = r#"agents:
  p:
    command: x
    variants:
      a: {env: {K: "1", A: "1"}}
      b: {env: {K: "2"}}
      same-a: {env: {K: "1"}}
      cmd-a: {command: y}
      cmd-b: {command: z}
      headless: {mode: headless}
  t:
    mode: tmux
    command: x
    variants:
      headless: {mode: headless}
      resumable: {resume_command: r}
      chat-log: {chat_log_command: c}
"#;

fn mods_default(reference: &str) -> String {
    format!("{AGENT_MODS_AGENT}default_agent: {reference:?}\n{AGENT_WF}")
}

fn wf_agent(reference: &str) -> String {
    format!(
        "workflows:\n  - name: w\n    agent: {reference:?}\n    steps:\n      - {{name: s, prompt: p}}\n"
    )
}

fn step_agent(reference: &str) -> String {
    format!(
        "workflows:\n  - name: w\n    steps:\n      - {{name: s, agent: {reference:?}, prompt: p}}\n"
    )
}

fn branch_agent(reference: &str) -> String {
    format!(
        "workflows:\n  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {{name: b, agent: {reference:?}, prompt: p}}\n"
    )
}

#[test]
fn TestAGENT_ComposedRefs_Validation() {
    subtests(
        &[
            Case::new("duplicate_modifier", mods_default("p:a:a"))
                .want(r#"default_agent: agent ref "p:a:a": duplicate modifier "a""#),
            Case::new("unknown_modifier", mods_default("p:a:nope"))
                .want(r#"default_agent: agent ref "p:a:nope": unknown modifier "nope" for agent "p" (declared variants: "#),
            Case::new("conflicting_env", mods_default("p:b:a"))
                .want(r#"default_agent: agent ref "p:a:b": modifiers "a" and "b" both set env K to different values"#),
            Case::new("conflicting_field", mods_default("p:cmd-a:cmd-b"))
                .want(r#"default_agent: agent ref "p:cmd-a:cmd-b": modifiers "cmd-a" and "cmd-b" both set command to different values"#),
            Case::new("identical_values_compose", mods_default("p:a:same-a")),
            Case::new("composed_shape_checked", mods_default("t:headless:chat-log"))
                .want("chat_log_command is only valid for tmux-mode agents"),
            Case::new("composed_headless_resumable", mods_default("t:resumable:headless")),
            Case::new("where_workflow", [AGENT_MODS_AGENT, &wf_agent("p:a:a")].concat())
                .want(r#"workflow "w": agent ref "p:a:a": duplicate modifier "a""#),
            Case::new("where_step", [AGENT_MODS_AGENT, &step_agent("p:a:a")].concat())
                .want(r#"workflow "w" step "s": agent ref "p:a:a": duplicate modifier "a""#),
            Case::new("where_branch", [AGENT_MODS_AGENT, &branch_agent("p:a:a")].concat())
                .want(r#"workflow "w" step "g" branch "b": agent ref "p:a:a": duplicate modifier "a""#),
            Case::new("where_alias", [AGENT_MODS_AGENT, "agent_aliases:\n  al: \"p:a:a\"\n", AGENT_WF].concat())
                .want(r#"agent_aliases: alias "al": agent ref "p:a:a": duplicate modifier "a""#),
        ],
        validate_case,
    );
}

#[test]
fn TestAGENT_ComposedRefs_AnyOrderAndAlias() {
    let h = H::new();
    h.write_config(&format!(
        "agent_aliases:\n  combo: \"p:y:x\"\n{}",
        agent_yaml(
            &format!(
                "  p:\n    command: {:?}\n    variants:\n      x: {{env: {{CONF_X: \"1\"}}}}\n      y: {{env: {{CONF_Y: \"1\"}}}}\n",
                h.stub_path
            ),
            r#"workflows:
  - name: w
    steps:
      - {name: forward, agent: "p:x:y", prompt: p}
      - {name: reversed, agent: "p:y:x", prompt: p}
      - {name: aliased, agent: combo, prompt: p}
"#,
        )
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls_by_step(&h);
    for (step, reference) in [
        ("forward", "p:x:y"),
        ("reversed", "p:y:x"),
        ("aliased", "combo"),
    ] {
        let c = calls.step(step);
        if c.var("CONF_X") != "1" || c.var("CONF_Y") != "1" {
            errorf!(h, "step {step} missing composed env: {:?}", c.env);
        }
        if c.var("SAKUSEN_AGENT") != reference {
            errorf!(
                h,
                "step {step} SAKUSEN_AGENT = {:?}, want {reference:?}",
                c.var("SAKUSEN_AGENT")
            );
        }
    }
}

const ALIAS_BASE: &str = "agents:\n  a:\n    command: x\n    variants:\n      v: {env: {K: v}}\n";

#[test]
fn TestAGENT_Aliases_Validation() {
    subtests(
        &[
            Case::new("colon_in_name", [ALIAS_BASE, "agent_aliases:\n  \"al:x\": a\n", AGENT_WF].concat())
                .want(r#"agent_aliases: invalid alias name "al:x" (must be kebab-case: [a-z0-9-]+)"#),
            Case::new("collides_with_agent", [ALIAS_BASE, "agent_aliases:\n  a: a\n", AGENT_WF].concat())
                .want(r#"agent_aliases: alias "a" collides with an existing agent or variant slug"#),
            Case::new("chained", [ALIAS_BASE, "agent_aliases:\n  one: a\n  two: one\n", AGENT_WF].concat())
                .want(r#"agent_aliases: alias "two" targets alias "one" — alias chains are not supported; point it directly at an agent or variant"#),
            Case::new("unknown_target", [ALIAS_BASE, "agent_aliases:\n  one: nope\n", AGENT_WF].concat())
                .want("agent_aliases: alias \"one\" targets unknown agent \"nope\" (no such slug under `agents:`)"),
            Case::new("variant_target", [ALIAS_BASE, "agent_aliases:\n  one: \"a:v\"\ndefault_agent: one\n", AGENT_WF].concat()),
        ],
        validate_case,
    );
}

const SELECTION_BASE: &str = "agents:\n  a: {command: x}\n";
const NO_SUCH_SLUG: &str = "(no such slug under `agents:`)";

#[test]
fn TestAGENT_Selection_UnknownAgentRejected() {
    subtests(
        &[
            Case::new("default_agent", [SELECTION_BASE, "default_agent: nope\n", AGENT_WF].concat())
                .want(format!(r#"default_agent: unknown agent "nope" {NO_SUCH_SLUG}"#)),
            Case::new("workflow", [SELECTION_BASE, "workflows:\n  - name: w\n    agent: nope\n    steps:\n      - {name: s, prompt: p}\n"].concat())
                .want(format!(r#"workflow "w": unknown agent "nope" {NO_SUCH_SLUG}"#)),
            Case::new("step", [SELECTION_BASE, "workflows:\n  - name: w\n    steps:\n      - {name: s, agent: nope, prompt: p}\n"].concat())
                .want(format!(r#"workflow "w" step "s": unknown agent "nope" {NO_SUCH_SLUG}"#)),
            Case::new("branch", [SELECTION_BASE, "workflows:\n  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: b, agent: nope, prompt: p}\n"].concat())
                .want(format!(r#"workflow "w" step "g" branch "b": unknown agent "nope" {NO_SUCH_SLUG}"#)),
        ],
        validate_case,
    );
}

#[test]
fn TestAGENT_Selection_ImplicitClaudeFailsAtRun() {
    let h = H::new();
    h.write_config(&format!(
        "poll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\n{AGENT_WF}"
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let msg = agent_field(&h, 1, "error_message");
    for want in [
        "step \"s\" failed: ",
        "no agent \"claude\" configured: define it under `agents:`",
    ] {
        if !msg.contains(want) {
            errorf!(h, "error_message missing {want:?}: {msg:?}");
        }
    }
}

#[test]
fn TestAGENT_Selection_WorkflowLevelAgent() {
    let h = H::new();
    let agents = format!(
        "  agent-one: {{command: {0:?}, env: {{CONF_MARK: one}}}}\n  agent-two: {{command: {0:?}, env: {{CONF_MARK: two}}}}\n  agent-three: {{command: {0:?}, env: {{CONF_MARK: three}}}}\n",
        h.stub_path
    );
    h.write_config(&default_yaml(
        "agent-one",
        &agents,
        r#"workflows:
  - name: w
    agent: agent-two
    steps:
      - {name: first, prompt: p}
      - {name: second, agent: agent-three, prompt: p}
"#,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls_by_step(&h);
    if calls.len() != 2 {
        fatalf!(h, "got {} stub steps, want 2: {calls:?}", calls.len());
    }
    let c = calls.step("first");
    if c.var("SAKUSEN_AGENT") != "agent-two" || c.var("CONF_MARK") != "two" {
        errorf!(
            h,
            "first ran under {:?}/{:?}, want workflow agent-two",
            c.var("SAKUSEN_AGENT"),
            c.var("CONF_MARK")
        );
    }
    let c = calls.step("second");
    if c.var("SAKUSEN_AGENT") != "agent-three" || c.var("CONF_MARK") != "three" {
        errorf!(
            h,
            "second ran under {:?}/{:?}, want step agent-three",
            c.var("SAKUSEN_AGENT"),
            c.var("CONF_MARK")
        );
    }
}

#[test]
fn TestAGENT_Selection_MixedAgentsPerStep() {
    let h = H::new();
    h.write_config(&format!(
        r#"default_agent: agent-one
agents:
  agent-one:
    mode: headless
    command: {0:?}
    env: {{CONF_MARK: one, CONF_ONE_ONLY: "1"}}
  agent-two:
    mode: headless
    command: {0:?}
    env: {{CONF_MARK: two}}
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: mixed
    steps:
      - {{name: first, prompt: "First step", summarization_strategy: last_message}}
      - {{name: second, agent: agent-two, prompt: "Second step using: {{{{steps.first.context}}}}"}}
"#,
        h.stub_path
    ));
    h.respond("first", "first-agent-output");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");
    h.assert_merged(1);

    let calls = agent_calls_by_step(&h);
    if calls.len() != 2 {
        fatalf!(h, "got {} stub steps, want 2: {calls:?}", calls.len());
    }
    let c = calls.step("first");
    if c.var("SAKUSEN_AGENT") != "agent-one" || c.var("CONF_MARK") != "one" {
        errorf!(
            h,
            "first ran under {:?}/{:?}",
            c.var("SAKUSEN_AGENT"),
            c.var("CONF_MARK")
        );
    }
    let c = calls.step("second");
    if c.var("SAKUSEN_AGENT") != "agent-two" || c.var("CONF_MARK") != "two" {
        errorf!(
            h,
            "second ran under {:?}/{:?}",
            c.var("SAKUSEN_AGENT"),
            c.var("CONF_MARK")
        );
    }
    if c.has("CONF_ONE_ONLY") {
        errorf!(
            h,
            "agent-one's env carried into agent-two: {:?}",
            c.var("CONF_ONE_ONLY")
        );
    }
    let prompt = h.captured_prompt(1, "second");
    if !prompt.contains("Second step using: first-agent-output") {
        errorf!(h, "second prompt lacks first step's context: {prompt:?}");
    }
}

const ROLES_BASE: &str = "agents:\n  hd: {command: x}\n  tm: {mode: tmux, command: x}\n";
const FANOUT_CHILD: &str =
    "  - name: child\n    agent: tm\n    steps:\n      - {name: cs, prompt: p}\n";

#[test]
fn TestAGENT_HeadlessOnly_Validation() {
    subtests(
        &[
            Case::new("loop_on_tmux", [ROLES_BASE, "workflows:\n  - name: w\n    steps:\n      - {name: s, agent: tm, prompt: p, loop: {goto: s, max_iterations: 2}}\n"].concat())
                .want(r#"workflow "w" step "s": loop steps cannot use a tmux-mode agent"#),
            Case::new("explicit_on_headless", [ROLES_BASE, "workflows:\n  - name: w\n    steps:\n      - {name: s, agent: hd, prompt: p, advance: explicit}\n"].concat())
                .want(r#"workflow "w" step "s": advance: explicit requires a tmux-mode agent"#),
            Case::new("branch_on_tmux", [ROLES_BASE, "workflows:\n  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: b, agent: tm, prompt: p}\n"].concat())
                .want(r#"workflow "w" step "g" branch "b": parallel branches cannot use a tmux-mode agent "tm""#),
            Case::new("fanout_child_tmux", [ROLES_BASE, "workflows:\n  - name: w\n    steps:\n      - {name: p, agent: hd, prompt: p}\n      - {name: f, fanout: {from: p, workflow: child}}\n", FANOUT_CHILD].concat())
                .want(r#"workflow "w" step "f": fanout workflow "child" step "cs" resolves to a tmux-mode agent (fanout children must run headless)"#),
            Case::new("fanout_node_child_tmux", [ROLES_BASE, "workflows:\n  - name: w\n    steps:\n      - {name: f, fanout: {workflow: child, nodes: [{name: n, input: i}]}}\n", FANOUT_CHILD].concat())
                .want(r#"workflow "w" step "f": fanout node "n" workflow "child" step "cs" resolves to a tmux-mode agent (fanout children must run headless)"#),
            Case::new("group_under_tmux_default", [ROLES_BASE, "default_agent: tm\nworkflows:\n  - name: w\n    steps:\n      - name: g\n        parallel:\n          branches:\n            - {name: b, agent: hd, prompt: p}\n"].concat()),
        ],
        validate_case,
    );
}

const MUST_BE_HEADLESS: &str =
    ": must be a headless agent (tmux-mode agents cannot run synchronous passes)";
const UNKNOWN_NOPE: &str = ": unknown agent \"nope\" (no such slug under `agents:`)";

#[test]
fn TestAGENT_SystemRoles_Validation() {
    subtests(
        &[
            Case::new(
                "merge_unknown",
                [ROLES_BASE, "merge_conflicts: {agent: nope}\n", AGENT_WF].concat(),
            )
            .want(format!("merge_conflicts.agent{UNKNOWN_NOPE}")),
            Case::new(
                "merge_tmux",
                [ROLES_BASE, "merge_conflicts: {agent: tm}\n", AGENT_WF].concat(),
            )
            .want(format!("merge_conflicts.agent \"tm\"{MUST_BE_HEADLESS}")),
            Case::new(
                "summarizer_unknown",
                [ROLES_BASE, "summarizer: {agent: nope}\n", AGENT_WF].concat(),
            )
            .want(format!("summarizer.agent{UNKNOWN_NOPE}")),
            Case::new(
                "summarizer_tmux",
                [ROLES_BASE, "summarizer: {agent: tm}\n", AGENT_WF].concat(),
            )
            .want(format!("summarizer.agent \"tm\"{MUST_BE_HEADLESS}")),
            Case::new(
                "slug_unknown",
                [ROLES_BASE, "summarizer: {slug_agent: nope}\n", AGENT_WF].concat(),
            )
            .want(format!("summarizer.slug_agent{UNKNOWN_NOPE}")),
            Case::new(
                "slug_tmux",
                [ROLES_BASE, "summarizer: {slug_agent: tm}\n", AGENT_WF].concat(),
            )
            .want(format!("summarizer.slug_agent \"tm\"{MUST_BE_HEADLESS}")),
        ],
        validate_case,
    );
}

#[test]
fn TestAGENT_Summarizer_AgentContract() {
    let h = H::new();
    let script = agent_script(
        &h,
        "summarizer.sh",
        r#"purpose="$SAKUSEN_PURPOSE"
env | sort > "$HOME/sum-$purpose.env"
pwd > "$HOME/sum-$purpose.cwd"
dirname "$SAKUSEN_PROMPT_FILE" > "$HOME/sum-$purpose.dir"
[ -f "$SAKUSEN_PROMPT_FILE" ] && cp "$SAKUSEN_PROMPT_FILE" "$HOME/sum-$purpose.prompt"
case "$purpose" in
  slug) printf 'generated-slug\n' ;;
  *) printf '  summarized title \n\n' > "$SAKUSEN_RESULT_FILE"
     echo "never-streamed-into-log" ;;
esac
"#,
    );
    h.write_config(&format!(
        "default_agent: stub\nsummarizer: {{agent: sum, slug_agent: sum}}\n{}",
        agent_yaml(
            &(command_agent("stub", &h.stub_path) + &command_agent("sum", &script)),
            AGENT_WF,
        )
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "implement the widget"]);
    agent_wait_status(&h, 1, "completed");

    h.eventually(AGENT_WAIT, "summarizer title applied", || {
        agent_field(&h, 1, "title") == "summarized title"
    });
    let env = agent_read(&h, &format!("{}/sum-title.env", h.home));
    if env.contains("\nSAKUSEN_AGENT=") {
        errorf!(h, "synchronous call exported SAKUSEN_AGENT:\n{env}");
    }
    if !env.contains("SAKUSEN_PURPOSE=title\n") {
        errorf!(h, "synchronous call lacks SAKUSEN_PURPOSE=title:\n{env}");
    }
    let dir = agent_read(&h, &format!("{}/sum-title.dir", h.home));
    let dir = dir.trim();
    if dir.starts_with(&h.project_dir) || dir.contains(".sakusen") {
        errorf!(h, "prompt file not in a scratch directory: {dir}");
    }
    if agent_exists(dir) {
        errorf!(h, "scratch dir {dir} still exists after the call");
    }
    for want in ["/prompt.txt\n", "/result.txt\n"] {
        if !env.contains(want) {
            errorf!(h, "env missing {want:?}:\n{env}");
        }
    }
    let logs = agent_logs(&h, 1);
    if logs.contains("never-streamed-into-log") {
        errorf!(h, "synchronous output reached the task log:\n{logs}");
    }
    let slug = agent_field(&h, 1, "slug");
    if !slug.contains("generated-slug") {
        errorf!(h, "slug = {slug:?}, want stdout-derived generated-slug");
    }
}

#[test]
fn TestAGENT_Summarizer_FailingCallIgnoresResultFile() {
    let h = H::new();
    let script = agent_script(
        &h,
        "fail-summarizer.sh",
        r#"printf 'must be ignored\n' > "$SAKUSEN_RESULT_FILE"
touch "$HOME/summarizer-ran"
exit 7
"#,
    );
    h.write_config(&format!(
        "default_agent: stub\nsummarizer: {{agent: sum}}\n{}",
        agent_yaml(
            &(command_agent("stub", &h.stub_path) + &command_agent("sum", &script)),
            AGENT_WF,
        )
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "fallback title input"]);
    agent_wait_status(&h, 1, "completed");

    h.eventually(AGENT_WAIT, "summarizer ran", || {
        agent_exists(&format!("{}/summarizer-ran", h.home))
    });
    h.consistently(
        Duration::from_secs(1),
        "failed call's result is not applied",
        || agent_field(&h, 1, "title") != "must be ignored",
    );
}

#[test]
fn TestAGENT_Summarizer_BareCommandRemoved() {
    let h = H::new();
    // The removal may surface as a load rejection or as an ignored key, so both
    // count; what must not happen is the bare command running.
    let script = agent_script(
        &h,
        "bare.sh",
        "touch \"$HOME/bare-ran\"\ncat > /dev/null\necho \"bare title\"\n",
    );
    h.write_config(&format!(
        "default_agent: stub\nsummarizer: {{command: {script:?}}}\n{}",
        agent_yaml(&command_agent("stub", &h.stub_path), AGENT_WF)
    ));
    if h.sakusen(&["validate"]).code != 0 {
        return;
    }
    h.start_daemon();
    h.must_sakusen(&["create", "bare command input"]);
    agent_wait_status(&h, 1, "completed");
    h.consistently(
        Duration::from_secs(1),
        "bare summarizer command not run",
        || !agent_exists(&format!("{}/bare-ran", h.home)),
    );
}

#[test]
fn TestAGENT_Spawn_StartsInWorkdirKeepsFilesAtRoot() {
    let h = H::new();
    h.write_config(&stub_yaml(
        &h,
        r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
      - name: g
        parallel:
          branches:
            - {name: b1, prompt: p}
"#,
    ));
    h.write_file("sub/dir/.keep", "");
    h.must_git(&["add", "sub/dir/.keep"]);
    h.must_git(&["commit", "-m", "subdir"]);
    h.start_daemon();
    agent_create(&h, &["--workdir", "sub/dir"]);
    agent_wait_status(&h, 1, "completed");

    let wt = agent_worktree(&h, 1);
    let calls = agent_calls_by_step(&h);
    for step in ["s", "b1"] {
        let c = calls.step(step);
        let want = format!("{wt}/sub/dir");
        if c.cwd != want {
            errorf!(h, "{step} CWD = {:?}, want {want:?}", c.cwd);
        }
        if c.var("SAKUSEN_WORKTREE") != wt {
            errorf!(
                h,
                "{step} SAKUSEN_WORKTREE = {:?}, want root {wt:?}",
                c.var("SAKUSEN_WORKTREE")
            );
        }
        if !c
            .var("SAKUSEN_PROMPT_FILE")
            .starts_with(&format!("{wt}/.sakusen/"))
        {
            errorf!(
                h,
                "{step} prompt file not under checkout root: {:?}",
                c.var("SAKUSEN_PROMPT_FILE")
            );
        }
    }
    if !agent_exists(&format!("{wt}/.sakusen-output.log")) {
        errorf!(h, "raw output capture missing at checkout root");
    }
}

#[test]
fn TestAGENT_Spawn_NoWorkdirStartsAtCheckoutRoot() {
    let h = H::new();
    h.write_config(&stub_yaml(&h, AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let wt = agent_worktree(&h, 1);
    let got = agent_calls_by_step(&h).step("s").cwd;
    if got != wt {
        errorf!(h, "CWD = {got:?}, want checkout root {wt:?}");
    }
}

#[test]
fn TestAGENT_Spawn_InvalidWorkdirFails() {
    subtests(
        &[
            ("headless_missing", "headless", "nope", "workdir \"nope\": "),
            ("headless_file", "headless", "afile", "workdir \"afile\": "),
            ("tmux_missing", "tmux", "nope", "workdir \"nope\": "),
        ],
        |&(_name, mode, workdir, want)| {
            let h = H::new();
            h.write_config(&default_yaml(
                "stub",
                &format!("  stub: {{mode: {mode}, command: {:?}}}\n", h.stub_path),
                AGENT_WF,
            ));
            h.write_file("afile", "x");
            h.must_git(&["add", "afile"]);
            h.must_git(&["commit", "-m", "a file"]);
            h.start_daemon();
            agent_create(&h, &["--workdir", workdir]);
            agent_wait_status(&h, 1, "failed");

            let msg = agent_field(&h, 1, "error_message");
            let suffix = if workdir == "afile" {
                "is not a directory"
            } else {
                "does not exist"
            };
            if !msg.contains(want) || !msg.contains(suffix) {
                errorf!(h, "error_message = {msg:?}, want {want:?} and {suffix:?}");
            }
            let calls = h.stub_calls("step");
            if !calls.is_empty() {
                errorf!(h, "agent started despite invalid workdir: {calls:?}");
            }
        },
    );
}

#[test]
fn TestAGENT_Prompt_OnlyThroughFile() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"cat > "$HOME/stdin"
echo "$#" > "$HOME/argc"
cp "$SAKUSEN_PROMPT_FILE" "$HOME/prompt"
printf 'ok\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&probe_yaml(
        &script,
        "workflows:\n  - name: w\n    steps:\n      - {name: my-step, prompt: \"Resolved {{task.title}}\"}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let got = agent_read(&h, &format!("{}/prompt", h.home));
    if got != "Resolved agent task" {
        errorf!(h, "prompt file = {got:?}");
    }
    let got = agent_read(&h, &format!("{}/stdin", h.home));
    if !got.is_empty() {
        errorf!(h, "agent received stdin {got:?}");
    }
    let got = agent_read(&h, &format!("{}/argc", h.home));
    if got.trim() != "0" {
        errorf!(h, "agent received {} arguments", got.trim());
    }
    let wt = agent_worktree(&h, 1);
    let got = agent_read(&h, &format!("{wt}/.sakusen/step-prompt-my-step.txt"));
    if got != "Resolved agent task" {
        errorf!(h, "step-prompt-my-step.txt = {got:?}");
    }
}

#[test]
fn TestAGENT_Prompt_EmptyYieldsEmptyFile() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"if [ "$SAKUSEN_STEP" = second ]; then
  wc -c < "$SAKUSEN_PROMPT_FILE" | tr -d ' ' > "$HOME/size"
fi
printf 'ok\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&probe_yaml(
        &script,
        r#"workflows:
  - name: w
    steps:
      - {name: first, prompt: p, summarization_strategy: none}
      - {name: second, prompt: "{{steps.first.context}}"}
"#,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let got = agent_read(&h, &format!("{}/size", h.home));
    if got.trim() != "0" {
        errorf!(h, "empty prompt file size = {:?}, want 0", got.trim());
    }
}

#[test]
fn TestAGENT_Prompt_RewrittenOnEverySpawn() {
    let h = H::new();
    h.write_config(&stub_yaml(&h, &[NO_RETRY, AGENT_WF].concat()));
    h.hook(
        "s",
        r#"if [ ! -f "$HOME/first-done" ]; then
  touch "$HOME/first-done"
  echo tampered > "$SAKUSEN_PROMPT_FILE"
  exit 1
fi
"#,
    );
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");
    h.must_sakusen(&["retry", "1"]);
    agent_wait_status(&h, 1, "completed");

    let got = h.captured_prompt(1, "s");
    if got != "p" {
        errorf!(h, "prompt after retry = {got:?}, want rewritten \"p\"");
    }
}

#[test]
fn TestAGENT_Prompt_ParallelBranchFiles() {
    let h = H::new();
    h.write_config(&stub_yaml(
        &h,
        r#"workflows:
  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: shared-a, prompt: alpha}
            - {name: shared-b, prompt: beta}
"#,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let wt = agent_worktree(&h, 1);
    for (branch, want) in [("shared-a", "alpha"), ("shared-b", "beta")] {
        let got = agent_read(&h, &format!("{wt}/.sakusen/step-prompt-{branch}.txt"));
        if got != want {
            errorf!(h, "step-prompt-{branch}.txt = {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestAGENT_Prompt_IsolatedBranchUsesOwnWorktree() {
    let h = H::new();
    h.write_config(&stub_yaml(
        &h,
        r#"workflows:
  - name: w
    steps:
      - name: g
        parallel:
          isolation: worktree
          branches:
            - {name: iso, prompt: alpha}
"#,
    ));
    h.hook("iso", "echo \"branch output\" > branch.txt\n");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let wt = agent_worktree(&h, 1);
    let call = agent_calls_by_step(&h).step("iso");
    let prefix = format!("{wt}-iso/.sakusen/");
    if !call.var("SAKUSEN_PROMPT_FILE").starts_with(&prefix) {
        errorf!(
            h,
            "isolated branch prompt file = {:?}, want under {prefix:?}",
            call.var("SAKUSEN_PROMPT_FILE")
        );
    }
}

#[test]
fn TestAGENT_Log_RegionAndPromptEcho() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"printf 'streamed line   \t\n'
printf '\n'
printf 'second streamed\n'
printf 'ok\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&probe_yaml(
        &script,
        "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: \"echoed prompt body\"}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let logs = agent_logs(&h, 1);
    let mut at = 0;
    for want in [
        "=== Step: s (task #1) ===",
        "Prompt:",
        "echoed prompt body",
        "streamed line",
        "second streamed",
        "=== Step s finished (exit=0) ===",
    ] {
        match logs[at..].find(want) {
            Some(i) => at += i + want.len(),
            None => fatalf!(h, "logs missing {want:?} after offset {at}:\n{logs}"),
        }
    }
    for line in logs.split('\n') {
        if line.contains("streamed line") && !line.ends_with("] streamed line") {
            errorf!(
                h,
                "forwarded line not timestamped and right-trimmed: {line:?}"
            );
        }
    }
    if logs.contains("] \n") {
        errorf!(h, "blank stdout line forwarded to the task log:\n{logs}");
    }
}

#[test]
fn TestAGENT_Log_LoopIterationHeader() {
    let h = H::new();
    h.write_config(&stub_yaml(
        &h,
        "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, loop: {goto: s, max_iterations: 2}}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let logs = agent_logs(&h, 1);
    for want in [
        "=== Step: s (task #1) ===",
        "=== Step: s (task #1) [iteration 1] ===",
    ] {
        if !logs.contains(want) {
            errorf!(h, "logs missing {want:?}:\n{logs}");
        }
    }
}

#[test]
fn TestAGENT_Result_FileTrimmedAndBeatsStdout() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"printf '\n  file answer \n\n' > "$SAKUSEN_RESULT_FILE"
echo "stdout decoy"
"#,
    );
    h.write_config(&probe_yaml(&script, LAST_MESSAGE_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let got = h.step_context(1, "s");
    if got != "file answer" {
        errorf!(h, "step context = {got:?}, want trimmed file content");
    }
}

#[test]
fn TestAGENT_Result_StdoutFallback() {
    subtests(
        &[
            ("missing", ""),
            ("blank", r#"printf '  \n\t\n' > "$SAKUSEN_RESULT_FILE""#),
        ],
        |&(_name, writer)| {
            let h = H::new();
            let script = agent_script(
                &h,
                "probe.sh",
                &format!(
                    "{writer}\necho \"stdout-only-fallback-line\"\necho \"stderr-noise\" >&2\n"
                ),
            );
            h.write_config(&probe_yaml(&script, LAST_MESSAGE_WF));
            h.start_daemon();
            agent_create(&h, &[]);
            agent_wait_status(&h, 1, "completed");

            let got = h.step_context(1, "s");
            if got != "stdout-only-fallback-line" {
                errorf!(h, "step context = {got:?}, want stdout line without stderr");
            }
        },
    );
}

#[test]
fn TestAGENT_Result_StdoutTailIsLast50Lines() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        "for i in $(seq 1 60); do echo \"tail-line-$i\"; done\n",
    );
    h.write_config(&probe_yaml(&script, LAST_MESSAGE_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let got = h.step_context(1, "s");
    let lines: Vec<&str> = got.split('\n').collect();
    if lines.len() != 50 || lines[0] != "tail-line-11" || lines[49] != "tail-line-60" {
        errorf!(
            h,
            "tail = {} lines, first {:?}, last {:?}",
            lines.len(),
            lines[0],
            lines[lines.len() - 1]
        );
    }
}

#[test]
fn TestAGENT_Result_TailKeepsBlankLines() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        "echo \"evicted-by-blanks\"\nfor i in $(seq 1 49); do echo; done\necho \"kept-last\"\n",
    );
    h.write_config(&probe_yaml(&script, LAST_MESSAGE_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let got = h.step_context(1, "s");
    if got.contains("evicted-by-blanks") || !got.contains("kept-last") {
        errorf!(
            h,
            "context = {got:?}, want blank lines to occupy the 50-line window"
        );
    }
}

#[test]
fn TestAGENT_Result_StaleFileRemovedBeforeSpawn() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"if [ ! -f "$HOME/first-done" ]; then
  touch "$HOME/first-done"
  printf 'stale result\n' > "$SAKUSEN_RESULT_FILE"
  exit 1
fi
echo "fresh stdout"
"#,
    );
    h.write_config(&probe_yaml(&script, &[NO_RETRY, LAST_MESSAGE_WF].concat()));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");
    h.must_sakusen(&["retry", "1"]);
    agent_wait_status(&h, 1, "completed");

    let got = h.step_context(1, "s");
    if got != "fresh stdout" {
        errorf!(h, "step context = {got:?}, want the retry's own output");
    }
}

#[test]
fn TestAGENT_Result_RawCaptureVerbatim() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"printf 'kept stdout   \n\nafter blank\n'
echo "kept stderr" >&2
printf 'ok\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&probe_yaml(&script, AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let wt = agent_worktree(&h, 1);
    let raw = agent_read(&h, &format!("{wt}/.sakusen-output.log"));
    if !raw.contains("kept stderr\n") {
        errorf!(h, "raw capture missing stderr line: {raw:?}");
    }
    // The two streams interleave at line boundaries in no fixed order.
    let stdout_only = raw.replacen("kept stderr\n", "", 1);
    if !stdout_only.contains("kept stdout   \n\nafter blank\n") {
        errorf!(h, "raw capture missing stdout block: {raw:?}");
    }
    let got = agent_read(&h, &format!("{wt}/.sakusen/step-result-s.txt"));
    if got != "ok\n" {
        errorf!(h, "result file at step-result-s.txt = {got:?}");
    }
}

#[test]
fn TestAGENT_LongLine_KeepsLaterOutput() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"head -c 1100000 /dev/zero | tr '\0' 'x'
echo
echo "after-long-line"
"#,
    );
    h.write_config(&probe_yaml(
        &script,
        "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, timeout: 10s, summarization_strategy: last_message}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    h.eventually(AGENT_WAIT, "task finished", || {
        let status = agent_field(&h, 1, "status");
        status == "completed" || status == "failed"
    });

    let got = h.step_context(1, "s");
    if !got.contains("after-long-line") {
        errorf!(
            h,
            "output after an over-long line was lost: context has {} bytes",
            got.len()
        );
    }
}

#[test]
fn TestAGENT_Env_ContractWinsAndValuesLiteral() {
    let h = H::with_env([("CONF_DAEMON", "from-daemon")]);
    h.write_config(&default_yaml(
        "a",
        &format!(
            "  a:\n    command: {:?}\n    env:\n      SAKUSEN_STEP: masked\n      CONF_LITERAL: \"$HOME and `date` 'q'\"\n",
            h.stub_path
        ),
        AGENT_WF,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let c = agent_calls_by_step(&h).step("s");
    if c.step != "s" {
        errorf!(h, "SAKUSEN_STEP overridden by record env: {c:?}");
    }
    if c.var("CONF_LITERAL") != "$HOME and `date` 'q'" {
        errorf!(h, "env value not literal: {:?}", c.var("CONF_LITERAL"));
    }
    if c.var("CONF_DAEMON") != "from-daemon" {
        errorf!(
            h,
            "headless spawn did not inherit daemon env: CONF_DAEMON={:?}",
            c.var("CONF_DAEMON")
        );
    }
}

#[test]
fn TestAGENT_Env_ClaudeCodeStrippedOnHeadlessOnly() {
    let h = H::with_env([("CLAUDECODE", "inherited")]);
    let script = agent_script(
        &h,
        "probe.sh",
        r#"echo "${CLAUDECODE-unset}" > "$HOME/claudecode-$SAKUSEN_STEP"
printf 'ok\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    let sum = agent_script(
        &h,
        "summarizer.sh",
        r#"echo "${CLAUDECODE-unset}" > "$HOME/claudecode-summarizer"
printf 'title\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    let tmux_script = agent_script(
        &h,
        "tmux.sh",
        r#"echo "${CLAUDECODE-unset}" > "$HOME/claudecode-$SAKUSEN_STEP"
touch "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-1.json"
exec sleep 120
"#,
    );
    h.write_config(&format!(
        "default_agent: a\nsummarizer: {{agent: sum}}\n{}",
        agent_yaml(
            &format!(
                "  a: {{command: {script:?}, env: {{CLAUDECODE: record}}}}\n  sum: {{command: {sum:?}, env: {{CLAUDECODE: record}}}}\n  tm: {{mode: tmux, command: {tmux_script:?}, env: {{CLAUDECODE: record}}}}\n"
            ),
            r#"workflows:
  - name: w
    steps:
      - {name: headless, prompt: p}
      - {name: tmux-step, agent: tm, prompt: p}
"#,
        )
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "summarize me"]);
    agent_wait_status(&h, 1, "completed");

    for (name, want) in [
        ("headless", "unset"),
        ("tmux-step", "record"),
        ("summarizer", "record"),
    ] {
        let path = format!("{}/claudecode-{name}", h.home);
        let mut got = String::new();
        h.eventually(
            AGENT_WAIT,
            &format!("claudecode probe {name}"),
            || match fs::read_to_string(&path) {
                Ok(data) => {
                    got = data.trim().to_string();
                    true
                }
                Err(_) => false,
            },
        );
        if got != want {
            errorf!(h, "CLAUDECODE in {name} = {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestAGENT_Env_ParallelBranchSeesBranchNameAsStep() {
    let h = H::new();
    h.write_config(&stub_yaml(
        &h,
        r#"workflows:
  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: branch-one, prompt: p}
"#,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls_by_step(&h);
    if !calls.contains("branch-one") || calls.step("branch-one").var("SAKUSEN_STEP") != "branch-one"
    {
        errorf!(h, "branch spawn did not see its branch name: {calls:?}");
    }
}

#[test]
fn TestAGENT_Outcome_NonZeroExitFailsAndDiscardsResult() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"printf 'discard me\n' > "$SAKUSEN_RESULT_FILE"
echo "last output line"
exit 3
"#,
    );
    h.write_config(&probe_yaml(&script, &[NO_RETRY, LAST_MESSAGE_WF].concat()));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let msg = agent_field(&h, 1, "error_message");
    if !msg.starts_with("step \"s\" exited with code 3") || !msg.contains("last output line") {
        errorf!(h, "error_message = {msg:?}");
    }
    let steps = agent_steps(&h, 1);
    let got = &steps["s"]["context"];
    if !got.is_null() && got != "" {
        errorf!(h, "result of failing step recorded: {got}");
    }
    h.consistently(
        Duration::from_millis(500),
        "failed task is not retried automatically",
        || agent_field(&h, 1, "status") == "failed",
    );
}

#[test]
fn TestAGENT_Outcome_SignalReportsMinusOne() {
    let h = H::new();
    h.write_config(&default_yaml(
        "a",
        "  a: {command: 'kill -9 $$'}\n",
        &[NO_RETRY, AGENT_WF].concat(),
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let msg = agent_field(&h, 1, "error_message");
    if !msg.starts_with("step \"s\" exited with code -1") {
        errorf!(h, "error_message = {msg:?}");
    }
}

#[test]
fn TestAGENT_Outcome_SuccessfulRunCompletes() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.respond("implementing", "done text");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");
    h.assert_merged(1);
}

#[test]
fn TestAGENT_EmptyOutput_NoChangesFails() {
    let h = H::new();
    let script = agent_script(&h, "probe.sh", "git commit -q --allow-empty -m \"empty\"\n");
    h.write_config(&probe_yaml(&script, AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let want = "step \"s\" exited successfully but produced no output or code changes";
    let msg = agent_field(&h, 1, "error_message");
    if !msg.contains(want) {
        errorf!(h, "error_message = {msg:?}, want {want:?}");
    }
}

#[test]
fn TestAGENT_EmptyOutput_ChangesSucceedWithNoContext() {
    let h = H::new();
    let script = agent_script(&h, "probe.sh", "echo content > new-file.txt\n");
    h.write_config(&probe_yaml(&script, LAST_MESSAGE_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let steps = agent_steps(&h, 1);
    let got = steps["s"]["context"].as_str().unwrap_or("");
    if !got.is_empty() {
        errorf!(h, "context = {got:?}, want empty");
    }
}

#[test]
fn TestAGENT_EmptyOutput_UnignoredSakusenFilesCountAsChanges() {
    let h = H::new();
    let script = agent_script(&h, "probe.sh", "git commit -q --allow-empty -m \"empty\"\n");
    h.must_git(&["rm", "-q", ".gitignore"]);
    h.must_git(&["commit", "-qm", "track sakusen dir"]);
    h.write_config(&probe_yaml(&script, AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");
}

#[test]
fn TestAGENT_EmptyOutput_ComparesAgainstBranchPoint() {
    let h = H::new();
    h.write_config(&default_yaml("a", "  a: {command: 'true'}\n", AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    h.eventually(AGENT_WAIT, "task finished", || {
        let status = agent_field(&h, 1, "status");
        status == "completed" || status == "failed"
    });

    let status = agent_field(&h, 1, "status");
    if status != "failed" {
        errorf!(
            h,
            "no-op agent on a fresh branch: status {status:?}, want failed"
        );
    }
}

#[test]
fn TestAGENT_Timeout_FailsWithDeadlineMessage() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"printf 'too late\n' > "$SAKUSEN_RESULT_FILE"
exec sleep 60
"#,
    );
    // Retries are off so the first timeout fails the task.
    h.write_config(&probe_yaml(
        &script,
        "retry:\n  max_attempts: 0\nworkflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, timeout: 1s, summarization_strategy: last_message}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let msg = agent_field(&h, 1, "error_message");
    let want = "step \"s\" failed: step timed out after 1s: context deadline exceeded; giving up after 1 attempts";
    if msg != want {
        errorf!(h, "error_message = {msg:?}, want {want:?}");
    }
    let logs = agent_logs(&h, 1);
    if logs.contains("finished (exit=") {
        errorf!(h, "footer written on timeout:\n{logs}");
    }
    let steps = agent_steps(&h, 1);
    let got = &steps["s"]["context"];
    if !got.is_null() && got != "" {
        errorf!(h, "timed-out step recorded a result: {got}");
    }
}

#[test]
fn TestAGENT_Timeout_UnresolvablePromptFails() {
    let h = H::new();
    h.write_file(".sakusen/prompts/shared.md", "shared body");
    h.write_config(&stub_yaml(
        &h,
        r#"workflows:
  - name: w
    steps:
      - {name: first, prompt: p}
      - {name: second, prompt: "{{prompt.shared}}"}
"#,
    ));
    h.hook(
        "first",
        "rm \"$SAKUSEN_PROJECT_PATH/.sakusen/prompts/shared.md\"\n",
    );
    h.start_daemon();
    agent_create(&h, &[]);
    // The deleted include breaks CLI config loading, so read through the
    // daemon-backed MCP surface.
    let mcp = h.mcp();
    let mut msg = String::new();
    h.eventually(AGENT_WAIT, "task failed", || {
        let (text, is_err) = mcp.must_call("get_task", json!({"task_id": 1}));
        if is_err {
            fatalf!(h, "get_task: {text}");
        }
        let resp: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => fatalf!(h, "decode get_task: {e}"),
        };
        msg = resp["task"]["error_message"]
            .as_str()
            .unwrap_or("")
            .to_string();
        resp["task"]["status"] == "failed"
    });
    if !msg.contains("step \"second\": prompt: ") {
        errorf!(h, "error_message = {msg:?}");
    }
}

#[test]
fn TestAGENT_Parallel_BranchOutcomeReasons() {
    let h = H::new();
    h.write_config(&stub_yaml(
        &h,
        r#"workflows:
  - name: w
    steps:
      - name: g
        parallel:
          require: 1
          branches:
            - {name: good, prompt: p}
            - {name: exits, prompt: p}
            - {name: slow, prompt: p, timeout: 1s}
"#,
    ));
    h.respond("good", "good result");
    h.hook("exits", "exit 4\n");
    h.hook("slow", "exec sleep 60\n");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let aggregate = h.step_context(1, "g");
    for want in [
        "good result",
        "(failed: exit 4)",
        "(failed: timed out after 1s)",
    ] {
        if !aggregate.contains(want) {
            errorf!(h, "aggregate missing {want:?}:\n{aggregate}");
        }
    }
    let steps = agent_steps(&h, 1);
    for (name, want) in [
        ("exits", "failed"),
        ("slow", "failed"),
        ("good", "completed"),
    ] {
        let got = steps[name]["status"].as_str().unwrap_or("");
        if got != want {
            errorf!(h, "branch {name} status = {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestAGENT_Parallel_BranchSkipsOutputCheck() {
    let h = H::new();
    h.write_config(&default_yaml(
        "a",
        "  a: {command: 'true'}\n",
        r#"workflows:
  - name: w
    steps:
      - name: g
        parallel:
          branches:
            - {name: silent, prompt: p}
"#,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");
}

fn agent_conflict_hook(step: &str) -> String {
    format!(
        r#"printf task > conflict.txt
root="$SAKUSEN_PROJECT_PATH"
printf main > "$root/conflict.txt"
git -C "$root" add conflict.txt
git -C "$root" commit -qm "main side"
{step}"#
    )
}

fn merge_config(agents: &str) -> String {
    format!(
        "default_agent: stub\nagents:\n{agents}poll_interval: 100ms\ngit:\n  base_branch: main\non_complete: merge\nworkflows:\n  - name: w\n    steps:\n      - {{name: s, prompt: p}}\n"
    )
}

#[test]
fn TestAGENT_MergeConflict_ResolverInvocation() {
    let h = H::new();
    let agents = format!(
        "  stub: {{command: {0:?}}}\n  resolver: {{command: {0:?}, env: {{CONF_MARK: resolver}}}}\nmerge_conflicts: {{agent: resolver}}\n",
        h.stub_path
    );
    h.write_config(&merge_config(&agents));
    h.hook("s", &agent_conflict_hook(""));
    h.hook(
        "resolve-conflicts",
        "printf merged > conflict.txt\ngit add conflict.txt\n",
    );
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls(&h, "merge_conflict");
    if calls.len() != 1 {
        fatalf!(h, "resolver calls = {}, want 1: {calls:?}", calls.len());
    }
    let c = &calls[0];
    if c.step != "resolve-conflicts"
        || c.var("SAKUSEN_AGENT") != "resolver"
        || c.var("CONF_MARK") != "resolver"
    {
        errorf!(
            h,
            "resolver env: step={:?} agent={:?} mark={:?}",
            c.step,
            c.var("SAKUSEN_AGENT"),
            c.var("CONF_MARK")
        );
    }
    let got = h.must_git(&["show", "main:conflict.txt"]);
    if got.trim() != "merged" {
        errorf!(h, "main:conflict.txt = {:?}, want merged", got.trim());
    }
}

#[test]
fn TestAGENT_MergeConflict_NonZeroExitFails() {
    let h = H::new();
    h.write_config(&merge_config(&command_agent("stub", &h.stub_path)));
    h.hook("s", &agent_conflict_hook(""));
    h.hook("resolve-conflicts", "exit 5\n");
    h.start_daemon();
    agent_create(&h, &[]);
    h.eventually(AGENT_WAIT, "merge failed", || {
        agent_field(&h, 1, "status") == "merge-failed"
    });

    let msg = agent_field(&h, 1, "error_message");
    if !msg.contains("conflict resolution exited with code 5") {
        errorf!(h, "error_message = {msg:?}");
    }
}

#[test]
fn TestAGENT_MergeConflict_TmuxFallthroughNeedsHeadlessClaude() {
    let h = H::new();
    h.write_config(&merge_config(&tmux_agent("stub", &h.stub_path)));
    h.hook(
        "s",
        &agent_conflict_hook(
            "touch \"$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-1.json\"\nexec sleep 120\n",
        ),
    );
    h.start_daemon();
    agent_create(&h, &[]);
    h.eventually(AGENT_WAIT, "merge failed", || {
        agent_field(&h, 1, "status") == "merge-failed"
    });

    let msg = agent_field(&h, 1, "error_message");
    for want in [
        "failed to resolve merge conflicts: ",
        "workflow agent \"stub\" is tmux-mode and no headless \"claude\" agent is configured",
    ] {
        if !msg.contains(want) {
            errorf!(h, "error_message missing {want:?}: {msg:?}");
        }
    }
}

#[test]
fn TestAGENT_Outcome_FailureCascadesToBlockedTasks() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        "while [ ! -f \"$HOME/release\" ]; do sleep 0.05; done\nexit 2\n",
    );
    h.write_config(&probe_yaml(&script, &[NO_RETRY, AGENT_WF].concat()));
    h.start_daemon();
    agent_create(&h, &[]);
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "blocked input", "title": "blocked", "workflow": "w", "blocked_by": [1]}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    h.write_file(&format!("{}/release", h.home), "");

    agent_wait_status(&h, 1, "failed");
    agent_wait_status(&h, 2, "failed");
    let msg = agent_field(&h, 1, "error_message");
    if !msg.contains("step \"s\" exited with code 2") {
        errorf!(h, "error_message = {msg:?}");
    }
}

const CONTINUATION_PROMPT: &str = "The previous run of this step was interrupted before it finished.
Continue the step from where you left off.
First check the current state of the worktree (git status, git diff), since some of your earlier changes may already be in place.
Earlier changes may also already be committed in wip(sakusen) checkpoint commits at HEAD, so check git log and git show too.
Finish with the step's final result exactly as originally instructed.";

const TRANSIENT_ERROR: &str =
    r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;

/// One run of the resumable agent: which of its two commands ran (from argv),
/// the session id it saw and its prompt.
#[derive(Debug)]
struct SessionRun {
    command: String,
    session: String,
    prompt: String,
}

fn session_dir(h: &H) -> String {
    format!("{}/sessions", h.root)
}

/// Writes an agent script that records each run's argv, `SAKUSEN_SESSION_ID`
/// and prompt, then runs `behaviour` with the 1-based run number in `$n`, then
/// delegates to the stub. `command` passes `fresh` and `resume_command` passes
/// `resume`.
fn session_agent(h: &H, behaviour: &str) -> String {
    agent_script(
        h,
        "resumable.sh",
        &format!(
            r#"dir={dir:?}
mkdir -p "$dir"
n=$(( $(cat "$dir/count" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$dir/count"
cp "$SAKUSEN_PROMPT_FILE" "$dir/prompt-$n"
printf '%s\t%s\n' "$*" "${{SAKUSEN_SESSION_ID-unset}}" > "$dir/run-$n.tmp"
mv "$dir/run-$n.tmp" "$dir/run-$n"
{behaviour}
exec {stub:?}
"#,
            dir = session_dir(h),
            stub = h.stub_path,
        ),
    )
}

/// A project whose default agent is the resumable script, with a 1 s retry
/// backoff. `extra` is inserted before the workflows.
fn session_yaml(script: &str, extra: &str, workflows: &str) -> String {
    format!(
        "default_agent: r\nagents:\n  r:\n    command: \"'{script}' fresh\"\n    resume_command: \"'{script}' resume\"\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: none\nretry:\n  backoff_min: 1s\n  backoff_max: 1s\n{extra}{workflows}"
    )
}

fn session_runs(h: &H) -> Vec<SessionRun> {
    let dir = session_dir(h);
    let mut runs = Vec::new();
    for n in 1.. {
        let Ok(line) = fs::read_to_string(format!("{dir}/run-{n}")) else {
            break;
        };
        let (command, session) = line.trim_end().split_once('\t').unwrap_or((&line, ""));
        runs.push(SessionRun {
            command: command.to_string(),
            session: session.to_string(),
            prompt: fs::read_to_string(format!("{dir}/prompt-{n}")).unwrap_or_default(),
        });
    }
    runs
}

fn await_session_runs(h: &H, n: usize) -> Vec<SessionRun> {
    h.eventually(AGENT_WAIT, &format!("{n} agent runs"), || {
        session_runs(h).len() >= n
    });
    session_runs(h)
}

fn is_uuid_v4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && s.chars().all(|c| c == '-' || c.is_ascii_digit() || ('a'..='f').contains(&c))
        && parts[2].starts_with('4')
}

/// Checks that `run` started a fresh session with a new UUID and the step prompt.
fn want_fresh(h: &H, label: &str, run: &SessionRun, step_prompt: &str) {
    if run.command != "fresh" || !is_uuid_v4(&run.session) || run.prompt != step_prompt {
        errorf!(
            h,
            "{label}: want a fresh run with a UUIDv4 and the step prompt {step_prompt:?}, got {run:?}"
        );
    }
}

/// Checks that `run` resumed `session` with the continuation prompt.
fn want_resume(h: &H, label: &str, run: &SessionRun, session: &str) {
    if run.command != "resume" || run.session != session || run.prompt != CONTINUATION_PROMPT {
        errorf!(
            h,
            "{label}: want resume_command with session {session:?} and the continuation prompt, got {run:?}"
        );
    }
}

fn want_log_lines(h: &H, id: i32, lines: &[&str]) {
    let logs = agent_logs(h, id);
    let mut rest = logs.as_str();
    for want in lines {
        match rest.find(want) {
            Some(i) => rest = &rest[i + want.len()..],
            None => errorf!(h, "logs missing {want:?} in order:\n{logs}"),
        }
    }
}

fn first_run_fails(output: &str) -> String {
    format!("if [ \"$n\" = 1 ]; then printf '%s\\n' {output:?}; exit 1; fi")
}

#[test]
fn TestAGENT_HeadlessSession_TransientRetryResumes() {
    let h = H::new();
    let script = session_agent(&h, &first_run_fails(TRANSIENT_ERROR));
    h.write_config(&session_yaml(&script, "", AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let runs = session_runs(&h);
    if runs.len() != 2 {
        fatalf!(h, "runs = {runs:?}, want 2");
    }
    want_fresh(&h, "first run", &runs[0], "p");
    want_resume(&h, "retry", &runs[1], &runs[0].session);
    want_log_lines(
        &h,
        1,
        &[
            "=== Step s: starting fresh agent session (no recorded session) ===",
            "=== Step s: resuming agent session (resume 1/3) ===",
        ],
    );
    let chat = &h.task(1)["latest_chat"];
    if chat["session_id"] == runs[0].session.as_str() {
        errorf!(h, "headless session exposed as latest_chat: {chat}");
    }
}

#[test]
fn TestAGENT_HeadlessSession_NoResumeCommandRecordsNothing() {
    let h = H::new();
    h.write_config(&stub_yaml(&h, AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls(&h, "step");
    if calls.len() != 1 || calls[0].has("SAKUSEN_SESSION_ID") {
        errorf!(h, "agent without resume_command got a session id: {calls:?}");
    }
    let logs = agent_logs(&h, 1);
    if logs.contains("agent session") {
        errorf!(h, "session line logged for a non-resumable agent:\n{logs}");
    }
}

#[test]
fn TestAGENT_HeadlessSession_MaxResumesZeroStartsFresh() {
    let h = H::new();
    let script = session_agent(&h, &first_run_fails(TRANSIENT_ERROR));
    h.write_config(&session_yaml(
        &script,
        "",
        "workflows:\n  - name: w\n    retry: {max_resumes: 0}\n    steps:\n      - {name: s, prompt: p}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let runs = session_runs(&h);
    if runs.len() != 2 {
        fatalf!(h, "runs = {runs:?}, want 2");
    }
    want_fresh(&h, "first run", &runs[0], "p");
    want_fresh(&h, "retry", &runs[1], "p");
    if runs[1].session == runs[0].session {
        errorf!(h, "fresh retry reused session {:?}", runs[0].session);
    }
    let logs = agent_logs(&h, 1);
    let disabled = logs
        .matches("=== Step s: starting fresh agent session (resume disabled) ===")
        .count();
    if disabled != 2 {
        errorf!(h, "resume disabled logged {disabled} times, want 2:\n{logs}");
    }
}

#[test]
fn TestAGENT_HeadlessSession_ResumeLimitStartsFresh() {
    let h = H::new();
    let script = session_agent(
        &h,
        &format!(
            "if [ \"$n\" -le 2 ]; then printf '%s\\n' {TRANSIENT_ERROR:?}; exit 1; fi"
        ),
    );
    h.write_config(&session_yaml(&script, "", "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, retry: {max_resumes: 1}}\n"));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let runs = session_runs(&h);
    if runs.len() != 3 {
        fatalf!(h, "runs = {runs:?}, want 3");
    }
    want_fresh(&h, "first run", &runs[0], "p");
    want_resume(&h, "first retry", &runs[1], &runs[0].session);
    want_fresh(&h, "second retry", &runs[2], "p");
    if runs[2].session == runs[0].session {
        errorf!(h, "run past the limit reused session {:?}", runs[0].session);
    }
    want_log_lines(
        &h,
        1,
        &[
            "resuming agent session (resume 1/1)",
            "=== Step s: starting fresh agent session (resume limit reached) ===",
        ],
    );
}

#[test]
fn TestAGENT_HeadlessSession_CompletedSessionStartsFresh() {
    let h = H::new();
    let script = session_agent(&h, "");
    h.write_config(&session_yaml(
        &script,
        "",
        "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, loop: {goto: s, max_iterations: 2}}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    // How many passes the loop makes belongs to the loop rules; every pass
    // after the first finds the previous pass's session completed.
    let runs = session_runs(&h);
    if runs.len() < 2 {
        fatalf!(h, "runs = {runs:?}, want at least 2");
    }
    for (i, run) in runs.iter().enumerate() {
        want_fresh(&h, &format!("pass {i}"), run, "p");
        if runs[..i].iter().any(|r| r.session == run.session) {
            errorf!(h, "pass {i} reused a completed session: {runs:?}");
        }
    }
    let logs = agent_logs(&h, 1);
    let completed = logs
        .matches("=== Step s: starting fresh agent session (previous run completed) ===")
        .count();
    if completed != runs.len() - 1 {
        errorf!(h, "previous run completed logged {completed} times, want {}:\n{logs}", runs.len() - 1);
    }
}

#[test]
fn TestAGENT_HeadlessSession_NotFoundFallsBackToFresh() {
    let h = H::new();
    let script = session_agent(
        &h,
        &format!(
            "{}\nif [ \"$n\" = 2 ]; then echo 'No conversation found with session ID: x' >&2; exit 1; fi",
            first_run_fails(TRANSIENT_ERROR)
        ),
    );
    h.write_config(&session_yaml(&script, "", AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let runs = session_runs(&h);
    if runs.len() != 3 {
        fatalf!(h, "runs = {runs:?}, want 3");
    }
    want_resume(&h, "retry", &runs[1], &runs[0].session);
    want_fresh(&h, "fallback", &runs[2], "p");
    if runs[2].session == runs[0].session {
        errorf!(h, "fallback reused the missing session");
    }
    want_log_lines(
        &h,
        1,
        &[
            "resuming agent session (resume 1/3)",
            "=== Step s: starting fresh agent session (session not found on resume) ===",
        ],
    );
}

#[test]
fn TestAGENT_HeadlessSession_OtherResumeFailureDoesNotFallBack() {
    let h = H::new();
    let script = session_agent(
        &h,
        &format!(
            "{}\nif [ \"$n\" = 2 ]; then echo 'resume broke'; exit 3; fi",
            first_run_fails(TRANSIENT_ERROR)
        ),
    );
    h.write_config(&session_yaml(&script, "  max_attempts: 1\n", AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let runs = session_runs(&h);
    if runs.len() != 2 {
        errorf!(h, "runs = {runs:?}, want the failed resume and no fallback");
    }
    let msg = agent_field(&h, 1, "error_message");
    if !msg.starts_with("step \"s\" exited with code 3") {
        errorf!(h, "error_message = {msg:?}");
    }
}

#[test]
fn TestAGENT_HeadlessSession_DaemonCrashResumes() {
    let h = H::new();
    let script = session_agent(&h, "if [ \"$n\" = 1 ]; then exec sleep 60; fi");
    h.write_config(&session_yaml(&script, "", AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    let first = await_session_runs(&h, 1);

    h.kill_daemon();
    h.start_daemon();
    agent_wait_status(&h, 1, "completed");

    let runs = session_runs(&h);
    if runs.len() != 2 {
        fatalf!(h, "runs = {runs:?}, want 2");
    }
    want_resume(&h, "re-run after crash", &runs[1], &first[0].session);
}

#[test]
fn TestAGENT_HeadlessSession_RetryWithResumeContinuesSession() {
    let h = H::new();
    let script = session_agent(&h, &first_run_fails("boom"));
    h.write_config(&session_yaml(&script, "  max_attempts: 0\n", AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    h.must_sakusen(&["retry", "1", "--resume"]);
    agent_wait_status(&h, 1, "completed");

    let runs = session_runs(&h);
    if runs.len() != 2 {
        fatalf!(h, "runs = {runs:?}, want 2");
    }
    want_fresh(&h, "first run", &runs[0], "p");
    want_resume(&h, "retry --resume", &runs[1], &runs[0].session);
    want_log_lines(&h, 1, &["=== Step s: resuming agent session (resume 1/3) ==="]);
}

#[test]
fn TestAGENT_HeadlessSession_PlainRetryIsExplicitRestart() {
    let h = H::new();
    let script = session_agent(&h, &format!("{}\nif [ \"$n\" = 2 ]; then echo boom; exit 1; fi", first_run_fails("boom")));
    h.write_config(&session_yaml(&script, "  max_attempts: 0\n", AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    h.must_sakusen(&["retry", "1"]);
    await_session_runs(&h, 2);
    agent_wait_status(&h, 1, "failed");
    h.must_sakusen(&["retry", "1", "--resume"]);
    agent_wait_status(&h, 1, "completed");

    let runs = session_runs(&h);
    if runs.len() != 3 {
        fatalf!(h, "runs = {runs:?}, want 3");
    }
    want_fresh(&h, "plain retry", &runs[1], "p");
    if runs[1].session == runs[0].session {
        errorf!(h, "plain retry reused the session");
    }
    want_resume(&h, "retry --resume", &runs[2], &runs[1].session);
    let logs = agent_logs(&h, 1);
    let restarts = logs
        .matches("=== Step s: starting fresh agent session (explicit restart) ===")
        .count();
    if restarts != 1 {
        errorf!(h, "explicit restart logged {restarts} times, want 1:\n{logs}");
    }
}
