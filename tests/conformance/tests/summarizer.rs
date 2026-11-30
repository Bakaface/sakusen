#![allow(non_snake_case)]
use conformance::prelude::*;
use std::fs;
use std::path::Path;

// Upper bound only: refinement and merges slow down sharply on a busy machine.
const SUM_WAIT: Duration = Duration::from_secs(45);

const STEP_ONE: &str = "      - name: a\n        summarization_strategy: last_message\n        prompt: \"do a\"\n";
const STEPS_TWO: &str = "      - name: a\n        summarization_strategy: last_message\n        prompt: \"do a\"\n      - name: b\n        summarization_strategy: last_message\n        prompt: \"do b\"\n";
// Streams well past the 4096-byte small-chat threshold.
const BIG_CHAT: &str = "for i in $(seq 1 120); do echo \"chat line $i xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"; done\n";

/// Fails a failed step at once instead of retrying it.
const NO_RETRY: &str = "retry: {max_attempts: 0}\n";

struct Cfg<'a> {
    /// Body of the `summarizer:` block, indented; empty for no block.
    summarizer: &'a str,
    /// Further entries under `agents:`, indented.
    agents: &'a str,
    /// List items under the workflow's `steps:`.
    steps: &'a str,
    /// Further top-level keys.
    top: &'a str,
    default_agent: &'a str,
    on_complete: &'a str,
}

impl Default for Cfg<'_> {
    fn default() -> Self {
        Cfg {
            summarizer: "  agent: sum\n",
            agents: "",
            steps: STEP_ONE,
            top: "",
            default_agent: "stub",
            on_complete: "merge",
        }
    }
}

/// The summarizer agent wrapper: captures the prompt by purpose, then honours
/// per-purpose gate and failure markers before answering through the stub.
fn sum_wrapper(h: &H, name: &str, mark: &str) -> String {
    let root = &h.root;
    let path = format!("{root}/{name}.sh");
    let stub = &h.stub_path;
    h.write_file(
        &path,
        &format!(
            r#"mkdir -p {root}/prompts
cp "$SAKUSEN_PROMPT_FILE" "{root}/prompts/$SAKUSEN_PURPOSE.$$"
printf '%s\n' "$SAKUSEN_PURPOSE" >> {root}/runner-{mark}.log
if [ -f "{root}/gate-$SAKUSEN_PURPOSE" ]; then
  touch "{root}/in-$SAKUSEN_PURPOSE.$$"
  waited=0
  until [ -f "{root}/open-$SAKUSEN_PURPOSE" ]; do
    waited=$((waited + 1))
    [ "$waited" -gt 800 ] && exit 9
    sleep 0.05
  done
fi
if [ -f "{root}/fail-$SAKUSEN_PURPOSE" ]; then
  echo "fail-stdout"
  echo "fail-stderr" >&2
  exit 7
fi
exec {stub}
"#
        ),
    );
    format!("sh {path}")
}

fn sum_config(h: &H, c: Cfg) -> String {
    let stub = &h.stub_path;
    let wrapper = sum_wrapper(h, "sum", "sum");
    let summarizer = if c.summarizer.is_empty() {
        String::new()
    } else {
        format!("summarizer:\n{}", c.summarizer)
    };
    format!(
        "default_agent: {}\nagents:\n  stub:\n    mode: headless\n    command: {stub:?}\n  sum:\n    mode: headless\n    command: {wrapper:?}\n{}{summarizer}poll_interval: 100ms\ngit:\n  base_branch: main\non_complete: {}\n{}workflows:\n  - name: w\n    steps:\n{}",
        c.default_agent, c.agents, c.on_complete, c.top, c.steps
    )
}

/// Starts a daemon on a config whose steps stream nothing and whose stub answers
/// every summarizer purpose with distinct text.
fn sum_start(h: &H, c: Cfg) {
    let yaml = sum_config(h, c);
    h.write_config(&yaml);
    sum_answers(h);
    h.start_daemon();
}

fn sum_answers(h: &H) {
    h.respond_default("step output");
    h.respond_purpose("title", "Generated Title");
    h.respond_purpose("slug", "generated-slug");
    h.respond_purpose("summarize", "final summary");
    h.respond_purpose("summarize_chat", "chat summary");
    h.respond_purpose("summarize_chat_chunk", "chunk summary");
}

/// Makes each named step leave a change, so finalization is not fast-tracked.
fn sum_changes(h: &H, steps: &[&str]) {
    for step in steps {
        h.hook(step, &format!("echo {step} > change-{step}.txt\n"));
    }
}

/// Makes each named step commit its change, so the branch differs from base.
fn sum_commits(h: &H, steps: &[&str]) {
    for step in steps {
        h.hook(
            step,
            &format!(
                "echo {step} > change-{step}.txt\ngit add change-{step}.txt\ngit -c user.name=t -c user.email=t@t commit -qm {step}\n"
            ),
        );
    }
}

/// Makes `step` stream a chat past the small-chat threshold.
fn sum_chatty(h: &H, step: &str) {
    h.hook(step, &format!("echo {step} > change-{step}.txt\n{BIG_CHAT}"));
}

fn sum_field(h: &H, id: u32, field: &str) -> String {
    h.task(id)[field].as_str().unwrap_or_default().to_string()
}

fn sum_wait_field(h: &H, id: u32, field: &str, want: &str) {
    h.eventually(SUM_WAIT, &format!("task {id} {field} = {want:?}"), || {
        sum_field(h, id, field) == want
    });
}

/// Waits until refinement has finished: the task has left `init`.
fn sum_wait_refined(h: &H, id: u32) {
    h.eventually(SUM_WAIT, &format!("task {id} leaves init"), || {
        sum_field(h, id, "status") != "init"
    });
}

fn sum_wait_done(h: &H, id: u32) {
    h.wait_status_in(id, "completed", SUM_WAIT);
}

fn sum_logs(h: &H, id: u32) -> String {
    h.sakusen(&["logs", &id.to_string()]).stdout
}

fn sum_wait_log(h: &H, id: u32, want: &str) {
    h.eventually(SUM_WAIT, &format!("task {id} log has {want:?}"), || {
        sum_logs(h, id).contains(want)
    });
}

/// Prompts seen for `purpose`, in no particular order.
fn sum_prompts(h: &H, purpose: &str) -> Vec<String> {
    let dir = format!("{}/prompts", h.root);
    let prefix = format!("{purpose}.");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .collect()
}

fn sum_one_prompt(h: &H, purpose: &str) -> String {
    h.wait_stub(purpose, 1);
    let prompts = sum_prompts(h, purpose);
    if prompts.len() != 1 {
        errorf!(h, "{purpose} prompts: got {}, want 1", prompts.len());
    }
    prompts.into_iter().next().unwrap_or_default()
}

fn sum_arm(h: &H, purpose: &str) {
    h.write_file(&format!("{}/gate-{purpose}", h.root), "");
}

fn sum_await_gate(h: &H, purpose: &str, n: usize) {
    let (dir, prefix) = (h.root.clone(), format!("in-{purpose}."));
    h.eventually(SUM_WAIT, &format!("{n} calls held at {purpose}"), || {
        fs::read_dir(&dir).is_ok_and(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
                .count()
                >= n
        })
    });
}

fn sum_open(h: &H, purpose: &str) {
    h.write_file(&format!("{}/open-{purpose}", h.root), "");
}

fn sum_fail(h: &H, purpose: &str) {
    h.write_file(&format!("{}/fail-{purpose}", h.root), "");
}

fn sum_count(h: &H, purpose: &str, want: usize) {
    let got = h.stub_calls(purpose).len();
    if got != want {
        errorf!(h, "{purpose} calls: got {got}, want {want}");
    }
}

fn sum_runner_calls(h: &H, mark: &str, purpose: &str) -> usize {
    fs::read_to_string(format!("{}/runner-{mark}.log", h.root))
        .unwrap_or_default()
        .lines()
        .filter(|l| *l == purpose)
        .count()
}

/// An agent entry whose command is `body`, for answers the stub cannot give.
fn sum_agent(name: &str, body: &str) -> String {
    format!("  {name}:\n    mode: headless\n    command: {body:?}\n")
}

#[test]
fn TestSUM_Runner_AgentRunsEveryPurpose() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_done(&h, 1);
    for purpose in ["title", "slug", "summarize"] {
        if sum_runner_calls(&h, "sum", purpose) != 1 {
            errorf!(h, "{purpose} did not run once through summarizer.agent");
        }
    }
}

