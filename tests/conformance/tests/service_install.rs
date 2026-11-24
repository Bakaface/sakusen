#![allow(non_snake_case)]
use conformance::prelude::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const WAIT: Duration = Duration::from_secs(30);
const LABEL: &str = "com.bakaface.sakusen.daemon";
const NOT_INSTALLED: &str = "Service: not installed";

/// Stands in for launchctl and systemctl so no test reaches the real service
/// manager. Each call is appended to `<root>/service-calls.log`. The job counts
/// as loaded while `<root>/service-loaded` exists; `bootstrap` and `restart`
/// create it, `bootout` and `disable` remove it. A file `<root>/fail-<subcommand>`
/// makes that subcommand print its content to stderr and exit 5.
const SERVICE_STUB: &str = r#"#!/bin/bash
root="${0%/bin/*}"
name="${0##*/}"
echo "$name $*" >> "$root/service-calls.log"
args=("$@")
[ "${args[0]}" = "--user" ] && args=("${args[@]:1}")
sub="${args[0]}"
if [ -f "$root/fail-$sub" ]; then
  cat "$root/fail-$sub" >&2
  exit 5
fi
case "$sub" in
  print|is-active) [ -f "$root/service-loaded" ] || exit 3 ;;
  bootstrap|restart) touch "$root/service-loaded" ;;
  bootout|disable) rm -f "$root/service-loaded" ;;
esac
exit 0
"#;

fn service_stubs(h: &H) {
    for name in ["launchctl", "systemctl"] {
        let path = format!("{}/{name}", h.bin_dir);
        if let Err(e) = std::fs::write(&path, SERVICE_STUB)
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)))
        {
            fatalf!(h, "write {name} stub: {e}");
        }
    }
}

fn service_calls(h: &H) -> Vec<String> {
    std::fs::read_to_string(format!("{}/service-calls.log", h.root))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn set_loaded(h: &H, loaded: bool) {
    let marker = format!("{}/service-loaded", h.root);
    let result = if loaded {
        std::fs::write(&marker, "")
    } else {
        std::fs::remove_file(&marker).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        })
    };
    if let Err(e) = result {
        fatalf!(h, "set service loaded={loaded}: {e}");
    }
}

fn plist_path(h: &H) -> String {
    format!("{}/Library/LaunchAgents/{LABEL}.plist", h.home)
}

/// The launchd target, with the uid read from the test's own files.
fn launchd_target(h: &H) -> String {
    let uid = std::fs::metadata(&h.root)
        .map(|m| m.uid())
        .unwrap_or_else(|e| fatalf!(h, "stat root: {e}"));
    format!("gui/{uid}/{LABEL}")
}

fn log_path(h: &H) -> String {
    format!("{}/sakusen/daemon.log", h.home)
}

fn plain_dir(h: &H) -> String {
    let dir = format!("{}/plain", h.root);
    h.write_file(&format!("{dir}/.keep"), "");
    dir
}

fn running(h: &H) -> bool {
    h.sakusen(&["daemon", "status"])
        .stdout
        .contains("Daemon is running")
}

/// True once a client command gets through, not merely once the PID is written.
fn reachable(h: &H) -> bool {
    running(h)
        && !h
            .sakusen(&["tracks", "list"])
            .stderr
            .to_lowercase()
            .contains("connect")
}

/// Runs `daemon start` in `dir` on another thread, runs `during` once it is
/// reachable, and returns the finished command's output. `during` must end
/// with the daemon shutting down.
fn foreground(h: &H, dir: &str, during: impl FnOnce()) -> Output {
    std::thread::scope(|s| {
        let daemon = s.spawn(|| h.sakusen_in(dir, &["daemon", "start"]));
        h.eventually(WAIT, "the foreground daemon to accept clients", || {
            daemon.is_finished() || reachable(h)
        });
        if !daemon.is_finished() {
            during();
        }
        match daemon.join() {
            Ok(out) => out,
            Err(_) => fatalf!(h, "daemon thread panicked"),
        }
    })
}

fn stop(h: &H) {
    let out = h.sakusen(&["daemon", "stop"]);
    if out.code != 0 {
        errorf!(h, "daemon stop: exit {}: {}", out.code, out.stderr);
    }
}

fn pid_of(h: &H) -> String {
    let out = h.must_sakusen(&["daemon", "status"]);
    out.lines()
        .next()
        .unwrap_or_default()
        .strip_prefix("Daemon is running (PID: ")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| fatalf!(h, "unexpected status output: {out:?}"))
        .to_string()
}

