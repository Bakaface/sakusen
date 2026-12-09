#![allow(non_snake_case)]
use conformance::prelude::*;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

// Upper bounds only: tmux sessions and merges slow down sharply on a busy machine.
const ENV_WAIT: Duration = Duration::from_secs(60);
const ENV_FLOW_WAIT: Duration = Duration::from_secs(90);

/// A script that records its working directory and environment, so any command
/// position in `.sakusen.yml` can be observed the same way.
struct Probe<'a> {
    h: &'a H,
    dir: String,
    script: String,
}

struct Dump {
    cwd: String,
    env: HashMap<String, String>,
}

impl Dump {
    fn get(&self, key: &str) -> &str {
        self.env.get(key).map(String::as_str).unwrap_or("")
    }
}

impl<'a> Probe<'a> {
    fn new(h: &'a H) -> Probe<'a> {
        let dir = format!("{}/probes", h.root);
        let script = format!("{}/probe.sh", h.root);
        h.write_file(
            &script,
            &format!(
                r#"#!/bin/bash
dir={dir:?}
mkdir -p "$dir"
tmp=$(mktemp "$dir/.tmp.XXXXXX")
{{ pwd; env; }} > "$tmp"
mv "$tmp" "$dir/$1.$$"
"#
            ),
        );
        h.write_file(&format!("{dir}/.keep"), "");
        Probe { h, dir, script }
    }

    /// The shell text that records one dump under `label`.
    fn cmd(&self, label: &str) -> String {
        format!("bash {} {label}", self.script)
    }

    fn dumps(&self, label: &str) -> Vec<Dump> {
        let prefix = format!("{label}.");
        let mut paths: Vec<_> = fs::read_dir(&self.dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default();
        paths.sort();
        paths
            .iter()
            .filter_map(|path| fs::read(path).ok())
            .map(|data| {
                let text = String::from_utf8_lossy(&data);
                let (cwd, rest) = text.split_once('\n').unwrap_or((&text, ""));
                Dump {
                    cwd: cwd.to_string(),
                    env: rest
                        .split('\n')
                        .filter_map(|line| line.split_once('='))
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                }
            })
            .collect()
    }

    fn wait_for(&self, label: &str, what: &str, pred: impl Fn(&Dump) -> bool) -> Dump {
        let mut found = None;
        self.h.eventually(ENV_WAIT, what, || {
            found = self.dumps(label).into_iter().find(|d| pred(d));
            found.is_some()
        });
        match found {
            Some(dump) => dump,
            None => self.h.fatal(format!("{what}: no dump")),
        }
    }

    /// Waits for a dump under `label` whose variable `key` equals `value`.
    fn where_var(&self, label: &str, key: &str, value: &str) -> Dump {
        self.wait_for(label, &format!("{label} dump with {key}={value}"), |d| {
            d.get(key) == value
        })
    }

    /// Waits for a dump under `label` that has `key` set.
    fn with_var(&self, label: &str, key: &str) -> Dump {
        self.wait_for(label, &format!("{label} dump with {key} set"), |d| {
            d.env.contains_key(key)
        })
    }

    /// Waits for the first dump under `label`.
    fn one(&self, label: &str) -> Dump {
        self.wait_for(label, &format!("{label} dump"), |_| true)
    }
}

fn env_expect(h: &H, context: &str, d: &Dump, want: &[(&str, &str)], absent: &[&str]) {
    for (k, v) in want {
        match d.env.get(*k) {
            Some(got) if got == v => {}
            got => errorf!(h, "{context}: {k} = {got:?}, want {v:?}"),
        }
    }
    for k in absent {
        if let Some(got) = d.env.get(*k) {
            errorf!(h, "{context}: {k} = {got:?}, want absent");
        }
    }
}

#[derive(Default)]
struct EnvCfg<'a> {
    /// default_agent; "stub" when empty.
    default: &'a str,
    /// Flow mapping for both agents' env.
    agent_env: &'a str,
    /// Further keys under git:.
    git: &'a str,
    /// Further top-level keys.
    top: &'a str,
    /// The steps of workflow "w"; a single step when empty.
    steps: &'a str,
    /// Omit tm's resume_command.
    no_resume: bool,
}

/// Wires both agents through the probe: "stub" (headless) records under label
/// "agent" and "tm" under "tm".
fn env_config(h: &H, p: &Probe, c: EnvCfg) -> String {
    let default = if c.default.is_empty() {
        "stub"
    } else {
        c.default
    };
    let agent_env = if c.agent_env.is_empty() {
        "{CONF_AGENT_ENV: from-agent-env}"
    } else {
        c.agent_env
    };
    let steps = if c.steps.is_empty() {
        "      - name: implementing\n        prompt: \"Implement the task\"\n"
    } else {
        c.steps
    };
    let stub = &h.stub_path;
    let resume = if c.no_resume {
        String::new()
    } else {
        format!(
            "    resume_command: \"{} && exec {stub}\"\n",
            p.cmd("resume")
        )
    };
    let (agent, tm, chatlog, git, top) =
        (p.cmd("agent"), p.cmd("tm"), p.cmd("chatlog"), c.git, c.top);
    format!(
        r#"default_agent: {default}
agents:
  stub:
    mode: headless
    command: "{agent} && exec {stub}"
    env: {agent_env}
    variants:
      fast:
        env: {{CONF_VARIANT: "1"}}
  tm:
    mode: tmux
    command: "{tm} && exec {stub}"
{resume}    chat_log_command: "{chatlog}; if [ -n \"$SAKUSEN_SESSION_ID\" ]; then head -c 6000 /dev/zero | tr '\\0' x; fi"
    env: {agent_env}
poll_interval: 100ms
git:
  base_branch: main
{git}on_complete: merge
{top}workflows:
  - name: w
    steps:
{steps}"#
    )
}

fn env_create(h: &H, args: &[&str]) {
    let mut full = vec!["create", "--title", "env task", "--workflow", "w"];
    full.extend_from_slice(args);
    full.push("env task input");
    h.must_sakusen(&full);
}

fn env_sentinel_hook(payload: &str) -> String {
    format!(
        r#"mkdir -p "$SAKUSEN_DONE_DIR"
printf '%s' '{payload}' > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-123456.json"
exec sleep 120"#
    )
}

const CHAT_LOG_ONLY: &[&str] = &["SAKUSEN_SENTINEL_FILE", "SAKUSEN_TRANSCRIPT_PATH"];
const DONE_VARS: &[&str] = &["SAKUSEN_DONE_DIR", "SAKUSEN_DONE_PREFIX"];
/// Every variable a process with no contract must lack.
const ALL_CONTRACT: &[&str] = &[
    "SAKUSEN_TASK_ID",
    "SAKUSEN_STEP",
    "SAKUSEN_WORKTREE",
    "SAKUSEN_PROJECT_PATH",
    "SAKUSEN_PURPOSE",
    "SAKUSEN_AGENT",
    "SAKUSEN_TRACK_ID",
    "SAKUSEN_PROMPT_FILE",
    "SAKUSEN_RESULT_FILE",
    "SAKUSEN_RAW_STREAM",
    "SAKUSEN_DONE_DIR",
    "SAKUSEN_DONE_PREFIX",
    "SAKUSEN_SESSION_ID",
    "SAKUSEN_SENTINEL_FILE",
    "SAKUSEN_TRANSCRIPT_PATH",
    "SAKUSEN_LOOP_ITERATION",
    "SAKUSEN_TASK_TITLE",
];

fn concat(lists: &[&[&'static str]]) -> Vec<&'static str> {
    lists.concat()
}

fn exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

fn session_recorded(h: &H, session: &str) {
    h.eventually(ENV_WAIT, "session id recorded", || {
        h.task(1)["latest_chat"]["session_id"] == session
    });
}

#[test]
fn TestENV_HeadlessStep_Contract() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(&h, &p, EnvCfg::default()));
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let d = p.one("agent");
    let wt = d.get("SAKUSEN_WORKTREE");
    if !Path::new(wt).is_absolute() || wt != d.cwd || wt == h.project_dir {
        errorf!(
            h,
            "SAKUSEN_WORKTREE = {wt:?}, cwd = {:?}, want the absolute task worktree",
            d.cwd
        );
    }
    env_expect(
        &h,
        "headless step",
        &d,
        &[
            ("SAKUSEN_TASK_ID", "1"),
            ("SAKUSEN_STEP", "implementing"),
            ("SAKUSEN_PROJECT_PATH", &h.project_dir),
            ("SAKUSEN_PURPOSE", "step"),
            ("SAKUSEN_AGENT", "stub"),
            (
                "SAKUSEN_PROMPT_FILE",
                &format!("{wt}/.sakusen/step-prompt-implementing.txt"),
            ),
            (
                "SAKUSEN_RESULT_FILE",
                &format!("{wt}/.sakusen/step-result-implementing.txt"),
            ),
            (
                "SAKUSEN_RAW_STREAM",
                &format!("{}/.sakusen/logs/1/raw-implementing.jsonl", h.project_dir),
            ),
            ("CONF_AGENT_ENV", "from-agent-env"),
        ],
        &concat(&[
            DONE_VARS,
            CHAT_LOG_ONLY,
            &[
                "SAKUSEN_TRACK_ID",
                "SAKUSEN_SESSION_ID",
                "SAKUSEN_LOOP_ITERATION",
                "SAKUSEN_TASK_TITLE",
            ],
        ]),
    );
    if !h
        .captured_prompt(1, "implementing")
        .contains("Implement the task")
    {
        errorf!(h, "prompt file does not hold the resolved prompt");
    }
}

#[test]
fn TestENV_Agent_IncludesVariantModifier() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            steps: "      - name: implementing\n        agent: stub:fast\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
    env_expect(
        &h,
        "variant",
        &p.one("agent"),
        &[
            ("SAKUSEN_AGENT", "stub:fast"),
            ("CONF_VARIANT", "1"),
            ("CONF_AGENT_ENV", "from-agent-env"),
        ],
        &[],
    );
}

#[test]
fn TestENV_TmuxStep_Contract() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            steps: "      - name: do.it\n        agent: tm\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.start_daemon();
    env_create(&h, &[]);

