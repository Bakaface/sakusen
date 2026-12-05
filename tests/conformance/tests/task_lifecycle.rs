#![allow(non_snake_case)]
use conformance::harness::setup_fail;
use conformance::prelude::*;

mod task_lifecycle_support;
use task_lifecycle_support::*;

#[test]
fn TestTASK_HappyPath_CompletesAndMerges() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.hook("implementing", "echo done > work.txt");
    let id = task_create(&h, &["--title", "do thing", "do thing"]);
    h.wait_status(id, "completed");
    h.assert_merged(id);
    let calls = h.stub_calls("step").len();
    if calls != 1 {
        errorf!(h, "stub step calls: got {calls}, want 1");
    }
}

#[test]
fn TestTASK_Statuses_WireNames() {
    let h = H::new();
    let out = h.sakusen(&["wait", "1", "--status", "bogus"]);
    if out.code != 1 {
        errorf!(h, "exit = {}, want 1", out.code);
    }
    let Some((_, list)) = out.stderr.split_once("(valid: ") else {
        fatalf!(h, "no status list in {:?}", out.stderr);
    };
    let list = list.split(')').next().unwrap_or_default();
    let mut got: Vec<&str> = list.split(',').map(str::trim).collect();
    got.sort_unstable();
    let want = [
        "awaiting-approval",
        "awaiting-children",
        "completed",
        "failed",
        "finalizing",
        "init",
        "merge-blocked",
        "merge-failed",
        "pending",
        "resolving-conflicts",
        "running",
        "summarizing",
        "summarizing_step",
        "tmux",
    ];
    if got != want {
        errorf!(h, "statuses = {got:?}, want {want:?}");
    }
}

#[test]
fn TestTASK_Statuses_NewTaskStartsInInit() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let created = task_mcp_create(
        &h,
        &h.mcp(),
        json!({"input": "x", "workflow": "simple", "project_path": h.project_dir}),
    );
    if created["status"] != "init" {
        errorf!(h, "status at creation = {}, want init", created["status"]);
    }
}

#[test]
fn TestTASK_Statuses_MergeFailedKeepsBranchOutstanding() {
    let h = H::new();
    task_start(&h, "  verify_command: \"false\"\n", "", SIMPLE_WF);
    h.hook("implementing", "echo done > work.txt");
    let before = h.must_git(&["rev-parse", "main"]);
    let id = task_create(&h, &["--title", "t", "work"]);
    h.wait_status(id, "merge-failed");
    if task_field(&h, id, "error_message").is_empty() {
        errorf!(h, "merge-failed task has no error message");
    }
    let after = h.must_git(&["rev-parse", "main"]);
    if after != before {
        errorf!(h, "main moved from {before} to {after}");
    }
    let branch = task_field(&h, id, "branch");
    let branch_ref = format!("refs/heads/{branch}");
    if h.git(&["rev-parse", "--verify", "--quiet", &branch_ref])
        .code
        != 0
    {
        errorf!(h, "branch {branch:?} is gone");
    }
}

#[test]
fn TestTASK_StatusGroups_TerminalAndNonTerminal() {
    let h = H::new();
    let workflows = format!("{SIMPLE_WF}{HUMAN_WF}{GATE_WF}");
    task_start(
        &h,
        "  verify_command: \"test -e $HOME/verify-ok\"\n",
        "retry: {max_attempts: 0}\n",
        &workflows,
    );
    h.hook("holding", "exit 1");
    h.hook(
        "implementing",
        r#"echo "$RANDOM" > "work-$SAKUSEN_TASK_ID.txt""#,
    );
    let mcp = h.mcp();

    let pending = task_create(
        &h,
        &[
            "--title",
            "p",
            "--workflow",
            "simple",
            "--not-before",
            FAR_FUTURE,
            "p",
        ],
    );
    h.wait_status(pending, "pending");
    let human = task_create(&h, &["--title", "h", "--workflow", "human", "h"]);
    h.wait_status(human, "awaiting-approval");
    for (id, status) in [(pending, "pending"), (human, "awaiting-approval")] {
        task_mcp_fails(
            &h,
            &mcp,
            &format!("task is not terminal (status: {status})"),
            "continue_task",
            json!({"task_id": id, "workflow": "simple"}),
        );
        task_fails(
            &h,
            &format!("task must be completed or failed to revert (status: {status})"),
            &["revert", &id.to_string()],
        );
    }
    task_fails(
        &h,
        "task is not in a continuable state (status: pending)",
        &["continue", &pending.to_string()],
    );

    let failed = task_create(&h, &["--title", "f", "--workflow", "gated", "f"]);
    h.wait_status(failed, "failed");
    let merge_failed = task_create(&h, &["--title", "m", "--workflow", "simple", "m"]);
    h.wait_status(merge_failed, "merge-failed");
    task_open(&h, "verify-ok");
    let completed = task_create(&h, &["--title", "c", "--workflow", "simple", "c"]);
    h.wait_status(completed, "completed");
    for id in [failed, merge_failed, completed] {
        let out = h.sakusen(&["revert", &id.to_string()]);
        if out.stderr.contains("must be completed or failed") {
            errorf!(
                h,
                "revert of terminal task {id} refused as non-terminal: {}",
                out.stderr
            );
        }
    }
}

#[test]
fn TestTASK_Transitions_TerminalTasksLeaveOnlyByReset() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", &format!("{SIMPLE_WF}{GATE_WF}"));
    h.hook("holding", r#"if [ ! -e "$HOME/pass" ]; then exit 1; fi"#);

    let done = task_create(&h, &["--title", "c", "--workflow", "simple", "c"]);
    h.wait_status(done, "completed");
    task_fails(
        &h,
        "task is not startable (status: completed)",
        &["start", &done.to_string()],
    );
    h.wait_status(done, "completed");

    let failed = task_create(&h, &["--title", "f", "--workflow", "gated", "f"]);
    h.wait_status(failed, "failed");
    task_fails(
        &h,
        "task is not startable (status: failed)",
        &["start", &failed.to_string()],
    );
    h.wait_status(failed, "failed");

    task_open(&h, "pass");
    h.must_sakusen(&["retry", &failed.to_string()]);
    h.wait_status(failed, "completed");
}