fn visit(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            visit(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn files_under(root: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    visit(Path::new(root), &mut found);
    found
}

/// Finds the daemon's PID file by content, so the suite never names its path.
fn pid_file(h: &H, pid: &str) -> PathBuf {
    files_under(&h.home)
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|body| body.trim() == pid))
        .unwrap_or_else(|| fatalf!(h, "no file under HOME holds pid {pid}"))
}

/// Starts and stops a daemon to learn where its PID file lives, leaving no
/// daemon running and the file absent.
fn learn_pid_file(h: &H) -> PathBuf {
    h.start_daemon();
    let path = pid_file(h, &pid_of(h));
    h.stop_daemon();
    if path.exists() {
        fatalf!(
            h,
            "PID file left behind by a clean stop: {}",
            path.display()
        );
    }
    path
}

fn write_pid(h: &H, path: &Path, body: &str) {
    if let Err(e) = std::fs::write(path, body) {
        fatalf!(h, "write {}: {e}", path.display());
    }
}

/// Asserts the daemon line, followed by the service line of a sandbox with no
/// service installed.
fn want_status(h: &H, dir: &str, want: &str) {
    let out = h.sakusen_in(dir, &["daemon", "status"]);
    let expected = format!("{want}\n{NOT_INSTALLED}\n");
    if out.code != 0 || out.stdout != expected {
        errorf!(
            h,
            "daemon status: exit {}, stdout {:?}, want exit 0 and {expected:?}",
            out.code,
            out.stdout
        );
    }
}

fn want_failure(h: &H, what: &str, out: &Output, want: &str) {
    if out.code != 1 || !out.stderr.contains(want) {
        errorf!(
            h,
            "{what}: exit {}, stderr {:?}, want exit 1 containing {want:?}",
            out.code,
            out.stderr
        );
    }
}

fn is_root(h: &H) -> bool {
    std::fs::metadata(&h.root).is_ok_and(|m| m.uid() == 0)
}

fn blocking_hook(h: &H, step: &str) -> String {
    let release = format!("{}/release", h.root);
    h.hook(
        step,
        &format!("while [ ! -f '{release}' ]; do sleep 0.1; done\n"),
    );
    release
}

#[test]
fn TestSVC_Start_StaysInForegroundAndLogsLifecycle() {
    let h = H::new();
    service_stubs(&h);
    let out = foreground(&h, &h.project_dir, || {
        if !reachable(&h) {
            errorf!(h, "foreground daemon is not reachable");
        }
        stop(&h);
    });
    if out.code != 0 {
        errorf!(h, "daemon start exit {}: {}", out.code, out.stderr);
    }
    let started = regex::Regex::new(r"Daemon started, listening on \S+ \(pid=\d+, ppid=\d+\)")
        .unwrap_or_else(|e| fatalf!(h, "regex: {e}"));
    if !started.is_match(&out.stderr) {
        errorf!(h, "no startup line in:\n{}", out.stderr);
    }
    if !out.stderr.contains("Daemon stopped") {
        errorf!(h, "no `Daemon stopped` line:\n{}", out.stderr);
    }
}

#[test]
fn TestSVC_Start_WorksOutsideAnyProject() {
    let h = H::new();
    service_stubs(&h);
    let dir = plain_dir(&h);
    let out = foreground(&h, &dir, || stop(&h));
    if out.code != 0 {
        errorf!(h, "daemon start outside a project: exit {}", out.code);
    }
}

#[test]
fn TestSVC_Start_CreatesNoLogFile() {
    let h = H::new();
    service_stubs(&h);
    foreground(&h, &h.project_dir, || stop(&h));
    let logs: Vec<_> = files_under(&h.home)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .collect();
    if !logs.is_empty() {
        errorf!(h, "daemon created log files: {logs:?}");
    }
}

#[test]
fn TestSVC_Start_InvalidConfigFails() {
    let h = H::new();
    service_stubs(&h);
    h.write_config("workflows: [unterminated\n");
    let out = h.sakusen(&["daemon", "start"]);
    want_failure(&h, "invalid config", &out, "failed to load config: ");
    if running(&h) {
        errorf!(h, "a daemon started despite the invalid config");
    }
}