#[test]
fn TestSUM_Runner_SlugAgentTakesOnlySlug() {
    let h = H::new();
    let other = sum_wrapper(&h, "other", "other");
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  slug_agent: other\n",
            agents: &sum_agent("other", &other),
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_done(&h, 1);
    let got = (
        sum_runner_calls(&h, "sum", "title"),
        sum_runner_calls(&h, "sum", "slug"),
        sum_runner_calls(&h, "other", "title"),
        sum_runner_calls(&h, "other", "slug"),
    );
    if got != (1, 0, 0, 1) {
        errorf!(h, "(sum title, sum slug, other title, other slug) = {got:?}");
    }
}

#[test]
fn TestSUM_Runner_SlugWithoutOverrideUsesAgent() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_field(&h, 1, "slug", "generated-slug");
    if sum_runner_calls(&h, "sum", "slug") != 1 {
        errorf!(h, "slug call did not use the shared agent");
    }
}

#[test]
fn TestSUM_Runner_AcceptsVariantAndAliasWithRecordEnv() {
    let h = H::new();
    let wrapper = sum_wrapper(&h, "record", "record");
    let agents = format!(
        "  base:\n    mode: headless\n    command: {wrapper:?}\n    env: {{CONF_MARK: parent}}\n    variants:\n      fast: {{env: {{CONF_MARK: variant}}}}\n"
    );
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: base:fast\n  slug_agent: nick\n",
            agents: &agents,
            top: "agent_aliases:\n  nick: base\n",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_refined(&h, 1);
    let mark = |purpose: &str| {
        h.stub_calls(purpose)
            .first()
            .and_then(|c| c.env.get("CONF_MARK").cloned())
    };
    if mark("title").as_deref() != Some("variant") {
        errorf!(h, "title variant env: {:?}", mark("title"));
    }
    if mark("slug").as_deref() != Some("parent") {
        errorf!(h, "slug alias env: {:?}", mark("slug"));
    }
}

#[test]
fn TestSUM_Runner_LocalBlockReplacesGlobalWholesale() {
    let h = H::new();
    let other = sum_wrapper(&h, "other", "other");
    h.write_global_config(&format!(
        "agents:\n  other:\n    mode: headless\n    command: {other:?}\nsummarizer:\n  agent: other\n  slug_agent: other\n"
    ));
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_refined(&h, 1);
    if sum_runner_calls(&h, "other", "slug") != 0 {
        errorf!(h, "global slug_agent survived the project summarizer block");
    }
    if sum_runner_calls(&h, "sum", "slug") != 1 {
        errorf!(h, "slug call did not fall back to the project agent");
    }
}

#[test]
fn TestSUM_Runner_BareSlugCommandNotUsed() {
    let h = H::new();
    // The removal may surface as a load rejection or as an ignored key, so both
    // count; what must not happen is the bare command running.
    let marker = format!("{}/bare-slug-ran", h.root);
    let body = format!("touch {marker}; cat > /dev/null; echo bare-slug");
    let yaml = sum_config(
        &h,
        Cfg {
            summarizer: &format!("  agent: sum\n  slug_command: {body:?}\n"),
            ..Default::default()
        },
    );
    h.write_config(&yaml);
    if h.sakusen(&["validate"]).code != 0 {
        return;
    }
    sum_answers(&h);
    h.start_daemon();
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_refined(&h, 1);
    if Path::new(&marker).exists() {
        errorf!(h, "bare slug_command ran");
    }
}

#[test]
fn TestSUM_Runner_BareCommandNotUsed() {
    let h = H::new();
    let marker = format!("{}/bare-ran", h.root);
    let body = format!("touch {marker}; cat > /dev/null; echo bare");
    let yaml = sum_config(
        &h,
        Cfg {
            summarizer: &format!("  command: {body:?}\n"),
            ..Default::default()
        },
    );
    h.write_config(&yaml);
    if h.sakusen(&["validate"]).code != 0 {
        return;
    }
    sum_answers(&h);
    h.start_daemon();
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_refined(&h, 1);
    if Path::new(&marker).exists() {
        errorf!(h, "bare summarizer.command ran");
    }
}

#[test]
fn TestSUM_NoSummarizer_TaskStillRuns() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            summarizer: "",
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "Plain Input Title"]);
    sum_wait_done(&h, 1);
    let got = (sum_field(&h, 1, "title"), sum_field(&h, 1, "slug"));
    if got != ("Plain Input Title".to_string(), "plain-input-title".to_string()) {
        errorf!(h, "(title, slug) = {got:?}");
    }
    if !h.stub_calls("title").is_empty() || !h.stub_calls("summarize").is_empty() {
        errorf!(h, "summarizer ran with none configured");
    }
    let logs = sum_logs(&h, 1);
    if !logs.contains("Warning: summarizer failed") || !logs.contains("no summarizer configured") {
        errorf!(h, "no-summarizer warning missing:\n{logs}");
    }
}

#[test]
fn TestSUM_NoSummarizer_ErrorNamesOnlyAgent() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            summarizer: "",
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "plain input"]);
    sum_wait_done(&h, 1);
    let logs = sum_logs(&h, 1);
    if !logs.contains("summarizer.agent") || logs.contains("summarizer.command") {
        errorf!(h, "no-summarizer error should name only summarizer.agent:\n{logs}");
    }
}

#[test]
fn TestSUM_Agent_FileContract() {
    let h = H::new();
    let body = r#"[ -z "$(cat)" ] || echo stdin-not-empty >> "$HOME/contract-errors"; { echo "$SAKUSEN_PROMPT_FILE"; echo "$SAKUSEN_RESULT_FILE"; } >> "$HOME/contract-paths"; grep -q "contract input" "$SAKUSEN_PROMPT_FILE" || echo prompt-missing >> "$HOME/contract-errors"; if [ "$SAKUSEN_PURPOSE" = title ]; then echo "From Result File" > "$SAKUSEN_RESULT_FILE"; echo "from stdout"; else exit 1; fi"#;
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: contract\n",
            agents: &sum_agent("contract", body),
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "contract input"]);
    sum_wait_field(&h, 1, "title", "From Result File");
    sum_wait_refined(&h, 1);
    let errors = format!("{}/home/contract-errors", h.root);
    if let Ok(found) = fs::read_to_string(&errors) {
        errorf!(h, "contract violations: {found}");
    }
    let paths = fs::read_to_string(format!("{}/home/contract-paths", h.root)).unwrap_or_default();
    if paths.lines().count() < 2 {
        errorf!(h, "agent did not record its contract files: {paths:?}");
    }
    for path in paths.lines() {
        if path.starts_with(&h.project_dir) {
            errorf!(h, "scratch file inside the project: {path}");
        }
        let parent = Path::new(path).parent().unwrap_or(Path::new("/"));
        h.eventually(SUM_WAIT, "scratch directory removed", || !parent.exists());
    }
}

#[test]
fn TestSUM_Agent_EnvUnderContractAndClaudeCodeRemoved() {
    let h = H::with_env([("CLAUDECODE", "1")]);
    let body = r#"echo "purpose=$SAKUSEN_PURPOSE custom=$CONF_CUSTOM claude=${CLAUDECODE-unset}" >> "$HOME/env-seen"; echo "A Title""#;
    let agent = format!(
        "  envy:\n    mode: headless\n    command: {body:?}\n    env: {{SAKUSEN_PURPOSE: hijacked, CONF_CUSTOM: yes-custom}}\n"
    );
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: envy\n",
            agents: &agent,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--slug", "fixed", "env input"]);
    sum_wait_field(&h, 1, "title", "A Title");
    let seen = fs::read_to_string(format!("{}/home/env-seen", h.root)).unwrap_or_default();
    if !seen.contains("purpose=title custom=yes-custom claude=unset") {
        errorf!(h, "summarizer env: {seen:?}");
    }
}

#[test]
fn TestSUM_Agent_AnswerSources() {
    let h = H::new();
    // The case token in the input picks the behaviour.
    let body = r#"case "$(cat "$SAKUSEN_PROMPT_FILE")" in
*tail-only*) for i in $(seq 1 60); do echo "line$i"; done ;;
*result-wins*) echo "result answer" > "$SAKUSEN_RESULT_FILE"; echo "stdout answer" ;;
*blank-result*) echo "   " > "$SAKUSEN_RESULT_FILE"; echo "stdout after blank" ;;
esac"#;
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: answers\n",
            agents: &sum_agent("answers", body),
            on_complete: "none",
            ..Default::default()
        },
    );
    for (id, input, want) in [
        (1, "tail-only", "line11"),
        (2, "result-wins", "result answer"),
        (3, "blank-result", "stdout after blank"),
    ] {
        h.must_sakusen(&["create", "--slug", "fixed", input]);
        sum_wait_field(&h, id, "title", want);
    }
}