    let d = p.one("tm");
    let wt = d.get("SAKUSEN_WORKTREE");
    env_expect(
        &h,
        "tmux step",
        &d,
        &[
            ("SAKUSEN_TASK_ID", "1"),
            ("SAKUSEN_STEP", "do.it"),
            ("SAKUSEN_PROJECT_PATH", &h.project_dir),
            ("SAKUSEN_PURPOSE", "step"),
            ("SAKUSEN_AGENT", "tm"),
            (
                "SAKUSEN_PROMPT_FILE",
                &format!("{wt}/.sakusen/step-prompt-do.it.txt"),
            ),
            ("SAKUSEN_DONE_DIR", &format!("{wt}/.sakusen/step-done")),
            ("SAKUSEN_DONE_PREFIX", "do_it"),
            ("CONF_AGENT_ENV", "from-agent-env"),
        ],
        &[
            "SAKUSEN_RESULT_FILE",
            "SAKUSEN_RAW_STREAM",
            "SAKUSEN_SESSION_ID",
            "SAKUSEN_SENTINEL_FILE",
            "SAKUSEN_TRANSCRIPT_PATH",
        ],
    );
    // The stub's sentinel uses the prefix above, so completing proves it matched.
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
}

#[test]
fn TestENV_ParallelBranches_Contract() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            steps: r#"      - name: group
        parallel:
          isolation: worktree
          branches:
            - name: try-a
              prompt: a
            - name: try-b
              agent: stub:fast
              prompt: b
"#,
            ..Default::default()
        },
    ));
    h.start_daemon();
    env_create(&h, &[]);

    let a = p.where_var("agent", "SAKUSEN_STEP", "try-a");
    let b = p.where_var("agent", "SAKUSEN_STEP", "try-b");
    env_expect(
        &h,
        "branch a",
        &a,
        &[
            ("SAKUSEN_PURPOSE", "step"),
            ("SAKUSEN_AGENT", "stub"),
            ("SAKUSEN_TASK_ID", "1"),
            (
                "SAKUSEN_RAW_STREAM",
                &format!("{}/.sakusen/logs/1/raw-try-a.jsonl", h.project_dir),
            ),
        ],
        DONE_VARS,
    );
    env_expect(&h, "branch b", &b, &[("SAKUSEN_AGENT", "stub:fast")], &[]);
    if a.get("SAKUSEN_WORKTREE") == b.get("SAKUSEN_WORKTREE") || a.get("SAKUSEN_WORKTREE") != a.cwd
    {
        errorf!(
            h,
            "isolated branches share worktrees: a={:?} (cwd {:?}) b={:?}",
            a.get("SAKUSEN_WORKTREE"),
            a.cwd,
            b.get("SAKUSEN_WORKTREE")
        );
    }
    let want = format!(
        "{}/.sakusen/step-prompt-try-a.txt",
        a.get("SAKUSEN_WORKTREE")
    );
    if a.get("SAKUSEN_PROMPT_FILE") != want {
        errorf!(
            h,
            "SAKUSEN_PROMPT_FILE = {:?}, want {want:?}",
            a.get("SAKUSEN_PROMPT_FILE")
        );
    }
}

#[test]
fn TestENV_Workdir_WorktreeStaysRoot() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(&h, &p, EnvCfg::default()));
    h.write_file("sub/.keep", "");
    h.must_git(&["add", "sub/.keep"]);
    h.must_git(&["commit", "-m", "add sub"]);
    h.start_daemon();
    env_create(&h, &["--workdir", "sub"]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let d = p.one("agent");
    let want = format!("{}/sub", d.get("SAKUSEN_WORKTREE"));
    if d.cwd != want {
        errorf!(h, "cwd = {:?}, want {want:?}", d.cwd);
    }
}

#[test]
fn TestENV_LoopExit_Contract() {
    let h = H::with_env([("SAKUSEN_AGENT", "from-daemon")]);
    let p = Probe::new(&h);
    let steps = format!(
        r#"      - name: looping
        prompt: go
        loop:
          goto: looping
          max_iterations: 5
          exit_condition:
            command: '{}; test "$SAKUSEN_LOOP_ITERATION" = 1'
"#,
        p.cmd("loop")
    );
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            steps: &steps,
            ..Default::default()
        },
    ));
    h.hook(
        "looping",
        r#"if [ -e "$SAKUSEN_RESULT_FILE" ]; then touch "$HOME/stale-result"; fi"#,
    );
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    for iteration in ["0", "1"] {
        let d = p.where_var("loop", "SAKUSEN_LOOP_ITERATION", iteration);
        env_expect(
            &h,
            &format!("loop exit {iteration}"),
            &d,
            &[
                ("SAKUSEN_TASK_ID", "1"),
                ("SAKUSEN_STEP", "looping"),
                ("SAKUSEN_PROJECT_PATH", &h.project_dir),
                ("SAKUSEN_PURPOSE", "loop_exit"),
                // Not exported here, so the daemon's own value passes through.
                ("SAKUSEN_AGENT", "from-daemon"),
            ],
            &concat(&[
                DONE_VARS,
                CHAT_LOG_ONLY,
                &[
                    "SAKUSEN_PROMPT_FILE",
                    "SAKUSEN_RESULT_FILE",
                    "SAKUSEN_SESSION_ID",
                    "SAKUSEN_TASK_TITLE",
                    "SAKUSEN_TRACK_ID",
                    "CONF_AGENT_ENV",
                ],
            ]),
        );
        if d.get("SAKUSEN_WORKTREE").is_empty() || d.get("SAKUSEN_WORKTREE") != d.cwd {
            errorf!(
                h,
                "loop exit {iteration}: SAKUSEN_WORKTREE = {:?}, cwd = {:?}",
                d.get("SAKUSEN_WORKTREE"),
                d.cwd
            );
        }
    }
    if exists(&format!("{}/stale-result", h.home)) {
        errorf!(
            h,
            "result file from the previous pass was still present at spawn"
        );
    }
}

