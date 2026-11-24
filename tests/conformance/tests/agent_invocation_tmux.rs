#![allow(non_snake_case)]
mod agent_invocation_support;

use agent_invocation_support::*;
use conformance::harness::setup_fail;
use conformance::prelude::*;
use std::fs;
use std::fs::FileTimes;
use std::os::unix::fs::PermissionsExt;
use std::time::SystemTime;

const AGENT_HUMAN_WF: &str =
    "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: step-prompt, human: true}\n";

/// Publishes a turn-end sentinel atomically, optionally back-dated, so the
/// monitor can never read a half-written file.
fn agent_sentinel(h: &H, wt: &str, name: &str, body: &str, age: Duration) {
    let dir = format!("{wt}/.sakusen/step-done");
    let tmp = format!("{dir}/.tmp-{name}");
    h.write_file(&tmp, body);
    if !age.is_zero() {
        let when = SystemTime::now() - age;
        let times = FileTimes::new().set_accessed(when).set_modified(when);
        let set = fs::File::options()
            .write(true)
            .open(&tmp)
            .and_then(|f| f.set_times(times));
        if let Err(e) = set {
            setup_fail(&format!("set sentinel times: {e}"));
        }
    }
    if let Err(e) = fs::rename(&tmp, format!("{dir}/{name}")) {
        setup_fail(&format!("publish sentinel: {e}"));
    }
}

fn agent_latest_chat(h: &H, id: i32) -> Value {
    h.task(id)["latest_chat"].clone()
}