#[test]
fn TestSVC_Start_UnusableStateDirFails() {
    let h = H::new();
    service_stubs(&h);
    if is_root(&h) {
        // Root writes through the mode bits, so the failure cannot occur.
        return;
    }
    let readonly = format!("{}/readonly", h.root);
    if let Err(e) = std::fs::create_dir(&readonly)
        .and_then(|()| std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o555)))
    {
        fatalf!(h, "create read-only directory: {e}");
    }
    let out = h.sakusen_env(
        [("XDG_CONFIG_HOME", readonly.as_str())],
        &["daemon", "start"],
    );
    if out.code != 1 {
        errorf!(h, "exit {}, want 1: {}", out.code, out.stderr);
    }
    let known = out.stderr.contains("failed to open database: ")
        || out.stderr.contains("failed to create directories: ");
    if !known {
        errorf!(h, "unexpected startup error: {}", out.stderr);
    }
}

#[test]
fn TestSVC_Socket_OverlongPathFails() {
    let h = H::new();
    service_stubs(&h);
    let deep = format!("{}/{}", h.root, "d".repeat(120));
    let out = h.sakusen_env([("XDG_CONFIG_HOME", deep.as_str())], &["daemon", "start"]);
    want_failure(
        &h,
        "overlong socket path",
        &out,
        &format!("cannot probe daemon socket {deep}/sakusen/daemon.sock: "),
    );
}

#[test]
fn TestSVC_Files_CleanStopLeavesNotRunning() {
    let h = H::new();
    service_stubs(&h);
    let dir = plain_dir(&h);
    h.start_daemon();
    h.stop_daemon();
    want_status(&h, &dir, "Daemon is not running");
    let out = h.sakusen(&["daemon", "stop"]);
    want_failure(
        &h,
        "stop after stop",
        &out,
        "daemon not running or cannot connect: ",
    );
}

#[test]
fn TestSVC_Files_CrashLeftoversDoNotBlockStart() {
    let h = H::new();
    service_stubs(&h);
    h.start_daemon();
    let before = pid_of(&h);
    h.kill_daemon();
    h.start_daemon();
    if pid_of(&h) == before {
        errorf!(h, "status still reports the killed daemon's pid {before}");
    }
}

#[test]
fn TestSVC_Files_StaleSocketRemovedAndLogged() {
    let h = H::new();
    service_stubs(&h);
    h.start_daemon();
    h.kill_daemon();
    let out = foreground(&h, &h.project_dir, || stop(&h));
    if out.code != 0 {
        errorf!(
            h,
            "start over a crashed daemon's files: exit {}: {}",
            out.code,
            out.stderr
        );
    }
    let removed = regex::Regex::new(r"Removed stale daemon socket \S+/daemon\.sock")
        .unwrap_or_else(|e| fatalf!(h, "regex: {e}"));
    if !removed.is_match(&out.stderr) {
        errorf!(h, "no stale-socket line:\n{}", out.stderr);
    }
}

#[test]
fn TestSVC_SecondStart_RefusedWhileDaemonIsLive() {
    let h = H::new();
    service_stubs(&h);
    h.start_daemon();
    let first = pid_of(&h);
    let (sender, receiver) = std::sync::mpsc::channel();
    let second = std::thread::scope(|s| {
        s.spawn(|| {
            let _ = sender.send(h.sakusen(&["daemon", "start"]));
        });
        let second = receiver.recv_timeout(Duration::from_secs(30)).ok();
        if second.is_none() {
            // Lets the thread finish: the unrefused daemon owns the socket now.
            let _ = h.sakusen(&["daemon", "stop"]);
        }
        second
    });
    let Some(second) = second else {
        fatalf!(h, "a second daemon started while one was live");
    };
    let refusal = format!("daemon already running (PID {first}, socket ");
    if second.code != 1 || !second.stderr.contains(&refusal) {
        errorf!(
            h,
            "refused start: exit {}, stderr {:?}, want exit 1 containing {refusal:?}",
            second.code,
            second.stderr
        );
    }
    if pid_of(&h) != first {
        errorf!(h, "the live daemon lost its PID record");
    }
    if !reachable(&h) {
        errorf!(h, "the live daemon stopped accepting clients");
    }
}