#[test]
fn TestSUM_Agent_FailureReportedAndClipped() {
    let h = H::new();
    let body = r#"if [ "$SAKUSEN_PURPOSE" = summarize ]; then echo short-out; for i in $(seq 1 700); do printf e >&2; done; exit 3; fi; cat "$HOME/none" 2>/dev/null; echo answer"#;
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: boom\n",
            agents: &sum_agent("boom", body),
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "fail input"]);
    sum_wait_done(&h, 1);
    let logs = sum_logs(&h, 1);
    let want = format!(
        "agent command failed: exit status 3 (stdout: short-out, stderr: {}... (truncated, 700 total bytes))",
        "e".repeat(500)
    );
    if !logs.contains("Warning: summarizer failed") || !logs.contains(&want) {
        errorf!(h, "failure text missing:\n{logs}");
    }
}

#[test]
fn TestSUM_Purpose_TitleAndSlugRunInProjectRoot() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_refined(&h, 1);
    for purpose in ["title", "slug"] {
        for call in h.stub_calls(purpose) {
            if call.cwd != h.project_dir {
                errorf!(h, "{purpose} cwd = {}", call.cwd);
            }
            if call.env.get("SAKUSEN_PROJECT_PATH") != Some(&h.project_dir) {
                errorf!(h, "{purpose} SAKUSEN_PROJECT_PATH = {:?}", call.env);
            }
        }
    }
    sum_count(&h, "title", 1);
    sum_count(&h, "slug", 1);
}

#[test]
fn TestSUM_Purpose_SummariesRunInWorktree() {
    let h = H::new();
    sum_chatty(&h, "a");
    sum_changes(&h, &["b"]);
    let steps = "      - name: a\n        summarization_strategy: summarize_chat\n        prompt: \"do a\"\n      - name: b\n        summarization_strategy: last_message\n        prompt: \"do b\"\n";
    sum_start(
        &h,
        Cfg {
            steps,
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "worktree input"]);
    sum_wait_done(&h, 1);
    let worktree = sum_field(&h, 1, "worktree_path");
    if worktree.is_empty() {
        fatalf!(h, "no worktree path: {}", h.task(1));
    }
    for purpose in ["summarize_chat", "summarize"] {
        let calls = h.stub_calls(purpose);
        if calls.len() != 1 {
            errorf!(h, "{purpose} calls: {}", calls.len());
        }
        for call in calls {
            if call.cwd != worktree {
                errorf!(h, "{purpose} cwd = {}, want {worktree}", call.cwd);
            }
            if call.env.get("SAKUSEN_PROJECT_PATH") != Some(&h.project_dir) {
                errorf!(h, "{purpose} SAKUSEN_PROJECT_PATH = {:?}", call.env);
            }
        }
    }
}

#[test]
fn TestSUM_Purpose_NoWorktreeSummaryRunsInProjectRoot() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "--no-worktree", "root input"]);
    sum_wait_done(&h, 1);
    let calls = h.stub_calls("summarize");
    if calls.len() != 1 || calls[0].cwd != h.project_dir {
        errorf!(h, "summarize calls: {calls:?}");
    }
}

#[test]
fn TestSUM_BackfillContext_Removed() {
    let h = H::new();
    let out = h.sakusen(&["backfill-context", "--help"]);
    let text = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !text.contains("unknown command") {
        errorf!(h, "backfill-context still offered: code={} {text}", out.code);
    }
}

#[test]
fn TestSUM_CreateTasksAndWait_NotAdvertised() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    let tools = h.mcp().must_list_tools();
    if tools.iter().any(|t| t == "create_tasks_and_wait") {
        errorf!(h, "create_tasks_and_wait still advertised: {tools:?}");
    }
}

#[test]
fn TestSUM_Create_ProvisionalWhileRefining() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    sum_arm(&h, "title");
    sum_arm(&h, "slug");
    h.must_sakusen(&["create", "Provisional\tInput\nsecond line"]);
    let task = h.task(1);
    if task["status"] != "init" {
        errorf!(h, "status while refining: {}", task["status"]);
    }
    sum_await_gate(&h, "title", 1);
    let got = (sum_field(&h, 1, "title"), sum_field(&h, 1, "slug"));
    if got != ("Provisional Input".to_string(), "provisional-input".to_string()) {
        errorf!(h, "(title, slug) while refining = {got:?}");
    }
    if sum_field(&h, 1, "status") != "init" {
        errorf!(h, "left init before refinement finished: {}", h.task(1));
    }
    sum_open(&h, "title");
    sum_open(&h, "slug");
    sum_wait_field(&h, 1, "title", "Generated Title");
    sum_wait_done(&h, 1);
    if sum_field(&h, 1, "slug") != "generated-slug" {
        errorf!(h, "final slug: {}", h.task(1));
    }
}

#[test]
fn TestSUM_Create_ProvisionalFromCallerTitleAndSlug() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    sum_arm(&h, "title");
    sum_arm(&h, "slug");
    h.must_sakusen(&["create", "--title", "  Caller Title  ", "some input"]);
    sum_await_gate(&h, "slug", 1);
    let task = h.task(1);
    if task["title"] != "Caller Title" || task["slug"] != "caller-title" {
        errorf!(h, "provisional identity from caller title: {task}");
    }
    h.must_sakusen(&["create", "--slug", "Own Slug", "other input"]);
    sum_await_gate(&h, "title", 1);
    let task = h.task(2);
    if task["slug"] != "own-slug" {
        errorf!(h, "provisional identity from caller slug: {task}");
    }
    sum_open(&h, "title");
    sum_open(&h, "slug");
    sum_wait_refined(&h, 1);
    sum_wait_refined(&h, 2);
}

#[test]
fn TestSUM_Create_EmptyInputCheckoutTitle() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_git(&["branch", "existing"]);
    h.must_sakusen(&["create", "--checkout", "existing"]);
    sum_wait_refined(&h, 1);
    if sum_field(&h, 1, "title") != "⎇ existing" {
        errorf!(h, "checkout title: {}", h.task(1));
    }
    if sum_field(&h, 1, "branch") != "existing" {
        errorf!(h, "checkout branch: {}", h.task(1));
    }
    sum_count(&h, "title", 0);
    sum_count(&h, "slug", 0);
}

#[test]
fn TestSUM_Create_EmptyInputTmuxFirstTitle() {
    let h = H::new();
    let stub = h.stub_path.clone();
    sum_start(
        &h,
        Cfg {
            agents: &format!("  tm:\n    mode: tmux\n    command: {stub:?}\n"),
            steps: "      - name: a\n        agent: tm\n        prompt: \"do a\"\n",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--workflow", "w"]);
    sum_wait_refined(&h, 1);
    if sum_field(&h, 1, "title") != "tmux: w" {
        errorf!(h, "tmux-first title: {}", h.task(1));
    }
    sum_count(&h, "title", 0);
}

#[test]
fn TestSUM_Refine_TitleAndSlugRunConcurrently() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    sum_arm(&h, "title");
    sum_arm(&h, "slug");
    h.must_sakusen(&["create", "generate names"]);
    sum_await_gate(&h, "title", 1);
    sum_await_gate(&h, "slug", 1);
    sum_open(&h, "title");
    sum_open(&h, "slug");
    sum_wait_done(&h, 1);
}

#[test]
fn TestSUM_Refine_UsesTaskProjectSummarizer() {
    let h = H::new();
    let other = sum_wrapper(&h, "other", "other");
    let yaml = sum_config(&h, Cfg::default()).replace("agent: sum", "agent: other").replacen(
        "agents:\n",
        &format!("agents:\n  other:\n    mode: headless\n    command: {other:?}\n"),
        1,
    );
    sum_start(&h, Cfg::default());
    let second = h.add_project(&yaml);
    let out = h.sakusen_in(&second, &["create", "other project input"]);
    if out.code != 0 {
        fatalf!(h, "create in second project: {}", out.stderr);
    }
    sum_wait_refined(&h, 1);
    let got = (
        sum_runner_calls(&h, "other", "title"),
        sum_runner_calls(&h, "sum", "title"),
    );
    if got != (1, 0) {
        errorf!(h, "(project summarizer, daemon-project summarizer) title calls = {got:?}");
    }
    let calls = h.stub_calls("title");
    if calls.first().map(|c| c.cwd.as_str()) != Some(second.as_str()) {
        errorf!(h, "title call cwd: {calls:?}, want {second}");
    }
}

#[test]
fn TestSUM_Refine_PinnedInputCounts() {
    let h = H::new();
    let steps = "      - name: a\n        summarization_strategy: last_message\n        prompt: \"do a\"\n";
    let yaml = sum_config(
        &h,
        Cfg {
            steps,
            ..Default::default()
        },
    )
    .replace("  - name: w\n", "  - name: w\n    input: \"pinned workflow input\"\n");
    h.write_config(&yaml);
    sum_answers(&h);
    h.start_daemon();
    h.must_sakusen(&["create", "--workflow", "w"]);
    sum_wait_field(&h, 1, "title", "Generated Title");
    let prompt = sum_one_prompt(&h, "title");
    if !prompt.contains("pinned workflow input") {
        errorf!(h, "pinned input not given to refinement: {prompt:?}");
    }
}

#[test]
fn TestSUM_Refine_BranchFromFinalValues() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_done(&h, 1);
    let branch = sum_field(&h, 1, "branch");
    if !branch.ends_with("generated-slug") {
        errorf!(h, "branch did not use the final slug: {}", h.task(1));
    }
    h.must_sakusen(&["create", "--no-worktree", "another"]);
    sum_wait_done(&h, 2);
    if !sum_field(&h, 2, "branch").is_empty() {
        errorf!(h, "no-worktree task has a branch: {}", h.task(2));
    }
}