#[test]
fn TestENV_CommitMessage_Contract() {
    let h = H::new();
    let p = Probe::new(&h);
    let git = format!(
        "  commit_message_command: '{}; echo \"feat: env\"'\n",
        p.cmd("commit")
    );
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            git: &git,
            ..Default::default()
        },
    ));
    h.hook("implementing", "echo changed > changed.txt");
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let d = p.one("commit");
    env_expect(
        &h,
        "commit message",
        &d,
        &[
            ("SAKUSEN_TASK_ID", "1"),
            ("SAKUSEN_TASK_TITLE", "env task"),
            ("SAKUSEN_PROJECT_PATH", &h.project_dir),
            ("SAKUSEN_PURPOSE", "commit_message"),
        ],
        &concat(&[
            DONE_VARS,
            CHAT_LOG_ONLY,
            &[
                "SAKUSEN_STEP",
                "SAKUSEN_AGENT",
                "SAKUSEN_PROMPT_FILE",
                "SAKUSEN_RESULT_FILE",
                "SAKUSEN_SESSION_ID",
                "SAKUSEN_LOOP_ITERATION",
                "SAKUSEN_TRACK_ID",
                "CONF_AGENT_ENV",
            ],
        ]),
    );
    if d.get("SAKUSEN_WORKTREE").is_empty() {
        errorf!(h, "SAKUSEN_WORKTREE not set");
    }
}

#[test]
fn TestENV_TrackID_SetOnTrackedTasks() {
    let h = H::new();
    let p = Probe::new(&h);
    let git = format!(
        "  commit_message_command: '{}; echo \"feat: env\"'\n",
        p.cmd("commit")
    );
    let steps = format!(
        r#"      - name: implementing
        prompt: go
        loop:
          goto: implementing
          max_iterations: 2
          exit_condition:
            command: '{}'
"#,
        p.cmd("loop")
    );
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            git: &git,
            steps: &steps,
            ..Default::default()
        },
    ));
    h.hook("implementing", "echo changed > changed.txt");
    h.start_daemon();
    h.must_sakusen(&["tracks", "create", "env-track"]);
    env_create(&h, &["--track", "env-track"]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let track_id = h.task(1)["track_id"].to_string();
    let want = [("SAKUSEN_TRACK_ID", track_id.as_str())];
    env_expect(&h, "step", &p.one("agent"), &want, &[]);
    env_expect(&h, "loop exit", &p.one("loop"), &want, &[]);
    env_expect(&h, "commit message", &p.one("commit"), &want, &[]);
}

#[test]
fn TestENV_AgentEnv_ContractWinsAndOthersPass() {
    let h = H::new();
    let p = Probe::new(&h);
    let literal = "a$HOME'b`c\"d";
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            agent_env: r#"{SAKUSEN_TASK_ID: masked, SAKUSEN_STEP: masked, SAKUSEN_SESSION_ID: pass-through, CONF_LITERAL: 'a$HOME''b`c"d'}"#,
            steps: "      - name: head\n        prompt: go\n      - name: pane\n        agent: tm\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    for (label, step) in [("agent", "head"), ("tm", "pane")] {
        env_expect(
            &h,
            label,
            &p.one(label),
            &[
                ("SAKUSEN_TASK_ID", "1"),
                ("SAKUSEN_STEP", step),
                ("SAKUSEN_SESSION_ID", "pass-through"),
                ("CONF_LITERAL", literal),
            ],
            &[],
        );
    }
}

#[test]
fn TestENV_TmuxSetup_WrapperScriptAndTemplates() {
    let h = H::new();
    let p = Probe::new(&h);
    let vars = format!("{}/setup-vars", h.root);
    let top = format!(
        r#"tmux-setup-command: '{}; printf "%s\n%s\n%s\n" "{{{{agent_command}}}}" "{{{{run_agent}}}}" "{{{{worktree_path}}}}" > {vars}; tmux send-keys -t "{{{{session_name}}}}" "{{{{run_agent}}}}" Enter'
"#,
        p.cmd("tmuxsetup")
    );
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            agent_env: "{CONF_Z: last, CONF_A: first}",
            top: &top,
            steps: "      - name: pane\n        agent: tm\n        advance: explicit\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.hook("pane", r#"touch "$HOME/agent-exited""#);
    h.start_daemon();
    env_create(&h, &[]);

    let setup = p.one("tmuxsetup");
    env_expect(
        &h,
        "tmux setup",
        &setup,
        &[],
        &concat(&[ALL_CONTRACT, &["CONF_A", "CONF_Z"]]),
    );

    let exited = format!("{}/agent-exited", h.home);
    h.eventually(ENV_WAIT, "agent launched through run_agent", || {
        exists(&exited)
    });
    env_expect(
        &h,
        "run_agent keeps the contract",
        &p.one("tm"),
        &[
            ("SAKUSEN_STEP", "pane"),
            ("CONF_A", "first"),
            ("CONF_Z", "last"),
        ],
        &[],
    );

    let data = match fs::read_to_string(&vars) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {vars}: {e}"),
    };
    let lines: Vec<&str> = data.trim().split('\n').collect();
    let [agent_command, run_agent, worktree_path] = lines.as_slice() else {
        fatalf!(h, "template values = {data:?}, want 3 lines");
    };
    if !agent_command.contains(&p.cmd("tm")) {
        errorf!(
            h,
            "{{{{agent_command}}}} = {agent_command:?}, want the agent's command"
        );
    }
    if *worktree_path != setup.get("PWD") && *worktree_path != setup.cwd {
        errorf!(
            h,
            "{{{{worktree_path}}}} = {worktree_path:?}, setup cwd = {:?}",
            setup.cwd
        );
    }

    let text = match fs::read_to_string(run_agent) {
        Ok(text) => text,
        Err(e) => fatalf!(h, "read {{{{run_agent}}}} script: {e}"),
    };
    let mut last = 0;
    for key in [
        "CONF_A",
        "CONF_Z",
        "SAKUSEN_AGENT",
        "SAKUSEN_DONE_DIR",
        "SAKUSEN_STEP",
        "SAKUSEN_TASK_ID",
        "SAKUSEN_WORKTREE",
    ] {
        match text.find(&format!("export {key}=")) {
            Some(i) if i >= last => last = i,
            _ => {
                errorf!(h, "wrapper exports out of sorted order at {key}:\n{text}");
                break;
            }
        }
    }
    if !text.trim().ends_with("bash") {
        errorf!(h, "wrapper does not end in an interactive bash:\n{text}");
    }
    h.consistently(
        Duration::from_secs(1),
        "pane survives the agent's exit",
        || h.tmux_sessions().len() == 1,
    );
}

