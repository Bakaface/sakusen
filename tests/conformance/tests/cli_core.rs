#![allow(non_snake_case)]
use conformance::prelude::*;
use regex::Regex;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const NO_PROJECT: &str = "no .sakusen.yml found — run 'sakusen init' first";
const NO_DAEMON: &str = "failed to connect to daemon: failed to connect to daemon: ";
// Keeps a created task pending, so no agent runs.
const FAR_FUTURE: &str = "2099-01-02T15:04:05Z";
const SHORT_WAIT: Duration = Duration::from_secs(5);
const BACKFILL_UNKNOWN: &str = r#"unknown command "backfill-context" for "sakusen""#;

const VALID_YAML: &str = r#"workflows:
  - name: default
    steps:
      - name: implementing
        prompt: "x"
"#;

const UNKNOWN_AGENT_YAML: &str = r#"workflows:
  - name: default
    steps:
      - name: implementing
        prompt: "x"
        agent: claude:fable
"#;

const ZERO_ID_COMMANDS: &[&[&str]] = &[
    &["stop", "0"],
    &["retry", "0"],
    &["retry-merge", "0"],
    &["revert", "0"],
    &["continue", "0"],
    &["logs", "0"],
    &["detach", "0"],
    &["attach-branch", "0"],
    &["delete", "0", "-y"],
];

const NOT_INSTALLED: &str = "Service: not installed";
const SECRETS_NOTE: &str = "Secrets are not captured; agents must get them from your environment (see \"Running supervised\" in the README).";

/// Puts stub `launchctl` and `systemctl` first on the sandbox PATH, so no test
/// reaches the real service manager. Each logs its arguments to
/// `<root>/service-calls.log`. The `<root>/service-loaded` marker is the loaded
/// state: starting the service creates it and stopping removes it. While
/// `<root>/service-fail` exists every state-changing call fails.
fn stub_service_managers(h: &H) {
    let root = &h.root;
    let launchctl = format!(
        r#"#!/bin/bash
echo "launchctl $*" >> '{root}/service-calls.log'
case "$1" in
  print) [ -f '{root}/service-loaded' ] && exit 0; echo "Could not find service" >&2; exit 113 ;;
esac
[ -f '{root}/service-fail' ] && {{ echo "stub refused"; exit 1; }}
case "$1" in
  bootstrap) touch '{root}/service-loaded' ;;
  bootout) rm -f '{root}/service-loaded' ;;
esac
exit 0
"#
    );
    let systemctl = format!(
        r#"#!/bin/bash
echo "systemctl $*" >> '{root}/service-calls.log'
case "$2" in
  is-active) [ -f '{root}/service-loaded' ] && exit 0; exit 3 ;;
esac
[ -f '{root}/service-fail' ] && {{ echo "stub refused"; exit 1; }}
case "$2" in
  restart) touch '{root}/service-loaded' ;;
  disable) rm -f '{root}/service-loaded' ;;
esac
exit 0
"#
    );
    for (name, body) in [("launchctl", launchctl), ("systemctl", systemctl)] {
        let path = format!("{}/{name}", h.bin_dir);
        h.write_file(&path, &body);
        if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o755)) {
            fatalf!(h, "chmod {path}: {e}");
        }
    }
}

fn service_calls(h: &H) -> String {
    fs::read_to_string(format!("{}/service-calls.log", h.root)).unwrap_or_default()
}

/// The service definition path for this OS, under the sandbox HOME, which is
/// also the sandbox XDG_CONFIG_HOME.
fn service_path(h: &H) -> String {
    if cfg!(target_os = "macos") {
        format!(
            "{}/Library/LaunchAgents/com.bakaface.sakusen.daemon.plist",
            h.home
        )
    } else {
        format!("{}/systemd/user/sakusen.service", h.home)
    }
}

/// Returns a directory outside any git repository and project.
fn plain_dir(h: &H) -> String {
    let dir = format!("{}/plain", h.root);
    h.write_file(&format!("{dir}/.keep"), "");
    dir
}

fn want_fail(h: &H, dir: &str, args: &[&str], want: &str) {
    let out = h.sakusen_in(dir, args);
    if out.code != 1 || !out.stderr.contains(want) {
        errorf!(
            h,
            "sakusen {args:?}: exit {}, want 1 with {want:?}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
}

fn want_out(h: &H, dir: &str, args: &[&str], want: &str) -> String {
    let out = h.sakusen_in(dir, args);
    if out.code != 0 || !out.stdout.contains(want) {
        errorf!(
            h,
            "sakusen {args:?}: exit {}, want 0 with {want:?}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    out.stdout
}

/// Creates a task that stays pending and returns its ID.
fn pending(h: &H, input: &str, args: &[&str]) -> String {
    let mut all = vec!["create", "--not-before", FAR_FUTURE];
    all.extend_from_slice(args);
    all.push(input);
    let out = h.must_sakusen(&all);
    let rest = out.split_once('#').map_or("", |(_, rest)| rest);
    rest.split(' ').next().unwrap_or("").to_string()
}

fn json_list(h: &H, stdout: &str) -> Vec<Value> {
    match serde_json::from_str::<Option<Vec<serde_json::Map<String, Value>>>>(stdout) {
        Ok(list) => list
            .unwrap_or_default()
            .into_iter()
            .map(Value::Object)
            .collect(),
        Err(e) => fatalf!(h, "decode list: {e}\nraw: {stdout}"),
    }
}

/// `yaml` with automatic retries of failed steps turned off.
fn no_retries(yaml: String) -> String {
    yaml.replacen("workflows:\n", "retry: {max_attempts: 0}\nworkflows:\n", 1)
}

fn two_step_yaml(h: &H) -> String {
    simple_workflow_yaml(h) + "      - name: reviewing\n        prompt: \"Review the task\"\n"
}

fn tmux_workflow_yaml(h: &H) -> String {
    simple_workflow_yaml(h).replacen("mode: headless", "mode: tmux", 1)
}

fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).unwrap().is_match(text)
}

/// Lists the scaffolded agent scripts in name order.
fn agent_scripts(h: &H) -> Vec<PathBuf> {
    let dir = format!("{}/.sakusen/agents", h.project_dir);
    let mut scripts: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    scripts.sort();
    scripts
}

fn want_ordered(h: &H, out: &str, labels: &[&str]) {
    let mut at = None;
    for label in labels {
        let found = out.find(label);
        if found.is_none() || found <= at {
            errorf!(h, "label {label:?} missing or out of order in:\n{out}");
            return;
        }
        at = found;
    }
}

#[test]
fn TestCLICore_Root_HelpAndUnknownCommands() {
    let h = H::new();
    let plain = plain_dir(&h);

    h.sub("no_subcommand_prints_help_without_config", || {
        h.write_global_config("a: [\n");
        want_out(&h, &plain, &[], "Sakusen orchestrates");
        h.write_global_config("");
    });
    let help: &[&[&str]] = &[
        &["--help"],
        &["-h"],
        &["help"],
        &["create", "--help"],
        &["create", "-h"],
        &["help", "create"],
    ];
    for args in help {
        h.sub(&args.join("_"), || {
            want_out(&h, &plain, args, "Usage:");
        });
    }
    h.sub("unknown_command", || {
        want_fail(
            &h,
            &plain,
            &["zzzzzz"],
            r#"unknown command "zzzzzz" for "sakusen""#,
        );
    });
    h.sub("close_name_suggests", || {
        let out = h.sakusen_in(&plain, &["creat"]);
        if out.code != 1
            || !out.stderr.contains("Did you mean this?")
            || !out.stderr.contains("create")
        {
            errorf!(h, "exit {} stderr {:?}", out.code, out.stderr);
        }
    });
    for group in ["daemon", "depends-on", "tracks"] {
        h.sub(&format!("group_{group}"), || {
            want_out(&h, &plain, &[group], "Usage:");
            want_out(&h, &plain, &[group, "zzzzzz"], "Usage:");
        });
    }
}

#[test]
fn TestCLICore_Config_ProjectRequirement() {
    let h = H::new();
    let plain = plain_dir(&h);

    h.sub("missing_project_fails", || {
        want_fail(&h, &plain, &["create", "x"], NO_PROJECT);
    });
    h.sub("args_validated_before_config", || {
        want_fail(&h, &plain, &["retry"], "accepts 1 arg(s), received 0");
        want_fail(&h, &plain, &["tasks", "--bogus"], "unknown flag: --bogus");
    });
    let exempt: &[&[&str]] = &[
        &["version"],
        &["help"],
        &["completion"],
        &["init"],
        &["validate"],
        &["mcp"],
        &["wait", "1"],
        &["daemon", "status"],
        &["daemon", "stop"],
        &["daemon", "workers"],
        &["projects", "list"],
        &["tui", "--help"],
    ];
    for args in exempt {
        h.sub(&format!("exempt_{}", args.join("_")), || {
            let out = h.sakusen_in(&plain, args);
            if out.stderr.contains(NO_PROJECT) {
                errorf!(h, "sakusen {args:?} demanded a project: {}", out.stderr);
            }
        });
    }
    h.sub("load_failure_stops_exempt_command", || {
        h.write_global_config("a: [\n");
        want_fail(&h, &plain, &["version"], "failed to load config: ");
        h.write_global_config("");
    });
    h.sub("load_failure_does_not_stop_validate", || {
        h.write_global_config("a: [\n");
        let out = h.sakusen_in(&plain, &["validate"]);
        if out.stderr.contains("failed to load config") {
            errorf!(
                h,
                "validate stopped by ambient load failure: {}",
                out.stderr
            );
        }
        h.write_global_config("");
    });
}

#[test]
fn TestCLICore_Config_ProjectDiscovery() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));

    h.sub("nearest_ancestor_inside_repo", || {
        let sub = format!("{}/a/b", h.project_dir);
        h.write_file(&format!("{sub}/.keep"), "");
        let out = h.sakusen_in(&sub, &["agents"]);
        if out.stderr.contains(NO_PROJECT) {
            errorf!(h, "config not found from subdirectory: {}", out.stderr);
        }
    });
    h.sub("search_stops_at_git_toplevel", || {
        let nested = format!("{}/nested", h.project_dir);
        h.write_file(&format!("{nested}/.keep"), "");
        h.must_git_in(&nested, &["init", "-b", "main"]);
        want_fail(&h, &nested, &["agents"], NO_PROJECT);
    });
    h.sub("outside_git_only_cwd_is_checked", || {
        let outer = format!("{}/outer", h.root);
        let inner = format!("{outer}/inner");
        h.write_file(&format!("{outer}/.sakusen.yml"), &simple_workflow_yaml(&h));
        h.write_file(&format!("{inner}/.keep"), "");
        want_fail(&h, &inner, &["agents"], NO_PROJECT);
        let out = h.sakusen_in(&outer, &["agents"]);
        if out.stderr.contains(NO_PROJECT) {
            errorf!(h, "config in cwd not found: {}", out.stderr);
        }
    });
    h.sub("malformed_project_config", || {
        let broken = format!("{}/broken", h.root);
        h.write_file(&format!("{broken}/.sakusen.yml"), "a: [\n");
        want_fail(&h, &broken, &["agents"], "failed to load config: ");
    });
}

