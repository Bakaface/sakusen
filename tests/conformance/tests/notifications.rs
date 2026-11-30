#![allow(non_snake_case)]
use conformance::harness::setup_fail;
use conformance::prelude::*;
use conformance::skip_unless_platform;

const ALL_ON: &str = "notifications:\n  enabled: true\n  on_complete: true\n  on_failed: true\n  on_waiting_input: true\n  on_merge_blocked: true\n";
const ENABLED_ONLY: &str = "notifications:\n  enabled: true\n";
/// Fails a failed step at once instead of retrying it.
const NO_RETRY: &str = "retry: {max_attempts: 0}\n";
const SIMPLE: &str = "  - name: simple\n    steps:\n      - {name: s1, prompt: p, summarization_strategy: last_message}\n";
const COMPLETED: &str = "Agent Completed";
const FAILED: &str = "Agent Failed";
const NEEDS_INPUT: &str = "Agent Needs Input";
const ALL_DONE: &str = "All Tasks Completed";
const BLOCKED: &str = "Merge Blocked";
const TITLES: [&str; 5] = [COMPLETED, FAILED, NEEDS_INPUT, ALL_DONE, BLOCKED];

const WAIT: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_millis(1200);

fn config(h: &H, top: &str, workflows: &str) -> String {
    format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: {:?}\n  tm:\n    mode: tmux\n    command: {:?}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: merge\n{top}workflows:\n{workflows}",
        h.stub_path, h.stub_path
    )
}

fn workflow(block: &str) -> String {
    format!(
        "  - name: w\n    notifications:\n{block}    steps:\n      - {{name: s1, prompt: p, summarization_strategy: last_message}}\n"
    )
}

fn start(h: &H, top: &str, workflows: &str) {
    h.write_config(&config(h, top, workflows));
    h.start_daemon();
}

fn create(h: &H) {
    h.must_sakusen(&[
        "create",
        "--title",
        "do thing",
        "--workflow",
        "w",
        "input text",
    ]);
}

fn create_simple(h: &H) {
    h.must_sakusen(&[
        "create",
        "--title",
        "do thing",
        "--workflow",
        "simple",
        "input text",
    ]);
}

fn work(h: &H) {
    h.hook("s1", "echo work > work.txt\n");
}

fn fail_agent(h: &H) {
    h.hook("s1", "exit 3\n");
}

/// Splits a delivery log line back into title and body. Newlines in the body
/// arrive as spaces.
fn parse(line: &str) -> Option<(String, String)> {
    if let Some(rest) = line.strip_prefix("osascript -e display notification \"") {
        let (body, title) = rest.rsplit_once("\" with title \"")?;
        let title = title.strip_suffix('"')?;
        return Some((title.to_string(), body.to_string()));
    }
    let mut rest = line.strip_prefix("notify-send ")?;
    while let Some(next) = rest.strip_prefix("--") {
        rest = next.split_once(' ')?.1;
    }
    let title = TITLES.iter().find(|t| rest.starts_with(**t))?;
    Some((
        title.to_string(),
        rest[title.len()..].trim_start().to_string(),
    ))
}

fn sent(h: &H) -> Vec<(String, String)> {
    h.notifications().iter().filter_map(|l| parse(l)).collect()
}

fn count(h: &H, title: &str) -> usize {
    sent(h).iter().filter(|(t, _)| t == title).count()
}

fn body_of(h: &H, title: &str) -> String {
    sent(h)
        .into_iter()
        .find(|(t, _)| t == title)
        .map(|(_, b)| b)
        .unwrap_or_else(|| fatalf!(h, "no {title:?} notification: {:?}", h.notifications()))
}

fn wait_for(h: &H, title: &str, n: usize) {
    h.eventually(WAIT, &format!("{n} {title:?} notification(s)"), || {
        count(h, title) >= n
    });
}

fn stays_silent(h: &H, title: &str) {
    h.consistently(SETTLE, &format!("no {title:?} notification"), || {
        count(h, title) == 0
    });
}

fn stays_at(h: &H, title: &str, n: usize) {
    h.consistently(SETTLE, &format!("exactly {n} {title:?}"), || {
        count(h, title) == n
    });
}

fn nothing_sent(h: &H) {
    h.consistently(SETTLE, "no notification at all", || {
        h.notifications().is_empty()
    });
}

fn want_body(h: &H, title: &str, want: &str) {
    let got = body_of(h, title);
    if got != want {
        errorf!(h, "{title} body: got {got:?}, want {want:?}");
    }
}

#[test]
fn TestNOTIF_Defaults_SendNothing() {
    let h = H::new();
    start(&h, "", SIMPLE);
    create_simple(&h);
    h.wait_status(1, "completed");
    nothing_sent(&h);
}