#[test]
fn TestENV_VerifyAndWorktreeSetup_NoContract() {
    let h = H::with_env([("CONF_DAEMON_VALUE", "reaches-all")]);
    let p = Probe::new(&h);
    h.write_file("synced.txt", "synced\n");
    h.write_file(".git/info/exclude", "synced.txt\n");
    let git = format!("  verify_command: '{}'\n", p.cmd("verify"));
    let top = format!(
        r#"worktree-setup-commands:
  - '{}; echo "{{{{worktree_path}}}}" > "$HOME/setup-worktree"'
worktree-sync-paths:
  copy:
    - synced.txt
"#,
        p.cmd("setup")
    );
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            git: &git,
            top: &top,
            ..Default::default()
        },
    ));
    h.hook(
        "implementing",
        r#"cp synced.txt "$HOME/saw-synced"; echo changed > changed.txt"#,
    );
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let absent = concat(&[ALL_CONTRACT, &["CONF_AGENT_ENV"]]);
    let verify = p.one("verify");
    env_expect(
        &h,
        "verify",
        &verify,
        &[("CONF_DAEMON_VALUE", "reaches-all")],
        &absent,
    );
    let setup = p.one("setup");
    env_expect(
        &h,
        "worktree setup",
        &setup,
        &[("CONF_DAEMON_VALUE", "reaches-all")],
        &absent,
    );
    if setup.cwd != h.project_dir {
        errorf!(h, "worktree setup cwd = {:?}, want project root", setup.cwd);
    }

    let agent = p.one("agent");
    let worktree = agent.get("SAKUSEN_WORKTREE");
    if verify.cwd != worktree {
        errorf!(
            h,
            "verify cwd = {:?}, want worktree {worktree:?}",
            verify.cwd
        );
    }
    let got = match fs::read_to_string(format!("{}/setup-worktree", h.home)) {
        Ok(got) => got,
        Err(e) => fatalf!(h, "read setup-worktree: {e}"),
    };
    if got.trim() != worktree {
        errorf!(h, "{{{{worktree_path}}}} = {got:?}, want {worktree:?}");
    }
    if let Err(e) = fs::metadata(format!("{}/saw-synced", h.home)) {
        errorf!(h, "worktree sync path not available to the agent: {e}");
    }
}

fn env_conflict_setup<'a>(h: &'a H) -> Probe<'a> {
    let p = Probe::new(h);
    h.write_config(&env_config(h, &p, EnvCfg::default()));
    h.hook(
        "implementing",
        r#"echo task-side > conflict.txt
cd "$SAKUSEN_PROJECT_PATH"
echo main-side > conflict.txt
git add conflict.txt
git commit -qm "main side""#,
    );
    h.hook(
        "resolve-conflicts",
        "echo resolved > conflict.txt\ngit add conflict.txt",
    );
    h.start_daemon();
    h.must_sakusen(&["tracks", "create", "env-track"]);
    env_create(h, &["--track", "env-track"]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
    p
}

#[test]
fn TestENV_MergeConflictResolver_Contract() {
    let h = H::new();
    let p = env_conflict_setup(&h);

    let d = p.where_var("agent", "SAKUSEN_PURPOSE", "merge_conflict");
    let wt = d.get("SAKUSEN_WORKTREE");
    let track_id = h.task(1)["track_id"].to_string();
    env_expect(
        &h,
        "resolver",
        &d,
        &[
            ("SAKUSEN_TASK_ID", "1"),
            ("SAKUSEN_STEP", "resolve-conflicts"),
            ("SAKUSEN_PROJECT_PATH", &h.project_dir),
            ("SAKUSEN_AGENT", "stub"),
            ("SAKUSEN_TRACK_ID", &track_id),
            (
                "SAKUSEN_PROMPT_FILE",
                &format!("{wt}/.sakusen/step-prompt-resolve-conflicts.txt"),
            ),
            (
                "SAKUSEN_RESULT_FILE",
                &format!("{wt}/.sakusen/step-result-resolve-conflicts.txt"),
            ),
            (
                "SAKUSEN_RAW_STREAM",
                &format!(
                    "{}/.sakusen/logs/1/raw-resolve-conflicts.jsonl",
                    h.project_dir
                ),
            ),
        ],
        &concat(&[
            DONE_VARS,
            CHAT_LOG_ONLY,
            &["SAKUSEN_SESSION_ID", "SAKUSEN_LOOP_ITERATION"],
        ]),
    );
}

// A rebase --continue that honoured this GIT_EDITOR would fail and leave the
// task merge-failed.
#[test]
fn TestENV_GitEditor_RebaseContinueDoesNotLaunchEditor() {
    let h = H::with_env([("GIT_EDITOR", "false")]);
    env_conflict_setup(&h);
    let out = h.must_git(&["show", "main:conflict.txt"]);
    if !out.contains("resolved") {
        errorf!(
            h,
            "merged conflict.txt = {out:?}, want the resolved content"
        );
    }
}

#[test]
fn TestENV_ContinueSession_Contract() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            default: "tm",
            steps: "      - name: implementing\n        agent: stub\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    h.must_sakusen(&["continue", "1"]);
    let d = p.where_var("tm", "SAKUSEN_STEP", "continue");
    let wt = d.get("SAKUSEN_WORKTREE");
    env_expect(
        &h,
        "continue session",
        &d,
        &[
            ("SAKUSEN_TASK_ID", "1"),
            ("SAKUSEN_PROJECT_PATH", &h.project_dir),
            ("SAKUSEN_PURPOSE", "step"),
            ("SAKUSEN_AGENT", "tm"),
            (
                "SAKUSEN_PROMPT_FILE",
                &format!("{wt}/.sakusen/session-prompt-continue.txt"),
            ),
            ("SAKUSEN_DONE_DIR", &format!("{wt}/.sakusen/step-done")),
            ("SAKUSEN_DONE_PREFIX", "continue"),
            ("CONF_AGENT_ENV", "from-agent-env"),
        ],
        &concat(&[
            CHAT_LOG_ONLY,
            &[
                "SAKUSEN_RESULT_FILE",
                "SAKUSEN_SESSION_ID",
                "SAKUSEN_LOOP_ITERATION",
                "SAKUSEN_TASK_TITLE",
                "SAKUSEN_TRACK_ID",
            ],
        ]),
    );
    if !p.dumps("resume").is_empty() {
        errorf!(h, "fresh continue session ran resume_command");
    }
}

#[test]
fn TestENV_TmuxDirectSession_Label() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            default: "tm",
            ..Default::default()
        },
    ));
    h.start_daemon();
    let (text, is_err) = h.mcp().must_call(
        "create_task",
        json!({"title": "direct", "input": "go direct", "tmux_direct": true}),
    );
    if is_err {
        fatalf!(h, "create_task: {text}");
    }
    let d = p.where_var("tm", "SAKUSEN_STEP", "tmux-direct");
    let want = format!(
        "{}/.sakusen/session-prompt-tmux-direct.txt",
        d.get("SAKUSEN_WORKTREE")
    );
    env_expect(
        &h,
        "tmux-direct",
        &d,
        &[
            ("SAKUSEN_PROMPT_FILE", &want),
            ("SAKUSEN_DONE_PREFIX", "tmux-direct"),
        ],
        &["SAKUSEN_RESULT_FILE"],
    );
}