#[test]
fn TestCLICore_RemovedBackfill_UnknownOutsideProject() {
    let h = H::new();
    want_fail(&h, &plain_dir(&h), &["backfill-context"], BACKFILL_UNKNOWN);
}

#[test]
fn TestCLICore_Config_TaskCommandsNeedNoProject() {
    let h = H::new();
    let plain = plain_dir(&h);
    // A git repository without `.sakusen.yml`, as a task worktree is.
    let repo = format!("{}/repo", h.root);
    h.write_file(&format!("{repo}/.keep"), "");
    h.must_git_in(&repo, &["init", "-b", "main"]);

    let exempt: &[&[&str]] = &[
        &["tasks"],
        &["tasks", "1"],
        &["edit", "1", "-t", "x"],
        &["delete", "1", "-y"],
        &["start", "1"],
        &["stop", "1"],
        &["retry", "1"],
        &["retry-merge", "1"],
        &["revert", "1"],
        &["continue", "1"],
        &["logs", "1"],
        &["cleanup", "1"],
        &["attach", "1"],
        &["detach", "1"],
        &["attach-branch", "1"],
        &["step-output", "1", "--step", "s"],
        &[
            "publish-items",
            "--task",
            "1",
            "--step",
            "s",
            "--file",
            "missing.json",
        ],
        &["wait", "1", "--timeout", "1s"],
        &["wait-for-tasks", "1", "2"],
        &["depends-on", "add", "1", "2"],
        &["depends-on", "rm", "1", "2"],
        &["depends-on", "list", "1"],
        &["daemon", "install", "--help"],
        &["daemon", "uninstall", "--help"],
    ];
    for dir in [&plain, &repo] {
        for args in exempt {
            let out = h.sakusen_in(dir, args);
            if out.stderr.contains(NO_PROJECT) {
                errorf!(
                    h,
                    "sakusen {args:?} in {dir} demanded a project: {}",
                    out.stderr
                );
            }
        }
        for args in [
            &["create", "x"][..],
            &["agents"],
            &["list"],
            &["tracks", "list"],
            &["routines", "list"],
        ] {
            want_fail(&h, dir, args, NO_PROJECT);
        }
    }
}

#[test]
fn TestCLICore_ProjectExemption_CompletionSubcommandsExempt() {
    let h = H::new();
    let plain = plain_dir(&h);
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let out = h.sakusen_in(&plain, &["completion", shell]);
        if out.code != 0 || out.stdout.is_empty() {
            errorf!(
                h,
                "completion {shell} outside a project: exit {} stderr {:?}",
                out.code,
                out.stderr
            );
        }
    }
}

#[test]
fn TestCLICore_ErrorOutput_FailuresExitOneOnStderr() {
    let h = H::new();
    let plain = plain_dir(&h);
    let cases: &[(&str, &[&str])] = &[
        ("usage", &["retry"]),
        ("runtime", &["validate", "/nonexistent/x.yml"]),
    ];
    for (name, args) in cases {
        h.sub(name, || {
            let out = h.sakusen_in(&plain, args);
            if out.code != 1 || !out.stderr.starts_with("Error: ") || !out.stdout.is_empty() {
                errorf!(
                    h,
                    "exit {}\nstdout: {:?}\nstderr: {:?}",
                    out.code,
                    out.stdout,
                    out.stderr
                );
            }
        });
    }
}

#[test]
fn TestCLICore_ErrorOutput_RuntimeFailureOnceWithoutUsage() {
    let h = H::new();
    let msg = "config file not found: /nonexistent/x.yml";
    let out = h.sakusen_in(plain_dir(&h), &["validate", "/nonexistent/x.yml"]);
    if out.code != 1 || out.stderr.matches(msg).count() != 1 || out.stderr.contains("Usage:") {
        errorf!(
            h,
            "exit {}, want the error once and no usage:\n{}",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestCLICore_ErrorOutput_UsageErrorOnceWithUsage() {
    let h = H::new();
    let msg = "accepts 1 arg(s), received 0";
    let out = h.sakusen_in(plain_dir(&h), &["retry"]);
    if out.code != 1 || out.stderr.matches(msg).count() != 1 || !out.stderr.contains("Usage:") {
        errorf!(
            h,
            "exit {}, want the error once with usage:\n{}",
            out.code,
            out.stderr
        );
    }
}

#[test]
fn TestCLICore_Args_Validation() {
    let h = H::new();
    let plain = plain_dir(&h);
    let cases: &[(&str, &[&str], &str)] = &[
        ("exact_none", &["retry"], "accepts 1 arg(s), received 0"),
        (
            "exact_extra",
            &["retry", "1", "2"],
            "accepts 1 arg(s), received 2",
        ),
        (
            "at_most",
            &["tasks", "1", "2"],
            "accepts at most 1 arg(s), received 2",
        ),
        (
            "between",
            &["routines", "run", "a", "b", "c"],
            "accepts between 1 and 2 arg(s), received 3",
        ),
        (
            "at_least",
            &["wait"],
            "requires at least 1 arg(s), only received 0",
        ),
        (
            "no_args_declared",
            &["projects", "list", "zzz"],
            r#"unknown command "zzz" for "sakusen projects list""#,
        ),
        (
            "unknown_flag",
            &["tasks", "--bogus"],
            "unknown flag: --bogus",
        ),
        (
            "unknown_shorthand",
            &["tasks", "-Z"],
            "unknown shorthand flag: 'Z' in -Z",
        ),
        (
            "bad_flag_value",
            &["tasks", "--routine-id", "x"],
            "invalid argument",
        ),
        (
            "dash_id_is_a_flag",
            &["retry", "-1"],
            "unknown shorthand flag: '1' in -1",
        ),
    ];
    for (name, args, want) in cases {
        h.sub(name, || want_fail(&h, &plain, args, want));
    }
    h.sub("ignores_extra_args", || {
        want_out(&h, &plain, &["version", "x", "y"], "");
        want_out(
            &h,
            &plain,
            &["daemon", "status", "x"],
            "Daemon is not running",
        );
    });
}

#[test]
fn TestCLICore_RemovedBackfill_ExtraArgsNotIgnored() {
    let h = H::new();
    want_fail(
        &h,
        &plain_dir(&h),
        &["backfill-context", "a", "b"],
        BACKFILL_UNKNOWN,
    );
}

#[test]
fn TestCLICore_TaskID_RejectedBeforeDaemonContact() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let commands: &[&[&str]] = &[
        &["start", "abc"],
        &["stop", "abc"],
        &["retry", "abc"],
        &["retry-merge", "abc"],
        &["revert", "abc"],
        &["continue", "abc"],
        &["logs", "abc"],
        &["detach", "abc"],
        &["attach-branch", "abc"],
        &["attach", "abc"],
        &["edit", "abc", "-t", "x"],
        &["delete", "abc", "-y"],
        &["step-output", "abc"],
        &["tasks", "abc"],
        &["cleanup", "abc"],
        &["depends-on", "list", "abc"],
    ];
    for args in commands {
        h.sub(args[0], || {
            want_fail(&h, &h.project_dir, args, "invalid task ID: abc");
        });
    }
}

#[test]
fn TestCLICore_TaskID_ZeroRejectedAfterConnecting() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));

    for args in ZERO_ID_COMMANDS {
        h.sub(&format!("daemon_down_{}", args[0]), || {
            want_fail(&h, &h.project_dir, args, NO_DAEMON);
        });
    }
    h.sub("daemon_down_edit_checks_first", || {
        want_fail(
            &h,
            &h.project_dir,
            &["edit", "0", "-t", "x"],
            "task id is required",
        );
    });

    h.start_daemon();
    for args in ZERO_ID_COMMANDS {
        h.sub(&format!("daemon_up_{}", args[0]), || {
            want_fail(&h, &h.project_dir, args, "task id is required");
        });
    }
    h.sub("negative_after_double_dash", || {
        want_fail(
            &h,
            &h.project_dir,
            &["stop", "--", "-1"],
            "task id is required",
        );
    });
}