#[test]
fn TestNOTIF_MasterSwitch_BeatsSwitchesAndOverrides() {
    let h = H::new();
    let top = "notifications:\n  enabled: false\n  on_complete: true\n  on_failed: true\n";
    start(&h, top, &workflow("      on_complete: true\n"));
    create(&h);
    h.wait_status(1, "completed");
    nothing_sent(&h);
}

#[test]
fn TestNOTIF_Block_ReplacesLowerTierWhole() {
    let h = H::new();
    h.write_global_config("notifications:\n  enabled: true\n  on_complete: true\n");
    start(
        &h,
        "notifications:\n  enabled: true\n  on_failed: true\n",
        SIMPLE,
    );
    create_simple(&h);
    h.wait_status(1, "completed");
    stays_silent(&h, COMPLETED);
}

#[test]
fn TestNOTIF_TierWithoutBlock_KeepsLowerValues() {
    let h = H::new();
    h.write_global_config("notifications:\n  enabled: true\n  on_complete: true\n");
    start(&h, "", SIMPLE);
    create_simple(&h);
    wait_for(&h, COMPLETED, 1);
}

#[test]
fn TestNOTIF_GlobalSakusenYml_OverridesConfigYaml() {
    let h = H::new();
    h.write_global_config("notifications:\n  enabled: true\n  on_complete: true\n");
    h.write_file(
        &format!("{}/.sakusen.yml", h.home),
        "notifications:\n  enabled: true\n",
    );
    start(&h, "", SIMPLE);
    create_simple(&h);
    h.wait_status(1, "completed");
    stays_silent(&h, COMPLETED);
}

#[test]
fn TestNOTIF_ProjectFile_OverridesGlobalTiers() {
    let h = H::new();
    h.write_global_config("notifications:\n  enabled: false\n");
    h.write_file(
        &format!("{}/.sakusen.yml", h.home),
        "notifications:\n  enabled: false\n",
    );
    start(
        &h,
        "notifications:\n  enabled: true\n  on_complete: true\n",
        SIMPLE,
    );
    create_simple(&h);
    wait_for(&h, COMPLETED, 1);
}

#[test]
fn TestNOTIF_ProjectBlock_AppliesToItsOwnTasks() {
    let h = H::new();
    h.write_config(&config(&h, "", SIMPLE));
    let other = h.add_project(&config(
        &h,
        "notifications:\n  enabled: true\n  on_complete: true\n",
        SIMPLE,
    ));
    h.start_daemon();
    let out = h.sakusen_in(&other, &["create", "--title", "other", "-w", "simple", "x"]);
    if out.code != 0 {
        setup_fail(&format!("create in second project: {}", out.stderr));
    }
    h.wait_status(1, "completed");
    h.eventually(
        Duration::from_secs(15),
        "the project's own notification",
        || count(&h, COMPLETED) >= 1,
    );
}

#[test]
fn TestNOTIF_ProjectBlock_DoesNotReachOtherProjects() {
    let h = H::new();
    h.write_config(&config(
        &h,
        "notifications:\n  enabled: true\n  on_complete: true\n",
        SIMPLE,
    ));
    let other = h.add_project(&config(&h, "", SIMPLE));
    h.start_daemon();
    let out = h.sakusen_in(&other, &["create", "--title", "other", "-w", "simple", "x"]);
    if out.code != 0 {
        setup_fail(&format!("create in second project: {}", out.stderr));
    }
    h.wait_status(1, "completed");
    // Task 2 is notified, which anchors how late task 1's would have arrived.
    h.must_sakusen(&["create", "--title", "anchor", "--workflow", "simple", "y"]);
    h.wait_status(2, "completed");
    h.eventually(WAIT, "the anchor task's notification", || {
        sent(&h).iter().any(|(_, b)| b == "2: anchor")
    });
    if sent(&h).iter().any(|(_, b)| b == "1: other") {
        errorf!(h, "project without a block was notified: {:?}", sent(&h));
    }
}

#[test]
fn TestNOTIF_WorkflowOverride_TurnsEventOn() {
    let h = H::new();
    start(&h, ENABLED_ONLY, &workflow("      on_complete: true\n"));
    create(&h);
    wait_for(&h, COMPLETED, 1);
}

#[test]
fn TestNOTIF_WorkflowOverride_TurnsEventOffAndSilencesAllDone() {
    let h = H::new();
    start(&h, ALL_ON, &workflow("      on_complete: false\n"));
    create(&h);
    h.wait_status(1, "completed");
    nothing_sent(&h);
}

#[test]
fn TestNOTIF_Override_UnsetFieldFallsThrough() {
    let h = H::new();
    start(&h, ALL_ON, &workflow("      on_failed: false\n"));
    create(&h);
    wait_for(&h, COMPLETED, 1);
}