#[test]
fn TestENV_RestoredSession_ResumesWithSessionID() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            steps: "      - name: paused\n        agent: tm\n        advance: explicit\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.hook("paused", &env_sentinel_hook(r#"{"session_id":"sess-42"}"#));
    h.start_daemon();
    env_create(&h, &[]);
    session_recorded(&h, "sess-42");

    h.kill_daemon();
    env_kill_sessions(&h);
    h.start_daemon();

    let d = p.one("resume");
    env_expect(
        &h,
        "resumed session",
        &d,
        &[
            ("SAKUSEN_SESSION_ID", "sess-42"),
            ("SAKUSEN_STEP", "paused"),
            ("SAKUSEN_PURPOSE", "step"),
            ("CONF_AGENT_ENV", "from-agent-env"),
        ],
        &["SAKUSEN_RESULT_FILE"],
    );
    let want = format!(
        "{}/.sakusen/session-prompt-paused.txt",
        d.get("SAKUSEN_WORKTREE")
    );
    if d.get("SAKUSEN_PROMPT_FILE") != want {
        errorf!(
            h,
            "SAKUSEN_PROMPT_FILE = {:?}, want {want:?}",
            d.get("SAKUSEN_PROMPT_FILE")
        );
    }
}

#[test]
fn TestENV_RestoredSession_FreshWithoutResumeCommand() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            no_resume: true,
            steps: "      - name: paused\n        agent: tm\n        advance: explicit\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.hook("paused", &env_sentinel_hook(r#"{"session_id":"sess-42"}"#));
    h.start_daemon();
    env_create(&h, &[]);
    session_recorded(&h, "sess-42");

    h.kill_daemon();
    env_kill_sessions(&h);
    let before = p.dumps("tm").len();
    h.start_daemon();
    h.eventually(ENV_WAIT, "session restarted", || {
        p.dumps("tm").len() > before
    });
    for d in p.dumps("tm") {
        env_expect(&h, "fresh restore", &d, &[], &["SAKUSEN_SESSION_ID"]);
    }
}

/// Ends the private tmux server and waits for it to be gone, so a restored
/// session never races the old server's exit.
fn env_kill_sessions(h: &H) {
    h.tmux(&["kill-server"]);
    h.eventually(ENV_WAIT, "tmux server gone", || {
        h.tmux_sessions().is_empty()
    });
}

const CHATTY_STEPS: &str = "      - name: chatty\n        agent: tm\n        advance: explicit\n        summarization_strategy: summarize_chat\n        prompt: go\n";

#[test]
fn TestENV_ChatLog_Contract() {
    let h = H::with_env([("CLAUDECODE", "1"), ("CLAUDECODEX", "kept")]);
    let p = Probe::new(&h);
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            top: "summarizer:\n  agent: stub\n",
            steps: CHATTY_STEPS,
            ..Default::default()
        },
    ));
    h.hook("chatty", &env_sentinel_hook(r#"{"session_id":"sess-7"}"#));
    h.respond_default("summary\n");
    h.start_daemon();
    env_create(&h, &[]);
    session_recorded(&h, "sess-7");
    let (text, is_err) = h.mcp().must_call("advance_task", json!({"task_id": 1}));
    if is_err {
        fatalf!(h, "advance_task: {text}");
    }

    let d = p.with_var("chatlog", "SAKUSEN_SESSION_ID");
    env_expect(
        &h,
        "chat log",
        &d,
        &[
            ("SAKUSEN_TASK_ID", "1"),
            ("SAKUSEN_STEP", "chatty"),
            ("SAKUSEN_SESSION_ID", "sess-7"),
            ("CONF_AGENT_ENV", "from-agent-env"),
            ("CLAUDECODEX", "kept"),
        ],
        &concat(&[
            DONE_VARS,
            &[
                "SAKUSEN_PROJECT_PATH",
                "SAKUSEN_PURPOSE",
                "SAKUSEN_AGENT",
                "SAKUSEN_PROMPT_FILE",
                "SAKUSEN_RESULT_FILE",
                "SAKUSEN_TRACK_ID",
                "CLAUDECODE",
            ],
        ]),
    );
    if d.get("SAKUSEN_WORKTREE").is_empty() {
        errorf!(h, "chat log: SAKUSEN_WORKTREE not set");
    }

    let sum = p.where_var("agent", "SAKUSEN_PURPOSE", "summarize_chat");
    env_expect(
        &h,
        "summarize_chat",
        &sum,
        &[("CONF_AGENT_ENV", "from-agent-env")],
        &[
            "SAKUSEN_TASK_ID",
            "SAKUSEN_STEP",
            "SAKUSEN_WORKTREE",
            "SAKUSEN_AGENT",
        ],
    );
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
}

/// Plants the sentinel from the tmux setup command, which runs before the
/// step's first chat-log capture and before the daemon's monitor can consume
/// the file. The step's hook keeps the stub from writing a newer sentinel of
/// its own, which the capture would pick instead. Returns that capture's dump.
fn env_sentinel_chat_log(h: &H, payload: &str) -> Dump {
    let p = Probe::new(h);
    let source = format!("{}/sentinel-payload", h.root);
    h.write_file(&source, payload);
    let top = format!(
        "tmux-setup-command: 'mkdir -p {{{{worktree_path}}}}/.sakusen/step-done; cp {source} {{{{worktree_path}}}}/.sakusen/step-done/chatty-123456.json'\n"
    );
    h.write_config(&env_config(
        h,
        &p,
        EnvCfg {
            top: &top,
            steps: CHATTY_STEPS,
            ..Default::default()
        },
    ));
    h.hook("chatty", "exec sleep 120");
    h.start_daemon();
    env_create(h, &[]);
    p.with_var("chatlog", "SAKUSEN_SENTINEL_FILE")
}

#[test]
fn TestENV_ChatLog_SentinelVars() {
    let h = H::new();
    let d = env_sentinel_chat_log(&h, r#"{"transcript_path":"/tmp/transcript.jsonl"}"#);
    let sentinel = format!(
        "{}/.sakusen/step-done/chatty-123456.json",
        d.get("SAKUSEN_WORKTREE")
    );
    env_expect(
        &h,
        "chat log",
        &d,
        &[
            ("SAKUSEN_SENTINEL_FILE", &sentinel),
            ("SAKUSEN_TRANSCRIPT_PATH", "/tmp/transcript.jsonl"),
        ],
        &[],
    );
}

#[test]
fn TestENV_ChatLog_UnparseableSentinelStillCounts() {
    let h = H::new();
    let d = env_sentinel_chat_log(&h, "not json");
    let sentinel = format!(
        "{}/.sakusen/step-done/chatty-123456.json",
        d.get("SAKUSEN_WORKTREE")
    );
    env_expect(
        &h,
        "chat log",
        &d,
        &[("SAKUSEN_SENTINEL_FILE", &sentinel)],
        &["SAKUSEN_TRANSCRIPT_PATH"],
    );
}

/// A per-process scratch TMPDIR, created before the harness starts so the
/// daemon inherits it. Named after the run so its leak check covers it.
/// Idempotent, so a test can recompute the path.
fn scratch_tmpdir() -> String {
    let run = std::env::var("CONF_RUN_ID").unwrap_or_else(|_| "x".to_string());
    let path = format!("/tmp/c{run}-env{}", std::process::id());
    fs::create_dir_all(&path)
        .and_then(|()| fs::canonicalize(&path))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or(path)
}

struct RemoveDirOnDrop(String);

impl Drop for RemoveDirOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn TestENV_SummarizerAgent_Contract() {
    let h = H::with_env([("TMPDIR", scratch_tmpdir())]);
    let tmp = scratch_tmpdir();
    let _remove_tmp = RemoveDirOnDrop(tmp.clone());
    let p = Probe::new(&h);
    // A single-step workflow promotes its step output and skips the summarize call.
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            top: "summarizer:\n  agent: stub\n",
            steps: "      - name: one\n        prompt: go\n      - name: two\n        prompt: go\n",
            ..Default::default()
        },
    ));
    h.respond_purpose("title", "Probe title\n");
    h.respond_purpose("slug", "probe-slug\n");
    h.respond_purpose("summarize", "probe summary\n");
    h.start_daemon();
    h.must_sakusen(&["create", "--workflow", "w", "needs a generated title"]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let want = [("CONF_AGENT_ENV", "from-agent-env")];
    let absent = concat(&[
        DONE_VARS,
        CHAT_LOG_ONLY,
        &[
            "SAKUSEN_TASK_ID",
            "SAKUSEN_STEP",
            "SAKUSEN_WORKTREE",
            "SAKUSEN_AGENT",
            "SAKUSEN_TRACK_ID",
            "SAKUSEN_SESSION_ID",
        ],
    ]);
    for purpose in ["title", "slug", "summarize"] {
        let d = p.where_var("agent", "SAKUSEN_PURPOSE", purpose);
        env_expect(&h, purpose, &d, &want, &absent);
        if d.get("SAKUSEN_PROJECT_PATH").is_empty() {
            errorf!(h, "{purpose}: SAKUSEN_PROJECT_PATH not set");
        }
        let prompt = d.get("SAKUSEN_PROMPT_FILE");
        let (scratch, base) = prompt.rsplit_once('/').unwrap_or(("", prompt));
        if base != "prompt.txt" || d.get("SAKUSEN_RESULT_FILE") != format!("{scratch}/result.txt") {
            errorf!(
                h,
                "{purpose}: scratch files = {prompt:?}, {:?}",
                d.get("SAKUSEN_RESULT_FILE")
            );
        }
        if !scratch.starts_with(&format!("{tmp}/")) {
            errorf!(
                h,
                "{purpose}: scratch dir {scratch:?} is not under TMPDIR {tmp:?}"
            );
        }
        match fs::metadata(scratch) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            other => errorf!(
                h,
                "{purpose}: scratch dir {scratch:?} still exists ({other:?})"
            ),
        }
    }
    env_expect(
        &h,
        "summarize",
        &p.where_var("agent", "SAKUSEN_PURPOSE", "summarize"),
        &[("SAKUSEN_PROJECT_PATH", &h.project_dir)],
        &[],
    );
}