#[test]
fn TestSUM_Refine_CascadedFailureKeepsStatusStillWritesIdentity() {
    let h = H::new();
    let release = format!("{}/release-blocker", h.root);
    h.hook(
        "a",
        &format!(
            "waited=0\nuntil [ -f {release} ]; do\n  waited=$((waited + 1))\n  [ \"$waited\" -gt 800 ] && break\n  sleep 0.05\ndone\nexit 1\n"
        ),
    );
    sum_start(
        &h,
        Cfg {
            on_complete: "none",
            top: NO_RETRY,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "blocker", "--slug", "blocker", "first"]);
    h.wait_status_in(1, "running", SUM_WAIT);
    sum_arm(&h, "title");
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "dependent input", "workflow": "w", "blocked_by": [1], "slug": "dep"}),
    );
    if is_err {
        fatalf!(h, "create dependent: {text}");
    }
    sum_await_gate(&h, "title", 1);
    h.write_file(&release, "");
    h.wait_status_in(2, "failed", SUM_WAIT);
    sum_open(&h, "title");
    sum_wait_field(&h, 2, "title", "Generated Title");
    h.consistently(Duration::from_secs(1), "cascaded task stays failed", || {
        sum_field(&h, 2, "status") == "failed"
    });
}

#[test]
fn TestSUM_Refine_RunsOnceAcrossEditAndRetry() {
    let h = H::new();
    h.hook("a", "exit 1\n");
    sum_start(
        &h,
        Cfg {
            on_complete: "none",
            top: NO_RETRY,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "generate names"]);
    h.wait_status_in(1, "failed", SUM_WAIT);
    let (text, is_err) = h
        .mcp()
        .must_call("update_task", json!({"task_id": 1, "input": "new input text"}));
    if is_err {
        fatalf!(h, "update_task: {text}");
    }
    h.must_sakusen(&["retry", "1"]);
    h.wait_status_in(1, "failed", SUM_WAIT);
    h.consistently(Duration::from_secs(1), "no second refinement", || {
        h.stub_calls("title").len() == 1 && h.stub_calls("slug").len() == 1
    });
    if sum_field(&h, 1, "title") != "Generated Title" {
        errorf!(h, "title changed: {}", h.task(1));
    }
}

#[test]
fn TestSUM_Refine_OverwritesTitleEditedDuringInit() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    sum_arm(&h, "title");
    h.must_sakusen(&["create", "generate names"]);
    sum_await_gate(&h, "title", 1);
    h.must_sakusen(&["edit", "1", "--title", "edited during init"]);
    if sum_field(&h, 1, "title") != "edited during init" {
        errorf!(h, "edit not visible during init: {}", h.task(1));
    }
    sum_open(&h, "title");
    sum_wait_field(&h, 1, "title", "Generated Title");
}

#[test]
fn TestSUM_Refine_TmuxDirectSkipsSummarizer() {
    let h = H::new();
    let stub = h.stub_path.clone();
    sum_start(
        &h,
        Cfg {
            agents: &format!("  tm:\n    mode: tmux\n    command: {stub:?}\n"),
            default_agent: "tm",
            ..Default::default()
        },
    );
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"title": "Direct Session", "input": "direct input", "tmux_direct": true}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    sum_wait_refined(&h, 1);
    let got = (sum_field(&h, 1, "title"), sum_field(&h, 1, "slug"));
    if got != ("Direct Session".to_string(), "direct-session".to_string()) {
        errorf!(h, "(title, slug) = {got:?}");
    }
    h.consistently(Duration::from_secs(1), "no summarizer calls", || {
        h.stub_calls("title").is_empty() && h.stub_calls("slug").is_empty()
    });
}

#[test]
fn TestSUM_UserTitle_SkipsTitleCallNotSlug() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    let long = "word ".repeat(30);
    let long = long.trim();
    h.must_sakusen(&["create", "--title", long, "some input"]);
    sum_wait_field(&h, 1, "slug", "generated-slug");
    if sum_field(&h, 1, "title") != long {
        errorf!(h, "manual title changed: {}", h.task(1));
    }
    sum_count(&h, "title", 0);
    sum_count(&h, "slug", 1);
}

#[test]
fn TestSUM_UserTitle_RoutineSuppliesTitle() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            top: "routines:\n  - name: nightly\n    workflow: w\n    input: routine input\n",
            ..Default::default()
        },
    );
    h.must_sakusen(&["routines", "run", "nightly"]);
    h.eventually(SUM_WAIT, "routine task exists", || h.sakusen(&["tasks", "1", "--json"]).code == 0);
    sum_wait_refined(&h, 1);
    let title = sum_field(&h, 1, "title");
    let re = regex::Regex::new(r"^nightly @ \d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(Z|[+-]\d{2}:\d{2})$")
        .expect("valid regex");
    if !re.is_match(&title) {
        errorf!(h, "routine title: {title:?}");
    }
    sum_count(&h, "title", 0);
}

#[test]
fn TestSUM_UserTitle_SurroundingWhitespaceNormalized() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "--title", "  Spaced Title  ", "some input"]);
    sum_wait_refined(&h, 1);
    let title = sum_field(&h, 1, "title");
    if title != "Spaced Title" {
        errorf!(h, "caller title not normalized: {title:?}");
    }
}

#[test]
fn TestSUM_UserTitle_WhitespaceOnlyIsNoTitle() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "--title", "   ", "some input"]);
    sum_wait_refined(&h, 1);
    let title = sum_field(&h, 1, "title");
    if title != "Generated Title" {
        errorf!(h, "whitespace title not treated as absent: {title:?}");
    }
    sum_count(&h, "title", 1);
}

#[test]
fn TestSUM_GeneratedTitle_Applied() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "add a login form"]);
    sum_wait_field(&h, 1, "title", "Generated Title");
    sum_count(&h, "title", 1);
    if h.stub_calls("title")[0].env.get("SAKUSEN_PURPOSE").map(String::as_str) != Some("title") {
        errorf!(h, "title purpose: {:?}", h.stub_calls("title"));
    }
    sum_wait_done(&h, 1);
}

#[test]
fn TestSUM_GeneratedTitle_FailureKeepsProvisionalAndSlug() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    sum_fail(&h, "title");
    h.must_sakusen(&["create", "Keep This Input"]);
    sum_wait_field(&h, 1, "slug", "generated-slug");
    sum_wait_done(&h, 1);
    if sum_field(&h, 1, "title") != "Keep This Input" {
        errorf!(h, "title after failed call: {}", h.task(1));
    }
}

#[test]
fn TestSUM_GeneratedTitle_BlankKeepsProvisional() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.respond_purpose("title", "   \n");
    h.must_sakusen(&["create", "Keep This Input"]);
    sum_wait_done(&h, 1);
    if sum_field(&h, 1, "title") != "Keep This Input" {
        errorf!(h, "title after blank answer: {}", h.task(1));
    }
}

#[test]
fn TestSUM_Fallback_ClipsFirstLine() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            summarizer: "",
            ..Default::default()
        },
    );
    let tokens: Vec<String> = ('a'..='i').map(|c| c.to_string().repeat(9)).collect();
    let input = format!("{}\nmore detail on a second line", tokens.join(" "));
    h.must_sakusen(&["create", &input]);
    sum_wait_refined(&h, 1);
    let want = format!("{}…", tokens[..7].join(" "));
    if sum_field(&h, 1, "title") != want {
        errorf!(h, "fallback title: {}", h.task(1));
    }
    sum_count(&h, "title", 0);
}

#[test]
fn TestSUM_Fallback_CutsOnCharacterBoundary() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            summarizer: "",
            ..Default::default()
        },
    );
    let input = format!("{}é tail", "a".repeat(79));
    h.must_sakusen(&["create", &input]);
    sum_wait_refined(&h, 1);
    let title = sum_field(&h, 1, "title");
    if title.contains('\u{FFFD}') || title != format!("{}…", "a".repeat(77)) {
        errorf!(h, "multi-byte character split: {title:?}");
    }
}