#[test]
fn TestTASK_RetryMerge_ConcurrentRequestsHaveOneWinner() {
    let h = H::new();
    task_start(
        &h,
        "  verify_command: \"test -e $HOME/armed && { touch $HOME/verifying; while [ ! -e $HOME/release ]; do sleep 0.05; done; } || test -e $HOME/armed\"\n",
        "",
        SIMPLE_WF,
    );
    h.hook("implementing", "echo done > work.txt");
    let id = task_create(&h, &["--title", "t", "work"]);
    h.wait_status(id, "merge-failed");

    task_open(&h, "armed");
    let sid = id.to_string();
    let results: Vec<Output> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..2)
            .map(|_| scope.spawn(|| h.sakusen(&["retry-merge", &sid])))
            .collect();
        runs.into_iter().filter_map(|run| run.join().ok()).collect()
    });
    let wins = results.iter().filter(|r| r.code == 0).count();
    let losses: Vec<&str> = results
        .iter()
        .filter(|r| r.code != 0)
        .map(|r| r.stderr.as_str())
        .collect();
    if wins != 1
        || losses.len() != 1
        || !losses[0].contains("task is not merge-failed (status: finalizing)")
    {
        errorf!(
            h,
            "wins={wins} losses={losses:?}, want one win and one not-merge-failed loss"
        );
    }
    task_open(&h, "release");
    h.wait_status(id, "completed");
}

#[test]
fn TestTASK_Timestamps_StartedAtWriteOnceAcrossGate() {
    let h = H::new();
    task_start(&h, "", "", HUMAN_WF);
    let id = task_create(&h, &["--title", "t", "--workflow", "human", "work"]);
    h.wait_status(id, "awaiting-approval");
    let started = task_field(&h, id, "started_at");
    if started.is_empty() {
        fatalf!(h, "started_at unset at the gate");
    }
    let completed = task_field(&h, id, "completed_at");
    if !completed.is_empty() {
        errorf!(h, "completed_at = {completed:?} before completion");
    }
    h.must_sakusen(&["continue", &id.to_string()]);
    h.wait_status(id, "completed");
    task_expect(&h, id, "started_at", &started);
    if task_field(&h, id, "completed_at").is_empty() {
        errorf!(h, "completed_at unset after completion");
    }
}

#[test]
fn TestTASK_Timestamps_RetryClearsStartAndCompletion() {
    let h = H::new();
    task_start(&h, "", "max_workers: 1\n", &format!("{SIMPLE_WF}{GATE_WF}"));
    let id = task_create(&h, &["--title", "t", "--workflow", "simple", "work"]);
    h.wait_status(id, "completed");
    // A held task fills the only worker, so the retried task cannot be claimed
    // again before the retry response is read back.
    h.hook("holding", &task_hold("slot"));
    task_create(&h, &["--title", "s", "--workflow", "gated", "slot"]);
    task_await_started(&h, "slot");
    let reset = task_decode(
        &h,
        &task_call(&h, &h.mcp(), "retry_task", json!({"task_id": id})),
    );
    if reset["status"] != "pending" {
        errorf!(h, "status = {}, want pending", reset["status"]);
    }
    for field in ["started_at", "completed_at"] {
        if !reset[field].is_null() {
            errorf!(h, "{field} = {} after retry, want cleared", reset[field]);
        }
    }
    task_open(&h, "slot");
    h.eventually(TASK_WAIT, "retried run stamps started_at", || {
        task_field(&h, id, "status") == "completed" && !task_field(&h, id, "started_at").is_empty()
    });
}

#[test]
fn TestTASK_Timestamps_AgentFailureSetsCompletedAt() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", SIMPLE_WF);
    h.hook("implementing", "exit 1");
    let id = task_create(&h, &["--title", "t", "work"]);
    h.wait_status(id, "failed");
    if task_field(&h, id, "completed_at").is_empty() {
        errorf!(h, "completed_at unset on a failed task");
    }
}

#[test]
fn TestTASK_Timestamps_MergeFailedSetsCompletedAt() {
    let h = H::new();
    task_start(&h, "  verify_command: \"false\"\n", "", SIMPLE_WF);
    h.hook("implementing", "echo done > work.txt");
    let id = task_create(&h, &["--title", "t", "work"]);
    h.wait_status(id, "merge-failed");
    if task_field(&h, id, "completed_at").is_empty() {
        errorf!(h, "completed_at unset on a merge-failed task");
    }
}

#[test]
fn TestTASK_Create_InputHandling() {
    let h = H::new();
    h.must_git(&["branch", "feat"]);
    let pinned_wf = "  - name: pinned\n    input: \"  pinned input  \"\n    steps:\n      - name: s\n        prompt: \"p\"\n";
    task_start(&h, "", "", &format!("{SIMPLE_WF}{pinned_wf}{TMUX_WF}"));
    let mcp = h.mcp();

    let id = task_create(&h, &["--title", "t", "--no-worktree", "  spaced  "]);
    task_expect(&h, id, "input", "spaced");

    let out = h.sakusen_stdin(
        "  line one\nline two\n",
        &["create", "--title", "t", "--no-worktree"],
    );
    if out.code != 0 {
        fatalf!(h, "create from stdin: exit {}: {}", out.code, out.stderr);
    }
    let stdin_id = task_id_from(&h, &out.stdout);
    task_expect(&h, stdin_id, "input", "line one\nline two");

    let required = "input is required (provide as argument or via stdin)";
    task_fails(
        &h,
        required,
        &["create", "--title", "t", "--workflow", "simple"],
    );
    task_fails(
        &h,
        required,
        &["create", "--title", "t", "--workflow", "simple", "   "],
    );
    task_mcp_fails(
        &h,
        &mcp,
        "input cannot be empty",
        "create_task",
        json!({"input": "   ", "workflow": "simple", "project_path": h.project_dir}),
    );

    let pinned = task_create(
        &h,
        &["--title", "t", "--workflow", "pinned", "--no-worktree"],
    );
    task_expect(&h, pinned, "input", "pinned input");
    let checkout = task_create(&h, &["--workflow", "simple", "--checkout", "feat"]);
    task_expect(&h, checkout, "input", "");
    let tmux_first = task_create(&h, &["--workflow", "tmuxy", "--no-worktree"]);
    task_expect(&h, tmux_first, "input", "");

    let created = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "x", "workflow": "simple", "project_path": h.project_dir, "worktree": false, "images": ["/b.png", "/a.png"]}),
    );
    if created["images"] != json!(["/b.png", "/a.png"]) {
        errorf!(h, "images = {}, want [/b.png /a.png]", created["images"]);
    }
}