#[test]
fn TestCLICore_DaemonDown_ErrorsAndNoAutoStart() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let connecting: &[&[&str]] = &[
        &["create", "x"],
        &["agents"],
        &["tracks", "list"],
        &["stop", "1"],
    ];
    for args in connecting {
        h.sub(args[0], || want_fail(&h, &h.project_dir, args, NO_DAEMON));
    }
    let not_running: &[&[&str]] = &[&["routines"], &["routines", "list"], &["projects", "list"]];
    for args in not_running {
        h.sub(&args.join("_"), || {
            want_fail(
                &h,
                &h.project_dir,
                args,
                "daemon not running: failed to connect to daemon: ",
            );
        });
    }
    let status = h.sakusen(&["daemon", "status"]).stdout;
    if !status.contains("Daemon is not running") {
        errorf!(h, "a command started the daemon: {status:?}");
    }
}

#[test]
fn TestCLICore_RemovedBackfill_UnknownWithDaemonDown() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    want_fail(&h, &h.project_dir, &["backfill-context"], BACKFILL_UNKNOWN);
}

#[test]
fn TestCLICore_Completion_ScriptsForEachShell() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    for shell in ["bash", "zsh", "fish", "powershell"] {
        h.sub(shell, || {
            let out = want_out(&h, &h.project_dir, &["completion", shell], "sakusen");
            if out.len() < 100 {
                errorf!(h, "script too short: {out:?}");
            }
        });
    }
}

// Candidates are read through __complete, the entry point generated completion
// scripts call.

#[test]
fn TestCLICore_Completion_TaskCandidatesByStatus() {
    let h = H::new();
    h.write_config(&no_retries(simple_workflow_yaml(&h)));
    h.hook(
        "implementing",
        r#"if [ "$SAKUSEN_TASK_ID" = 2 ]; then exit 1; fi"#,
    );
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "done-task", "first"]);
    h.wait_status(1, "completed");
    h.must_sakusen(&["create", "--title", "bad-task", "second"]);
    h.wait_status(2, "failed");
    let later_id = pending(&h, "third", &["--title", "later-task"]);
    // `create` replies while the task is still `init`.
    h.wait_status(&later_id, "pending");

    let done = "1\t[completed] done-task";
    let bad = "2\t[failed] bad-task";
    let later = "3\t[pending] later-task";
    let all = [done, bad, later];
    let cases: &[(&str, &[&str])] = &[
        ("start", &[later]),
        ("stop", &[]),
        ("retry", &[bad]),
        ("retry-merge", &[]),
        ("revert", &[done]),
        ("continue", &[done, bad]),
        ("cleanup", &[done, bad]),
        ("attach", &[]),
        ("tasks", &all),
        ("edit", &all),
        ("delete", &all),
        ("logs", &all),
        ("step-output", &all),
    ];
    for (command, want) in cases {
        h.sub(command, || {
            let out = want_out(&h, &h.project_dir, &["__complete", command, ""], ":4");
            for line in all {
                let wanted = want.contains(&line);
                if out.contains(line) != wanted {
                    errorf!(
                        h,
                        "candidate {line:?} present={}, want {wanted}\n{out}",
                        !wanted
                    );
                }
            }
        });
    }
    for command in ["detach", "attach-branch", "wait"] {
        h.sub(&format!("none_{command}"), || {
            let out = want_out(&h, &h.project_dir, &["__complete", command, ""], "");
            if out.contains("\t[") {
                errorf!(h, "offered tasks: {out}");
            }
        });
    }
    h.sub("only_first_positional", || {
        let out = want_out(&h, &h.project_dir, &["__complete", "tasks", "1", ""], ":4");
        if out.contains("\t[") {
            errorf!(h, "offered tasks for second positional: {out}");
        }
    });
}

#[test]
fn TestCLICore_Daemon_StartAndStatus() {
    let h = H::new();
    stub_service_managers(&h);
    let plain = plain_dir(&h);

    let out = want_out(&h, &plain, &["daemon", "status"], "");
    if out != format!("Daemon is not running\n{NOT_INSTALLED}\n") {
        errorf!(h, "status = {out:?}");
    }
    h.start_daemon();
    let out = want_out(&h, &plain, &["daemon", "status"], "");
    if !matches(
        &format!(r"^Daemon is running \(PID: \d+\)\n{NOT_INSTALLED}\n$"),
        &out,
    ) {
        errorf!(h, "status = {out:?}");
    }
    h.kill_daemon();
    let out = want_out(&h, &plain, &["daemon", "status"], "");
    if out != format!("Daemon is not running\n{NOT_INSTALLED}\n") {
        errorf!(h, "status = {out:?}");
    }
}

#[test]
fn TestCLICore_Daemon_StatusServiceLine() {
    let h = H::new();
    stub_service_managers(&h);
    let plain = plain_dir(&h);
    let path = service_path(&h);
    let kind = if cfg!(target_os = "macos") {
        "launchd"
    } else {
        "systemd"
    };

    h.write_file(&path, "unit\n");
    want_out(
        &h,
        &plain,
        &["daemon", "status"],
        &format!("\nService: {kind} {path} (installed, not loaded)\n"),
    );
    h.write_file(&format!("{}/service-loaded", h.root), "");
    want_out(
        &h,
        &plain,
        &["daemon", "status"],
        &format!("\nService: {kind} {path} (installed, loaded)\n"),
    );
    if let Err(e) = fs::remove_file(&path) {
        fatalf!(h, "remove {path}: {e}");
    }
    want_out(
        &h,
        &plain,
        &["daemon", "status"],
        &format!("\nService: {kind} {path} (file missing, loaded)\n"),
    );
}

#[test]
fn TestCLICore_Daemon_InstallStatusUninstall() {
    let h = H::new();
    stub_service_managers(&h);
    let plain = plain_dir(&h);
    let path = service_path(&h);

    let out = want_out(&h, &plain, &["daemon", "install"], "");
    let want = format!(
        "Installed {path}\nLogs: {}/sakusen/daemon.log\n{SECRETS_NOTE}\n",
        h.home
    );
    if out != want {
        errorf!(h, "install output = {out:?}, want {want:?}");
    }
    if !Path::new(&path).is_file() {
        errorf!(h, "no service definition at {path}");
    }
    let calls = service_calls(&h);
    let started = if cfg!(target_os = "macos") {
        matches(r"(?m)^launchctl bootstrap gui/\d+ ", &calls)
    } else {
        calls.contains("systemctl --user restart sakusen.service\n")
    };
    if !started {
        errorf!(h, "install did not start the service:\n{calls}");
    }
    want_out(&h, &plain, &["daemon", "status"], "(installed, loaded)\n");

    let out = want_out(&h, &plain, &["daemon", "uninstall"], "");
    let removed = if cfg!(target_os = "macos") {
        matches(
            &format!(
                r"^Unloaded gui/\d+/com\.bakaface\.sakusen\.daemon\nRemoved {}\n$",
                regex::escape(&path)
            ),
            &out,
        )
    } else {
        out == format!("Stopped sakusen.service and removed {path}\n")
    };
    if !removed {
        errorf!(h, "uninstall output = {out:?}");
    }
    if Path::new(&path).exists() {
        errorf!(h, "service definition left at {path}");
    }
    let out = want_out(&h, &plain, &["daemon", "status"], "");
    if !out.ends_with(&format!("\n{NOT_INSTALLED}\n")) {
        errorf!(h, "status after uninstall = {out:?}");
    }
    let out = want_out(&h, &plain, &["daemon", "uninstall", "extra"], "");
    if out != "Service not installed\n" {
        errorf!(h, "second uninstall = {out:?}");
    }
}