#[test]
fn TestNOTIF_RoutineOverride_BeatsWorkflowOnlyForItsTasks() {
    let h = H::new();
    let routines =
        "routines:\n  - name: r\n    workflow: w\n    notifications:\n      on_complete: true\n";
    let yaml = format!(
        "{}{routines}",
        config(&h, ENABLED_ONLY, &workflow("      on_complete: false\n"))
    );
    h.write_config(&yaml);
    h.start_daemon();
    create(&h);
    h.wait_status(1, "completed");
    stays_silent(&h, COMPLETED);
    h.must_sakusen(&["routines", "run", "r"]);
    h.wait_status(2, "completed");
    wait_for(&h, COMPLETED, 1);
    want_body(
        &h,
        COMPLETED,
        &format!("2: {}", h.task(2)["title"].as_str().unwrap_or("")),
    );
}

/// Rewrites the project config from inside the step, after the task has
/// started, so the lookup at notification time misses.
fn replace_config_during_step(h: &H, replacement: &str) {
    let path = format!("{}/.sakusen.yml", h.project_dir);
    h.write_file(&format!("{}/replacement.yml", h.root), replacement);
    h.hook("s1", &format!("cp '{}/replacement.yml' '{path}'\n", h.root));
}

#[test]
fn TestNOTIF_DeletedWorkflow_FallsBackToGlobalSwitches() {
    let h = H::new();
    let top = "on_complete: none\nnotifications:\n  enabled: true\n  on_complete: true\n";
    let without = config(&h, top, SIMPLE).replace("on_complete: merge\n", "");
    let both = format!("{SIMPLE}{}", workflow("      on_complete: false\n"));
    let with = config(&h, top, &both).replace("on_complete: merge\n", "");
    h.write_config(&with);
    replace_config_during_step(&h, &without);
    h.start_daemon();
    create(&h);
    wait_for(&h, COMPLETED, 1);
}

#[test]
fn TestNOTIF_Validate_OverrideBlockErrors() {
    subtests(
        &[
            (
                "bogus: true",
                r#"notifications: unknown field "bogus""#,
                "valid: on_complete, on_failed, on_waiting_input, notify_if",
            ),
            (
                "enabled: true",
                r#"notifications: unknown field "enabled""#,
                "unknown field",
            ),
            (
                "on_merge_blocked: true",
                r#"notifications: unknown field "on_merge_blocked""#,
                "unknown field",
            ),
            (
                "notify_if: {bogus: 1, step_context_nonempty: s1}",
                r#"notify_if: unknown field "bogus""#,
                "valid: step_context_nonempty, step_context_contains, marker",
            ),
            (
                "notify_if: {step_context_nonempty: s1, step_context_contains: s1, marker: m}",
                "notifications.notify_if: set exactly one of `step_context_nonempty` or `step_context_contains`, not both",
                "not both",
            ),
            (
                "notify_if: {marker: m}",
                "notifications.notify_if: set one of `step_context_nonempty` or `step_context_contains`",
                "set one of",
            ),
            (
                "notify_if: {step_context_contains: s1, marker: \"  \"}",
                "notifications.notify_if: `marker` is required with `step_context_contains`",
                "required",
            ),
            (
                "notify_if: {step_context_nonempty: s1, marker: m}",
                "notifications.notify_if: `marker` is only valid with `step_context_contains`",
                "only valid",
            ),
            (
                "notify_if: {step_context_nonempty: ghost}",
                r#"notifications.notify_if: step "ghost" does not exist"#,
                "ghost",
            ),
        ],
        |&(line, want, also)| {
            let h = H::new();
            h.write_config(&config(&h, "", &workflow(&format!("      {line}\n"))));
            let out = h.sakusen(&["validate"]);
            let all = format!("{}{}", out.stdout, out.stderr);
            if out.code == 0 || !all.contains(want) || !all.contains(also) {
                errorf!(
                    h,
                    "{line}: exit {}, output {all:?}, want {want:?}",
                    out.code
                );
            }
        },
    );
}