#[test]
fn TestSVC_Stop_SilentAndWorksOutsideProject() {
    let h = H::new();
    service_stubs(&h);
    let dir = plain_dir(&h);
    h.start_daemon();
    let out = h.sakusen_in(&dir, &["daemon", "stop"]);
    if out.code != 0 || !out.stdout.is_empty() || !out.stderr.is_empty() {
        errorf!(
            h,
            "daemon stop: exit {}, stdout {:?}, stderr {:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    h.eventually(WAIT, "the daemon to stop", || !running(&h));
}

#[test]
fn TestSVC_Stop_NoDaemonFails() {
    let h = H::new();
    service_stubs(&h);
    let dir = plain_dir(&h);
    let out = h.sakusen_in(&dir, &["daemon", "stop"]);
    want_failure(
        &h,
        "stop without a daemon",
        &out,
        "daemon not running or cannot connect: ",
    );
}

#[test]
fn TestSVC_Status_RunningAndNotRunning() {
    let h = H::new();
    service_stubs(&h);
    let dir = plain_dir(&h);
    want_status(&h, &dir, "Daemon is not running");
    h.start_daemon();
    let out = h.sakusen_in(&dir, &["daemon", "status"]);
    let shape = regex::Regex::new(r"^Daemon is running \(PID: \d+\)\nService: not installed\n$")
        .unwrap_or_else(|e| fatalf!(h, "regex: {e}"));
    if out.code != 0 || !shape.is_match(&out.stdout) {
        errorf!(h, "status: exit {}, stdout {:?}", out.code, out.stdout);
    }
}

#[test]
fn TestSVC_Status_CorruptPidFileIsLeftInPlace() {
    let h = H::new();
    service_stubs(&h);
    let dir = plain_dir(&h);
    let path = learn_pid_file(&h);
    for body in ["12345\n", "not-a-pid"] {
        write_pid(&h, &path, body);
        want_status(&h, &dir, "Daemon is not running");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body) {
            errorf!(h, "corrupt PID file {body:?} was changed or removed");
        }
    }
}

#[test]
fn TestSVC_Status_DeadPidRemovesFile() {
    let h = H::new();
    service_stubs(&h);
    h.start_daemon();
    let path = pid_file(&h, &pid_of(&h));
    h.kill_daemon();
    if !path.exists() {
        fatalf!(h, "SIGKILL should leave the PID file behind");
    }
    want_status(&h, &h.project_dir, "Daemon is not running");
    if path.exists() {
        errorf!(h, "stale PID file was not deleted");
    }
}

#[test]
fn TestSVC_Status_UnsignalablePidCountsAsNotRunning() {
    let h = H::new();
    service_stubs(&h);
    let path = learn_pid_file(&h);
    if is_root(&h) {
        // Root may signal pid 1, so the permission failure cannot occur.
        return;
    }
    write_pid(&h, &path, "1");
    want_status(&h, &h.project_dir, "Daemon is not running");
    if path.exists() {
        errorf!(
            h,
            "PID file was not deleted after the failed liveness check"
        );
    }
}

#[test]
fn TestSVC_Status_UnreadablePidFileFails() {
    let h = H::new();
    service_stubs(&h);
    let path = learn_pid_file(&h);
    if let Err(e) = std::fs::create_dir(&path) {
        fatalf!(h, "replace PID file with a directory: {e}");
    }
    let out = h.sakusen(&["daemon", "status"]);
    if out.code != 1 || out.stderr.trim().is_empty() {
        errorf!(h, "status: exit {}, stderr {:?}", out.code, out.stderr);
    }
}

fn wait_agent_running(h: &H, id: i64) {
    h.wait_status(id, "running");
    h.wait_stub("step", 1);
}

#[test]
fn TestSVC_Shutdown_SignalsRunOneShutdown() {
    subtests(&["TERM", "INT"], |signal| {
        let h = H::new();
        service_stubs(&h);
        h.write_config(&simple_workflow_yaml(&h));
        let mut pid = String::new();
        let out = foreground(&h, &h.project_dir, || {
            pid = pid_of(&h);
            h.hook(
                "implementing",
                &format!("kill -{signal} {pid}\nkill -{signal} {pid}\nsleep 5\n"),
            );
            h.must_sakusen(&["create", "--title", "t", "x"]);
        });
        if out.code != 0 {
            errorf!(h, "SIG{signal}: exit {}, stderr {}", out.code, out.stderr);
        }
        let stops = out.stderr.matches("Daemon stopped").count();
        if stops != 1 {
            errorf!(
                h,
                "SIG{signal}: {stops} `Daemon stopped` lines:\n{}",
                out.stderr
            );
        }
        want_status(&h, &h.project_dir, "Daemon is not running");
    });
}

#[test]
fn TestSVC_Shutdown_FinishesBeforeProcessExits() {
    let h = H::new();
    service_stubs(&h);
    let out = foreground(&h, &h.project_dir, || stop(&h));
    // The start command has returned, so the whole sequence must be complete.
    want_status(&h, &h.project_dir, "Daemon is not running");
    if !out.stderr.contains("Daemon stopped") {
        errorf!(h, "exited before finishing shutdown:\n{}", out.stderr);
    }
}

#[test]
fn TestSVC_Shutdown_KeepsMainCheckoutEdits() {
    let h = H::new();
    service_stubs(&h);
    h.write_config(&simple_workflow_yaml(&h));
    blocking_hook(&h, "implementing");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "x"]);
    wait_agent_running(&h, 1);
    h.write_file("dirty.txt", "mine\n");
    h.stop_daemon();
    let body = std::fs::read_to_string(format!("{}/dirty.txt", h.project_dir)).unwrap_or_default();
    if body != "mine\n" {
        errorf!(h, "shutdown changed the uncommitted file: {body:?}");
    }
}