#[test]
fn TestCLICore_Daemon_InstallWarnsAboutUnsupervisedDaemon() {
    let h = H::new();
    stub_service_managers(&h);
    let plain = plain_dir(&h);
    h.start_daemon();

    let out = want_out(&h, &plain, &["daemon", "install"], "");
    let warning = "Warning: a daemon is already running outside the service. The service instance will keep retrying and take over once it stops; run 'sakusen daemon stop'.\n";
    if !out.starts_with(warning) || !out.contains("\nInstalled ") {
        errorf!(h, "install output = {out:?}");
    }
}

#[test]
fn TestCLICore_Daemon_InstallErrors() {
    let h = H::new();
    stub_service_managers(&h);
    let plain = plain_dir(&h);
    let path = service_path(&h);

    h.sub("empty_path", || {
        let out = h.sakusen_env([("PATH", "")], &["daemon", "install"]);
        let want = "PATH is empty; run install from a shell with the PATH your agents need";
        if out.code != 1 || !out.stderr.contains(want) {
            errorf!(h, "exit {}, stderr {:?}", out.code, out.stderr);
        }
        if Path::new(&path).exists() || !service_calls(&h).is_empty() {
            errorf!(h, "install with an empty PATH touched the service manager");
        }
    });
    h.sub("service_manager_failure", || {
        h.write_file(&format!("{}/service-fail", h.root), "");
        let out = h.sakusen_in(&plain, &["daemon", "install"]);
        let want = if cfg!(target_os = "macos") {
            r"launchctl enable gui/\d+/com\.bakaface\.sakusen\.daemon: exit status 1: stub refused"
        } else {
            r"systemctl --user daemon-reload: exit status 1: stub refused"
        };
        if out.code != 1 || !matches(want, &out.stderr) {
            errorf!(
                h,
                "exit {}, stdout {:?}, stderr {:?}",
                out.code,
                out.stdout,
                out.stderr
            );
        }
    });
}

#[test]
fn TestCLICore_Daemon_Stop() {
    let h = H::new();
    let plain = plain_dir(&h);

    want_fail(
        &h,
        &plain,
        &["daemon", "stop"],
        "daemon not running or cannot connect: ",
    );
    h.start_daemon();
    let out = h.sakusen_in(&plain, &["daemon", "stop"]);
    if out.code != 0 || !out.stdout.is_empty() {
        errorf!(
            h,
            "daemon stop: exit {} stdout {:?} stderr {:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    h.eventually(SHORT_WAIT, "daemon reports stopped", || {
        h.sakusen(&["daemon", "status"])
            .stdout
            .contains("Daemon is not running")
    });
}

// A real TUI needs a terminal, so this covers only what the CLI shows without one.

#[test]
fn TestCLICore_TUI_HelpOutsideProject() {
    let h = H::new();
    let out = want_out(&h, &plain_dir(&h), &["tui", "--help"], "--global");
    if !out.contains("-g") {
        errorf!(h, "no -g shorthand:\n{out}");
    }
}

#[test]
fn TestCLICore_Init_ScaffoldsProject() {
    let h = H::new();

    let out = want_out(&h, &h.project_dir, &["init"], "Initialized Sakusen\n");
    for want in [
        "  Config: ",
        "  Agents: ",
        "scaffolded scripts — user-owned, edit freely)",
        "Detected project type: ",
        "Note: the scaffolded agent scripts require `claude` and `jq` on PATH.",
    ] {
        if !out.contains(want) {
            errorf!(h, "init output lacks {want:?}:\n{out}");
        }
    }
    if let Err(e) = fs::metadata(format!("{}/.sakusen.yml", h.project_dir)) {
        errorf!(h, ".sakusen.yml not written: {e}");
    }
    let scripts = agent_scripts(&h);
    if scripts.is_empty() {
        fatalf!(h, "no agent scripts scaffolded");
    }
    for path in &scripts {
        let info = match fs::metadata(path) {
            Ok(info) => info,
            Err(e) => fatalf!(h, "stat {path:?}: {e}"),
        };
        let want = if path.extension().is_some_and(|ext| ext == "sh") {
            0o755
        } else {
            0o644
        };
        let mode = info.permissions().mode() & 0o777;
        if mode != want {
            errorf!(h, "{path:?} mode {mode:o}, want {want:o}");
        }
    }
    let gitignore = match fs::read_to_string(format!("{}/.gitignore", h.project_dir)) {
        Ok(text) => text,
        Err(e) => fatalf!(h, "read .gitignore: {e}"),
    };
    for entry in [".sakusen/", ".sakusen-output.log"] {
        let count = gitignore.split('\n').filter(|line| *line == entry).count();
        if count != 1 {
            errorf!(h, ".gitignore has {count} {entry:?} lines:\n{gitignore}");
        }
    }
}

#[test]
fn TestCLICore_Init_ExistingConfigAndUserFilesKept() {
    let h = H::new();

    h.sub("agent_script_not_overwritten", || {
        h.must_sakusen(&["init"]);
        let scripts = agent_scripts(&h);
        if scripts.is_empty() {
            fatalf!(h, "no agent scripts scaffolded");
        }
        h.write_file(&scripts[0].to_string_lossy(), "mine\n");
        if let Err(e) = fs::remove_file(format!("{}/.sakusen.yml", h.project_dir)) {
            fatalf!(h, "remove .sakusen.yml: {e}");
        }
        h.must_sakusen(&["init"]);
        let data = fs::read_to_string(&scripts[0]).unwrap_or_default();
        if data != "mine\n" {
            errorf!(h, "user script overwritten: {data:?}");
        }
    });
}

#[test]
fn TestCLICore_Init_CwdOnlyAndNotGit() {
    let h = H::new();

    h.sub("not_a_git_repository", || {
        want_fail(&h, &plain_dir(&h), &["init"], "not a git repository");
    });
    h.sub("acts_on_cwd_not_ancestor", || {
        let sub = format!("{}/sub", h.project_dir);
        h.write_file(&format!("{sub}/.keep"), "");
        want_out(&h, &sub, &["init"], "Initialized Sakusen");
        if let Err(e) = fs::metadata(format!("{sub}/.sakusen.yml")) {
            errorf!(h, "config not written in cwd: {e}");
        }
        if Path::new(&format!("{}/.sakusen.yml", h.project_dir)).exists() {
            errorf!(h, "config written in the ancestor");
        }
    });
    h.sub("existing_config_is_a_no_op", || {
        h.write_file(".sakusen.yml", "mine: true\n");
        want_out(&h, &h.project_dir, &["init"], ".sakusen.yml already exists");
        let data =
            fs::read_to_string(format!("{}/.sakusen.yml", h.project_dir)).unwrap_or_default();
        if data != "mine: true\n" {
            errorf!(h, "config changed: {data:?}");
        }
    });
}

#[test]
fn TestCLICore_Validate_Paths() {
    let h = H::new();
    let dir = plain_dir(&h);
    let path = format!("{dir}/c.yml");
    h.write_file(&path, VALID_YAML);

    h.sub("explicit_valid", || {
        want_out(
            &h,
            &dir,
            &["validate", &path],
            &format!("{path} is valid\n"),
        );
    });
    h.sub("relative_path_is_absolutised", || {
        want_out(
            &h,
            &dir,
            &["validate", "c.yml"],
            &format!("{path} is valid\n"),
        );
    });
    h.sub("missing_path", || {
        let missing = format!("{dir}/missing.yml");
        want_fail(
            &h,
            &dir,
            &["validate", &missing],
            &format!("config file not found: {missing}"),
        );
    });
    h.sub("missing_default", || {
        want_fail(
            &h,
            &dir,
            &["validate"],
            &format!("no .sakusen.yml found in {dir} — pass a path explicitly"),
        );
    });
    h.sub("default_is_cwd_without_ancestor_search", || {
        let parent = format!("{}/x", h.project_dir);
        let child = format!("{parent}/y");
        h.write_file(&format!("{parent}/.sakusen.yml"), VALID_YAML);
        h.write_file(&format!("{child}/.keep"), "");
        want_out(
            &h,
            &parent,
            &["validate"],
            &format!("{parent}/.sakusen.yml is valid\n"),
        );
        want_fail(
            &h,
            &child,
            &["validate"],
            &format!("no .sakusen.yml found in {child}"),
        );
    });
    h.sub("file_with_problems", || {
        let bad = format!("{dir}/bad.yml");
        h.write_file(&bad, "workflows: [\n");
        want_fail(&h, &dir, &["validate", &bad], &format!("{bad}: "));
    });
    h.sub("warning_line_then_valid", || {
        let warned = format!("{dir}/warned.yml");
        h.write_file(
            &warned,
            &format!(
                "{VALID_YAML}routines:\n  - name: r\n    workflow: default\n    cadence: \"@every 5s\"\n"
            ),
        );
        let out = want_out(
            &h,
            &dir,
            &["validate", &warned],
            &format!("{warned} is valid\n"),
        );
        if !matches(
            &format!(r"(?m)^{}: warning: .+\n", regex::escape(&warned)),
            &out,
        ) {
            errorf!(h, "no warning line:\n{out}");
        }
    });
}