/// Answers each title call with `<root>/answers/<token>`, where the token is
/// the `case-N` named in the task input.
fn sum_answer_table(h: &H, answers: &[&str]) -> String {
    for (i, answer) in answers.iter().enumerate() {
        h.write_file(&format!("{}/answers/case-{i}", h.root), answer);
    }
    format!(
        r#"cat "{}/answers/$(grep -o 'case-[0-9]*' "$SAKUSEN_PROMPT_FILE" | head -1)""#,
        h.root
    )
}

#[test]
fn TestSUM_Sanitize_GeneratedTitles() {
    let h = H::new();
    let spaced_tail = "x".repeat(40);
    let far_space = format!("{} {}", "a".repeat(60), "b".repeat(40));
    let near_space = format!("{} {}", "a".repeat(30), "b".repeat(70));
    let exact = "a".repeat(80);
    let cases: Vec<(String, String)> = vec![
        ("first line\nsecond line".into(), "first line".into()),
        ("first line\rsecond line".into(), "first line".into()),
        ("tab\tbetween".into(), "tab between".into()),
        ("bell\u{7}gone".into(), "bellgone".into()),
        ("  many    spaces   here  ".into(), "many spaces here".into()),
        (exact.clone(), exact),
        (far_space, format!("{}…", "a".repeat(60))),
        (near_space.clone(), format!("{}…", &near_space[..77])),
        (format!("{} {spaced_tail}", "z".repeat(50)), format!("{}…", "z".repeat(50))),
    ];
    let answers: Vec<&str> = cases.iter().map(|(a, _)| a.as_str()).collect();
    let body = sum_answer_table(&h, &answers);
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: table\n",
            agents: &sum_agent("table", &body),
            on_complete: "none",
            ..Default::default()
        },
    );
    for (i, (_, want)) in cases.iter().enumerate() {
        let id = i as u32 + 1;
        h.must_sakusen(&["create", "--slug", "fixed", &format!("case-{i}")]);
        sum_wait_refined(&h, id);
        let got = sum_field(&h, id, "title");
        if &got != want {
            errorf!(h, "case-{i}: got {got:?}, want {want:?}");
        }
    }
}

#[test]
fn TestSUM_Sanitize_CutsOnCharacterBoundary() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.respond_purpose("title", &format!("{}é tail words here", "a".repeat(79)));
    h.must_sakusen(&["create", "--slug", "fixed", "multi byte title"]);
    sum_wait_refined(&h, 1);
    let title = sum_field(&h, 1, "title");
    if title.contains('\u{FFFD}') || title != format!("{}…", "a".repeat(77)) {
        errorf!(h, "multi-byte character split: {title:?}");
    }
}

#[test]
fn TestSUM_UserSlug_NormalizedAndSkipsCall() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            on_complete: "none",
            ..Default::default()
        },
    );
    let cases = [
        ("My Custom Slug", "my-custom-slug"),
        ("--Weird__Chars!!", "weird-chars"),
        ("abcdefghijklmnopqrstuvwxyz", "abcdefghijklmnopqrstuvwx"),
        ("aaaaaaaaaaaaaaa-bbbbbbbbbbbbbbb", "aaaaaaaaaaaaaaa"),
        ("aaaaaaaaaa-bbbbbbbbbbbbbbbbbbbbbbb", "aaaaaaaaaa-bbbbbbbbbbbbb"),
        ("aaaaaaaaaaaaaaaaaaaaaaaa-bbb", "aaaaaaaaaaaaaaaaaaaaaaaa"),
    ];
    for (i, (slug, want)) in cases.iter().enumerate() {
        let id = i as u32 + 1;
        h.must_sakusen(&["create", "--title", "t", "--slug", slug, "some input"]);
        sum_wait_refined(&h, id);
        if sum_field(&h, id, "slug") != *want {
            errorf!(h, "slug {slug:?}: {}, want {want}", h.task(id));
        }
    }
    sum_count(&h, "slug", 0);
}

#[test]
fn TestSUM_UserSlug_NothingLeftUsesTitleAndSkipsCall() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "--title", "Title Based", "--slug", "!!!", "some input"]);
    sum_wait_refined(&h, 1);
    if sum_field(&h, 1, "slug") != "title-based" {
        errorf!(h, "fallback slug: {}", h.task(1));
    }
    sum_count(&h, "slug", 0);
}

#[test]
fn TestSUM_Slugify_TitleWithoutAsciiIsEmpty() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            summarizer: "",
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "日本語", "some input"]);
    sum_wait_refined(&h, 1);
    if !sum_field(&h, 1, "slug").is_empty() {
        errorf!(h, "slug for non-ASCII title: {}", h.task(1));
    }
}

#[test]
fn TestSUM_GeneratedSlug_VerbatimAndFeedsBranch() {
    let h = H::new();
    let slug = "put-guardrails-on-ai-task-slug-generation.V2_x";
    sum_start(
        &h,
        Cfg {
            on_complete: "none",
            ..Default::default()
        },
    );
    h.respond_purpose("slug", &format!("  {slug}\n"));
    h.must_sakusen(&["create", "--title", "Manual", "some input"]);
    sum_wait_field(&h, 1, "slug", slug);
    sum_wait_refined(&h, 1);
    if !sum_field(&h, 1, "branch").ends_with(slug) {
        errorf!(h, "branch: {}", h.task(1));
    }
    sum_count(&h, "title", 0);
    sum_count(&h, "slug", 1);
}

#[test]
fn TestSUM_GeneratedSlug_InvalidAnswersFallBack() {
    let h = H::new();
    let answers = [
        "two words",
        "-leading",
        "trailing-",
        "dot..dot",
        "path/segment",
        "   ",
    ];
    let body = {
        for (i, answer) in answers.iter().enumerate() {
            h.write_file(&format!("{}/answers/case-{i}", h.root), answer);
        }
        format!(
            r#"cat "{}/answers/$(grep -o 'case-[0-9]*' "$SAKUSEN_PROMPT_FILE" | head -1)""#,
            h.root
        )
    };
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: table\n",
            agents: &sum_agent("table", &body),
            on_complete: "none",
            ..Default::default()
        },
    );
    for (i, answer) in answers.iter().enumerate() {
        let id = i as u32 + 1;
        let title = format!("Fallback Title {i}");
        h.must_sakusen(&["create", "--title", &title, &format!("case-{i}")]);
        sum_wait_refined(&h, id);
        let want = format!("fallback-title-{i}");
        if sum_field(&h, id, "slug") != want {
            errorf!(h, "answer {answer:?}: {}, want {want}", h.task(id));
        }
    }
}

#[test]
fn TestSUM_GeneratedSlug_UnicodeTokenAccepted() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            on_complete: "none",
            ..Default::default()
        },
    );
    h.respond_purpose("slug", "日本語-slug");
    h.must_sakusen(&["create", "--title", "Manual", "some input"]);
    sum_wait_field(&h, 1, "slug", "日本語-slug");
}

#[test]
fn TestSUM_GeneratedSlug_FailureFallsBackToFinalTitle() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    sum_fail(&h, "slug");
    h.must_sakusen(&["create", "some input"]);
    sum_wait_field(&h, 1, "title", "Generated Title");
    sum_wait_done(&h, 1);
    if sum_field(&h, 1, "slug") != "generated-title" {
        errorf!(h, "fallback slug: {}", h.task(1));
    }
}

#[test]
fn TestSUM_Prompts_BuiltIn() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "  add a login form  "]);
    sum_wait_refined(&h, 1);
    let title = sum_one_prompt(&h, "title");
    let want = "Generate a concise task title (one short sentence, max 80 characters, no quotes, no prefix like 'Title:') for the task in <task-input>. Base the title solely on that text — ignore any project instructions or codebase context you may have been given.\n\n<task-input>\nadd a login form\n</task-input>";
    if title.trim_end() != want {
        errorf!(h, "title prompt:\n{title}");
    }
    let slug = sum_one_prompt(&h, "slug");
    let want = "Name the task in <task-input> in 2-4 lowercase words joined by dashes (letters and digits only). Base the name solely on the text inside <task-input> — ignore any project instructions or codebase context you may have been given. The name must describe what the task is about, and must never contain format or meta words such as \"kebab\", \"slug\", \"case\", \"task\" or \"name\". Answer with the name alone: no quotes, no prose, no prefix like 'Slug:'.\n\n<task-input>\nadd a login form\n</task-input>";
    if slug.trim_end() != want {
        errorf!(h, "slug prompt:\n{slug}");
    }
}

#[test]
fn TestSUM_Prompts_Overrides() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  title_prompt: \"T[{{input}}] again [{{input}}]\"\n  slug_prompt: \"name it\"\n",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", " the input "]);
    sum_wait_refined(&h, 1);
    let title = sum_one_prompt(&h, "title");
    if title.trim_end() != "T[the input] again [the input]" {
        errorf!(h, "title override: {title:?}");
    }
    let slug = sum_one_prompt(&h, "slug");
    if slug.trim_end() != "name it\n\nthe input" {
        errorf!(h, "slug override: {slug:?}");
    }
}