#[test]
fn TestENV_ResultFile_PreferredOverStdoutWithFallback() {
    let h = H::new();
    let p = Probe::new(&h);
    let config = env_config(
        &h,
        &p,
        EnvCfg {
            steps: "      - name: filed\n        prompt: go\n      - name: printed\n        agent: plain\n        prompt: go\n",
            ..Default::default()
        },
    )
    .replacen(
        "agents:\n",
        "agents:\n  plain:\n    mode: headless\n    command: \"echo printed-on-stdout\"\n",
        1,
    );
    h.write_config(&config);
    h.respond("filed", "from the result file\n");
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let got = h.step_output(1, "filed");
    if !got.contains("from the result file") || got.contains("decoy") {
        errorf!(h, "filed step output = {got:?}");
    }
    let got = h.step_output(1, "printed");
    if !got.contains("printed-on-stdout") {
        errorf!(h, "printed step output = {got:?}, want the stdout tail");
    }
}

#[test]
fn TestENV_ClaudeCode_StrippedOnlyFromAgentSpawns() {
    let h = H::with_env([("CLAUDECODE", "1"), ("CLAUDECODEX", "kept")]);
    let p = Probe::new(&h);
    let git = format!(
        "  verify_command: '{}'\n  commit_message_command: '{}; echo \"feat: env\"'\n",
        p.cmd("verify"),
        p.cmd("commit")
    );
    let top = format!(
        "summarizer:\n  agent: stub\nworktree-setup-commands:\n  - '{}'\n",
        p.cmd("setup")
    );
    let steps = format!(
        r#"      - name: head
        prompt: go
        loop:
          goto: head
          max_iterations: 2
          exit_condition:
            command: '{}'
      - name: pane
        agent: tm
        prompt: go
"#,
        p.cmd("loop")
    );
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            git: &git,
            top: &top,
            steps: &steps,
            ..Default::default()
        },
    ));
    h.hook("head", "echo changed > changed.txt");
    h.start_daemon();
    h.must_sakusen(&["create", "--workflow", "w", "needs a generated title"]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let stripped = [("CLAUDECODEX", "kept")];
    env_expect(
        &h,
        "headless",
        &p.where_var("agent", "SAKUSEN_STEP", "head"),
        &stripped,
        &["CLAUDECODE"],
    );
    env_expect(
        &h,
        "summarizer",
        &p.where_var("agent", "SAKUSEN_PURPOSE", "title"),
        &stripped,
        &["CLAUDECODE"],
    );

    let kept = [("CLAUDECODE", "1"), ("CLAUDECODEX", "kept")];
    for label in ["tm", "loop", "commit", "verify", "setup"] {
        env_expect(&h, label, &p.one(label), &kept, &[]);
    }
}

#[test]
fn TestENV_BareSummarizerCommand_NotInvoked() {
    let h = H::new();
    let p = Probe::new(&h);
    let top = format!(
        "summarizer:\n  command: '{}; echo Bare Title'\n",
        p.cmd("bare")
    );
    h.write_config(&env_config(
        &h,
        &p,
        EnvCfg {
            top: &top,
            ..Default::default()
        },
    ));
    h.start_daemon();
    if h.sakusen(&["create", "--workflow", "w", "needs a generated title"])
        .code
        != 0
    {
        return;
    }
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
    h.consistently(
        Duration::from_secs(1),
        "bare summarizer command stays unused",
        || p.dumps("bare").is_empty(),
    );
}

#[test]
fn TestENV_BackfillContext_CommandRemoved() {
    let h = H::new();
    let out = h.sakusen(&["--help"]);
    if format!("{}{}", out.stdout, out.stderr).contains("backfill-context") {
        errorf!(
            h,
            "backfill-context still offered:\n{}{}",
            out.stdout,
            out.stderr
        );
    }
}

fn env_mcp_err(h: &H, m: &Mcp, tool: &str, args: Value, want: &str) {
    let (text, is_err) = m.must_call(tool, args.clone());
    if !is_err || !text.contains(want) {
        errorf!(
            h,
            "{tool}({args}): isErr={is_err} text={text:?}, want error containing {want:?}"
        );
    }
}

#[test]
fn TestENV_MCP_IdentityErrors() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    const NO_TASK: &str = "task_id is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)";
    const NO_STEP: &str = "step_name is required (SAKUSEN_STEP env var not set; this tool must be called from a running sakusen step)";
    let items = json!([{"input": "x"}]);

    h.sub("unset", || {
        let m = h.mcp();
        env_mcp_err(&h, &m, "publish_items", json!({"items": items}), NO_TASK);
        env_mcp_err(
            &h,
            &m,
            "update_step_output",
            json!({"content": "c"}),
            NO_TASK,
        );
        env_mcp_err(&h, &m, "update_track", json!({"context": "c"}), NO_TASK);
        env_mcp_err(
            &h,
            &m,
            "update_step_output",
            json!({"task_id": 1, "content": "c"}),
            NO_STEP,
        );
        env_mcp_err(
            &h,
            &m,
            "publish_items",
            json!({"task_id": 1, "items": items}),
            NO_STEP,
        );
    });
    h.sub("invalid", || {
        for value in ["abc", "0", "-3"] {
            let m = h.mcp_with_env([("SAKUSEN_TASK_ID", value), ("SAKUSEN_STEP", "s")]);
            let want = format!("invalid SAKUSEN_TASK_ID=\"{value}\"");
            env_mcp_err(
                &h,
                &m,
                "update_step_output",
                json!({"content": "c"}),
                &want,
            );
            env_mcp_err(&h, &m, "publish_items", json!({"items": items}), &want);
            env_mcp_err(&h, &m, "update_track", json!({"context": "c"}), &want);
        }
    });
    h.sub("negative_argument", || {
        let m = h.mcp_with_env([("SAKUSEN_TASK_ID", "1"), ("SAKUSEN_STEP", "s")]);
        let want = "task_id must be a positive integer";
        env_mcp_err(
            &h,
            &m,
            "update_step_output",
            json!({"task_id": -1, "content": "c"}),
            want,
        );
        env_mcp_err(
            &h,
            &m,
            "publish_items",
            json!({"task_id": -1, "items": items}),
            want,
        );
        env_mcp_err(
            &h,
            &m,
            "update_track",
            json!({"task_id": -1, "context": "c"}),
            want,
        );
    });
    h.sub("blank_step_env", || {
        let m = h.mcp_with_env([("SAKUSEN_TASK_ID", "1"), ("SAKUSEN_STEP", "   ")]);
        env_mcp_err(
            &h,
            &m,
            "update_step_output",
            json!({"content": "c", "step_name": "  "}),
            NO_STEP,
        );
    });
}