#[test]
fn TestTASK_Create_Rejections() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let mcp = h.mcp();

    let want = format!(
        "unknown workflow \"nope\" for project {} (check the `workflows:` list in .sakusen.yml)",
        h.project_dir
    );
    task_fails(
        &h,
        &want,
        &["create", "--title", "t", "--workflow", "nope", "x"],
    );
    task_fails(
        &h,
        "",
        &["create", "--title", "t", "--track", "no-such-track", "x"],
    );
    let n = task_count(&h);
    if n != 0 {
        errorf!(h, "rejected creates left {n} tasks");
    }

    let track = task_decode(
        &h,
        &task_call(
            &h,
            &mcp,
            "create_track",
            json!({"name": "bad wf", "workflow": "ghost", "project_path": h.project_dir}),
        ),
    );
    let slug = track["slug"].as_str().unwrap_or_default();
    task_fails(
        &h,
        &format!("track \"{slug}\" references unknown workflow \"ghost\""),
        &["create", "--title", "t", "--track", slug, "x"],
    );
    let n = task_count(&h);
    if n != 0 {
        errorf!(h, "rejected creates left {n} tasks");
    }

    for none in ["none", " NoNe "] {
        let created = task_mcp_create(
            &h,
            &mcp,
            json!({"input": "x", "workflow": "simple", "track": none, "project_path": h.project_dir, "worktree": false}),
        );
        if !created["track_id"].is_null() {
            errorf!(
                h,
                "track {none:?}: track_id = {}, want none",
                created["track_id"]
            );
        }
    }
}

#[test]
fn TestTASK_Create_UnknownProjectIsRegistered() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let other = h.add_project(&task_yaml(&h, "", "", SIMPLE_WF));
    let created = task_mcp_create(
        &h,
        &h.mcp(),
        json!({"input": "x", "workflow": "simple", "project_path": other}),
    );
    if created["project_path"] != other.as_str() {
        errorf!(
            h,
            "project_path = {}, want {other}",
            created["project_path"]
        );
    }
    let out = h.must_sakusen(&["projects", "list"]);
    if !out.contains(&other) {
        errorf!(h, "projects list lacks {other}:\n{out}");
    }
}

#[test]
fn TestTASK_CreateOptions_Precedence() {
    let h = H::new();
    h.must_git(&["branch", "feat"]);
    h.must_git(&["branch", "other"]);
    let pins = "  - name: pins\n    branch: pin-branch\n    target: other\n    workdir: sub\n    steps:\n      - name: s\n        prompt: \"p\"\n  - name: pinoff\n    worktree: false\n    steps:\n      - name: s\n        prompt: \"p\"\n";
    task_start(&h, "", "", &format!("{SIMPLE_WF}{pins}"));
    let mcp = h.mcp();
    let create = |args: &[&str]| {
        let mut all = vec!["--title", "t", "--not-before", FAR_FUTURE];
        all.extend_from_slice(args);
        task_create(&h, &all)
    };

    let def = create(&["x"]);
    task_expect(&h, def, "workflow", "");
    task_expect(&h, def, "worktree", "true");

    let pinned = create(&["--workflow", "pins", "x"]);
    task_expect(&h, pinned, "workflow", "pins");
    task_expect(&h, pinned, "branch_name", "pin-branch");
    task_expect(&h, pinned, "target_branch", "other");
    task_expect(&h, pinned, "workdir", "sub");
    let pin_off = create(&["--workflow", "pinoff", "x"]);
    task_expect(&h, pin_off, "worktree", "false");

    let explicit = create(&[
        "--workflow",
        "pins",
        "--target",
        "main",
        "--workdir",
        "elsewhere/./deep",
        "--branch",
        "mine",
        "x",
    ]);
    task_expect(&h, explicit, "branch_name", "mine");
    task_expect(&h, explicit, "target_branch", "main");
    task_expect(&h, explicit, "workdir", "elsewhere/deep");

    let checkout = create(&["--workflow", "pins", "--checkout", "feat", "x"]);
    task_expect(&h, checkout, "checkout_branch", "feat");
    task_expect(&h, checkout, "branch_name", "");

    let over = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "x", "workflow": "pinoff", "worktree": true, "not_before": FAR_FUTURE, "project_path": h.project_dir}),
    );
    if over["worktree"] != true {
        errorf!(h, "explicit worktree true over a pin: {}", over["worktree"]);
    }

    let no_wt = create(&["--no-worktree", "x"]);
    task_expect(&h, no_wt, "worktree", "false");

    let after = create(&["x"]);
    task_expect(&h, after, "worktree", "true");
    task_expect(&h, after, "workflow", "");

    task_fails(
        &h,
        "cannot specify both --checkout and --branch",
        &[
            "create",
            "--title",
            "t",
            "--checkout",
            "feat",
            "--branch",
            "mine",
            "x",
        ],
    );
    let count = task_count(&h);
    task_fails(
        &h,
        "",
        &["create", "--title", "t", "--workdir", "../escape", "x"],
    );
    let n = task_count(&h);
    if n != count {
        errorf!(h, "rejected workdir created a task: {count} -> {n}");
    }
}

#[test]
fn TestTASK_CreateOptions_TrackWorkflowBelowExplicit() {
    let h = H::new();
    task_start(&h, "", "", &format!("{SIMPLE_WF}{HUMAN_WF}"));
    let track = task_decode(
        &h,
        &task_call(
            &h,
            &h.mcp(),
            "create_track",
            json!({"name": "flow", "workflow": "human", "project_path": h.project_dir}),
        ),
    );
    let slug = track["slug"].as_str().unwrap_or_default();

    let from_track = task_create(
        &h,
        &[
            "--title",
            "t",
            "--track",
            slug,
            "--not-before",
            FAR_FUTURE,
            "x",
        ],
    );
    task_expect(&h, from_track, "workflow", "human");
    let explicit = task_create(
        &h,
        &[
            "--title",
            "t",
            "--track",
            slug,
            "--workflow",
            "simple",
            "--not-before",
            FAR_FUTURE,
            "x",
        ],
    );
    task_expect(&h, explicit, "workflow", "simple");
}

#[test]
fn TestTASK_Priorities() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let mcp = h.mcp();

    for p in ["low", "medium", "high", "urgent"] {
        let id = task_create(
            &h,
            &[
                "--title",
                "t",
                "--not-before",
                FAR_FUTURE,
                "--priority",
                p,
                "x",
            ],
        );
        task_expect(&h, id, "priority", p);
    }
    let id = task_create(&h, &["--title", "t", "--not-before", FAR_FUTURE, "x"]);
    task_expect(&h, id, "priority", "medium");

    let invalid = r#"invalid priority "bogus" (allowed: low, medium, high, urgent)"#;
    task_fails(
        &h,
        invalid,
        &["create", "--title", "t", "--priority", "bogus", "x"],
    );
    task_fails(
        &h,
        invalid,
        &["edit", &id.to_string(), "--priority", "bogus"],
    );
    task_expect(&h, id, "priority", "medium");

    h.must_sakusen(&["edit", &id.to_string(), "--priority", "urgent"]);
    task_expect(&h, id, "priority", "urgent");

    let created = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "x", "workflow": "simple", "priority": "bogus", "not_before": FAR_FUTURE, "project_path": h.project_dir}),
    );
    if created["priority"] != "medium" {
        errorf!(
            h,
            "invalid priority over MCP = {}, want medium",
            created["priority"]
        );
    }
}