#[test]
fn TestNOTIF_Validate_RoutineBlockErrors() {
    subtests(
        &[
            ("bogus: true", r#"notifications: unknown field "bogus""#),
            (
                "notify_if: {step_context_nonempty: ghost}",
                r#"notifications.notify_if: step "ghost" does not exist"#,
            ),
        ],
        |&(line, want)| {
            let h = H::new();
            let yaml = format!(
                "{}routines:\n  - name: r\n    workflow: simple\n    notifications:\n      {line}\n",
                config(&h, "", SIMPLE)
            );
            h.write_config(&yaml);
            let out = h.sakusen(&["validate"]);
            let all = format!("{}{}", out.stdout, out.stderr);
            if out.code == 0 || !all.contains(want) {
                errorf!(
                    h,
                    "{line}: exit {}, output {all:?}, want {want:?}",
                    out.code
                );
            }
        },
    );
}

#[test]
fn TestNOTIF_Validate_ParallelBranchIsAStep() {
    let h = H::new();
    let wf = "  - name: w\n    notifications:\n      notify_if: {step_context_nonempty: b1}\n    steps:\n      - name: group\n        parallel:\n          branches:\n            - {name: b1, prompt: p}\n            - {name: b2, prompt: p}\n";
    h.write_config(&config(&h, "", wf));
    let out = h.sakusen(&["validate"]);
    if out.code != 0 {
        errorf!(
            h,
            "validate: exit {}: {}{}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

fn notify_if_contains(marker: &str) -> String {
    format!(
        "      on_complete: true\n      notify_if: {{step_context_contains: s1, marker: {marker:?}}}\n"
    )
}

#[test]
fn TestNOTIF_NotifyIf_ContainsIsLiteralAndCaseSensitive() {
    subtests(
        &[
            ("SHIP", "ready to SHIP now", true),
            ("SHIP", "ready to ship now", false),
            ("a.c", "xa.cx", true),
            ("a.c", "abc", false),
        ],
        |&(marker, context, matches)| {
            let h = H::new();
            start(&h, ENABLED_ONLY, &workflow(&notify_if_contains(marker)));
            h.respond("s1", context);
            create(&h);
            if matches {
                wait_for(&h, COMPLETED, 1);
            } else {
                h.wait_status(1, "completed");
                stays_silent(&h, COMPLETED);
            }
        },
    );
}

#[test]
fn TestNOTIF_NotifyIf_NonemptyNeedsCapturedContext() {
    subtests(
        &[("last_message", true), ("none", false)],
        |&(strategy, matches)| {
            let h = H::new();
            let wf = format!(
                "  - name: w\n    notifications:\n      on_complete: true\n      notify_if: {{step_context_nonempty: s1}}\n    steps:\n      - {{name: s1, prompt: p, summarization_strategy: {strategy}}}\n"
            );
            start(&h, ENABLED_ONLY, &wf);
            h.respond("s1", "some context");
            create(&h);
            if matches {
                wait_for(&h, COMPLETED, 1);
            } else {
                h.wait_status(1, "completed");
                stays_silent(&h, COMPLETED);
            }
        },
    );
}

#[test]
fn TestNOTIF_NotifyIf_GatesOnlyCompletion() {
    let h = H::new();
    let block = format!("      on_failed: true\n{}", notify_if_contains("ABSENT"));
    start(&h, &[ENABLED_ONLY, NO_RETRY].concat(), &workflow(&block));
    fail_agent(&h);
    create(&h);
    wait_for(&h, FAILED, 1);
}

#[test]
fn TestNOTIF_NotifyIf_RoutineReplacesWorkflowCondition() {
    let h = H::new();
    let routines = "routines:\n  - name: r\n    workflow: w\n    notifications:\n      notify_if: {step_context_contains: s1, marker: PRESENT}\n";
    let yaml = format!(
        "{}{routines}",
        config(&h, ENABLED_ONLY, &workflow(&notify_if_contains("ABSENT")))
    );
    h.write_config(&yaml);
    h.respond("s1", "PRESENT");
    h.start_daemon();
    h.must_sakusen(&["routines", "run", "r"]);
    wait_for(&h, COMPLETED, 1);
}

#[test]
fn TestNOTIF_NotifyIf_NeedsOnCompleteResolvedTrue() {
    let h = H::new();
    let block = "      notify_if: {step_context_nonempty: s1}\n";
    start(&h, ENABLED_ONLY, &workflow(block));
    h.respond("s1", "context");
    create(&h);
    h.wait_status(1, "completed");
    nothing_sent(&h);
}

#[test]
fn TestNOTIF_NotifyIf_MismatchSkipsAllTasksCheck() {
    let h = H::new();
    start(&h, ALL_ON, &workflow(&notify_if_contains("ABSENT")));
    create(&h);
    h.wait_status(1, "completed");
    nothing_sent(&h);
}

#[test]
fn TestNOTIF_Completed_AfterMergeWithBody() {
    let h = H::new();
    start(&h, ALL_ON, SIMPLE);
    h.hook("s1", "echo work > work.txt\n");
    create_simple(&h);
    h.wait_status(1, "completed");
    wait_for(&h, COMPLETED, 1);
    want_body(&h, COMPLETED, "1: do thing");
    h.assert_merged(1);
}

#[test]
fn TestNOTIF_Completed_WhenFinalizationIsSkipped() {
    let h = H::new();
    start(&h, ALL_ON, SIMPLE);
    create_simple(&h);
    h.wait_status(1, "completed");
    wait_for(&h, COMPLETED, 1);
    want_body(&h, COMPLETED, "1: do thing");
}

#[test]
fn TestNOTIF_Completed_UntitledTaskUsesInput() {
    let h = H::new();
    start(&h, ALL_ON, SIMPLE);
    h.must_sakusen(&["create", "--workflow", "simple", "input text"]);
    h.wait_status(1, "completed");
    wait_for(&h, COMPLETED, 1);
    want_body(&h, COMPLETED, "1: input text");
}

#[test]
fn TestNOTIF_Paused_SendsNoCompletion() {
    let h = H::new();
    let wf = "  - name: simple\n    steps:\n      - {name: s1, prompt: p, human: true}\n      - {name: s2, prompt: p}\n";
    start(&h, ALL_ON, wf);
    create_simple(&h);
    h.wait_status(1, "awaiting-approval");
    wait_for(&h, NEEDS_INPUT, 1);
    stays_silent(&h, COMPLETED);
}

#[test]
fn TestNOTIF_AwaitingChildren_SendsNoCompletionForParent() {
    let h = H::new();
    let release = format!("{}/release", h.root);
    let wf = "  - name: parent\n    steps:\n      - {name: inv, prompt: p}\n      - name: spread\n        fanout: {from: inv, workflow: kid}\n  - name: kid\n    steps:\n      - {name: k1, prompt: p}\n";
    start(&h, ALL_ON, wf);
    let items = format!("{}/items.json", h.root);
    h.write_file(&items, r#"[{"input":"a","slug":"a"}]"#);
    h.hook(
        "inv",
        &format!("\"$CONF_BIN\" publish-items --file '{items}'\n"),
    );
    h.hook(
        "k1",
        &format!("while [ ! -f '{release}' ]; do sleep 0.1; done\n"),
    );
    h.must_sakusen(&["create", "--title", "p", "--workflow", "parent", "x"]);
    h.wait_status(1, "awaiting-children");
    h.consistently(SETTLE, "no completion for the suspended parent", || {
        !sent(&h)
            .iter()
            .any(|(t, b)| t == COMPLETED && b.starts_with("1: "))
    });
}

fn merge_failed_project(h: &H) -> String {
    let marker = format!("{}/verify-ok", h.root);
    let yaml = config(h, "", SIMPLE).replace(
        "git:\n  base_branch: main\n",
        &format!("{ALL_ON}git:\n  base_branch: main\n  verify_command: \"test -f {marker}\"\n"),
    );
    h.write_config(&yaml);
    h.hook("s1", "echo work > work.txt\n");
    h.start_daemon();
    create_simple(h);
    h.wait_status(1, "merge-failed");
    marker
}

#[test]
fn TestNOTIF_RetryMerge_SendsNoCompletion() {
    let h = H::new();
    let marker = merge_failed_project(&h);
    h.eventually(WAIT, "the finalization notifications", || {
        count(&h, ALL_DONE) == 1
    });
    let before = h.notifications().len();
    h.write_file(&marker, "");
    h.must_sakusen(&["retry-merge", "1"]);
    h.wait_status(1, "completed");
    h.consistently(SETTLE, "no notification from retry-merge", || {
        h.notifications().len() == before
    });
}

#[test]
fn TestNOTIF_TmuxFinish_SendsNoCompletion() {
    let h = H::new();
    let wf = "  - name: simple\n    steps:\n      - {name: s1, agent: tm, prompt: p}\n";
    // No turn-end sentinel: the daemon would auto-advance and race the
    // explicit advance below.
    h.hook("s1", "exec sleep 120");
    start(&h, ALL_ON, wf);
    create_simple(&h);
    h.wait_status(1, "tmux");
    wait_for(&h, NEEDS_INPUT, 1);
    want_body(&h, NEEDS_INPUT, "1: do thing");
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    h.wait_status(1, "completed");
    stays_silent(&h, COMPLETED);
    stays_silent(&h, ALL_DONE);
}

#[test]
fn TestNOTIF_MergeFailed_ReportsFailureNotCompletion() {
    let h = H::new();
    merge_failed_project(&h);
    h.eventually(WAIT, "a notification for the finalization result", || {
        count(&h, FAILED) + count(&h, COMPLETED) > 0
    });
    if count(&h, COMPLETED) != 0 {
        errorf!(h, "merge-failed task reported completion: {:?}", sent(&h));
    }
    if count(&h, FAILED) != 1 {
        errorf!(h, "want one failure report: {:?}", sent(&h));
    }
}

#[test]
fn TestNOTIF_Failed_BodyCarriesError() {
    let h = H::new();
    start(&h, &[ALL_ON, NO_RETRY].concat(), SIMPLE);
    fail_agent(&h);
    create_simple(&h);
    h.wait_status(1, "failed");
    wait_for(&h, FAILED, 1);
    let body = body_of(&h, FAILED);
    if !body.starts_with("1: do thing Error: ") {
        errorf!(h, "failure body: {body:?}");
    }
    stays_silent(&h, COMPLETED);
}

#[test]
fn TestNOTIF_Failed_OverrideEnablesOnlyWhenSet() {
    let h = H::new();
    start(&h, &[ENABLED_ONLY, NO_RETRY].concat(), &workflow("      on_failed: true\n"));
    fail_agent(&h);
    create(&h);
    wait_for(&h, FAILED, 1);
}

#[test]
fn TestNOTIF_Failed_NeedsOnFailed() {
    let h = H::new();
    start(&h, &[ENABLED_ONLY, NO_RETRY].concat(), SIMPLE);
    fail_agent(&h);
    create_simple(&h);
    h.wait_status(1, "failed");
    nothing_sent(&h);
}

#[test]
fn TestNOTIF_Failed_NotSentForStoppedAgent() {
    let h = H::new();
    let release = format!("{}/release", h.root);
    start(&h, ALL_ON, SIMPLE);
    h.hook(
        "s1",
        &format!("while [ ! -f '{release}' ]; do sleep 0.1; done\n"),
    );
    create_simple(&h);
    h.wait_status(1, "running");
    h.wait_stub("step", 1);
    h.must_sakusen(&["stop", "1"]);
    h.eventually(WAIT, "the task to leave running", || {
        h.task(1)["status"].as_str() != Some("running")
    });
    stays_silent(&h, FAILED);
}

#[test]
fn TestNOTIF_Failed_RequeuedRetrySendsOnlyFinalFailure() {
    let h = H::new();
    let retry = "retry: {backoff_min: 1s, backoff_max: 1s, max_attempts: 1}\n";
    start(&h, &format!("{ALL_ON}{retry}"), SIMPLE);
    h.hook(
        "s1",
        "echo 'API Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\"}}'\nexit 1\n",
    );
    create_simple(&h);
    h.wait_status_in(1, "failed", WAIT);
    let runs = h.stub_calls("step").len();
    if runs != 2 {
        errorf!(h, "step runs = {runs}, want 2 (one retry)");
    }
    wait_for(&h, FAILED, 1);
    stays_at(&h, FAILED, 1);
    let body = body_of(&h, FAILED);
    if !body.starts_with("1: do thing Error: ") || !body.ends_with("; giving up after 2 attempts") {
        errorf!(h, "failure body: {body:?}");
    }
}

#[test]
fn TestNOTIF_Failed_NotSentForShutdownInterruptedRun() {
    let h = H::new();
    let release = format!("{}/release", h.root);
    start(&h, ALL_ON, SIMPLE);
    h.hook(
        "s1",
        &format!("while [ ! -f '{release}' ]; do sleep 0.1; done\n"),
    );
    create_simple(&h);
    h.wait_status(1, "running");
    h.wait_stub("step", 1);
    h.stop_daemon();
    let sent = h.notifications();
    if !sent.is_empty() {
        errorf!(h, "notifications after shutdown: {sent:?}");
    }
}

#[test]
fn TestNOTIF_Failed_CascadeSendsNoExtraButCountsForAllDone() {
    let h = H::new();
    let release = format!("{}/release", h.root);
    start(&h, &[ALL_ON, NO_RETRY].concat(), SIMPLE);
    h.hook(
        "s1",
        &format!("while [ ! -f '{release}' ]; do sleep 0.1; done\nexit 3\n"),
    );
    create_simple(&h);
    h.wait_status(1, "running");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "dep", "title": "dep", "workflow": "simple", "blocked_by": [1], "project_path": h.project_dir}),
    );
    if is_err {
        fatalf!(h, "create dependent: {text}");
    }
    h.write_file(&release, "");
    h.wait_status(2, "failed");
    wait_for(&h, ALL_DONE, 1);
    stays_at(&h, FAILED, 1);
}

#[test]
fn TestNOTIF_AllTasksCompleted_CountsCascadeFailedDependents() {
    let h = H::new();
    let release = format!("{}/release", h.root);
    start(
        &h,
        &format!("notifications:\n  enabled: true\n  on_complete: true\n{NO_RETRY}"),
        SIMPLE,
    );
    h.hook(
        "s1",
        &format!("while [ ! -f '{release}' ]; do sleep 0.1; done\nexit 3\n"),
    );
    create_simple(&h);
    h.wait_status(1, "running");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "dep", "title": "dep", "workflow": "simple", "blocked_by": [1], "project_path": h.project_dir}),
    );
    if is_err {
        fatalf!(h, "create dependent: {text}");
    }
    if count(&h, ALL_DONE) != 0 {
        errorf!(h, "{ALL_DONE:?} before the blocker failed: {:?}", h.notifications());
    }
    h.write_file(&release, "");
    h.wait_status(1, "failed");
    h.wait_status(2, "failed");
    wait_for(&h, ALL_DONE, 1);
    stays_at(&h, ALL_DONE, 1);
    let stub_runs = h.stub_calls("step").len();
    if stub_runs != 1 {
        errorf!(h, "step runs = {stub_runs}, want 1 (the dependent never runs)");
    }
    want_body(&h, ALL_DONE, "All tasks have finished processing.");
}