/// Runs a step that holds until the test calls `env_release`, so identity
/// defaults can be exercised against a live step.
fn env_blocking_step(h: &H, track: bool) {
    let release = format!("{}/release", h.home);
    let running = format!("{}/running", h.home);
    h.write_config(&simple_workflow_yaml(h).replacen(
        "workflows:\n",
        r#"workflows:
  - name: fan
    steps:
      - name: implementing
        prompt: "Implement the task"
      - name: spawn
        fanout:
          from: implementing
          workflow: child
  - name: child
    steps:
      - name: child-step
        prompt: "child"
"#,
        1,
    ));
    h.hook(
        "implementing",
        &format!(
            r#"touch {running:?}
for _ in $(seq 1 600); do
  [ -e {release:?} ] && exit 0
  sleep 0.1
done"#
        ),
    );
    h.start_daemon();
    let mut args = vec!["create", "--title", "t", "--workflow", "fan"];
    if track {
        h.must_sakusen(&["tracks", "create", "env-track"]);
        args.extend(["--track", "env-track"]);
    }
    args.push("input");
    h.must_sakusen(&args);
    h.eventually(ENV_WAIT, "step running", || exists(&running));
}

fn env_release(h: &H) {
    h.write_file(&format!("{}/release", h.home), "");
}

#[test]
fn TestENV_MCP_DefaultsIdentityFromEnv() {
    let h = H::new();
    env_blocking_step(&h, true);
    let m = h.mcp_with_env([
        ("SAKUSEN_TASK_ID", "1"),
        ("SAKUSEN_STEP", "  implementing  "),
    ]);

    let (text, is_err) = m.must_call(
        "update_step_output",
        json!({"content": "from env identity"}),
    );
    if is_err {
        errorf!(h, "update_step_output: {text}");
    }
    let (text, is_err) = m.must_call("update_track", json!({"context": "track note"}));
    if is_err {
        errorf!(h, "update_track: {text}");
    }
    let (text, is_err) = m.must_call(
        "publish_items",
        json!({"items": [{"input": "item one", "slug": "one"}]}),
    );
    if is_err {
        errorf!(h, "publish_items: {text}");
    }
    env_release(&h);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);

    let got = h.task(2)["input"].clone();
    if got != "item one" {
        errorf!(
            h,
            "fanout child input = {got}, want the item published through env identity"
        );
    }
    let track = h.sakusen_json(&["tracks", "show", "env-track"]);
    let ctx = track["rendered_context"].as_str().unwrap_or("");
    if !ctx.contains("track note") {
        errorf!(h, "track context = {ctx:?}");
    }
}

#[test]
fn TestENV_CLI_PublishItemsDefaultsFromEnv() {
    let h = H::new();
    env_blocking_step(&h, false);
    let items = format!("{}/items.json", h.root);
    h.write_file(&items, r#"[{"input":"cli item","slug":"cli"}]"#);

    let out = h.sakusen_env(
        [("SAKUSEN_TASK_ID", "1"), ("SAKUSEN_STEP", " implementing ")],
        &["publish-items", "--file", &items],
    );
    if out.code != 0 || !out.stdout.contains("published 1 items") {
        errorf!(
            h,
            "publish-items: exit {} stdout={:?} stderr={:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    env_release(&h);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
    let got = h.task(2)["input"].clone();
    if got != "cli item" {
        errorf!(h, "fanout child input = {got}");
    }
}

#[test]
fn TestENV_CLI_PublishItemsIdentityErrors() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str], &'a str);
    let cases: &[Case] = &[
        (
            "task_unset",
            &[],
            &[],
            "--task is required (SAKUSEN_TASK_ID not set)",
        ),
        (
            "task_invalid",
            &[("SAKUSEN_TASK_ID", "abc")],
            &[],
            r#"invalid SAKUSEN_TASK_ID="abc""#,
        ),
        (
            "task_zero_env",
            &[("SAKUSEN_TASK_ID", "0")],
            &[],
            r#"invalid SAKUSEN_TASK_ID="0""#,
        ),
        (
            "task_negative_flag",
            &[("SAKUSEN_TASK_ID", "1")],
            &["--task", "-1"],
            "--task must be a positive integer",
        ),
        (
            "step_unset",
            &[("SAKUSEN_TASK_ID", "1")],
            &[],
            "--step is required (SAKUSEN_STEP not set)",
        ),
        (
            "step_blank",
            &[("SAKUSEN_TASK_ID", "1"), ("SAKUSEN_STEP", "  ")],
            &["--step", " "],
            "--step is required (SAKUSEN_STEP not set)",
        ),
    ];
    for (name, env, args, want) in cases {
        h.sub(name, || {
            let mut full = vec!["publish-items"];
            full.extend_from_slice(args);
            let out = h.sakusen_env(env.iter().copied(), &full);
            let output = format!("{}{}", out.stdout, out.stderr);
            if out.code == 0 || !output.contains(want) {
                errorf!(
                    h,
                    "exit {}, output {output:?}, want failure containing {want:?}",
                    out.code
                );
            }
        });
    }
}

#[test]
fn TestENV_MCP_SuspendToolsNotAdvertised() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let tools = h.mcp().must_list_tools();
    for tool in ["wait_for_tasks", "create_tasks_and_wait"] {
        if tools.iter().any(|t| t == tool) {
            errorf!(
                h,
                "{tool} (parent_task_id env default) still advertised: {tools:?}"
            );
        }
    }
}

#[test]
fn TestENV_CLI_WaitForTasksRemoved() {
    let h = H::new();
    let out = h.sakusen(&["--help"]);
    if format!("{}{}", out.stdout, out.stderr).contains("wait-for-tasks") {
        errorf!(
            h,
            "wait-for-tasks still offered:\n{}{}",
            out.stdout,
            out.stderr
        );
    }
}

/// Has no `workflows:` list, so the global tier's workflows stay in effect.
const NO_WORKFLOWS: &str = "git:\n  base_branch: main\n";

fn global_workflow(name: &str) -> String {
    format!("workflows:\n  - name: {name}\n    steps:\n      - name: s\n        prompt: x\n")
}

fn env_lists_workflow(h: &H, name: &str) -> bool {
    let (text, is_err) = h.mcp().must_call("list_workflows", json!({}));
    if is_err {
        fatalf!(h, "list_workflows: {text}");
    }
    text.contains(name)
}