#[test]
fn TestTASK_Title_DerivedAndSanitised() {
    let h = H::new();
    h.must_git(&["branch", "feat"]);
    task_start(&h, "", "", &format!("{SIMPLE_WF}{TMUX_WF}"));
    let mcp = h.mcp();
    let a20 = "a".repeat(20);
    let a60 = "a".repeat(60);
    let cases = [
        (
            "first_line",
            "first line\nsecond".to_string(),
            "first line".to_string(),
        ),
        (
            "carriage_return",
            "first\rsecond".to_string(),
            "first".to_string(),
        ),
        (
            "tabs_and_runs",
            "a\t b    c".to_string(),
            "a b c".to_string(),
        ),
        ("control_chars", "a\x01b".to_string(), "ab".to_string()),
        ("cut_at_80", "x".repeat(100), format!("{}…", "x".repeat(77))),
        (
            "back_to_space",
            format!("{a60} {}", "b".repeat(40)),
            format!("{a60}…"),
        ),
        (
            "early_space_ignored",
            format!("{a20} {}", "b".repeat(90)),
            format!("{a20} {}…", "b".repeat(56)),
        ),
    ];
    for (name, input, want) in &cases {
        h.sub(name, || {
            let created = task_mcp_create(
                &h,
                &mcp,
                json!({"input": input, "workflow": "simple", "worktree": false, "not_before": FAR_FUTURE, "project_path": h.project_dir}),
            );
            if created["title"] != want.as_str() {
                errorf!(h, "title = {}, want {want:?}", created["title"]);
            }
        });
    }

    let caller = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "ignored", "title": "Named", "workflow": "simple", "worktree": false, "not_before": FAR_FUTURE, "project_path": h.project_dir}),
    );
    if caller["title"] != "Named" {
        errorf!(h, "caller title = {}", caller["title"]);
    }
    let checkout = task_create(
        &h,
        &[
            "--workflow",
            "simple",
            "--checkout",
            "feat",
            "--not-before",
            FAR_FUTURE,
        ],
    );
    task_expect(&h, checkout, "title", "⎇ feat");
    let tmux_first = task_create(
        &h,
        &[
            "--workflow",
            "tmuxy",
            "--no-worktree",
            "--not-before",
            FAR_FUTURE,
        ],
    );
    task_expect(&h, tmux_first, "title", "tmux: tmuxy");
}

#[test]
fn TestTASK_Title_CutOnCharacterBoundary() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let input = format!("{}éééé", "a".repeat(79));
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": input, "workflow": "simple", "worktree": false, "not_before": FAR_FUTURE, "project_path": h.project_dir}),
    );
    if is_err {
        setup_fail(&format!("create_task: {text}"));
    }
    let want = format!("{}…", "a".repeat(77));
    let created = task_decode(&h, &text);
    if created["title"] != want.as_str() {
        errorf!(
            h,
            "title = {}, want 77 ASCII bytes and an ellipsis with no split character",
            created["title"]
        );
    }
}

#[test]
fn TestTASK_Title_CallerTitleSkipsGeneration() {
    let h = H::new();
    task_start(&h, "", "summarizer: {agent: stub}\n", SIMPLE_WF);
    h.respond_purpose("title", "AI title");
    let id = task_create(
        &h,
        &[
            "--title",
            "Mine",
            "--workflow",
            "simple",
            "--no-worktree",
            "--not-before",
            FAR_FUTURE,
            "work",
        ],
    );
    task_await_refined(&h, id);
    task_expect(&h, id, "title", "Mine");
    let calls = h.stub_calls("title").len();
    if calls != 0 {
        errorf!(h, "title summarizer ran {calls} times for a caller title");
    }
}

#[test]
fn TestTASK_Title_CallerTitleNormalisedAfterRefinement() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(
        &h,
        &[
            "--title",
            "  spaced  ",
            "--no-worktree",
            "--not-before",
            FAR_FUTURE,
            "work",
        ],
    );
    task_await_refined(&h, id);
    task_expect(&h, id, "title", "spaced");
}

#[test]
fn TestTASK_Title_WhitespaceOnlyCountsAsNoTitle() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(
        &h,
        &[
            "--title",
            "   ",
            "--no-worktree",
            "--not-before",
            FAR_FUTURE,
            "derived title",
        ],
    );
    task_await_refined(&h, id);
    task_expect(&h, id, "title", "derived title");
}

#[test]
fn TestTASK_Slug_CallerNormalisation() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let cases = [
        ("lowercase_and_runs", "Hello,  World!!", "hello-world"),
        ("trim_dashes", "--edge--", "edge"),
        (
            "limit_on_word_boundary",
            "aaaaaaaaaaaa-bbbbbbbbbbb-ccc",
            "aaaaaaaaaaaa-bbbbbbbbbbb",
        ),
        (
            "mid_word_back_to_dash",
            "aaaaaaaaaaaaaaa-bbbbbbbbbbbbbbb",
            "aaaaaaaaaaaaaaa",
        ),
        (
            "mid_word_early_dash_kept",
            "aaaa-bbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "aaaa-bbbbbbbbbbbbbbbbbbb",
        ),
        ("empty_counts_as_absent", "!!!", "fallback-title"),
    ];
    for (name, slug, want) in cases {
        h.sub(name, || {
            let id = task_create(
                &h,
                &[
                    "--title",
                    "Fallback Title",
                    "--slug",
                    slug,
                    "--no-worktree",
                    "--not-before",
                    FAR_FUTURE,
                    "x",
                ],
            );
            task_await_refined(&h, id);
            task_expect(&h, id, "slug", want);
        });
    }
}