#[test]
fn TestCLICore_Validate_GlobalTierAndFileOnly() {
    let h = H::new();
    let dir = plain_dir(&h);
    let path = format!("{dir}/c.yml");
    h.write_file(&path, UNKNOWN_AGENT_YAML);

    h.sub("unresolved_agent_fails_by_default", || {
        want_fail(
            &h,
            &dir,
            &["validate", &path],
            r#"unknown agent "claude:fable""#,
        );
    });
    h.sub("file_only_skips_resolution", || {
        want_out(
            &h,
            &dir,
            &["validate", "--file-only", &path],
            &format!("{path} is valid\n"),
        );
    });
    h.sub("broken_global_fails_validation_but_not_file_only", || {
        let good = format!("{dir}/good.yml");
        h.write_file(&good, VALID_YAML);
        h.write_global_config("a: [\n");
        let code = h.sakusen_in(&dir, &["validate", &good]).code;
        if code != 1 {
            errorf!(h, "exit {code}, want 1 for a broken global config");
        }
        want_out(
            &h,
            &dir,
            &["validate", "--file-only", &good],
            &format!("{good} is valid\n"),
        );
        h.write_global_config("");
    });
}

#[test]
fn TestCLICore_Validate_AgentFromGlobalTier() {
    let h = H::new();
    let dir = plain_dir(&h);
    let path = format!("{dir}/c.yml");
    h.write_file(
        &path,
        &UNKNOWN_AGENT_YAML.replacen("claude:fable", "shared", 1),
    );
    h.write_global_config("agents:\n  shared:\n    command: \"true\"\n");
    want_out(
        &h,
        &dir,
        &["validate", &path],
        &format!("{path} is valid\n"),
    );
}

#[test]
fn TestCLICore_ValidateWorkflow_ValidAndInvalid() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.write_file("dyn.yml", "steps:\n  - {name: a, prompt: b}\n");
    h.write_file(
        "bad.yml",
        "bogus: 1\nsteps:\n  - name: a\n    agent: claud\n",
    );

    h.sub("valid_prints_path_as_given", || {
        let out = want_out(
            &h,
            &h.project_dir,
            &["validate", "--workflow", "dyn.yml"],
            "",
        );
        if out != "dyn.yml is valid\n" {
            errorf!(h, "stdout = {out:?}");
        }
    });
    h.sub("errors_listed_with_count", || {
        let out = h.sakusen_in(&h.project_dir, &["validate", "--workflow", "bad.yml"]);
        if out.code != 1
            || !matches(r"(?m)^bad\.yml: error: .+$", &out.stderr)
            || !matches(r"(?m)^bad\.yml: [2-9]\d* error\(s\)$", &out.stderr)
        {
            errorf!(
                h,
                "exit {}\nstdout: {}\nstderr: {}",
                out.code,
                out.stdout,
                out.stderr
            );
        }
    });
    h.sub("missing_file", || {
        want_fail(
            &h,
            &h.project_dir,
            &["validate", "--workflow", "missing.yml"],
            "read workflow file: open missing.yml: no such file or directory",
        );
    });
}

#[test]
fn TestCLICore_ValidateWorkflow_ExclusiveAndLoadFailure() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.write_file("dyn.yml", "steps:\n  - {name: a, prompt: b}\n");
    let exclusive = "--workflow cannot be combined with a config path or --file-only";

    want_fail(
        &h,
        &h.project_dir,
        &["validate", "--workflow", "dyn.yml", ".sakusen.yml"],
        exclusive,
    );
    want_fail(
        &h,
        &h.project_dir,
        &["validate", "--workflow", "dyn.yml", "--file-only"],
        exclusive,
    );
    h.write_global_config("a: [\n");
    want_fail(
        &h,
        &h.project_dir,
        &["validate", "--workflow", "dyn.yml"],
        "load config: ",
    );
}

#[test]
fn TestCLICore_MCP_NeedsRunningDaemonNotProject() {
    let h = H::new();
    let plain = plain_dir(&h);

    let out = h.sakusen_in(&plain, &["mcp"]);
    if out.code == 0 || out.stderr.contains(NO_PROJECT) {
        errorf!(
            h,
            "mcp with no daemon: exit {}\nstdout: {}\nstderr: {}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    let status = h.sakusen(&["daemon", "status"]).stdout;
    if !status.contains("Daemon is not running") {
        errorf!(h, "mcp started a daemon: {status:?}");
    }
    h.start_daemon();
    if h.mcp().must_list_tools().is_empty() {
        errorf!(h, "no tools advertised");
    }
}

#[test]
fn TestCLICore_Version_OneLineAnywhere() {
    let h = H::new();
    let out = want_out(&h, &plain_dir(&h), &["version"], "\n");
    if out.matches('\n').count() != 1 || out.trim().is_empty() {
        errorf!(h, "version = {out:?}");
    }
}

#[test]
fn TestCLICore_Table_TasksLayout() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let id = pending(&h, "later input", &["--title", "later title"]);
    h.wait_status(&id, "pending");

    let out = h.must_sakusen(&["tasks"]);
    let lines: Vec<&str> = out.split('\n').collect();
    if lines.len() < 3 {
        fatalf!(h, "table too short: {lines:?}");
    }
    if !matches(r"^ID\s{2,}STATUS\s{2,}STEP\s{2,}TITLE\s*$", lines[0]) {
        errorf!(h, "header = {:?}", lines[0]);
    }
    if !matches(r"^--\s{2,}------\s{2,}----\s{2,}-----\s*$", lines[1]) {
        errorf!(h, "dashes = {:?}", lines[1]);
    }
    if !matches(r"^#1\s{2,}pending\s{2,}-\s{2,}later title\s*$", lines[2]) {
        errorf!(h, "row = {:?}", lines[2]);
    }
}

#[test]
fn TestCLICore_Table_AgentDescriptionTruncatesBytes() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();

    let short = "s".repeat(40);
    let ascii = "a".repeat(41);
    // The cut at byte 37 lands inside the two-byte é.
    let multibyte = format!("{}é{}", "b".repeat(36), "c".repeat(10));
    for (i, input) in [&short, &ascii, &multibyte].into_iter().enumerate() {
        h.must_sakusen(&["create", "--title", &format!("t{i}"), input]);
        h.wait_status(i + 1, "completed");
    }

    let out = h.must_sakusen(&["agents"]);
    for want in [
        short.clone(),
        format!("{}...", "a".repeat(37)),
        // The harness decodes output lossily, so the stray 0xC3 byte reads as U+FFFD.
        format!("{}\u{FFFD}...", "b".repeat(36)),
    ] {
        if !out.contains(&want) {
            errorf!(h, "agents table lacks {want:?}:\n{out}");
        }
    }
    if out.contains(&ascii) {
        errorf!(h, "41-byte input not truncated:\n{out}");
    }
}

#[test]
fn TestCLICore_Create_Validation() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let not_before = r#"--not-before: invalid not-before time "nope": expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00"#;
    let priority = r#"invalid priority "bad" (allowed: low, medium, high, urgent)"#;

    h.sub("not_before_checked_first", || {
        want_fail(
            &h,
            &h.project_dir,
            &["create", "--not-before", "nope", "-p", "bad"],
            not_before,
        );
    });
    h.sub("priority_checked_before_input", || {
        want_fail(&h, &h.project_dir, &["create", "-p", "bad"], priority);
    });
    h.sub("input_required", || {
        want_fail(
            &h,
            &h.project_dir,
            &["create"],
            "input is required (provide as argument or via stdin)",
        );
    });
    h.sub("checkout_with_branch_checked_after_connecting", || {
        let args = ["create", "--checkout", "a", "--branch", "b", "x"];
        want_fail(&h, &h.project_dir, &args, NO_DAEMON);
        h.start_daemon();
        want_fail(
            &h,
            &h.project_dir,
            &args,
            "cannot specify both --checkout and --branch",
        );
    });
}