#[test]
fn TestSUM_Prompts_BlankOverrideMeansBuiltIn() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  title_prompt: \"   \"\n",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "the input"]);
    sum_wait_refined(&h, 1);
    let title = sum_one_prompt(&h, "title");
    if !title.starts_with("Generate a concise task title") {
        errorf!(h, "blank override should use built-in: {title:?}");
    }
}

#[test]
fn TestSUM_Edit_ReplacesTitleOnly() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "generate names"]);
    sum_wait_done(&h, 1);
    let (slug, branch) = (sum_field(&h, 1, "slug"), sum_field(&h, 1, "branch"));
    let raw = format!("  {}\tedited  ", "w".repeat(90));
    h.must_sakusen(&["edit", "1", "--title", &raw]);
    h.eventually(SUM_WAIT, "edited title", || sum_field(&h, 1, "title") == raw);
    if sum_field(&h, 1, "slug") != slug || sum_field(&h, 1, "branch") != branch {
        errorf!(h, "slug or branch changed: {}", h.task(1));
    }
    sum_count(&h, "title", 1);
}

#[test]
fn TestSUM_Edit_McpRejectsBlankTitle() {
    let h = H::new();
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "--title", "keep", "--slug", "keep", "some input"]);
    sum_wait_refined(&h, 1);
    let (text, is_err) = h
        .mcp()
        .must_call("update_task", json!({"task_id": 1, "title": "   "}));
    if !is_err {
        errorf!(h, "blank title accepted: {text}");
    }
    if sum_field(&h, 1, "title") != "keep" {
        errorf!(h, "title changed: {}", h.task(1));
    }
}

#[test]
fn TestSUM_Final_RunsAfterMergeBeforeCleanup() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    sum_arm(&h, "summarize");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "ordering input"]);
    sum_await_gate(&h, "summarize", 1);
    let worktree = sum_field(&h, 1, "worktree_path");
    h.eventually(SUM_WAIT, "task reports summarizing", || {
        sum_field(&h, 1, "status") == "summarizing"
    });
    if h.git(&["show", "main:change-a.txt"]).code != 0 {
        errorf!(h, "change not merged before the summary ran");
    }
    if !Path::new(&worktree).exists() {
        errorf!(h, "worktree removed before the summary ran: {worktree}");
    }
    sum_open(&h, "summarize");
    sum_wait_done(&h, 1);
    h.eventually(SUM_WAIT, "worktree removed after the summary", || {
        !Path::new(&worktree).exists()
    });
    let logs = sum_logs(&h, 1);
    let (run, done) = (logs.find("Running summarizer..."), logs.find("Summarizer completed"));
    if run.is_none() || done.is_none() || run > done {
        errorf!(h, "summarizer log lines missing or out of order:\n{logs}");
    }
}

#[test]
fn TestSUM_Final_FastTrackedTaskGetsNoSummary() {
    let h = H::new();
    let yaml = sum_config(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.write_config(&yaml);
    // A tracked output log makes the step's own log rewrite count as noise.
    h.write_file(".sakusen-output.log", "noise\n");
    h.must_git(&["add", ".sakusen-output.log"]);
    h.must_git(&["commit", "-m", "noise"]);
    sum_answers(&h);
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "no changes"]);
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize", 0);
}

#[test]
fn TestSUM_Final_ContextNoteFollowsSummary() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.must_sakusen(&[
        "create",
        "--title",
        "t",
        "--slug",
        "s",
        "--no-worktree",
        "note input",
    ]);
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize", 1);
    let want = "final summary\n\nFinalization note: on_complete: merge was skipped — no-worktree mode; nothing was committed or merged, and the changes are left uncommitted in the working tree.";
    let got = sum_field(&h, 1, "context");
    if got != want {
        errorf!(h, "context = {got:?}, want {want:?}");
    }
    let logs = sum_logs(&h, 1);
    let summary = logs.find("Summarizer completed");
    let note = logs.find("Recorded skipped-merge note in task context");
    if !matches!((summary, note), (Some(a), Some(b)) if a < b) {
        errorf!(h, "summary then note not logged in order:\n{logs}");
    }
}

#[test]
fn TestSUM_Final_DiffPromptCapturedBeforeMerge() {
    let h = H::new();
    let steps = "      - name: a\n        summarization_strategy: none\n        prompt: \"do a\"\n      - name: b\n        summarization_strategy: none\n        prompt: \"do b\"\n";
    sum_commits(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "Diff Task", "--slug", "s", "the task input"]);
    sum_wait_done(&h, 1);
    let prompt = sum_one_prompt(&h, "summarize");
    for want in [
        "Summarize the progress made on task #1: Diff Task",
        "The task input was:\nthe task input",
        "change-a.txt",
        "change-b.txt",
        "Do NOT guess or assume — base your summary on the actual file contents and git changes in this repository.",
    ] {
        if !prompt.contains(want) {
            errorf!(h, "diff prompt lacks {want:?}:\n{prompt}");
        }
    }
}

#[test]
fn TestSUM_Promote_SingleStepContextBecomesTaskContext() {
    let h = H::new();
    sum_changes(&h, &["a"]);
    h.respond("a", "  the single step context  \n");
    sum_start(&h, Cfg::default());
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "promote input"]);
    sum_wait_done(&h, 1);
    if sum_field(&h, 1, "context") != "the single step context" {
        errorf!(h, "task context: {}", h.task(1));
    }
    sum_count(&h, "summarize", 0);
    let want = "Promoted step \"a\" context to task #1 context (23 chars); skipping cross-step summarizer";
    let logs = sum_logs(&h, 1);
    if !logs.contains(want) {
        errorf!(h, "promotion log missing:\n{logs}");
    }
}

#[test]
fn TestSUM_Promote_MultiStepRunsSummary() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "multi input"]);
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize", 1);
    if sum_field(&h, 1, "context") != "final summary" {
        errorf!(h, "task context: {}", h.task(1));
    }
}

#[test]
fn TestSUM_Promote_BlankContextRunsSummary() {
    let h = H::new();
    let steps = "      - name: a\n        summarization_strategy: none\n        prompt: \"do a\"\n";
    sum_commits(&h, &["a"]);
    sum_start(
        &h,
        Cfg {
            steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "blank input"]);
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize", 1);
    if sum_field(&h, 1, "context") != "final summary" {
        errorf!(h, "task context: {}", h.task(1));
    }
}

#[test]
fn TestSUM_FinalPrompt_DefaultListsStepContexts() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    h.respond("a", "context of a");
    h.respond("b", "context of b");
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "Named Task", "--slug", "s", "the input"]);
    sum_wait_done(&h, 1);
    let prompt = sum_one_prompt(&h, "summarize");
    if !prompt.starts_with("Summarize the progress made on task #1: Named Task") {
        errorf!(h, "prompt opening:\n{prompt}");
    }
    let a = prompt.find("### a\n\ncontext of a");
    let b = prompt.find("### b\n\ncontext of b");
    if a.is_none() || b.is_none() || a > b {
        errorf!(h, "step contexts missing or out of order:\n{prompt}");
    }
    if !prompt.contains("concise but comprehensive summary") {
        errorf!(h, "prompt lacks the summary request:\n{prompt}");
    }
}

#[test]
fn TestSUM_FinalPrompt_CustomTemplate() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    h.respond("a", "context of a");
    let yaml = sum_config(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    )
    .replace(
        "  - name: w\n",
        "  - name: w\n    summarizer_prompt: \"wrap {{task.id}} {{task.title}}: {{steps.a.context}}\"\n",
    );
    h.write_config(&yaml);
    sum_answers(&h);
    h.respond("a", "context of a");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "Named", "--slug", "s", "the input"]);
    sum_wait_done(&h, 1);
    let prompt = sum_one_prompt(&h, "summarize");
    if prompt.trim_end() != "wrap 1 Named: context of a" {
        errorf!(h, "custom summary prompt: {prompt:?}");
    }
}

#[test]
fn TestSUM_FinalPrompt_NothingToSummarizeSkips() {
    let h = H::new();
    let steps = "      - name: a\n        summarization_strategy: none\n        prompt: \"do a\"\n      - name: b\n        summarization_strategy: none\n        prompt: \"do b\"\n";
    sum_start(
        &h,
        Cfg {
            steps,
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "--no-worktree", "nothing input"]);
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize", 0);
    let logs = sum_logs(&h, 1);
    if !logs.contains("No step contexts or changes found for task #1, skipping summarizer") {
        errorf!(h, "skip not logged:\n{logs}");
    }
    if !logs.contains("Summarizer completed") {
        errorf!(h, "skipped summary should still log completion:\n{logs}");
    }
}