#[test]
fn TestTASK_Slug_GeneratedAnswers() {
    subtests(
        &[
            (
                "  Generated.Slug_that-is-much-longer-than-the-limit\n",
                "Generated.Slug_that-is-much-longer-than-the-limit",
            ),
            ("two words", "my-title"),
            ("-bad-", "my-title"),
            ("a..b", "my-title"),
            ("\n", "my-title"),
        ],
        |(answer, want)| {
            let h = H::new();
            task_start(&h, "", "summarizer: {slug_agent: stub}\n", SIMPLE_WF);
            h.respond_purpose("slug", answer);
            let id = task_create(
                &h,
                &[
                    "--title",
                    "My Title",
                    "--no-worktree",
                    "--not-before",
                    FAR_FUTURE,
                    "work",
                ],
            );
            task_await_refined(&h, id);
            task_expect(&h, id, "slug", want);
        },
    );
}

#[test]
fn TestTASK_Slug_CallerBeatsGenerated() {
    let h = H::new();
    task_start(&h, "", "summarizer: {slug_agent: stub}\n", SIMPLE_WF);
    h.respond_purpose("slug", "from-ai");
    let id = task_create(
        &h,
        &[
            "--title",
            "T",
            "--slug",
            "From Caller",
            "--no-worktree",
            "--not-before",
            FAR_FUTURE,
            "x",
        ],
    );
    task_expect(&h, id, "slug", "from-caller");
    task_await_refined(&h, id);
    task_expect(&h, id, "slug", "from-caller");
    let calls = h.stub_calls("slug").len();
    if calls != 0 {
        errorf!(h, "slug summarizer ran {calls} times for a caller slug");
    }
}

#[test]
fn TestTASK_Identity_RefinementRunsAfterCreateReturns() {
    let h = H::new();
    let script = task_slow_summarizer(&h, "gate", "cat >/dev/null\necho 'Refined Title'\n");
    task_start_with_sum_agent(&h, &script, "summarizer: {agent: sum}\n", SIMPLE_WF);
    let id = task_create(&h, &["--workflow", "simple", "some raw input"]);
    task_await_started(&h, "gate");
    h.consistently(
        Duration::from_millis(300),
        "task stays in init during refinement",
        || task_field(&h, id, "status") == "init",
    );
    task_expect(&h, id, "title", "some raw input");
    task_open(&h, "gate");
    h.wait_status(id, "completed");
    task_expect(&h, id, "title", "Refined Title");
    task_expect(&h, id, "slug", "refined-title");
}

#[test]
fn TestTASK_Identity_FailedTitleCallKeepsSlug() {
    let h = H::new();
    let script = task_script(
        &h,
        "summarizer.sh",
        "cat >/dev/null\nif [ \"$SAKUSEN_PURPOSE\" = slug ]; then echo good-slug; exit 0; fi\nexit 1\n",
    );
    task_start_with_sum_agent(
        &h,
        &script,
        "summarizer: {agent: sum, slug_agent: sum}\n",
        SIMPLE_WF,
    );
    let id = task_create(
        &h,
        &[
            "--no-worktree",
            "--not-before",
            FAR_FUTURE,
            "initial title text",
        ],
    );
    h.wait_status(id, "pending");
    task_expect(&h, id, "title", "initial title text");
    task_expect(&h, id, "slug", "good-slug");
}

#[test]
fn TestTASK_Identity_BranchResolution() {
    let h = H::new();
    h.must_git(&["branch", "feat"]);
    task_start(&h, "", "", SIMPLE_WF);

    let none = task_create(
        &h,
        &[
            "--title",
            "t",
            "--no-worktree",
            "--not-before",
            FAR_FUTURE,
            "x",
        ],
    );
    h.wait_status(none, "pending");
    task_expect(&h, none, "branch", "");

    let checkout = task_create(
        &h,
        &[
            "--title",
            "t",
            "--checkout",
            "feat",
            "--not-before",
            FAR_FUTURE,
            "x",
        ],
    );
    h.wait_status(checkout, "pending");
    task_expect(&h, checkout, "branch", "feat");

    let tmpl = task_create(
        &h,
        &[
            "--title",
            "t",
            "--branch",
            "topic/{{task.id}}",
            "--not-before",
            FAR_FUTURE,
            "x",
        ],
    );
    h.wait_status(tmpl, "pending");
    task_expect(&h, tmpl, "branch", &format!("topic/{tmpl}"));
}

#[test]
fn TestTASK_Identity_CascadeDuringRefinementStaysFailed() {
    let h = H::new();
    let script = task_slow_summarizer(&h, "gate", "cat >/dev/null\necho Title\n");
    task_start_with_sum_agent(&h, &script, "summarizer: {agent: sum}\nretry: {max_attempts: 0}\n", GATE_WF);
    h.hook("holding", &format!("{}exit 1\n", task_hold("run")));
    let mcp = h.mcp();
    let blocker = task_create(
        &h,
        &["--title", "b", "--slug", "b", "--workflow", "gated", "b"],
    );
    task_await_started(&h, "run");
    let created = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "dep", "workflow": "gated", "blocked_by": [blocker], "project_path": h.project_dir}),
    );
    let dep = task_value_id(&h, &created);
    task_await_started(&h, "gate");
    task_open(&h, "run");
    h.wait_status(dep, "failed");
    task_open(&h, "gate");
    h.consistently(
        Duration::from_secs(1),
        "cascaded task is not promoted",
        || task_field(&h, dep, "status") == "failed",
    );
}

#[test]
fn TestTASK_TmuxDirect_StartsSessionAndSkipsRefinement() {
    let h = H::new();
    h.must_git(&["branch", "feat"]);
    task_start(
        &h,
        "",
        "summarizer: {agent: stub, slug_agent: stub}\n",
        SIMPLE_WF,
    );
    let created = task_mcp_create(
        &h,
        &h.mcp(),
        json!({"input": "  direct prompt  ", "title": "Direct Title", "slug": "ignored-slug", "tmux_direct": true, "checkout_branch": "feat", "project_path": h.project_dir}),
    );
    let id = task_value_id(&h, &created);
    h.wait_status(id, "tmux");
    task_expect(&h, id, "slug", "direct-title");
    task_expect(&h, id, "branch", "feat");
    if h.tmux_sessions().is_empty() {
        errorf!(h, "no tmux session on the private server");
    }
    let calls = h.stub_calls("title").len() + h.stub_calls("slug").len();
    if calls != 0 {
        errorf!(h, "refinement ran for a direct task: {calls} calls");
    }
    let prompt = h.captured_prompt(id, "tmux-direct");
    if prompt.trim() != "direct prompt" {
        errorf!(h, "initial prompt = {prompt:?}");
    }
}