#[test]
fn TestCLICore_Create_FlagsReachTask() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["tracks", "create", "My Track"]);
    h.must_git(&["branch", "release"]);

    let id = pending(
        &h,
        "  flagged input  ",
        &[
            "--title",
            "Flag Title",
            "--slug",
            "flag-slug",
            "-p",
            "urgent",
            "-b",
            "feat/custom",
            "-w",
            "simple",
            "--workdir",
            "sub/dir",
            "--target",
            "release",
            "--track",
            "my-track",
        ],
    );
    h.wait_status(&id, "pending");
    let task = h.task(&id);
    for (key, want) in [
        ("input", "flagged input"),
        ("title", "Flag Title"),
        ("slug", "flag-slug"),
        ("priority", "urgent"),
        ("branch", "feat/custom"),
        ("workflow", "simple"),
        ("workdir", "sub/dir"),
        ("target_branch", "release"),
        ("not_before", FAR_FUTURE),
        ("status", "pending"),
    ] {
        if task[key] != want {
            errorf!(h, "{key} = {}, want {want}", task[key]);
        }
    }
    if task["track_id"].is_null() {
        errorf!(h, "track_id not set: {task}");
    }
}

#[test]
fn TestCLICore_Create_WorktreeAndCheckoutFlags() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_git(&["branch", "existing"]);

    let got = h.task(pending(&h, "a", &["--no-worktree"]))["worktree"].clone();
    if got != false {
        errorf!(h, "--no-worktree: worktree = {got}");
    }
    let got = h.task(pending(&h, "b", &["--no-worktree=false"]))["worktree"].clone();
    if got != true {
        errorf!(h, "--no-worktree=false: worktree = {got}");
    }
    let task = h.task(pending(&h, "", &["--checkout", "existing"]));
    if task["checkout_branch"] != "existing" && task["branch"] != "existing" {
        errorf!(h, "--checkout with empty input: {task}");
    }
}

#[test]
fn TestCLICore_Create_StdinInput() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();

    let created = Regex::new(r"Task #(\d+) created").unwrap();
    let create = |stdin: &str| -> Value {
        let out = h.sakusen_stdin(stdin, &["create", "--not-before", FAR_FUTURE]);
        match created.captures(&out.stdout) {
            Some(m) if out.code == 0 => h.task(&m[1]),
            _ => fatalf!(
                h,
                "create: exit {} stdout {:?} stderr {:?}",
                out.code,
                out.stdout,
                out.stderr
            ),
        }
    };
    let got = create("  line one\nline two\n\n")["input"].clone();
    if got != "line one\nline two" {
        errorf!(h, "input = {got}");
    }
    let got = create(&format!("kept\n{}\nlost\n", "x".repeat(70 * 1024)))["input"].clone();
    if got != "kept" {
        let head: String = got.to_string().chars().take(40).collect();
        errorf!(h, "input after an oversized line = {head}");
    }
}

#[test]
fn TestCLICore_Create_EmptyInputAllowedByWorkflow() {
    let h = H::new();
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: "{stub}"
  interactive:
    mode: tmux
    command: "{stub}"
git:
  base_branch: main
workflows:
  - name: plain
    steps:
      - name: implementing
        prompt: "x"
  - name: pinned
    input: "pre-set input"
    steps:
      - name: implementing
        prompt: "x"
  - name: interact
    agent: interactive
    steps:
      - name: shell
        prompt: "x"
"#
    ));
    h.start_daemon();

    want_fail(
        &h,
        &h.project_dir,
        &["create", "--not-before", FAR_FUTURE],
        "input is required",
    );
    want_fail(
        &h,
        &h.project_dir,
        &["create", "--not-before", FAR_FUTURE, "-w", "plain"],
        "input is required",
    );
    for wf in ["pinned", "interact"] {
        want_out(
            &h,
            &h.project_dir,
            &["create", "--not-before", FAR_FUTURE, "-w", wf],
            "created",
        );
    }
}

#[test]
fn TestCLICore_Edit() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));

    let no_flags = "at least one field flag is required (--title, --input, --summary, --priority, --step-context)";
    h.sub("no_flags", || {
        want_fail(&h, &h.project_dir, &["edit", "1"], no_flags);
    });
    h.sub("empty_value_counts_as_not_given", || {
        want_fail(&h, &h.project_dir, &["edit", "1", "--title", ""], no_flags);
    });
    h.sub("bad_priority_before_daemon", || {
        want_fail(
            &h,
            &h.project_dir,
            &["edit", "1", "-p", "bad"],
            r#"invalid priority "bad" (allowed: low, medium, high, urgent)"#,
        );
    });

    h.start_daemon();
    let id = pending(&h, "original", &["--title", "original title"]);
    h.sub("all_fields", || {
        let args = [
            "edit",
            &id,
            "-t",
            "new title",
            "-i",
            "new input",
            "-s",
            "new summary",
            "-p",
            "urgent",
        ];
        want_out(
            &h,
            &h.project_dir,
            &args,
            &format!("Task #{id} updated (4 field(s))\n"),
        );
        let task = h.task(&id);
        for (key, want) in [
            ("title", "new title"),
            ("input", "new input"),
            ("summary", "new summary"),
            ("priority", "urgent"),
        ] {
            if task[key] != want {
                errorf!(h, "{key} = {}, want {want:?}", task[key]);
            }
        }
    });
    h.sub("one_field_counts_one", || {
        want_out(
            &h,
            &h.project_dir,
            &["edit", &id, "--priority", "low"],
            "updated (1 field(s))\n",
        );
    });
    h.sub("missing_task", || {
        want_fail(
            &h,
            &h.project_dir,
            &["edit", "99", "-t", "x"],
            "update title on task 99: ",
        );
    });
}

#[test]
fn TestCLICore_Delete_Confirmation() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));

    h.sub("prompt_precedes_daemon_contact", || {
        let out = h.sakusen_stdin("n\n", &["delete", "7"]);
        let prompt = "Delete task #7? This will stop any running agent, remove the worktree, and delete the branch. [y/N] ";
        if out.code != 0 || !out.stdout.starts_with(prompt) || !out.stdout.contains("Cancelled") {
            errorf!(h, "exit {} stdout {:?}", out.code, out.stdout);
        }
    });

    h.start_daemon();
    let id = pending(&h, "doomed", &[]);
    for (name, stdin) in [("no", "n\n"), ("other", "maybe\n"), ("end_of_input", "")] {
        h.sub(&format!("declined_{name}"), || {
            let out = h.sakusen_stdin(stdin, &["delete", &id]);
            if out.code != 0 || !out.stdout.contains("Cancelled") {
                errorf!(h, "exit {} stdout {:?}", out.code, out.stdout);
            }
            if h.task(&id)["id"].is_null() {
                errorf!(h, "task deleted after declining");
            }
        });
    }
    h.sub("uppercase_yes_with_spaces", || {
        let out = h.sakusen_stdin("  YES \n", &["delete", &id]);
        if out.code != 0 || !out.stdout.contains(&format!("Task #{id} deleted")) {
            errorf!(
                h,
                "exit {} stdout {:?} stderr {:?}",
                out.code,
                out.stdout,
                out.stderr
            );
        }
        if h.sakusen(&["tasks", &id]).code == 0 {
            errorf!(h, "task still exists");
        }
    });
    h.sub("yes_flag_skips_prompt", || {
        let other = pending(&h, "doomed too", &[]);
        let out = want_out(
            &h,
            &h.project_dir,
            &["delete", &other, "-y"],
            &format!("Task #{other} deleted\n"),
        );
        if out.contains("[y/N]") {
            errorf!(h, "prompted despite --yes: {out:?}");
        }
    });
    h.sub("missing_task", || {
        want_fail(
            &h,
            &h.project_dir,
            &["delete", "99", "--yes"],
            "delete task 99: ",
        );
    });
}

#[test]
fn TestCLICore_Tasks_ListsEveryProjectNewestFirst() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let other = h.add_project(&simple_workflow_yaml(&h));
    h.start_daemon();

    pending(&h, "here", &["--title", "in first project"]);
    let created = h.sakusen_in(
        &other,
        &[
            "create",
            "--not-before",
            FAR_FUTURE,
            "--title",
            "in second project",
            "there",
        ],
    );
    if created.code != 0 {
        fatalf!(h, "create in second project: {}", created.stderr);
    }
    let out = h.must_sakusen(&["tasks"]);
    match (out.find("#2"), out.find("#1")) {
        (Some(first), Some(second)) if first <= second => {}
        _ => errorf!(h, "want #2 before #1:\n{out}"),
    }
    for want in ["in first project", "in second project"] {
        if !out.contains(want) {
            errorf!(h, "list lacks {want:?}:\n{out}");
        }
    }
}

#[test]
fn TestCLICore_Tasks_TmuxStatusListedFirst() {
    let h = H::new();
    h.write_config(&tmux_workflow_yaml(&h));
    h.hook("implementing", "exec sleep 120");
    h.start_daemon();

    h.must_sakusen(&["create", "--title", "interactive", "interactive task"]);
    h.wait_status(1, "tmux");
    pending(&h, "newer", &["--title", "newer"]);

    let ids: Vec<f64> = json_list(&h, &h.must_sakusen(&["tasks", "--json"]))
        .iter()
        .map(|task| task["id"].as_f64().unwrap_or(0.0))
        .collect();
    if ids != [1.0, 2.0] {
        errorf!(h, "order = {ids:?}, want the tmux task first");
    }
}