#[test]
fn TestSVC_Shutdown_KillsTaskSessionsAndSparesOthers() {
    let h = H::new();
    service_stubs(&h);
    let config = format!(
        "default_agent: stub\nagents:\n  stub:\n    mode: tmux\n    command: {:?}\npoll_interval: 100ms\ngit:\n  base_branch: main\non_complete: merge\nworkflows:\n  - name: simple\n    steps:\n      - {{name: implementing, prompt: p}}\n",
        h.stub_path
    );
    h.write_config(&config);
    // No turn-end sentinel: the task keeps its session until shutdown instead
    // of finishing and closing it on its own.
    h.hook("implementing", "exec sleep 120\n");
    h.start_daemon();
    h.must_sakusen(&["create", "--title", "t", "x"]);
    h.wait_status(1, "tmux");
    h.eventually(WAIT, "the task's tmux session", || {
        !h.tmux_sessions().is_empty()
    });
    let sessions = h.tmux_sessions();
    let task_session = sessions[0].clone();
    let prefix = task_session.split('-').next().unwrap_or("project");
    let foreign = format!("{prefix}-em");
    let created = h.tmux(&["new-session", "-d", "-s", &foreign, "sleep 60"]);
    if created.code != 0 {
        fatalf!(h, "create foreign session: {}", created.stderr);
    }
    h.stop_daemon();
    let after = h.tmux_sessions();
    if after.contains(&task_session) {
        errorf!(h, "task session survived shutdown: {after:?}");
    }
    if !after.contains(&foreign) {
        errorf!(h, "foreign session was killed: {after:?}");
    }
}

#[test]
fn TestSVC_Clients_CliFailsWithoutDaemon() {
    let h = H::new();
    service_stubs(&h);
    h.write_config(&simple_workflow_yaml(&h));
    let out = h.sakusen(&["create", "--title", "t", "x"]);
    if out.code == 0 || !out.stderr.contains("failed to connect to daemon: ") {
        errorf!(h, "create: exit {}, stderr {:?}", out.code, out.stderr);
    }
    want_status(&h, &h.project_dir, "Daemon is not running");
}

#[test]
fn TestSVC_Clients_McpFailsWithoutDaemon() {
    let h = H::new();
    service_stubs(&h);
    let out = h.sakusen_stdin("", &["mcp"]);
    let combined = format!("{}{}", out.stdout, out.stderr);
    if out.code == 0 || !combined.contains("sakusen daemon not reachable on ") {
        errorf!(h, "mcp: exit {}, output {combined:?}", out.code);
    }
    want_status(&h, &h.project_dir, "Daemon is not running");
    let help = h.sakusen(&["mcp", "--help"]);
    if !format!("{}{}", help.stdout, help.stderr).contains("sakusen daemon start") {
        errorf!(h, "mcp help does not mention `sakusen daemon start`");
    }
}

/// The suite observes only the launchd path: on Linux the binary takes the
/// systemd path instead, which the suite does not cover.
fn on_launchd() -> bool {
    cfg!(target_os = "macos")
}

fn install(h: &H, dir: &str) -> Output {
    h.sakusen_in(dir, &["daemon", "install"])
}