#[test]
fn TestTASK_TmuxDirect_SetupFailureFailsTask() {
    let h = H::new();
    h.write_config(&format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: headless\n    command: {:?}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: merge\nworkflows:\n{SIMPLE_WF}",
        h.stub_path
    ));
    h.start_daemon();
    let created = task_mcp_create(
        &h,
        &h.mcp(),
        json!({"input": "direct", "tmux_direct": true, "project_path": h.project_dir}),
    );
    let id = task_value_id(&h, &created);
    h.wait_status_in(id, "failed", Duration::from_secs(10));
    if task_field(&h, id, "error_message").is_empty() {
        errorf!(h, "failed direct task has no error message");
    }
}

#[test]
fn TestTASK_Blockers_ReferenceValidation() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", &format!("{SIMPLE_WF}{GATE_WF}"));
    h.hook("holding", "exit 1");
    let mcp = h.mcp();
    let other = h.add_project(&task_yaml(&h, "", "", SIMPLE_WF));
    let args = |input: String, extra: Value| {
        let mut args = json!({"input": input, "workflow": "simple", "project_path": h.project_dir});
        if let (Some(map), Some(extra)) = (args.as_object_mut(), extra.as_object()) {
            map.extend(extra.clone());
        }
        args
    };

    task_mcp_fails(
        &h,
        &mcp,
        "task #999 referenced in input does not exist",
        "create_task",
        args("see {{tasks.999.context}}".to_string(), json!({})),
    );
    let foreign = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "f", "workflow": "simple", "not_before": FAR_FUTURE, "project_path": other}),
    );
    let foreign_id = task_value_id(&h, &foreign);
    task_mcp_fails(
        &h,
        &mcp,
        &format!("task #{foreign_id} referenced in input belongs to another project"),
        "create_task",
        args(format!("see {{{{tasks.{foreign_id}.context}}}}"), json!({})),
    );

    let failed = task_create(&h, &["--title", "f", "--workflow", "gated", "f"]);
    h.wait_status(failed, "failed");
    task_mcp_fails(
        &h,
        &mcp,
        &format!("task #{failed} referenced in input is failed"),
        "create_task",
        args(format!("see {{{{tasks.{failed}.context}}}}"), json!({})),
    );
    task_mcp_fails(
        &h,
        &mcp,
        &format!("task #{failed} in blocked_by is failed"),
        "create_task",
        args("x".to_string(), json!({"blocked_by": [failed]})),
    );

    let done = task_create(&h, &["--title", "c", "--workflow", "simple", "c"]);
    h.wait_status(done, "completed");
    let no_block = task_mcp_create(
        &h,
        &mcp,
        args(
            format!("see {{{{tasks.{done}.context}}}}"),
            json!({"not_before": FAR_FUTURE}),
        ),
    );
    let ids = task_ids(&no_block["blocked_by"]);
    if !ids.is_empty() {
        errorf!(h, "completed reference added blockers: {ids:?}");
    }

    let parked = ["--workflow", "simple", "--not-before", FAR_FUTURE];
    let a = task_create(&h, &[&["--title", "a"], &parked[..], &["a"]].concat());
    let b = task_create(&h, &[&["--title", "b"], &parked[..], &["b"]].concat());
    let blocked = task_mcp_create(
        &h,
        &mcp,
        args(
            format!("{{{{tasks.{b}.context}}}} {{{{tasks.{a}.context}}}}"),
            json!({"blocked_by": [a]}),
        ),
    );
    let got = task_ids(&blocked["blocked_by"]);
    if got != [a, b] {
        errorf!(
            h,
            "blocked_by = {got:?}, want explicit then automatic: {:?}",
            [a, b]
        );
    }
}

#[test]
fn TestTASK_Blockers_MergeFailedBlockerAccepted() {
    let h = H::new();
    task_start(&h, "  verify_command: \"false\"\n", "", SIMPLE_WF);
    h.hook("implementing", "echo done > work.txt");
    let mcp = h.mcp();
    let blocker = task_create(&h, &["--title", "m", "--workflow", "simple", "m"]);
    h.wait_status(blocker, "merge-failed");
    let created = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "x", "workflow": "simple", "blocked_by": [blocker], "project_path": h.project_dir}),
    );
    let got = task_ids(&created["blocked_by"]);
    if got != [blocker] {
        errorf!(h, "blocked_by = {got:?}");
    }
    task_mcp_fails(
        &h,
        &mcp,
        &format!("task #{blocker} referenced in input is merge-failed"),
        "create_task",
        json!({"input": format!("{{{{tasks.{blocker}.context}}}}"), "workflow": "simple", "project_path": h.project_dir}),
    );
}

#[test]
fn TestTASK_Blockers_UnknownIDFailsCreate() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "x", "workflow": "simple", "blocked_by": [999], "project_path": h.project_dir}),
    );
    if !is_err {
        errorf!(h, "create with an unknown blocker succeeded: {text}");
    }
}

#[test]
fn TestTASK_Dependencies_Editing() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let parked = ["--title", "t", "--not-before", FAR_FUTURE, "x"];
    let a = task_create(&h, &parked);
    let b = task_create(&h, &parked);
    let c = task_create(&h, &parked);
    let (sa, sb, sc) = (a.to_string(), b.to_string(), c.to_string());

    h.must_sakusen(&["depends-on", "add", &sb, &sa]);
    h.must_sakusen(&["depends-on", "add", &sc, &sb]);
    h.must_sakusen(&["depends-on", "add", &sc, &sb]);
    let got = task_ids(&h.task(c)["blocked_by"]);
    if got.len() != 1 {
        errorf!(h, "duplicate edge changed blockers: {got:?}");
    }
    task_fails(
        &h,
        "adding this dependency would create a cycle",
        &["depends-on", "add", &sa, &sc],
    );
    task_fails(
        &h,
        "a task cannot depend on itself",
        &["depends-on", "add", &sa, &sa],
    );
    task_fails(
        &h,
        "task #999 not found",
        &["depends-on", "add", &sa, "999"],
    );
    task_fails(
        &h,
        "task #999 not found",
        &["depends-on", "add", "999", &sa],
    );

    h.must_sakusen(&["depends-on", "rm", &sc, &sb]);
    let got = task_ids(&h.task(c)["blocked_by"]);
    if !got.is_empty() {
        errorf!(h, "blockers after rm: {got:?}");
    }

    task_call(
        &h,
        &h.mcp(),
        "update_task",
        json!({"task_id": c, "add_blocked_by": [a]}),
    );
    let got = task_ids(&h.task(c)["blocked_by"]);
    if got != [a] {
        errorf!(h, "blockers after add_blocked_by: {got:?}");
    }
}