#[test]
fn TestCLICore_Tasks_EmptyMessageAndDaemonDown() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    let empty = "No tasks found. Create tasks with 'sakusen create' or via the TUI.";

    h.start_daemon();
    want_out(&h, &h.project_dir, &["tasks"], empty);
    let out = h.must_sakusen(&["tasks", "--json"]);
    if out.contains("No tasks") {
        errorf!(h, "--json printed the empty message: {out:?}");
    }

    pending(&h, "survives", &["--title", "survives"]);
    h.stop_daemon();
    want_out(&h, &h.project_dir, &["tasks"], "survives");
}

#[test]
fn TestCLICore_Tasks_RoutineFilter() {
    let h = H::new();
    h.write_config(&format!(
        r#"{}routines:
  - name: nightly
    cadence: "0 3 1 1 *"
    workflow: simple
"#,
        simple_workflow_yaml(&h)
    ));
    h.start_daemon();
    pending(&h, "unrelated", &["--title", "unrelated"]);
    h.must_sakusen(&["routines", "list"]);
    h.must_sakusen(&["routines", "run", "nightly"]);

    let routine_id = h.task(2)["periodic_id"].to_string();

    let list = json_list(
        &h,
        &h.must_sakusen(&["tasks", "--json", "--routine-id", &routine_id]),
    );
    if list.len() != 1 || list[0]["id"] != 2 {
        errorf!(h, "--routine-id {routine_id} = {list:?}, want only task 2");
    }
    let none = h.must_sakusen(&["tasks", "--json", "--routine-id", "9999"]);
    if none.trim() != "[]" {
        errorf!(h, "no match = {none:?}");
    }
}

#[test]
fn TestCLICore_TaskListJSON_DaemonUpFormat() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();

    let out = h.must_sakusen(&["tasks", "--json"]);
    if out.trim() != "[]" {
        errorf!(h, "empty list = {out:?}");
    }
    pending(&h, "x", &["--title", "x"]);
    let out = h.must_sakusen(&["tasks", "-j"]);
    if !out.starts_with("[\n  {\n    \"id\": 1,") {
        errorf!(h, "list is not two-space indented snake_case:\n{out}");
    }
    let list = json_list(&h, &out);
    if list.len() != 1 || list[0]["project_id"].is_null() {
        errorf!(h, "list = {list:?}");
    }
}

#[test]
fn TestCLICore_TaskListJSON_SameWithDaemonDown() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "done", "finished task"]);
    h.wait_status(1, "completed");

    let up = json_list(&h, &h.must_sakusen(&["tasks", "--json"]));
    h.stop_daemon();
    let down = json_list(&h, &h.must_sakusen(&["tasks", "--json"]));
    if up != down {
        errorf!(
            h,
            "list JSON differs\ndaemon up:   {up:?}\ndaemon down: {down:?}"
        );
    }
}

#[test]
fn TestCLICore_TaskListJSON_EmptySameWithDaemonDown() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.stop_daemon();
    let out = h.must_sakusen(&["tasks", "--json"]);
    if out.trim() != "[]" {
        errorf!(h, "empty list with the daemon down = {out:?}, want []");
    }
}

#[test]
fn TestCLICore_TaskDetail_PendingText() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["tracks", "create", "My Track"]);
    let blocker = pending(&h, "blocker", &["--title", "blocker"]);
    let id = pending(
        &h,
        "only line",
        &[
            "--title",
            "Detailed",
            "--slug",
            "detailed",
            "-b",
            "feat/{{slug}}",
            "--track",
            "my-track",
            "--workdir",
            "sub",
        ],
    );
    h.must_sakusen(&["depends-on", "add", &id, &blocker]);

    let out = h.must_sakusen(&["tasks", &id, "--routine-id", "9999"]);
    if !out.starts_with(&format!(
        "Task #{id}\n  Title:       Detailed\n  Status:      "
    )) {
        errorf!(h, "heading:\n{out}");
    }
    want_ordered(
        &h,
        &out,
        &[
            "  Title:",
            "  Status:",
            "  Slug:",
            "  Project:",
            "  Branch:",
            "  Branch tmpl:",
            "  Track:",
            "  Workdir:",
            "  Blocked by:",
            "  Not before:",
            "  Created:",
        ],
    );
    for want in [
        "  Track:       my-track\n".to_string(),
        format!("  Blocked by:  [{blocker}]\n"),
        format!("  Not before:  {FAR_FUTURE}\n"),
    ] {
        if !out.contains(&want) {
            errorf!(h, "detail lacks {want:?}:\n{out}");
        }
    }
    if !out.ends_with("\n\n  Input:\n    only line\n") {
        errorf!(h, "input section:\n{out}");
    }
    if !matches(
        r"(?m)^  Created:     \d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$",
        &out,
    ) {
        errorf!(h, "created line:\n{out}");
    }

    let detail = h.must_sakusen(&["tasks", &id, "--json"]);
    if !detail.starts_with(&format!("{{\n  \"id\": {id},")) {
        errorf!(h, "detail JSON:\n{detail}");
    }
}

#[test]
fn TestCLICore_TaskDetail_CompletedHasStepAndCommits() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.hook(
        "implementing",
        r#"echo x > made.txt; git add made.txt; git commit -q -m "agent change""#,
    );
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "done", "finished task"]);
    h.wait_status(1, "completed");

    let out = h.must_sakusen(&["tasks", "1"]);
    want_ordered(
        &h,
        &out,
        &[
            "  Step:",
            "  Commits:",
            "  Created:",
            "  Started:",
            "  Completed:",
            "  Input:",
        ],
    );
    if !out.contains("  Step:        implementing (index 0)\n") {
        errorf!(h, "step line:\n{out}");
    }
    if !matches(r"(?m)^  Commits:     \[[0-9a-f]+( [0-9a-f]+)*\]$", &out) {
        errorf!(h, "commits line:\n{out}");
    }
}

#[test]
fn TestCLICore_TaskDetail_FailedShowsWorktreeAndError() {
    let h = H::new();
    h.write_config(&no_retries(simple_workflow_yaml(&h)));
    h.hook("implementing", "exit 1");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "broken", "broken task"]);
    h.wait_status(1, "failed");

    let out = h.must_sakusen(&["tasks", "1"]);
    want_ordered(
        &h,
        &out,
        &[
            "  Step:",
            "  Worktree:",
            "  Error:",
            "  Created:",
            "  Input:",
        ],
    );
    if !out.contains(&format!("  Worktree:    {}", h.project_dir)) {
        errorf!(h, "worktree line:\n{out}");
    }
}

#[test]
fn TestCLICore_TaskDetail_NoWorktreeAndMissingTask() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let id = pending(&h, "here", &["--no-worktree"]);

    let out = h.must_sakusen(&["tasks", &id]);
    if !out.contains("  Worktree:    off (runs in current directory)\n") {
        errorf!(h, "worktree line:\n{out}");
    }
    want_fail(&h, &h.project_dir, &["tasks", "99"], "failed to get task: ");
}

#[test]
fn TestCLICore_TaskDetail_DaemonDown() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["tracks", "create", "My Track"]);
    let id = pending(&h, "offline", &["--track", "my-track"]);
    let track_id = h.task(&id)["track_id"].to_string();
    h.stop_daemon();

    let out = h.must_sakusen(&["tasks", &id]);
    if !out.contains(&format!("  Track:       #{track_id}\n")) {
        errorf!(h, "track line with the daemon down:\n{out}");
    }
    let task = h.task(&id);
    if task["id"].is_null() || task["project_id"].is_null() {
        errorf!(
            h,
            "detail JSON with the daemon down is not snake_case: {task}"
        );
    }
}

#[test]
fn TestCLICore_TaskDetail_TimesInLocalZone() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "zoned", "zoned task"]);
    h.wait_status(1, "completed");

    let check = |mode: &str| {
        let out = h.sakusen_env([("TZ", "Asia/Tokyo")], &["tasks", "1"]);
        for label in ["Created:", "Started:", "Completed:"] {
            let pattern = format!(
                r"(?m)^  {label}\s+\d{{4}}-\d{{2}}-\d{{2}}T\d{{2}}:\d{{2}}:\d{{2}}\+09:00$"
            );
            if out.code != 0 || !matches(&pattern, &out.stdout) {
                errorf!(
                    h,
                    "{mode}: {label} not in the local zone: exit {}\nstdout: {}\nstderr: {}",
                    out.code,
                    out.stdout,
                    out.stderr
                );
            }
        }
    };
    check("daemon running");
    h.stop_daemon();
    check("daemon down");
}