fn agent_session_id(h: &H, id: i32) -> String {
    agent_latest_chat(h, id)["session_id"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn agent_await_session(h: &H, id: i32, want: &str) {
    h.eventually(AGENT_WAIT, &format!("session id {want}"), || {
        agent_session_id(h, id) == want
    });
}

fn agent_wait_file(h: &H, path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    // Non-empty: a shell redirect creates the file before anything is written.
    h.eventually(AGENT_WAIT, &format!("file {base}"), || {
        fs::metadata(path).is_ok_and(|m| m.len() > 0)
    });
    agent_read(h, path)
}

/// Returns one line per recorded session start.
fn agent_spawns(h: &H) -> Vec<String> {
    match fs::read_to_string(format!("{}/spawns", h.home)) {
        Ok(data) if !data.is_empty() => data
            .trim_end_matches('\n')
            .split('\n')
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn agent_await_spawns(h: &H, n: usize) -> Vec<String> {
    h.eventually(AGENT_WAIT, &format!("{n} spawns"), || {
        agent_spawns(h).len() >= n
    });
    agent_spawns(h)
}

/// Records how the session started and stays alive.
fn agent_spawn_script(h: &H, name: &str, tag: &str) -> String {
    agent_script(
        h,
        name,
        &format!(
            r#"printf '{tag} sid=%s prompt=%s\n' "${{SAKUSEN_SESSION_ID-unset}}" "$(cat "$SAKUSEN_PROMPT_FILE" 2>/dev/null)" >> "$HOME/spawns"
exec sleep 120
"#
        ),
    )
}

#[test]
fn TestAGENT_Tmux_MixedWithHeadlessKeepsOwnEnv() {
    let h = H::new();
    h.write_config(&default_yaml(
        "head",
        &format!(
            "  head: {{command: {0:?}, env: {{CONF_ONLY_HEAD: \"1\"}}}}\n  tm: {{mode: tmux, command: {0:?}, env: {{CONF_ONLY_TMUX: \"1\"}}}}\n",
            h.stub_path
        ),
        r#"workflows:
  - name: w
    steps:
      - {name: first, prompt: p, summarization_strategy: last_message}
      - {name: second, agent: tm, prompt: "got {{steps.first.context}}"}
"#,
    ));
    h.respond("first", "head-output");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let calls = agent_calls_by_step(&h);
    if calls.step("second").has("CONF_ONLY_HEAD") {
        errorf!(
            h,
            "headless env leaked into tmux step: {:?}",
            calls.step("second").env
        );
    }
    if calls.step("first").has("CONF_ONLY_TMUX") {
        errorf!(
            h,
            "tmux env leaked into headless step: {:?}",
            calls.step("first").env
        );
    }
    let (first_dir, second_dir) = (
        calls.step("first").var("SAKUSEN_DONE_DIR").to_string(),
        calls.step("second").var("SAKUSEN_DONE_DIR").to_string(),
    );
    if second_dir.is_empty() || !first_dir.is_empty() {
        errorf!(
            h,
            "modes not per step: first={first_dir:?} second={second_dir:?}"
        );
    }
    let prompt = h.captured_prompt(1, "second");
    if prompt != "got head-output" {
        errorf!(h, "tmux prompt = {prompt:?}");
    }
}

#[test]
fn TestAGENT_Interactive_ContinueUsesClaudeTmuxAndLabel() {
    let h = H::new();
    let interactive = agent_spawn_script(&h, "interactive.sh", "continue");
    h.write_config(&default_yaml(
        "stub",
        &format!(
            "  stub: {{command: {:?}}}\n  claude-tmux: {{mode: tmux, command: {interactive:?}, env: {{CONF_MARK: interactive}}}}\n",
            h.stub_path
        ),
        AGENT_WF,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");
    h.must_sakusen(&["continue", "1"]);

    let spawns = agent_await_spawns(&h, 1);
    if !spawns[0].contains("sid=unset") {
        errorf!(h, "continue was not a fresh session: {}", spawns[0]);
    }
    let wt = agent_worktree(&h, 1);
    let prompt = agent_read(&h, &format!("{wt}/.sakusen/session-prompt-continue.txt"));
    if !prompt.contains("Continue Task #1") {
        errorf!(h, "continue prompt = {prompt:?}");
    }
    let script = agent_read(&h, &format!("{wt}/.sakusen/run-continue.sh"));
    if !script.contains("CONF_MARK='interactive'") && !script.contains("CONF_MARK=\"interactive\"")
    {
        errorf!(
            h,
            "run-continue.sh lacks the interactive agent env:\n{script}"
        );
    }

    agent_sentinel(
        &h,
        &wt,
        "continue-100.json",
        r#"{"session_id":"cont-1"}"#,
        Duration::ZERO,
    );
    agent_await_session(&h, 1, "cont-1");
    let chat = agent_latest_chat(&h, 1);
    let got = chat["step_name"].as_str().unwrap_or("");
    if got != "continue" {
        errorf!(h, "latest_chat.step_name = {got:?}, want continue");
    }
}

#[test]
fn TestAGENT_Interactive_NoTmuxAgentFails() {
    let h = H::new();
    h.write_config(&default_yaml(
        "stub",
        &command_agent("stub", &h.stub_path),
        AGENT_WF,
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let out = h.sakusen(&["continue", "1"]);
    let text = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0
        || !text.contains(
            "no interactive (tmux-mode) agent configured: define a tmux-mode agent under `agents:`",
        )
    {
        errorf!(h, "continue: exit {}\n{text}", out.code);
    }
}

#[test]
fn TestAGENT_Interactive_DefaultTmuxAgentRunsDirectTask() {
    let h = H::new();
    let direct = agent_spawn_script(&h, "direct.sh", "direct");
    h.write_config(&default_yaml("tm", &tmux_agent("tm", &direct), AGENT_WF));
    h.start_daemon();
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"input": "  direct input  ", "title": "direct", "tmux_direct": true}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }

    let spawns = agent_await_spawns(&h, 1);
    if !spawns[0].contains("prompt=direct input") {
        errorf!(h, "tmux-direct prompt not the trimmed input: {}", spawns[0]);
    }
    let wt = agent_worktree(&h, 1);
    if !agent_exists(&format!("{wt}/.sakusen/session-prompt-tmux-direct.txt")) {
        errorf!(h, "session-prompt-tmux-direct.txt not written");
    }
}

#[test]
fn TestAGENT_Tmux_WrapperScriptShape() {
    let h = H::new();
    let script = agent_script(
        &h,
        "probe.sh",
        r#"echo "$0" > "$HOME/script-name"
touch "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-1.json"
exec sleep 120
"#,
    );
    h.write_config(&default_yaml(
        "t",
        &format!(
            "  t:\n    mode: tmux\n    command: {script:?}\n    env:\n      ZZZ_LAST: \"z\"\n      CONF_LITERAL: \"$HOME and 'q'\"\n"
        ),
        "workflows:\n  - name: w\n    steps:\n      - {name: \"my step!\", prompt: p}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let wt = agent_worktree(&h, 1);
    let body = agent_read(&h, &format!("{wt}/.sakusen/run-step-my step!.sh"));
    match (
        body.find("export CONF_LITERAL="),
        body.find("export ZZZ_LAST="),
    ) {
        (Some(conf), Some(last)) if conf <= last => {}
        _ => errorf!(h, "exports not in sorted key order:\n{body}"),
    }
    if !body.contains("export CONF_LITERAL='$HOME and '\\''q'\\'''") {
        errorf!(h, "CONF_LITERAL not single-quoted literally:\n{body}");
    }
    if !body.contains("exec bash") {
        errorf!(h, "wrapper script does not keep the pane alive:\n{body}");
    }
    if !body.contains(&script) {
        errorf!(h, "wrapper script does not run the agent command:\n{body}");
    }
    let got = agent_wait_file(&h, &format!("{}/script-name", h.home));
    if got.trim() != script {
        errorf!(
            h,
            "$0 = {:?}, want the agent command run by bash",
            got.trim()
        );
    }
}

#[test]
fn TestAGENT_Tmux_SentinelDirAndPrefix() {
    let h = H::new();
    h.write_config(&default_yaml(
        "t",
        &tmux_agent("t", &h.stub_path),
        "workflows:\n  - name: w\n    steps:\n      - {name: \"my step!\", prompt: p}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let wt = agent_worktree(&h, 1);
    let c = agent_calls_by_step(&h).step("my step!");
    let want = format!("{wt}/.sakusen/step-done");
    if c.var("SAKUSEN_DONE_DIR") != want {
        errorf!(
            h,
            "SAKUSEN_DONE_DIR = {:?}, want {want:?}",
            c.var("SAKUSEN_DONE_DIR")
        );
    }
    if c.var("SAKUSEN_DONE_PREFIX") != "my_step_" {
        errorf!(
            h,
            "SAKUSEN_DONE_PREFIX = {:?}, want my_step_",
            c.var("SAKUSEN_DONE_PREFIX")
        );
    }
}

#[test]
fn TestAGENT_Tmux_SetupCommand() {
    let h = H::new();
    h.write_config(&format!(
        "default_agent: t\ntmux-setup-command: \"exit 9\"\n{}",
        agent_yaml(&tmux_agent("t", &h.stub_path), AGENT_WF)
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "completed");

    let logs = agent_logs(&h, 1);
    for want in [
        "=== Step: s (task #1) ===",
        "Tmux session \"",
        "\" initiated",
        "Attach with: sakusen attach 1",
    ] {
        if !logs.contains(want) {
            errorf!(h, "logs missing {want:?}:\n{logs}");
        }
    }
    if logs.contains("Prompt:") {
        errorf!(h, "tmux step echoed its prompt:\n{logs}");
    }
}

#[test]
fn TestAGENT_Tmux_SetupPlaceholderTakesOverPlacement() {
    let h = H::new();
    let marker = format!("{}/run-agent", h.root);
    h.write_config(&format!(
        "default_agent: t\ntmux-setup-command: \"echo {{{{run_agent}}}} > {marker}\"\n{}",
        agent_yaml(&tmux_agent("t", &h.stub_path), AGENT_WF)
    ));
    h.start_daemon();
    agent_create(&h, &[]);

    let got = agent_wait_file(&h, &marker);
    if !got.contains("run-step-s.sh") {
        errorf!(
            h,
            "{{{{run_agent}}}} expanded to {got:?}, want the wrapper script"
        );
    }
    h.eventually(AGENT_WAIT, "bare session created", || {
        h.tmux_sessions().len() == 1
    });
    h.consistently(
        Duration::from_secs(1),
        "the setup command owns starting the agent",
        || h.stub_calls("step").is_empty(),
    );
}

#[test]
fn TestAGENT_Tmux_RemovedClaudeCommandVariable() {
    subtests(
        &[Case::new(
            "project_scope",
            [
                "agents:\n  t: {mode: tmux, command: x}\ntmux-setup-command: \"x {{claude_command}}\"\n",
                AGENT_WF,
            ]
            .concat(),
        )
        .want("tmux-setup-command: template variable {{claude_command}} was removed — use {{agent_command}} (the resolved agent command) or {{run_agent}} (the wrapper script)")],
        validate_case,
    );
}

#[test]
fn TestAGENT_Sentinel_NearMissesIgnoredRealAdvances() {
    let h = H::new();
    h.write_config(&default_yaml(
        "t",
        &tmux_agent("t", &h.stub_path),
        "workflows:\n  - name: w\n    steps:\n      - {name: reviewing, prompt: p}\n",
    ));
    h.hook("reviewing", "exec sleep 120\n");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "tmux");
    let wt = agent_worktree(&h, 1);

    let steps = agent_steps(&h, 1);
    if steps["reviewing"]["status"] != "completed" {
        errorf!(
            h,
            "tmux step row not completed at spawn: {}",
            steps["reviewing"]
        );
    }
    for name in [
        "reviewing-tests-100.json",
        ".reviewing-100.json",
        "reviewing-100.txt",
        "reviewing-x100.json",
    ] {
        agent_sentinel(&h, &wt, name, "{}", Duration::ZERO);
    }
    h.consistently(
        Duration::from_secs(1),
        "near-miss sentinels do not advance",
        || agent_field(&h, 1, "status") == "tmux",
    );
    agent_sentinel(
        &h,
        &wt,
        "reviewing-200N.json",
        "not json at all",
        Duration::ZERO,
    );
    agent_wait_status(&h, 1, "completed");
}

#[test]
fn TestAGENT_Session_RecordedFromNewestSentinel() {
    let h = H::new();
    h.write_config(&default_yaml(
        "t",
        &tmux_agent("t", &h.stub_path),
        AGENT_HUMAN_WF,
    ));
    h.hook("s", "exec sleep 120\n");
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "tmux");
    let wt = agent_worktree(&h, 1);

    agent_sentinel(
        &h,
        &wt,
        "s-100.json",
        r#"{"session_id":"sess-a"}"#,
        Duration::ZERO,
    );
    agent_await_session(&h, 1, "sess-a");
    let chat = agent_latest_chat(&h, 1);
    if chat["step_name"] != "s" || chat["tmux_session_name"] == "" {
        errorf!(h, "latest_chat = {chat}");
    }

    agent_sentinel(
        &h,
        &wt,
        "s-200.json",
        r#"{"session_id":"sess-b"}"#,
        Duration::ZERO,
    );
    agent_await_session(&h, 1, "sess-b");

    agent_sentinel(
        &h,
        &wt,
        "s-300.json",
        r#"{"session_id":"sess-old"}"#,
        Duration::from_secs(3600),
    );
    agent_sentinel(&h, &wt, "s-400.json", "{}", Duration::from_secs(7200));
    h.consistently(
        Duration::from_secs(1),
        "older sentinels and missing ids leave the value",
        || agent_session_id(&h, 1) == "sess-b",
    );
}

#[test]
fn TestAGENT_ChatLog_EnvAndSummary() {
    let h = H::new();
    // The setup command plants the sentinel so the spawn-time capture sees it;
    // the monitor then records its session and clears it before advancing.
    // Failing until a session is recorded keeps that first capture empty so
    // the capture at advance runs too.
    let chat_log = agent_script(
        &h,
        "chat.sh",
        r#"[ -z "${SAKUSEN_SENTINEL_FILE:-}" ] || env | sort > "$HOME/chat-sentinel.env"
[ -n "${SAKUSEN_SESSION_ID:-}" ] || exit 1
env | sort > "$HOME/chat-session.env"
echo "CHAT-BODY-MARKER"
"#,
    );
    let setup = agent_script(
        &h,
        "setup.sh",
        r#"printf '{"session_id":"sess-1","transcript_path":"/tmp/transcript.jsonl"}' > .sakusen/step-done/.tmp
mv .sakusen/step-done/.tmp .sakusen/step-done/s-1.json
"#,
    );
    let sum = agent_script(
        &h,
        "sum.sh",
        r#"if [ "${SAKUSEN_PURPOSE:-}" = summarize_chat ]; then
  cp "$SAKUSEN_PROMPT_FILE" "$HOME/sum.prompt"
fi
printf 'chat summary\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&format!(
        "default_agent: t\nsummarizer: {{agent: sum}}\ntmux-setup-command: {setup:?}\n{}",
        agent_yaml(
            &format!(
                "  t:\n    mode: tmux\n    command: {:?}\n    chat_log_command: {chat_log:?}\n    env: {{SAKUSEN_STEP: masked, CONF_REC: chat-env}}\n  sum: {{command: {sum:?}}}\n",
                h.stub_path
            ),
            r#"workflows:
  - name: w
    steps:
      - {name: s, prompt: p}
      - {name: after, agent: sum, prompt: "{{steps.s.context}}"}
"#,
        )
    ));
    h.hook("s", "exec sleep 120\n");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "agent task", "agent task input"]);

    let with_sentinel = agent_wait_file(&h, &format!("{}/chat-sentinel.env", h.home));
    let wt = agent_worktree(&h, 1);
    let sentinel = format!("{wt}/.sakusen/step-done/s-1.json");
    for want in [
        "SAKUSEN_TASK_ID=1\n".to_string(),
        "SAKUSEN_STEP=s\n".to_string(),
        format!("SAKUSEN_WORKTREE={wt}\n"),
        "CONF_REC=chat-env\n".to_string(),
        format!("SAKUSEN_SENTINEL_FILE={sentinel}\n"),
        "SAKUSEN_TRANSCRIPT_PATH=/tmp/transcript.jsonl\n".to_string(),
    ] {
        if !with_sentinel.contains(&want) {
            errorf!(h, "chat_log_command env missing {want:?}:\n{with_sentinel}");
        }
    }
    let with_session = agent_wait_file(&h, &format!("{}/chat-session.env", h.home));
    if !with_session.contains("SAKUSEN_SESSION_ID=sess-1\n") {
        errorf!(
            h,
            "chat_log_command env lacks the recorded session:\n{with_session}"
        );
    }
    agent_wait_status(&h, 1, "completed");
    let got = h.step_context(1, "s");
    if got != "chat summary" {
        errorf!(h, "step context = {got:?}, want the summarizer's output");
    }
    let prompt = agent_read(&h, &format!("{}/sum.prompt", h.home));
    if !prompt.contains("CHAT-BODY-MARKER") {
        errorf!(h, "summarizer prompt lacks chat log output:\n{prompt}");
    }
}

#[test]
fn TestAGENT_ChatLog_FailureBlocksRequiredContext() {
    let h = H::new();
    let chat_log = agent_script(&h, "chat.sh", "exit 3\n");
    let sum = agent_script(&h, "sum.sh", "printf 'x\\n' > \"$SAKUSEN_RESULT_FILE\"\n");
    h.write_config(&format!(
        "default_agent: t\nsummarizer: {{agent: sum}}\n{}",
        agent_yaml(
            &format!(
                "  t: {{mode: tmux, command: {:?}, chat_log_command: {chat_log:?}}}\n  sum: {{command: {sum:?}}}\n",
                h.stub_path
            ),
            "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, require_context: true}\n      - {name: after, agent: sum, prompt: p}\n",
        )
    ));
    h.hook(
        "s",
        "touch \"$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-1.json\"\nexec sleep 120\n",
    );
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let msg = agent_field(&h, 1, "error_message");
    if !msg.contains("chat_log_command failed for tmux step \"s\"") {
        errorf!(h, "error_message = {msg:?}");
    }
}

#[test]
fn TestAGENT_ChatLog_HeadlessStreamedOutputOnly() {
    let h = H::new();
    let agent = agent_script(
        &h,
        "probe.sh",
        r#"for i in $(seq 1 200); do echo "streamed-chat-line-$i ------------------------"; done
printf 'x\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    let sum = agent_script(
        &h,
        "sum.sh",
        r#"cp "$SAKUSEN_PROMPT_FILE" "$HOME/sum.prompt"
printf 'headless summary\n' > "$SAKUSEN_RESULT_FILE"
"#,
    );
    h.write_config(&format!(
        "default_agent: a\nsummarizer: {{agent: sum}}\n{}",
        agent_yaml(
            &(command_agent("a", &agent) + &command_agent("sum", &sum)),
            "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: \"secret prompt body\"}\n",
        )
    ));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "agent task", "agent task input"]);
    agent_wait_status(&h, 1, "completed");

    let prompt = agent_wait_file(&h, &format!("{}/sum.prompt", h.home));
    let head: String = prompt.chars().take(2000).collect();
    if !prompt.contains("streamed-chat-line-200") {
        errorf!(h, "chat lacks the streamed output:\n{head}");
    }
    for unwanted in ["secret prompt body", "=== Step: s", "finished (exit="] {
        if prompt.contains(unwanted) {
            errorf!(h, "chat contains {unwanted:?}:\n{head}");
        }
    }
}

/// Records a session id, removes the session with the daemon down, and
/// restarts the daemon so it restores the task.
fn agent_restore(h: &H, wt: &str, session_id: &str) {
    if !session_id.is_empty() {
        agent_sentinel(
            h,
            wt,
            "s-100.json",
            &format!(r#"{{"session_id":{session_id:?}}}"#),
            Duration::ZERO,
        );
        agent_await_session(h, 1, session_id);
    }
    h.stop_daemon();
    if !session_id.is_empty() {
        agent_sentinel(
            h,
            wt,
            "s-200.json",
            r#"{"session_id":"sess-after"}"#,
            Duration::ZERO,
        );
    }
    for session in h.tmux_sessions() {
        h.tmux(&["kill-session", "-t", &session]);
    }
    h.eventually(AGENT_WAIT, "sessions gone", || h.tmux_sessions().is_empty());
    h.start_daemon();
}

fn agent_restore_config(h: &H, resume: bool) -> String {
    let fresh = agent_spawn_script(h, "fresh.sh", "fresh");
    let mut record = format!("  t:\n    mode: tmux\n    command: {fresh:?}\n");
    if resume {
        let script = agent_spawn_script(h, "resume.sh", "resume");
        record += &format!("    resume_command: {script:?}\n");
    }
    default_yaml("t", &record, AGENT_HUMAN_WF)
}

#[test]
fn TestAGENT_Resume_RecordedSessionUsesResumeCommand() {
    let h = H::new();
    h.write_config(&agent_restore_config(&h, true));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "tmux");
    let wt = agent_worktree(&h, 1);
    let first = agent_await_spawns(&h, 1);
    if !first[0].starts_with("fresh sid=unset") {
        errorf!(h, "non-restore run used resume_command: {}", first[0]);
    }

    agent_restore(&h, &wt, "sess-resume");
    let spawns = agent_await_spawns(&h, 2);
    if !spawns[1].starts_with("resume sid=sess-") {
        errorf!(
            h,
            "restore spawn = {:?}, want resume with the recorded id",
            spawns[1]
        );
    }
    agent_await_session(&h, 1, "sess-after");
}

#[test]
fn TestAGENT_Resume_NoResumeCommandStartsFresh() {
    let h = H::new();
    h.write_config(&agent_restore_config(&h, false));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "tmux");
    let wt = agent_worktree(&h, 1);
    agent_await_spawns(&h, 1);

    agent_restore(&h, &wt, "sess-x");
    let spawns = agent_await_spawns(&h, 2);
    if !spawns[1].starts_with("fresh sid=unset prompt=step-prompt") {
        errorf!(
            h,
            "restore spawn = {:?}, want a fresh session re-fed its prompt",
            spawns[1]
        );
    }
}

#[test]
fn TestAGENT_Resume_NoRecordedSessionStartsFresh() {
    let h = H::new();
    h.write_config(&agent_restore_config(&h, true));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "tmux");
    let wt = agent_worktree(&h, 1);
    agent_await_spawns(&h, 1);

    agent_restore(&h, &wt, "");
    let spawns = agent_await_spawns(&h, 2);
    if !spawns[1].starts_with("fresh sid=unset") {
        errorf!(
            h,
            "restore spawn = {:?}, want fresh without a session id",
            spawns[1]
        );
    }
}

#[test]
fn TestAGENT_Resume_LiveSessionIsLeftAlone() {
    let h = H::new();
    h.write_config(&agent_restore_config(&h, true));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "tmux");
    agent_await_spawns(&h, 1);

    h.kill_daemon();
    h.start_daemon();
    h.consistently(
        Duration::from_millis(1500),
        "no second spawn for a live session",
        || agent_spawns(&h).len() == 1,
    );
}

#[test]
fn TestAGENT_Tmux_ExitStatusNeverObservedAndNoTimeout() {
    let h = H::new();
    let agent = agent_script(&h, "probe.sh", "touch \"$HOME/ran\"\nexit 7\n");
    h.write_config(&default_yaml(
        "t",
        &tmux_agent("t", &agent),
        "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p, timeout: 1s}\n",
    ));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "tmux");
    let ran = format!("{}/ran", h.home);
    h.eventually(AGENT_WAIT, "file ran", || agent_exists(&ran));

    h.consistently(
        Duration::from_secs(2),
        "tmux step neither fails on exit nor times out",
        || agent_field(&h, 1, "status") == "tmux" && h.tmux_sessions().len() == 1,
    );
    let steps = agent_steps(&h, 1);
    if steps["s"]["status"] != "completed" {
        errorf!(h, "step row = {}, want completed at spawn", steps["s"]);
    }
}