#[test]
fn TestNOTIF_NeedsInput_OverrideAndGate() {
    let h = H::new();
    let wf = "  - name: w\n    notifications:\n      on_waiting_input: true\n    steps:\n      - {name: s1, prompt: p, human: true}\n  - name: quiet\n    steps:\n      - {name: q1, prompt: p, human: true}\n";
    start(&h, ENABLED_ONLY, wf);
    create(&h);
    h.wait_status(1, "awaiting-approval");
    wait_for(&h, NEEDS_INPUT, 1);
    want_body(&h, NEEDS_INPUT, "1: do thing");
    h.must_sakusen(&["create", "--title", "quiet", "--workflow", "quiet", "x"]);
    h.wait_status(2, "awaiting-approval");
    stays_at(&h, NEEDS_INPUT, 1);
}

#[test]
fn TestNOTIF_AllDone_AfterCompletionWithFixedBody() {
    let h = H::new();
    start(&h, ALL_ON, SIMPLE);
    create_simple(&h);
    wait_for(&h, ALL_DONE, 1);
    want_body(&h, ALL_DONE, "All tasks have finished processing.");
}

#[test]
fn TestNOTIF_AllDone_AfterFailure() {
    let h = H::new();
    start(&h, &[ALL_ON, NO_RETRY].concat(), SIMPLE);
    fail_agent(&h);
    create_simple(&h);
    wait_for(&h, ALL_DONE, 1);
}