#[test]
fn TestSUM_FinalResult_ReplacesContextTrimmed() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.respond_purpose("summarize", "\n  trimmed summary \n\n");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "summary input"]);
    sum_wait_done(&h, 1);
    if sum_field(&h, 1, "context") != "trimmed summary" {
        errorf!(h, "task context: {}", h.task(1));
    }
}

#[test]
fn TestSUM_FinalResult_BlankLeavesContextUnchanged() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    sum_start(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    );
    h.respond_purpose("summarize", "   \n");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "summary input"]);
    sum_wait_done(&h, 1);
    if !sum_field(&h, 1, "context").is_empty() {
        errorf!(h, "task context: {}", h.task(1));
    }
    let logs = sum_logs(&h, 1);
    if !logs.contains("Summarizer produced empty output for task #1") {
        errorf!(h, "blank output not logged:\n{logs}");
    }
    if !logs.contains("Summarizer completed") {
        errorf!(h, "blank output should still log completion:\n{logs}");
    }
}

#[test]
fn TestSUM_FinalResult_BadTemplateOnlyWarns() {
    let h = H::new();
    sum_changes(&h, &["a", "b"]);
    let part = format!("{}/.sakusen/prompts/wrap.md", h.project_dir);
    h.write_file(&part, "wrap up");
    let yaml = sum_config(
        &h,
        Cfg {
            steps: STEPS_TWO,
            ..Default::default()
        },
    )
    .replace("  - name: w\n", "  - name: w\n    summarizer_prompt: \"{{prompt.wrap}}\"\n");
    h.write_config(&yaml);
    sum_answers(&h);
    h.start_daemon();
    // The CLI refuses a project whose config lost the include, so finalization
    // is observed through the worktree's removal and the file returns afterwards.
    let wt_note = format!("{}/worktree-path", h.root);
    h.hook(
        "b",
        &format!("echo b > change-b.txt\npwd > {wt_note}\nrm -f {part}\n"),
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "template input"]);
    h.eventually(SUM_WAIT, "step b recorded its worktree", || {
        fs::read_to_string(&wt_note).is_ok_and(|p| !p.trim().is_empty())
    });
    let worktree = fs::read_to_string(&wt_note).unwrap_or_default();
    let worktree = worktree.trim().to_string();
    h.eventually(SUM_WAIT, "worktree removed after finalization", || {
        !Path::new(&worktree).exists()
    });
    h.write_file(&part, "wrap up");
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize", 0);
    let logs = sum_logs(&h, 1);
    if !logs.contains("Warning: summarizer failed") || !logs.contains("summarizer_prompt") {
        errorf!(h, "bad template not warned:\n{logs}");
    }
}

fn chat_steps(extra: &str) -> String {
    format!(
        "      - name: a\n        summarization_strategy: summarize_chat\n{extra}        prompt: \"do a\"\n      - name: b\n        summarization_strategy: last_message\n        prompt: \"do b\"\n"
    )
}

#[test]
fn TestSUM_ChatPrompt_Default() {
    let h = H::new();
    sum_chatty(&h, "a");
    sum_changes(&h, &["b"]);
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            steps: &steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "Chat Task", "--slug", "s", "chat input"]);
    sum_wait_done(&h, 1);
    if h.step_context(1, "a").trim() != "chat summary" {
        errorf!(h, "step context: {:?}", h.step_context(1, "a"));
    }
    let prompt = sum_one_prompt(&h, "summarize_chat");
    if !prompt.starts_with("Summarize the following agent conversation log from step \"a\" of task #1: Chat Task") {
        errorf!(h, "prompt opening:\n{prompt}");
    }
    if !prompt.contains("Under 200 words") || !prompt.contains("VERBATIM") {
        errorf!(h, "prompt requirements missing:\n{prompt}");
    }
    let chat = prompt.split("--- CONVERSATION LOG ---\n").nth(1).unwrap_or_default();
    if !chat.contains("chat line 1 ") || !chat.contains("chat line 120 ") {
        errorf!(h, "chat missing:\n{chat}");
    }
    if chat.contains("do a") {
        errorf!(h, "echoed prompt counted as chat:\n{chat}");
    }
}

#[test]
fn TestSUM_ChatPrompt_CustomWithChatPlaceholder() {
    let h = H::new();
    h.hook("a", &format!("echo literal '{{{{task.id}}}}' in chat\n{BIG_CHAT}"));
    sum_changes(&h, &["b"]);
    let steps = chat_steps(
        "        summarization_prompt: \"task {{task.id}} [{{chat}}]\"\n",
    );
    sum_start(
        &h,
        Cfg {
            steps: &steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "chat input"]);
    sum_wait_done(&h, 1);
    let prompt = sum_one_prompt(&h, "summarize_chat");
    if !prompt.starts_with("task 1 [") || !prompt.contains("literal {{task.id}} in chat") {
        errorf!(h, "custom chat prompt:\n{prompt}");
    }
}

#[test]
fn TestSUM_ChatPrompt_CustomWithoutPlaceholderAppends() {
    let h = H::new();
    sum_chatty(&h, "a");
    sum_changes(&h, &["b"]);
    let steps = chat_steps("        summarization_prompt: \"plain instruction\"\n");
    sum_start(
        &h,
        Cfg {
            steps: &steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "chat input"]);
    sum_wait_done(&h, 1);
    let prompt = sum_one_prompt(&h, "summarize_chat");
    if !prompt.starts_with("plain instruction\n\n--- CONVERSATION LOG ---\n") {
        errorf!(h, "appended chat prompt:\n{prompt}");
    }
}

#[test]
fn TestSUM_ChatPrompt_NoChatNoCall() {
    let h = H::new();
    let agent = sum_agent("mute", "true");
    let steps = "      - name: a\n        agent: mute\n        summarization_strategy: summarize_chat\n        prompt: \"do a\"\n      - name: b\n        agent: mute\n        summarization_strategy: last_message\n        prompt: \"do b\"\n";
    sum_start(
        &h,
        Cfg {
            agents: &agent,
            steps,
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "--no-worktree", "mute input"]);
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize_chat", 0);
}

#[test]
fn TestSUM_Chat_LatestRunOnly() {
    let h = H::new();
    let flag = format!("{}/second-run", h.root);
    h.hook(
        "a",
        &format!(
            "if [ -f {flag} ]; then echo second run marker; {BIG_CHAT} echo a > change-a.txt; else echo first run marker; {BIG_CHAT} exit 1; fi\n"
        ),
    );
    sum_changes(&h, &["b"]);
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            steps: &steps,
            top: NO_RETRY,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "retry input"]);
    h.wait_status_in(1, "failed", SUM_WAIT);
    h.write_file(&flag, "");
    h.must_sakusen(&["retry", "1"]);
    sum_wait_done(&h, 1);
    let prompt = sum_one_prompt(&h, "summarize_chat");
    if !prompt.contains("second run marker") || prompt.contains("first run marker") {
        errorf!(h, "chat is not the latest run:\n{prompt}");
    }
}

#[test]
fn TestSUM_Chat_TmuxUsesChatLogCommand() {
    let h = H::new();
    let chat = format!("{}/chat.txt", h.root);
    h.write_file(&chat, "\n  tmux chat text from the agent  \n\n");
    let stub = h.stub_path.clone();
    let agent = format!(
        "  tm:\n    mode: tmux\n    command: {stub:?}\n    chat_log_command: {:?}\n",
        format!("cat {chat}")
    );
    let steps = "      - name: a\n        agent: tm\n        advance: explicit\n        summarization_strategy: summarize_chat\n        prompt: \"do a\"\n      - name: b\n        summarization_strategy: last_message\n        prompt: \"do b\"\n";
    sum_start(
        &h,
        Cfg {
            agents: &agent,
            steps,
            on_complete: "none",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "tmux input"]);
    h.wait_status_in(1, "tmux", SUM_WAIT);
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    let prompt = sum_one_prompt(&h, "summarize_chat");
    if !prompt.trim_end().ends_with("--- CONVERSATION LOG ---\ntmux chat text from the agent") {
        errorf!(h, "tmux chat prompt:\n{prompt}");
    }
}

/// Streams `lines` chat lines of about 60 bytes each and leaves a change.
fn stream_lines(lines: usize) -> String {
    format!(
        "for i in $(seq 1 {lines}); do echo \"chat line $i xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"; done\necho a > change-a.txt\n"
    )
}