fn want_calls(h: &H, what: &str, want: &[String]) {
    let calls = service_calls(h);
    if calls != want {
        errorf!(h, "{what}: service manager calls {calls:?}, want {want:?}");
    }
}

fn want_service_line(h: &H, want: &str) {
    let out = h.sakusen(&["daemon", "status"]);
    let line = out.stdout.lines().nth(1).unwrap_or_default();
    if out.code != 0 || line != want {
        errorf!(
            h,
            "daemon status: exit {}, stdout {:?}, want service line {want:?}",
            out.code,
            out.stdout
        );
    }
}

fn mode(h: &H, path: &str) -> u32 {
    std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or_else(|e| fatalf!(h, "stat {path}: {e}"))
}

#[test]
fn TestSVC_Install_WritesAndLoadsLaunchAgent() {
    let h = H::new();
    service_stubs(&h);
    if !on_launchd() {
        return;
    }
    let dir = plain_dir(&h);
    let out = h.sakusen_env([("CONF_SECRET_TOKEN", "hunter2")], &["daemon", "install"]);
    let plist = plist_path(&h);
    let log = log_path(&h);
    let printed = format!(
        "Installed {plist}\nLogs: {log}\nSecrets are not captured; agents must get them from your environment (see \"Running supervised\" in the README).\n"
    );
    if out.code != 0 || out.stdout != printed {
        errorf!(
            h,
            "install: exit {}, stdout {:?}, stderr {:?}, want stdout {printed:?}",
            out.code,
            out.stdout,
            out.stderr
        );
    }
    let target = launchd_target(&h);
    let domain = target.trim_end_matches(&format!("/{LABEL}")).to_string();
    want_calls(
        &h,
        "fresh install",
        &[
            format!("launchctl print {target}"),
            format!("launchctl enable {target}"),
            format!("launchctl bootstrap {domain} {plist}"),
        ],
    );
    let body = std::fs::read_to_string(&plist).unwrap_or_else(|e| fatalf!(h, "read plist: {e}"));
    let program = format!(
        "<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}/sakusen</string>\n\t\t<string>daemon</string>\n\t\t<string>start</string>\n\t</array>",
        h.bin_dir
    );
    let wanted = [
        format!("<key>Label</key>\n\t<string>{LABEL}</string>"),
        program,
        "<key>RunAtLoad</key>\n\t<true/>".to_string(),
        "<key>KeepAlive</key>\n\t<true/>".to_string(),
        "<key>ThrottleInterval</key>\n\t<integer>10</integer>".to_string(),
        "<key>ExitTimeOut</key>\n\t<integer>60</integer>".to_string(),
        format!("<key>StandardOutPath</key>\n\t<string>{log}</string>"),
        format!("<key>StandardErrorPath</key>\n\t<string>{log}</string>"),
        format!("<key>WorkingDirectory</key>\n\t<string>{}</string>", h.home),
    ];
    for part in &wanted {
        if !body.contains(part.as_str()) {
            errorf!(h, "plist lacks {part:?}:\n{body}");
        }
    }
    let env = regex::Regex::new(
        r"<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key>\n\t\t<string>([^<]*)</string>\n\t\t<key>HOME</key>\n\t\t<string>([^<]*)</string>\n\t\t<key>XDG_CONFIG_HOME</key>\n\t\t<string>([^<]*)</string>\n\t</dict>",
    )
    .unwrap_or_else(|e| fatalf!(h, "regex: {e}"));
    match env.captures(&body) {
        Some(c)
            if c[1].starts_with(&format!("{}:", h.bin_dir)) && c[2] == h.home && c[3] == h.home => {
        }
        _ => errorf!(
            h,
            "plist environment is not exactly PATH, HOME, XDG_CONFIG_HOME:\n{body}"
        ),
    }
    if body.contains("CONF_SECRET_TOKEN") || body.contains("hunter2") {
        errorf!(h, "plist captured an unrelated variable:\n{body}");
    }
    if mode(&h, &plist) != 0o644 {
        errorf!(h, "plist mode {:o}, want 644", mode(&h, &plist));
    }
    let log_dir = format!("{}/sakusen", h.home);
    if mode(&h, &log_dir) != 0o755 {
        errorf!(h, "log directory mode {:o}, want 755", mode(&h, &log_dir));
    }
    want_service_line(&h, &format!("Service: launchd {plist} (installed, loaded)"));
    let again = install(&h, &dir);
    if again.code != 0 || std::fs::read_to_string(&plist).ok().as_deref() != Some(body.as_str()) {
        errorf!(h, "reinstall: exit {}, or the plist changed", again.code);
    }
}