#[test]
fn TestNOTIF_AllDone_WaitsForEveryTask() {
    let h = H::new();
    let release = format!("{}/release", h.root);
    let wf = format!("{SIMPLE}  - name: slow\n    steps:\n      - {{name: l1, prompt: p}}\n");
    start(&h, ALL_ON, &wf);
    h.hook(
        "l1",
        &format!("while [ ! -f '{release}' ]; do sleep 0.1; done\n"),
    );
    h.must_sakusen(&["create", "--title", "slow", "--workflow", "slow", "x"]);
    h.wait_status(1, "running");
    create_simple(&h);
    wait_for(&h, COMPLETED, 1);
    stays_silent(&h, ALL_DONE);
    h.write_file(&release, "");
    wait_for(&h, ALL_DONE, 1);
}

#[test]
fn TestNOTIF_AllDone_GatedByGlobalOnCompleteOnly() {
    let h = H::new();
    start(&h, ENABLED_ONLY, &workflow("      on_complete: true\n"));
    create(&h);
    wait_for(&h, COMPLETED, 1);
    stays_silent(&h, ALL_DONE);
}

#[test]
fn TestNOTIF_AllDone_SilencedFailureSkipsCheck() {
    let h = H::new();
    start(&h, &[ALL_ON, NO_RETRY].concat(), &workflow("      on_failed: false\n"));
    fail_agent(&h);
    create(&h);
    h.wait_status(1, "failed");
    nothing_sent(&h);
}