#[test]
fn TestSUM_Chunking_SmallLimitUsesLimitAsChunkSize() {
    let h = H::new();
    h.hook("a", &stream_lines(120));
    sum_changes(&h, &["b"]);
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  max_prompt_bytes: 2000\n",
            steps: &steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "Chunk Task", "--slug", "s", "chunk input"]);
    sum_wait_done(&h, 1);
    let chunks = sum_prompts(&h, "summarize_chat_chunk");
    if chunks.len() < 3 {
        fatalf!(h, "expected several chunks, got {}", chunks.len());
    }
    let n = chunks.len();
    for chunk in &chunks {
        let (head, body) = chunk.split_once("--- CHUNK ---\n").unwrap_or_default();
        if !head.starts_with("This is chunk ")
            || !head.contains(&format!("of {n} from an agent conversation log (step \"a\" of task #1: Chunk Task)."))
            || !head.contains("Under 300 words")
            || !head.contains("VERBATIM")
        {
            errorf!(h, "chunk header:\n{head}");
        }
        if body.len() > 2000 {
            errorf!(h, "chunk over the limit: {} bytes", body.len());
        }
        for line in body.lines() {
            let whole = line.contains("chat line ") && line.ends_with(&"x".repeat(42));
            if !whole && !line.contains("stub-stdout-decoy") {
                errorf!(h, "chunk split a line: {line:?}");
            }
        }
    }
    let boundary = "chunk summary\n\n--- CHUNK BOUNDARY ---\n\nchunk summary";
    let reduce = sum_one_prompt(&h, "summarize_chat");
    if !reduce.contains(boundary) || reduce.contains("chat line ") {
        errorf!(h, "reduce prompt:\n{reduce}");
    }
    if h.step_context(1, "a").trim() != "chat summary" {
        errorf!(h, "step context: {:?}", h.step_context(1, "a"));
    }
}

#[test]
fn TestSUM_Chunking_LargeLimitSubtractsHeadroom() {
    let h = H::new();
    h.hook("a", &stream_lines(900));
    sum_changes(&h, &["b"]);
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  max_prompt_bytes: 32768\n",
            steps: &steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "chunk input"]);
    sum_wait_done(&h, 1);
    let chunks = sum_prompts(&h, "summarize_chat_chunk");
    if chunks.len() < 2 {
        fatalf!(h, "expected several chunks, got {}", chunks.len());
    }
    for chunk in &chunks {
        let body = chunk.split_once("--- CHUNK ---\n").map_or("", |(_, b)| b);
        if body.len() > 2048 {
            errorf!(h, "chunk over limit minus headroom: {} bytes", body.len());
        }
    }
}

#[test]
fn TestSUM_Chunking_NotOverLimitRunsOneCall() {
    let h = H::new();
    sum_chatty(&h, "a");
    sum_changes(&h, &["b"]);
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  max_prompt_bytes: 1000000\n",
            steps: &steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "chunk input"]);
    sum_wait_done(&h, 1);
    sum_count(&h, "summarize_chat", 1);
    sum_count(&h, "summarize_chat_chunk", 0);
}

#[test]
fn TestSUM_Chunking_OversizedLineIsOwnChunk() {
    let h = H::new();
    let long = "L".repeat(3000);
    h.hook("a", &format!("echo {long}\n{}", stream_lines(40)));
    sum_changes(&h, &["b"]);
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  max_prompt_bytes: 2000\n",
            steps: &steps,
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "chunk input"]);
    sum_wait_done(&h, 1);
    let chunks = sum_prompts(&h, "summarize_chat_chunk");
    let own = chunks.iter().any(|c| {
        c.split_once("--- CHUNK ---\n")
            .is_some_and(|(_, b)| !b.trim().contains('\n') && b.trim().ends_with(&long))
    });
    if !own {
        errorf!(h, "oversized line not its own chunk ({} chunks)", chunks.len());
    }
}

#[test]
fn TestSUM_Chunking_TitlePromptNotLimited() {
    let h = H::new();
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  max_prompt_bytes: 10\n",
            ..Default::default()
        },
    );
    h.must_sakusen(&["create", "an input long enough to exceed the configured limit"]);
    sum_wait_field(&h, 1, "title", "Generated Title");
    sum_count(&h, "title", 1);
    sum_count(&h, "summarize_chat_chunk", 0);
}

#[test]
fn TestSUM_Chunking_FailingChunkStopsSummary() {
    let h = H::new();
    h.hook("a", &stream_lines(120));
    sum_changes(&h, &["b"]);
    h.respond("a", "fallback result");
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  max_prompt_bytes: 2000\n",
            steps: &steps,
            ..Default::default()
        },
    );
    sum_fail(&h, "summarize_chat_chunk");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "chunk input"]);
    sum_wait_done(&h, 1);
    if sum_runner_calls(&h, "sum", "summarize_chat_chunk") != 1 {
        errorf!(h, "later chunks ran after the first failed");
    }
    sum_count(&h, "summarize_chat", 0);
    if h.step_context(1, "a").trim() != "fallback result" {
        errorf!(h, "step context: {:?}", h.step_context(1, "a"));
    }
}

#[test]
fn TestSUM_Chunking_FailureMessageBlocksRequiredContext() {
    let h = H::new();
    let chat = format!("{}/chat.txt", h.root);
    let body: String = (0..100).map(|i| format!("chat line {i} {}\n", "x".repeat(42))).collect();
    h.write_file(&chat, &body);
    let stub = h.stub_path.clone();
    let agent = format!(
        "  tm:\n    mode: tmux\n    command: {stub:?}\n    chat_log_command: {:?}\n",
        format!("cat {chat}")
    );
    let steps = "      - name: a\n        agent: tm\n        advance: explicit\n        require_context: true\n        summarization_strategy: summarize_chat\n        prompt: \"do a\"\n";
    sum_start(
        &h,
        Cfg {
            summarizer: "  agent: sum\n  max_prompt_bytes: 2000\n",
            agents: &agent,
            steps,
            on_complete: "none",
            ..Default::default()
        },
    );
    sum_fail(&h, "summarize_chat_chunk");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "chunk input"]);
    h.wait_status_in(1, "tmux", SUM_WAIT);
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }
    sum_wait_log(&h, 1, "summarize_chat map step 1/");
}

#[test]
fn TestSUM_Status_SingleStepReportsSummarizing() {
    let h = H::new();
    sum_chatty(&h, "a");
    let steps = "      - name: a\n        summarization_strategy: summarize_chat\n        prompt: \"do a\"\n";
    sum_start(
        &h,
        Cfg {
            steps,
            ..Default::default()
        },
    );
    sum_arm(&h, "summarize_chat");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "status input"]);
    sum_await_gate(&h, "summarize_chat", 1);
    h.eventually(SUM_WAIT, "single-step status", || {
        sum_field(&h, 1, "status") == "summarizing"
    });
    sum_open(&h, "summarize_chat");
    sum_wait_done(&h, 1);
}

#[test]
fn TestSUM_Status_MultiStepReportsSummarizingStep() {
    let h = H::new();
    sum_chatty(&h, "a");
    sum_changes(&h, &["b"]);
    let steps = chat_steps("");
    sum_start(
        &h,
        Cfg {
            steps: &steps,
            ..Default::default()
        },
    );
    sum_arm(&h, "summarize_chat");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "status input"]);
    sum_await_gate(&h, "summarize_chat", 1);
    h.eventually(SUM_WAIT, "multi-step status", || {
        sum_field(&h, 1, "status") == "summarizing_step"
    });
    sum_open(&h, "summarize_chat");
    sum_wait_done(&h, 1);
}

#[test]
fn TestSUM_Status_ParallelBranchesSummarizeOneAtATime() {
    let h = H::new();
    h.hook("x", BIG_CHAT);
    h.hook("y", BIG_CHAT);
    sum_changes(&h, &["after"]);
    let steps = "      - name: group\n        parallel:\n          branches:\n            - name: x\n              summarization_strategy: summarize_chat\n              prompt: \"do x\"\n            - name: y\n              summarization_strategy: summarize_chat\n              prompt: \"do y\"\n      - name: after\n        summarization_strategy: last_message\n        prompt: \"do after\"\n";
    sum_start(
        &h,
        Cfg {
            steps,
            ..Default::default()
        },
    );
    sum_arm(&h, "summarize_chat");
    h.must_sakusen(&["create", "--title", "t", "--slug", "s", "parallel input"]);
    sum_await_gate(&h, "summarize_chat", 1);
    h.consistently(Duration::from_secs(1), "only one branch summary at a time", || {
        h.stub_calls("summarize_chat").len() <= 1
            && fs::read_dir(&h.root).is_ok_and(|e| {
                e.flatten()
                    .filter(|f| f.file_name().to_string_lossy().starts_with("in-summarize_chat."))
                    .count()
                    <= 1
            })
    });
    sum_open(&h, "summarize_chat");
    sum_wait_done(&h, 1);
}