#[test]
fn TestCLICore_TaskDetail_VerifyNote() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h).replacen(
        "  base_branch: main\n",
        "  base_branch: main\n  verify_command: \"echo verify broke; exit 1\"\n  verify_on_failure: ignore\n",
        1,
    ));
    h.hook("implementing", "echo x > made.txt");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "noted", "noted task"]);
    h.wait_status(1, "completed");

    let out = h.must_sakusen(&["tasks", "1"]);
    want_ordered(&h, &out, &["  Step:", "  Verify:", "  Created:"]);
    if !matches(
        r"(?m)^  Verify:      \S.*\n(               .*\n)+  Created:",
        &out,
    ) {
        errorf!(h, "verify note not printed as indented lines:\n{out}");
    }
}

#[test]
fn TestCLICore_Start() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let id = pending(&h, "run me", &["--title", "run me"]);

    want_out(
        &h,
        &h.project_dir,
        &["start", &id],
        &format!("Agent started for task #{id}\n"),
    );
    h.wait_status(&id, "completed");
    want_fail(
        &h,
        &h.project_dir,
        &["start", "99"],
        "failed to start agent: ",
    );
}

#[test]
fn TestCLICore_Agents_EmptyAndAlias() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();

    for command in ["agents", "list"] {
        want_out(&h, &h.project_dir, &[command], "No agents running");
    }
    let out = h.must_sakusen(&["agents", "-j"]);
    if out.trim() != "[]" {
        errorf!(h, "agents --json = {out:?}");
    }
}

#[test]
fn TestCLICore_Agents_TableAndJSON() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.hook("implementing", "exec sleep 120");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "busy", "busy agent"]);
    h.wait_status(1, "running");
    h.eventually(SHORT_WAIT, "agent listed", || {
        h.must_sakusen(&["agents"]).contains("#1")
    });

    let out = h.must_sakusen(&["agents"]);
    let lines: Vec<&str> = out.split('\n').collect();
    if lines.len() < 3 {
        fatalf!(h, "table too short: {lines:?}");
    }
    if !matches(r"^ID\s+TASK\s+DESCRIPTION\s+STATE\s+DURATION\s*$", lines[0]) {
        errorf!(h, "header = {:?}", lines[0]);
    }
    if !lines[1].starts_with("--") {
        errorf!(h, "dashes = {:?}", lines[1]);
    }
    if !matches(
        r"^\S+\s+#1\s+busy agent\s+running\s+(\d+[hms])+\s*$",
        lines[2],
    ) {
        errorf!(h, "row = {:?}", lines[2]);
    }

    let out = h.must_sakusen(&["agents", "--json"]);
    if !out.starts_with("[\n  {\n") {
        errorf!(h, "not two-space indented:\n{out}");
    }
    let list = json_list(&h, &out);
    if list.len() != 1 || list[0]["task_id"] != 1 {
        errorf!(h, "list = {list:?}");
    }
}

#[test]
fn TestCLICore_Agents_DeletedTaskEntriesGone() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "gone", "gone task"]);
    h.wait_status(1, "completed");
    h.must_sakusen(&["delete", "1", "-y"]);

    let out = h.must_sakusen(&["agents"]);
    if matches(r"(?m)^\S+\s+#1\s", &out) {
        errorf!(h, "agents still lists deleted task #1:\n{out}");
    }
}

#[test]
fn TestCLICore_Agents_NeverStartedEntryHasNoOverflowDuration() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h).replacen(
        "poll_interval: 100ms\n",
        "poll_interval: 100ms\nmax_workers: 1\n",
        1,
    ));
    h.hook("implementing", "exec sleep 120");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "busy", "busy task"]);
    h.wait_status(1, "running");
    h.must_sakusen(&["create", "--title", "queued", "queued task"]);
    h.eventually(SHORT_WAIT, "queued agent listed", || {
        matches(r"(?m)^\S+\s+#2\s", &h.must_sakusen(&["agents"]))
    });
    h.must_sakusen(&["stop", "2"]);

    let out = h.must_sakusen(&["agents"]);
    let row = out
        .lines()
        .find(|line| matches(r"^\S+\s+#2\s", line))
        .unwrap_or_default()
        .to_string();
    if row.contains("2562047h") {
        errorf!(
            h,
            "never-started agent shows an overflowed duration: {row:?}"
        );
    }
    let json = json_list(&h, &h.must_sakusen(&["agents", "--json"]));
    if json
        .iter()
        .any(|a| a["task_id"] == 2 && a["started_at"] == "0001-01-01T00:00:00Z")
    {
        errorf!(h, "never-started agent has a zero start time: {json:?}");
    }
}

#[test]
fn TestCLICore_Stop() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.hook("implementing", "exec sleep 120");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "busy", "busy agent"]);
    h.wait_status(1, "running");

    want_out(&h, &h.project_dir, &["stop", "1"], "Stopped task 1\n");
    want_fail(&h, &h.project_dir, &["stop", "99"], "stop task 99: ");
}

#[test]
fn TestCLICore_Retry_Messages() {
    let h = H::new();
    h.write_config(&no_retries(two_step_yaml(&h)));
    h.hook(
        "reviewing",
        r#"if [ ! -f "$HOME/failed-once" ]; then touch "$HOME/failed-once"; exit 1; fi"#,
    );
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "flaky", "flaky task"]);
    h.wait_status(1, "failed");

    want_out(
        &h,
        &h.project_dir,
        &["retry", "1", "--from-step", "reviewing"],
        "Task #1 reset for retry from step \"reviewing\"\n",
    );
    h.wait_status(1, "completed");
    let calls = h.stub_calls("step").len();
    if calls != 3 {
        errorf!(
            h,
            "stub step calls = {calls}, want 3: earlier steps must not rerun"
        );
    }
    want_fail(&h, &h.project_dir, &["retry", "99"], "retry task 99: ");
}

#[test]
fn TestCLICore_Retry_FromFirstStep() {
    let h = H::new();
    h.write_config(&no_retries(two_step_yaml(&h)));
    h.hook(
        "reviewing",
        r#"if [ ! -f "$HOME/failed-once" ]; then touch "$HOME/failed-once"; exit 1; fi"#,
    );
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "flaky", "flaky task"]);
    h.wait_status(1, "failed");

    want_out(
        &h,
        &h.project_dir,
        &["retry", "1"],
        "Task #1 reset for retry\n",
    );
    h.wait_status(1, "completed");
    let first = h
        .stub_calls("step")
        .iter()
        .filter(|call| call.step == "implementing")
        .count();
    if first != 2 {
        errorf!(h, "first step ran {first} times, want 2");
    }
}

#[test]
fn TestCLICore_Retry_ResumeMessagesAndStepCheck() {
    let h = H::new();
    h.write_config(&no_retries(two_step_yaml(&h)));
    h.hook(
        "reviewing",
        r#"n=$(cat "$HOME/fails" 2>/dev/null || echo 0); if [ "$n" -lt 2 ]; then echo $((n+1)) > "$HOME/fails"; exit 1; fi"#,
    );
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "flaky", "flaky task"]);
    h.wait_status(1, "failed");

    want_fail(
        &h,
        &h.project_dir,
        &["retry", "1", "--resume", "--from-step", "implementing"],
        r#"retry task 1: resume retry must target the step the task stopped at ("reviewing"), got "implementing""#,
    );
    want_out(
        &h,
        &h.project_dir,
        &["retry", "1", "--resume"],
        "Task #1 reset for retry, resuming the stopped-at step's session\n",
    );
    h.wait_status(1, "failed");
    want_out(
        &h,
        &h.project_dir,
        &["retry", "1", "--resume", "--from-step", "reviewing"],
        "Task #1 reset for retry from step \"reviewing\", resuming the stopped-at step's session\n",
    );
    h.wait_status(1, "completed");
    let first = h
        .stub_calls("step")
        .iter()
        .filter(|call| call.step == "implementing")
        .count();
    if first != 1 {
        errorf!(
            h,
            "first step ran {first} times, want 1: resume re-runs only the stopped-at step"
        );
    }
}

#[test]
fn TestCLICore_Retry_RejectsParallelBranchName() {
    let h = H::new();
    let stub = &h.stub_path;
    h.write_config(&format!(
        r#"default_agent: stub
agents:
  stub:
    mode: headless
    command: "{stub}"
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
retry: {{max_attempts: 0}}
workflows:
  - name: reviewed
    steps:
      - name: review
        parallel:
          require: all
          branches:
            - name: review-a
              prompt: "a"
            - name: review-b
              prompt: "b"
"#
    ));
    h.hook("review-b", "exit 1");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "parallel", "parallel task"]);
    h.wait_status(1, "failed");

    want_fail(
        &h,
        &h.project_dir,
        &["retry", "1", "--from-step", "review-b"],
        "retry task 1: ",
    );
}