/// Holds the PATH of a test with no tmux; `H` needs its value before it exists.
fn agent_tools_dir() -> String {
    format!(
        "{}/target/agent-tools-{}",
        env!("CARGO_MANIFEST_DIR"),
        std::process::id()
    )
}

#[test]
fn TestAGENT_Tmux_MissingBinaryFailsStep() {
    let h = H::with_env([("PATH", agent_tools_dir())]);
    // tmux shares a directory with git on some hosts, so PATH holds only shims.
    let tools = agent_tools_dir();
    let real_git = format!("{}/git", h.must_git(&["--exec-path"]).trim());
    for (name, path) in [("git", real_git.as_str()), ("sh", "/bin/sh")] {
        let shim = format!("{tools}/{name}");
        h.write_file(&shim, &format!("#!/bin/sh\nexec {path:?} \"$@\"\n"));
        if let Err(e) = fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)) {
            setup_fail(&format!("chmod {shim}: {e}"));
        }
    }
    h.write_config(&default_yaml("t", &tmux_agent("t", &h.stub_path), AGENT_WF));
    h.start_daemon();
    agent_create(&h, &[]);
    agent_wait_status(&h, 1, "failed");

    let msg = agent_field(&h, 1, "error_message");
    if !msg.contains("tmux is not installed or not in PATH (required for tmux-mode agents)") {
        errorf!(h, "error_message = {msg:?}");
    }
    let calls = h.stub_calls("");
    if !calls.is_empty() {
        errorf!(h, "agent ran without tmux: {calls:?}");
    }
    // Best-effort: a stale directory under target/ is harmless.
    let _ = fs::remove_dir_all(&tools);
}