#[test]
fn TestTASK_Cascade_FailsTransitiveDependents() {
    let h = H::new();
    task_start(&h, "", "retry: {max_attempts: 0}\n", &format!("{SIMPLE_WF}{GATE_WF}"));
    h.hook("holding", &format!("{}exit 1\n", task_hold("gate")));
    let root = task_create(&h, &["--title", "r", "--workflow", "gated", "r"]);
    task_await_started(&h, "gate");
    let parked = ["--workflow", "simple", "--not-before", FAR_FUTURE];
    let child = task_create(&h, &[&["--title", "c"], &parked[..], &["c"]].concat());
    let grand = task_create(&h, &[&["--title", "g"], &parked[..], &["g"]].concat());
    h.must_sakusen(&["depends-on", "add", &child.to_string(), &root.to_string()]);
    h.must_sakusen(&["depends-on", "add", &grand.to_string(), &child.to_string()]);
    h.wait_status(child, "pending");
    h.wait_status(grand, "pending");

    task_open(&h, "gate");
    h.wait_status(root, "failed");
    h.wait_status(child, "failed");
    h.wait_status(grand, "failed");
    task_expect(
        &h,
        child,
        "error_message",
        &format!("blocker task #{root} failed"),
    );
    task_expect(
        &h,
        grand,
        "error_message",
        &format!("blocker task #{child} failed"),
    );
    if task_field(&h, child, "completed_at").is_empty() {
        errorf!(h, "cascaded failure did not set completed_at");
    }
}

#[test]
fn TestTASK_Cascade_MergeFailedDoesNotCascade() {
    let h = H::new();
    task_start(&h, "  verify_command: \"false\"\n", "", SIMPLE_WF);
    h.hook("implementing", "echo done > work.txt");
    let root = task_create(&h, &["--title", "r", "r"]);
    let dep = task_create(&h, &["--title", "d", "--not-before", FAR_FUTURE, "d"]);
    h.must_sakusen(&["depends-on", "add", &dep.to_string(), &root.to_string()]);
    h.wait_status(root, "merge-failed");
    h.consistently(Duration::from_secs(1), "dependent stays pending", || {
        task_field(&h, dep, "status") == "pending"
    });
}

#[test]
fn TestTASK_Edit_Fields() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let mcp = h.mcp();
    let id = task_create(&h, &["--title", "t", "--not-before", FAR_FUTURE, "x"]);
    let sid = id.to_string();
    h.wait_status(id, "pending");

    task_fails(
        &h,
        "at least one field flag is required (--title, --input, --context, --priority, --step-prompt-append)",
        &["edit", &sid],
    );

    task_succeeds(
        &h,
        &format!("Task #{id} updated (3 field(s))"),
        &[
            "edit",
            &sid,
            "--title",
            "  Raw\tTitle ",
            "--input",
            "new input",
            "--context",
            "new context",
        ],
    );
    task_expect(&h, id, "title", "  Raw\tTitle ");
    task_expect(&h, id, "input", "new input");
    task_expect(&h, id, "context", "new context");

    task_fails(
        &h,
        "task #999 referenced in input does not exist",
        &["edit", &sid, "--input", "{{tasks.999.context}}"],
    );
    task_expect(&h, id, "input", "new input");
    task_fails(
        &h,
        "task #999 referenced in context does not exist",
        &["edit", &sid, "--context", "{{tasks.999.context}}"],
    );
    task_expect(&h, id, "context", "new context");

    let first = task_create(&h, &["--title", "a", "--not-before", FAR_FUTURE, "a"]);
    let second = task_create(&h, &["--title", "b", "--not-before", FAR_FUTURE, "b"]);
    h.must_sakusen(&[
        "edit",
        &sid,
        "--input",
        &format!("{{{{tasks.{first}.context}}}}"),
    ]);
    h.must_sakusen(&[
        "edit",
        &sid,
        "--input",
        &format!("{{{{tasks.{second}.context}}}}"),
    ]);
    let got = task_ids(&h.task(id)["blocked_by"]);
    if got != [first, second] {
        errorf!(
            h,
            "blocked_by = {got:?}, want edits to accumulate: {:?}",
            [first, second]
        );
    }

    task_call(
        &h,
        &mcp,
        "create_track",
        json!({"name": "edit track", "project_path": h.project_dir}),
    );
    task_call(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "track": "edit-track"}),
    );
    if task_field(&h, id, "track_id").is_empty() {
        errorf!(h, "track not attached");
    }
    task_call(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "track": "NONE"}),
    );
    task_expect(&h, id, "track_id", "");
}

#[test]
fn TestTASK_Edit_AnyStatusAndAbortOrder() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let id = task_create(&h, &["--title", "t", "x"]);
    let sid = id.to_string();
    h.wait_status(id, "completed");
    h.must_sakusen(&["edit", &sid, "--title", "after completion"]);
    task_expect(&h, id, "title", "after completion");

    task_fails(
        &h,
        "task #999 referenced in input does not exist",
        &[
            "edit",
            &sid,
            "--title",
            "applied first",
            "--input",
            "{{tasks.999.context}}",
        ],
    );
    task_expect(&h, id, "title", "applied first");
}

#[test]
fn TestTASK_NotBefore() {
    let h = H::new();
    task_start(&h, "", "", &format!("{SIMPLE_WF}{HUMAN_WF}"));
    let mcp = h.mcp();

    let hint = "expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00";
    task_fails(
        &h,
        &format!("--not-before: invalid not-before time \"tomorrow\": {hint}"),
        &["create", "--title", "t", "--not-before", "tomorrow", "x"],
    );
    task_fails(
        &h,
        "invalid not-before time \"2026-01-02T15:04:05\": ",
        &[
            "create",
            "--title",
            "t",
            "--not-before",
            "2026-01-02T15:04:05",
            "x",
        ],
    );

    let id = task_create(
        &h,
        &[
            "--title",
            "t",
            "--not-before",
            " 2099-01-02T17:04:05+02:00 ",
            "x",
        ],
    );
    h.wait_status(id, "pending");
    task_expect(&h, id, "not_before", "2099-01-02T15:04:05Z");

    task_call(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "not_before": "2099-03-01T00:00:00Z"}),
    );
    task_expect(&h, id, "not_before", "2099-03-01T00:00:00Z");
    task_call(
        &h,
        &mcp,
        "update_task",
        json!({"task_id": id, "clear_not_before": true}),
    );
    h.wait_status(id, "completed");
    task_expect(&h, id, "not_before", "");
    task_mcp_fails(
        &h,
        &mcp,
        &format!("not_before can only be changed on a pending task (task #{id} is completed)"),
        "update_task",
        json!({"task_id": id, "not_before": FAR_FUTURE}),
    );
    task_mcp_fails(
        &h,
        &mcp,
        "not_before can only be changed on a pending task (task #999 is not found)",
        "update_task",
        json!({"task_id": 999, "clear_not_before": true}),
    );
}