#[test]
fn TestSVC_Install_ReinstallBootsOutLoadedJob() {
    let h = H::new();
    service_stubs(&h);
    if !on_launchd() {
        return;
    }
    set_loaded(&h, true);
    let out = install(&h, &h.project_dir);
    if out.code != 0 {
        errorf!(h, "reinstall: exit {}: {}", out.code, out.stderr);
    }
    let target = launchd_target(&h);
    let domain = target.trim_end_matches(&format!("/{LABEL}")).to_string();
    want_calls(
        &h,
        "reinstall",
        &[
            format!("launchctl print {target}"),
            format!("launchctl bootout {target}"),
            format!("launchctl enable {target}"),
            format!("launchctl bootstrap {domain} {}", plist_path(&h)),
        ],
    );
}

#[test]
fn TestSVC_Install_WarnsOnlyAboutDaemonOutsideService() {
    let h = H::new();
    service_stubs(&h);
    if !on_launchd() {
        return;
    }
    let warning = "Warning: a daemon is already running outside the service. The service instance will keep retrying and take over once it stops; run 'sakusen daemon stop'.";
    let out = install(&h, &h.project_dir);
    if out.stdout.contains(warning) {
        errorf!(h, "warned with no daemon running: {:?}", out.stdout);
    }
    set_loaded(&h, false);
    h.start_daemon();
    let out = install(&h, &h.project_dir);
    if out.code != 0 || !out.stdout.contains(warning) {
        errorf!(
            h,
            "install beside a hand-started daemon: exit {}, stdout {:?}",
            out.code,
            out.stdout
        );
    }
    // The job was loaded before this install, so the live daemon is the service's.
    let out = install(&h, &h.project_dir);
    if out.code != 0 || out.stdout.contains(warning) {
        errorf!(
            h,
            "reinstall of a loaded job: exit {}, stdout {:?}",
            out.code,
            out.stdout
        );
    }
    if !reachable(&h) {
        errorf!(h, "install disturbed the running daemon");
    }
}

#[test]
fn TestSVC_Install_FailingCommandStopsAndKeepsDefinition() {
    subtests(&["enable", "bootstrap"], |sub| {
        let h = H::new();
        service_stubs(&h);
        if !on_launchd() {
            return;
        }
        h.write_file(
            &format!("{}/fail-{sub}", h.root),
            "Bootstrap failed: 5: Input/output error\n",
        );
        let out = install(&h, &h.project_dir);
        let target = launchd_target(&h);
        let domain = target.trim_end_matches(&format!("/{LABEL}")).to_string();
        let command = if *sub == "enable" {
            format!("launchctl enable {target}")
        } else {
            format!("launchctl bootstrap {domain} {}", plist_path(&h))
        };
        let shape = regex::Regex::new(&format!(
            "{}: .+: Bootstrap failed: 5: Input/output error",
            regex::escape(&command)
        ))
        .unwrap_or_else(|e| fatalf!(h, "regex: {e}"));
        if out.code != 1 || !shape.is_match(&out.stderr) {
            errorf!(
                h,
                "failing {sub}: exit {}, stderr {:?}, want exit 1 naming {command:?}",
                out.code,
                out.stderr
            );
        }
        if out.stdout.contains("Installed ") {
            errorf!(h, "failing {sub} still reported success: {:?}", out.stdout);
        }
        if !Path::new(&plist_path(&h)).exists() {
            errorf!(h, "failing {sub} removed the written plist");
        }
        if service_calls(&h).last() != Some(&command) {
            errorf!(
                h,
                "failing {sub}: install went on after it: {:?}",
                service_calls(&h)
            );
        }
    });
}

#[test]
fn TestSVC_Install_EmptyPathFails() {
    let h = H::new();
    service_stubs(&h);
    if !on_launchd() {
        return;
    }
    let out = h.sakusen_env([("PATH", "")], &["daemon", "install"]);
    want_failure(
        &h,
        "install with an empty PATH",
        &out,
        "PATH is empty; run install from a shell with the PATH your agents need",
    );
    if Path::new(&plist_path(&h)).exists() {
        errorf!(h, "a plist was written despite the empty PATH");
    }
    want_calls(&h, "install with an empty PATH", &[]);
}