/// One tmux step whose agent writes `transcript` and then a turn-end sentinel
/// naming it.
fn agent_error_turn_task(h: &H, transcript: &str) -> String {
    let path = format!("{}/transcript.jsonl", h.root);
    h.write_file(&path, transcript);
    h.write_config(&default_yaml(
        "t",
        &tmux_agent("t", &h.stub_path),
        "workflows:\n  - name: w\n    steps:\n      - {name: s, prompt: p}\n",
    ));
    h.hook(
        "s",
        &format!(
            r#"printf '{{"transcript_path":"%s"}}' {path:?} > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-100.json"
exec sleep 120
"#
        ),
    );
    h.start_daemon();
    agent_create(h, &[]);
    agent_wait_status(h, 1, "tmux");
    agent_worktree(h, 1)
}

fn assistant_turn(flagged: bool, text: &str) -> String {
    let flag = if flagged { r#""isApiErrorMessage":true,"# } else { "" };
    format!(
        "{}\n",
        json!({"type": "user", "message": {"content": "do it"}})
    ) + &format!(
        r#"{{"type":"assistant",{flag}"message":{{"role":"assistant","content":[{{"type":"text","text":{}}}]}}}}"#,
        json!(text)
    ) + "\n"
}

const AGENT_API_ERROR: &str = r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error"}}"#;

/// A transcript, and the class and reason its error turn is recorded with.
#[derive(Debug)]
struct ErrorTurn {
    name: &'static str,
    transcript: String,
    class: &'static str,
    reason: &'static str,
}

#[test]
fn TestAGENT_ErrorTurn_BlocksAutoAdvance() {
    subtests(
        &[
            ErrorTurn {
                name: "flagged_api_error",
                transcript: assistant_turn(true, AGENT_API_ERROR),
                class: "transient",
                reason: AGENT_API_ERROR,
            },
            ErrorTurn {
                name: "unflagged_usage_limit",
                transcript: assistant_turn(false, "Claude AI usage limit reached"),
                class: "quota",
                reason: "Claude AI usage limit reached",
            },
            ErrorTurn {
                name: "flagged_unclassified",
                transcript: assistant_turn(true, "Something odd\nsecond line"),
                class: "transient",
                reason: "Something odd",
            },
        ],
        |c: &ErrorTurn| {
            let h = H::new();
            let wt = agent_error_turn_task(&h, &c.transcript);
            let want = format!("{} error turn in step \"s\": {}", c.class, c.reason);
            h.eventually(AGENT_WAIT, "error turn recorded", || {
                agent_field(&h, 1, "error_message") == want
            });
            h.consistently(Duration::from_secs(2), "task stays in tmux", || {
                agent_field(&h, 1, "status") == "tmux"
            });
            let left: Vec<_> = fs::read_dir(format!("{wt}/.sakusen/step-done"))
                .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name()).collect())
                .unwrap_or_default();
            if !left.is_empty() {
                errorf!(h, "{}: sentinel not consumed: {left:?}", c.name);
            }
            let logs = agent_logs(&h, 1);
            let line = format!(
                "Step \"s\" ended on an error turn ({}): {}; not auto-advancing",
                c.class, c.reason
            );
            if !logs.contains(&line) {
                errorf!(h, "{}: logs missing {line:?}:\n{logs}", c.name);
            }
        },
    );
}

#[test]
fn TestAGENT_ErrorTurn_RealReplyAdvances() {
    subtests(
        &[
            (
                "quoted_error",
                assistant_turn(false, "Fixed the retry on overloaded_error and ECONNRESET."),
            ),
            (
                "error_then_reply",
                assistant_turn(true, "API Error: 529 overloaded_error") + &assistant_turn(false, "Done."),
            ),
            (
                "no_assistant_turn",
                format!("{}\n", json!({"type": "user", "message": {"content": "API Error: 529"}})),
            ),
        ],
        |(name, transcript): &(&str, String)| {
            let h = H::new();
            agent_error_turn_task(&h, transcript);
            agent_wait_status(&h, 1, "completed");
            let msg = agent_field(&h, 1, "error_message");
            if !msg.is_empty() {
                errorf!(h, "{name}: error_message = {msg:?}");
            }
        },
    );
}