#[test]
fn TestENV_GlobalSakusenConfig_XDGThenHome() {
    subtests(&["xdg_file_wins", "falls_through_to_home"], |case| {
        let h = H::new();
        h.write_config(NO_WORKFLOWS);
        h.write_file(
            &format!("{}/.sakusen.yml", h.home),
            &global_workflow("from-home"),
        );
        if *case == "xdg_file_wins" {
            h.write_file(
                &format!("{}/sakusen/config.yml", h.home),
                &global_workflow("from-xdg"),
            );
            h.start_daemon();
            if !env_lists_workflow(&h, "from-xdg") || env_lists_workflow(&h, "from-home") {
                errorf!(h, "want the XDG global file alone in effect");
            }
        } else {
            h.start_daemon();
            if !env_lists_workflow(&h, "from-home") {
                errorf!(h, "~/.sakusen.yml not used when the XDG file is absent");
            }
        }
    });
}

#[test]
fn TestENV_XDGConfigHome_RelocatesState() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let other = format!("{}/elsewhere", h.root);
    let out = h.sakusen_env([("XDG_CONFIG_HOME", other.as_str())], &["daemon", "status"]);
    if out.stdout.contains("Daemon is running") {
        errorf!(
            h,
            "another XDG_CONFIG_HOME saw this daemon: {:?}",
            out.stdout
        );
    }
    let out = h.sakusen(&["daemon", "status"]);
    if !out.stdout.contains("Daemon is running") {
        errorf!(
            h,
            "same XDG_CONFIG_HOME did not see the daemon: {:?}",
            out.stdout
        );
    }
}

#[test]
fn TestENV_XDGEmpty_FallsBackToDotConfig() {
    let h = H::with_env([("XDG_CONFIG_HOME", "")]);
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let dot_config = format!("{}/.config", h.home);
    let out = h.sakusen_env(
        [("XDG_CONFIG_HOME", dot_config.as_str())],
        &["daemon", "status"],
    );
    if !out.stdout.contains("Daemon is running") {
        errorf!(
            h,
            "empty XDG_CONFIG_HOME did not resolve to ~/.config: {:?}",
            out.stdout
        );
    }
}

#[test]
fn TestENV_Home_ScaffoldedChatLogUsesClaudeProjects() {
    let h = H::new();
    h.must_sakusen(&["init"]);
    let path = format!("{}/.sakusen/agents/claude-chat-log.sh", h.project_dir);
    let data = match fs::read_to_string(&path) {
        Ok(data) => data,
        Err(e) => fatalf!(h, "read {path}: {e}"),
    };
    if !data.contains("$HOME/.claude/projects") {
        errorf!(
            h,
            "chat-log script does not use $HOME/.claude/projects:\n{data}"
        );
    }
}

#[test]
fn TestENV_Tmux_InsideTmuxSwitchesClient() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h).replacen("mode: headless", "mode: tmux", 1));
    h.hook("implementing", "exec sleep 120");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "input"]);
    h.eventually(ENV_WAIT, "session exists", || h.tmux_sessions().len() == 1);

    let inside = h.sakusen_env([("TMUX", "/tmp/fake,1,0")], &["attach", "1"]);
    if inside.code == 0
        || !inside
            .stderr
            .contains("failed to switch to tmux session for task #1")
    {
        errorf!(
            h,
            "inside tmux: exit {} stderr {:?}, want a switch-client failure",
            inside.code,
            inside.stderr
        );
    }
    let outside = h.sakusen(&["attach", "1"]);
    if outside.stderr.contains("failed to switch") {
        errorf!(h, "outside tmux took the switch path: {:?}", outside.stderr);
    }
}

#[test]
fn TestENV_Path_LocatesTmuxAndAgents() {
    let h = H::new();
    let agent = format!("{}/on-path-agent", h.bin_dir);
    h.write_file(&agent, "#!/bin/bash\necho found-on-path\n");
    if let Err(e) = fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)) {
        fatalf!(h, "chmod {agent}: {e}");
    }
    h.write_config(&simple_workflow_yaml(&h).replacen(&h.stub_path, "on-path-agent", 1));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "input"]);
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
    let got = h.step_output(1, "implementing");
    if !got.contains("found-on-path") {
        errorf!(
            h,
            "step output = {got:?}, want the PATH-resolved agent's output"
        );
    }

    let empty = format!("{}/empty", h.root);
    let out = h.sakusen_env([("PATH", empty.as_str())], &["attach", "1"]);
    if out.code == 0 || !out.stderr.contains("tmux is not installed or not in PATH") {
        errorf!(
            h,
            "attach with no tmux: exit {} stderr {:?}",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestENV_Init_NotesScriptDependencies() {
    let h = H::new();
    let out = h.sakusen(&["init"]);
    let output = format!("{}{}", out.stdout, out.stderr);
    if out.code != 0 || !output.contains("claude") || !output.contains("jq") {
        errorf!(
            h,
            "init: exit {} output {output:?}, want a note naming claude and jq",
            out.code
        );
    }
}

#[test]
fn TestENV_RawStream_ErrorResultFailsStep() {
    let h = H::new();
    let p = Probe::new(&h);
    h.write_config(&env_config(&h, &p, EnvCfg::default()).replacen("workflows:\n", "retry: {max_attempts: 0}\nworkflows:\n", 1));
    h.hook(
        "implementing",
        r#"mkdir -p "$(dirname "$SAKUSEN_RAW_STREAM")"
printf '%s\n' '{"type":"system"}' '{"type":"result","is_error":true,"subtype":"error","result":"raw-boom"}' '{"type":"other"}' > "$SAKUSEN_RAW_STREAM""#,
    );
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "failed", ENV_FLOW_WAIT);
    let error = h.task(1)["error_message"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if !error.contains("step \"implementing\" returned an error result: raw-boom") {
        errorf!(
            h,
            "error message {error:?}, want the raw stream's error result"
        );
    }
}

#[test]
fn TestENV_HeadlessResumable_SessionIdFreshThenResumed() {
    let h = H::new();
    let p = Probe::new(&h);
    let stub = &h.stub_path;
    let (agent, resume) = (p.cmd("agent"), p.cmd("resume"));
    h.write_config(&format!(
        r#"default_agent: hr
agents:
  hr:
    mode: headless
    command: "{agent} && exec {stub}"
    resume_command: "{resume} && exec {stub}"
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
workflows:
  - name: w
    steps:
      - name: implementing
        prompt: "Implement the task"
        retry: {{max_attempts: 0}}
"#
    ));
    let failed = format!("{}/failed-once", h.root);
    h.hook(
        "implementing",
        &format!("if [ ! -f {failed} ]; then touch {failed}; exit 1; fi\n"),
    );
    h.start_daemon();
    env_create(&h, &[]);
    h.wait_status_in(1, "failed", ENV_FLOW_WAIT);
    let fresh = p.with_var("agent", "SAKUSEN_SESSION_ID");
    let id = fresh.get("SAKUSEN_SESSION_ID").to_string();
    let uuid =
        regex::Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
            .unwrap();
    if !uuid.is_match(&id) {
        errorf!(h, "fresh SAKUSEN_SESSION_ID = {id:?}, want a random UUID");
    }
    let (text, is_err) = h
        .mcp()
        .must_call("retry_task", json!({"task_id": 1, "resume": true}));
    if is_err {
        fatalf!(h, "resume retry: {text}");
    }
    h.wait_status_in(1, "completed", ENV_FLOW_WAIT);
    let resumed = p.one("resume");
    env_expect(
        &h,
        "resumed run",
        &resumed,
        &[
            ("SAKUSEN_SESSION_ID", &id),
            ("SAKUSEN_STEP", "implementing"),
        ],
        &[],
    );
}