#[test]
fn TestSVC_Uninstall_UnloadsAndRemoves() {
    let h = H::new();
    service_stubs(&h);
    if !on_launchd() {
        return;
    }
    let dir = plain_dir(&h);
    if install(&h, &dir).code != 0 {
        fatalf!(h, "install failed");
    }
    let plist = plist_path(&h);
    let target = launchd_target(&h);
    std::fs::remove_file(format!("{}/service-calls.log", h.root)).ok();
    let out = h.sakusen_in(&dir, &["daemon", "uninstall"]);
    let want = format!("Unloaded {target}\nRemoved {plist}\n");
    if out.code != 0 || out.stdout != want {
        errorf!(
            h,
            "uninstall: exit {}, stdout {:?}, want {want:?}",
            out.code,
            out.stdout
        );
    }
    want_calls(
        &h,
        "uninstall",
        &[
            format!("launchctl print {target}"),
            format!("launchctl bootout {target}"),
        ],
    );
    if Path::new(&plist).exists() {
        errorf!(h, "plist survived uninstall");
    }
    want_status(&h, &dir, "Daemon is not running");
}

#[test]
fn TestSVC_Uninstall_PartialAndAbsentStates() {
    subtests(&["neither", "loaded", "file"], |state| {
        let h = H::new();
        service_stubs(&h);
        if !on_launchd() {
            return;
        }
        let plist = plist_path(&h);
        if *state == "loaded" {
            set_loaded(&h, true);
        }
        if *state == "file" {
            h.write_file(&plist, "stale\n");
        }
        let out = h.sakusen(&["daemon", "uninstall"]);
        let want = match *state {
            "neither" => "Service not installed\n".to_string(),
            "loaded" => format!("Unloaded {}\n", launchd_target(&h)),
            _ => format!("Removed {plist}\n"),
        };
        if out.code != 0 || out.stdout != want {
            errorf!(
                h,
                "uninstall with {state}: exit {}, stdout {:?}, want {want:?}",
                out.code,
                out.stdout
            );
        }
        if Path::new(&plist).exists() {
            errorf!(h, "uninstall with {state} left the plist");
        }
    });
}

#[test]
fn TestSVC_Uninstall_BootoutFailureKeepsDefinition() {
    let h = H::new();
    service_stubs(&h);
    if !on_launchd() {
        return;
    }
    if install(&h, &h.project_dir).code != 0 {
        fatalf!(h, "install failed");
    }
    h.write_file(&format!("{}/fail-bootout", h.root), "Boot-out failed: 5\n");
    let out = h.sakusen(&["daemon", "uninstall"]);
    want_failure(
        &h,
        "uninstall with a failing bootout",
        &out,
        &format!("launchctl bootout {}: ", launchd_target(&h)),
    );
    if !Path::new(&plist_path(&h)).exists() {
        errorf!(h, "a failed bootout still removed the plist");
    }
}

#[test]
fn TestSVC_Status_ServiceLineStates() {
    let h = H::new();
    service_stubs(&h);
    if !on_launchd() {
        return;
    }
    let plist = plist_path(&h);
    want_service_line(&h, NOT_INSTALLED);
    set_loaded(&h, true);
    want_service_line(
        &h,
        &format!("Service: launchd {plist} (file missing, loaded)"),
    );
    h.write_file(&plist, "plist\n");
    want_service_line(&h, &format!("Service: launchd {plist} (installed, loaded)"));
    set_loaded(&h, false);
    want_service_line(
        &h,
        &format!("Service: launchd {plist} (installed, not loaded)"),
    );
    if !service_calls(&h)
        .iter()
        .all(|c| *c == format!("launchctl print {}", launchd_target(&h)))
    {
        errorf!(
            h,
            "status did more than query launchd: {:?}",
            service_calls(&h)
        );
    }
}

#[test]
fn TestSVC_Status_ServiceLineUnknownWithoutHome() {
    let h = H::new();
    service_stubs(&h);
    let out = h.sakusen_env([("HOME", "")], &["daemon", "status"]);
    let lines: Vec<&str> = out.stdout.lines().collect();
    let unknown = lines.len() == 2
        && lines[0] == "Daemon is not running"
        && lines[1].starts_with("Service: unknown (")
        && lines[1].ends_with(')');
    if out.code != 0 || !unknown {
        errorf!(
            h,
            "status without HOME: exit {}, stdout {:?}",
            out.code,
            out.stdout
        );
    }
}