#[test]
fn TestNOTIF_AllDone_NotDeduplicated() {
    let h = H::new();
    start(&h, ALL_ON, SIMPLE);
    create_simple(&h);
    wait_for(&h, ALL_DONE, 1);
    h.must_sakusen(&["create", "--title", "second", "--workflow", "simple", "x"]);
    wait_for(&h, ALL_DONE, 2);
}

fn start_blocked(h: &H, top: &str, dirty: &[&str]) {
    start(h, top, SIMPLE);
    work(h);
    for path in dirty {
        h.write_file(path, "x\n");
    }
    create_simple(h);
    h.wait_status(1, "merge-blocked");
}

#[test]
fn TestNOTIF_MergeBlocked_BodyListsFirstThreePaths() {
    let h = H::new();
    start_blocked(&h, ALL_ON, &["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);
    wait_for(&h, BLOCKED, 1);
    want_body(
        &h,
        BLOCKED,
        "#1: do thing Target checkout has uncommitted changes: ?? a.txt ?? b.txt ?? c.txt …and 2 more",
    );
}

#[test]
fn TestNOTIF_MergeBlocked_ThreePathsHaveNoSuffix() {
    let h = H::new();
    start_blocked(&h, ALL_ON, &["a.txt", "b.txt", "c.txt"]);
    wait_for(&h, BLOCKED, 1);
    want_body(
        &h,
        BLOCKED,
        "#1: do thing Target checkout has uncommitted changes: ?? a.txt ?? b.txt ?? c.txt",
    );
}

#[test]
fn TestNOTIF_MergeBlocked_SentOnceWhilePathsChange() {
    let h = H::new();
    start_blocked(&h, ALL_ON, &["a.txt"]);
    wait_for(&h, BLOCKED, 1);
    h.write_file("b.txt", "x\n");
    h.eventually(WAIT, "the blocking reason to change", || {
        h.task(1)["error_message"]
            .as_str()
            .is_some_and(|m| m.contains("b.txt"))
    });
    stays_at(&h, BLOCKED, 1);
}

#[test]
fn TestNOTIF_MergeBlocked_NeedsItsOwnSwitch() {
    let h = H::new();
    start_blocked(
        &h,
        "notifications:\n  enabled: true\n  on_complete: true\n",
        &["a.txt"],
    );
    stays_silent(&h, BLOCKED);
}

#[test]
fn TestNOTIF_MergeBlocked_NamesWrongBranch() {
    let h = H::new();
    start(&h, ALL_ON, SIMPLE);
    work(&h);
    h.must_git(&["checkout", "-q", "-b", "wrong-branch"]);
    create_simple(&h);
    h.wait_status(1, "merge-blocked");
    wait_for(&h, BLOCKED, 1);
    let body = body_of(&h, BLOCKED);
    if body.contains("uncommitted changes") || !body.contains("wrong-branch") {
        errorf!(h, "body does not name the wrong branch: {body:?}");
    }
}

#[test]
fn TestNOTIF_MergeBlocked_NamesDetachedHead() {
    let h = H::new();
    start(&h, ALL_ON, SIMPLE);
    work(&h);
    h.must_git(&["checkout", "-q", "--detach"]);
    create_simple(&h);
    h.wait_status(1, "merge-blocked");
    wait_for(&h, BLOCKED, 1);
    let body = body_of(&h, BLOCKED);
    if body.contains("uncommitted changes") || !body.to_lowercase().contains("detached") {
        errorf!(h, "body does not name the detached HEAD: {body:?}");
    }
}

#[test]
fn TestNOTIF_Delivery_OsascriptEscapesQuotes() {
    let h = H::new();
    skip_unless_platform!("macos", "osascript delivers notifications only on macOS");
    start(&h, ALL_ON, SIMPLE);
    h.must_sakusen(&[
        "create",
        "--title",
        r#"say "hi" \ there"#,
        "--workflow",
        "simple",
        "x",
    ]);
    wait_for(&h, COMPLETED, 1);
    let want = r#"osascript -e display notification "1: say \"hi\" \\ there" with title "Agent Completed""#;
    if !h.notifications().iter().any(|l| l == want) {
        errorf!(h, "want {want:?} in {:?}", h.notifications());
    }
}

#[test]
fn TestNOTIF_Delivery_NotifySendCarriesUrgency() {
    let h = H::new();
    skip_unless_platform!("linux", "notify-send delivers notifications on Linux");
    start(&h, ALL_ON, SIMPLE);
    create_simple(&h);
    wait_for(&h, COMPLETED, 1);
    let want = "notify-send --app-name=Sakusen --urgency=normal Agent Completed 1: do thing";
    if !h.notifications().iter().any(|l| l == want) {
        errorf!(h, "want {want:?} in {:?}", h.notifications());
    }
}

/// Makes every delivery attempt fail while still being counted.
fn break_delivery(h: &H) -> String {
    let attempts = format!("{}/delivery-attempts", h.root);
    for program in ["osascript", "notify-send"] {
        h.write_file(
            &format!("{}/{program}", h.bin_dir),
            &format!("#!/bin/bash\necho x >> '{attempts}'\nexit 1\n"),
        );
    }
    attempts
}

fn attempts(path: &str) -> usize {
    std::fs::read_to_string(path)
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

#[test]
fn TestNOTIF_DeliveryFailure_DoesNotAffectTaskOrRetry() {
    let h = H::new();
    let log = break_delivery(&h);
    let top = "notifications:\n  enabled: true\n  on_complete: true\n";
    start(&h, top, SIMPLE);
    work(&h);
    create_simple(&h);
    h.wait_status(1, "completed");
    h.assert_merged(1);
    h.eventually(WAIT, "the two delivery attempts", || attempts(&log) == 2);
    h.consistently(SETTLE, "no delivery retry", || attempts(&log) == 2);
}

#[test]
fn TestNOTIF_DeliveryFailure_MergeBlockedStillResolves() {
    let h = H::new();
    let log = break_delivery(&h);
    start_blocked(&h, ALL_ON, &["a.txt"]);
    h.eventually(WAIT, "the delivery attempt", || attempts(&log) == 1);
    if let Err(e) = std::fs::remove_file(format!("{}/a.txt", h.project_dir)) {
        fatalf!(h, "remove a.txt: {e}");
    }
    h.wait_status(1, "completed");
    h.assert_merged(1);
}