#[test]
fn TestTASK_Listing_TmuxFirstThenNewest() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let mcp = h.mcp();
    let parked = [
        "--title",
        "t",
        "--no-worktree",
        "--not-before",
        FAR_FUTURE,
        "x",
    ];
    let first = task_create(&h, &parked);
    let created = task_mcp_create(
        &h,
        &mcp,
        json!({"input": "direct", "tmux_direct": true, "project_path": h.project_dir}),
    );
    let direct = task_value_id(&h, &created);
    h.wait_status(direct, "tmux");
    let last = task_create(&h, &parked);

    let list = h.sakusen_json(&["tasks"]);
    let got: Vec<i64> = list
        .as_array()
        .map(|tasks| tasks.iter().filter_map(|t| t["id"].as_i64()).collect())
        .unwrap_or_default();
    let want = [direct, last, first];
    if got != want {
        errorf!(h, "order = {got:?}, want {want:?}");
    }
}

#[test]
fn TestTASK_Listing_ScopedToProject() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let other = h.add_project(&task_yaml(&h, "", "", SIMPLE_WF));
    let mcp = h.mcp();
    let here = task_create(&h, &["--title", "t", "--not-before", FAR_FUTURE, "x"]);
    task_mcp_create(
        &h,
        &mcp,
        json!({"input": "there", "workflow": "simple", "not_before": FAR_FUTURE, "project_path": other}),
    );

    let scoped = task_decode(
        &h,
        &task_call(
            &h,
            &mcp,
            "list_tasks",
            json!({"project_path": h.project_dir}),
        ),
    );
    let ids: Vec<i64> = scoped["tasks"]
        .as_array()
        .map(|tasks| tasks.iter().filter_map(|t| t["id"].as_i64()).collect())
        .unwrap_or_default();
    if ids != [here] {
        errorf!(h, "project listing = {ids:?}, want only #{here}");
    }
    let all = task_decode(
        &h,
        &task_call(&h, &mcp, "list_tasks", json!({"all_projects": true})),
    );
    let n = all["tasks"].as_array().map_or(0, Vec::len);
    if n != 2 {
        errorf!(h, "all-projects listing has {n} tasks, want 2");
    }
}

#[test]
fn TestTASK_Wait_ValidationAndExitCodes() {
    let h = H::new();
    let expect_fail = |want: &str, args: &[&str]| {
        let out = h.sakusen_in(&h.root, args);
        if out.code != 1 || !out.stdout.is_empty() || !out.stderr.contains(want) {
            errorf!(
                h,
                "sakusen {args:?}: code={} stdout={:?} stderr={:?}, want exit 1 with {want:?}",
                out.code,
                out.stdout,
                out.stderr
            );
        }
    };
    expect_fail("invalid task ID: abc", &["wait", "abc"]);
    expect_fail("invalid task ID: 0", &["wait", "0"]);
    expect_fail(
        "--timeout must not be negative",
        &["wait", "1", "--timeout", "-1s"],
    );
    expect_fail(
        "unknown status \"bogus\" (valid: ",
        &["wait", "1", "--status", "bogus"],
    );
    expect_fail("failed to connect to daemon: ", &["wait", "1"]);

    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    expect_fail("999", &["wait", "999", "--timeout", "5s"]);
}

#[test]
fn TestTASK_Wait_MatchTimeoutAndOutput() {
    let h = H::new();
    task_start(&h, "", "", SIMPLE_WF);
    let done = task_create(&h, &["--title", "c", "c"]);
    h.wait_status(done, "completed");
    let parked = task_create(&h, &["--title", "p", "--not-before", FAR_FUTURE, "p"]);
    h.wait_status(parked, "pending");
    let (s_done, s_parked) = (done.to_string(), parked.to_string());
    let list_len = |v: &Value| v.as_array().map_or(0, Vec::len);

    let out = h.sakusen_in(
        &h.root,
        &[
            "wait",
            &s_parked,
            &s_done,
            &s_done,
            "--status",
            "completed",
            "--status",
            "completed",
        ],
    );
    if out.code != 0 {
        fatalf!(h, "wait: exit {}: {}", out.code, out.stderr);
    }
    if !out.stdout.contains("\n  ") {
        errorf!(h, "output is not indented JSON: {:?}", out.stdout);
    }
    let result = task_decode(&h, &out.stdout);
    if list_len(&result["matched"]) != 1
        || result["timed_out"] == true
        || list_len(&result["tasks"]) != 2
    {
        errorf!(h, "unexpected wait result: {result}");
    }
    if list_len(&result["tasks"]) == 2 && result["tasks"][0]["id"] != parked {
        errorf!(h, "tasks not in input order: {}", result["tasks"]);
    }

    let out = h.sakusen(&["wait", &s_done]);
    if out.code != 0 {
        errorf!(
            h,
            "default targets include completed: exit {}: {}",
            out.code,
            out.stderr
        );
    }
    let matched = task_decode(&h, &out.stdout);
    if list_len(&matched["matched"]) != 1 {
        errorf!(h, "matched = {}", matched["matched"]);
    }

    let out = h.sakusen(&["wait", &s_parked, "--status", "pending"]);
    if out.code != 0 {
        errorf!(
            h,
            "pending is a valid target: exit {}: {}",
            out.code,
            out.stdout
        );
    }

    let out = h.sakusen(&["wait", &s_parked, "--timeout", "200ms"]);
    if out.code != 2 {
        fatalf!(h, "timeout exit = {}, want 2: {}", out.code, out.stdout);
    }
    let timed = task_decode(&h, &out.stdout);
    if list_len(&timed["matched"]) != 0 || timed["timed_out"] != true {
        errorf!(h, "timeout result: {timed}");
    }
}

#[test]
fn TestTASK_Wait_WakesOnStatusChange() {
    let h = H::new();
    task_start(&h, "", "", HUMAN_WF);
    let id = task_create(&h, &["--title", "t", "--workflow", "human", "x"]);
    let out = h.sakusen(&[
        "wait",
        &id.to_string(),
        "--status",
        "awaiting-approval",
        "--timeout",
        "45s",
    ]);
    if out.code != 0 {
        fatalf!(h, "wait: exit {}: {}", out.code, out.stderr);
    }
    let result = task_decode(&h, &out.stdout);
    if result["matched"].as_array().map_or(0, Vec::len) != 1 {
        errorf!(h, "matched = {}", result["matched"]);
    }
}
