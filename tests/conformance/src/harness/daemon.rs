//! Daemon lifecycle and teardown.

use std::fs::OpenOptions;
use std::process::{Command, Stdio};

use super::process::{self, detach};
use super::{DAEMON_READY_LIMIT, H, STOP_GRACE, read_lines};
use crate::harness::setup_fail;

impl H {
    /// Launches the daemon and waits until the CLI can reach it.
    pub fn start_daemon(&self) {
        // `daemon status` deletes a dead daemon's PID file. Clearing it before
        // the spawn stops a readiness probe from deleting the new daemon's file.
        if self.has_daemon() {
            self.sakusen(&["daemon", "status"]);
        }
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.daemon_log)
            .unwrap_or_else(|e| setup_fail(&format!("open daemon log: {e}")));
        let log_err = log
            .try_clone()
            .unwrap_or_else(|e| setup_fail(&format!("clone daemon log: {e}")));
        let mut cmd = Command::new(&self.sakusen);
        cmd.args(["daemon", "start"])
            .current_dir(&self.project_dir)
            .env_clear()
            .envs(self.env_with(&[]))
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err));
        detach(&mut cmd);
        let child = cmd
            .spawn()
            .unwrap_or_else(|e| setup_fail(&format!("start daemon: {e}")));
        *self.daemon.lock().unwrap() = Some(child);

        let ready = self.poll(DAEMON_READY_LIMIT, || {
            self.daemon_exited() || self.daemon_ready()
        });
        if self.daemon_exited() {
            self.dump_logs();
            setup_fail("daemon exited during startup");
        }
        if !ready {
            self.dump_logs();
            setup_fail(&format!("daemon not ready after {DAEMON_READY_LIMIT:?}"));
        }
    }

    /// Follows the status check with a client command, because the status can
    /// report running before the daemon accepts connections. A project without
    /// config rejects the command before connecting, which still counts.
    fn daemon_ready(&self) -> bool {
        if !self
            .sakusen(&["daemon", "status"])
            .stdout
            .contains("Daemon is running")
        {
            return false;
        }
        !self
            .sakusen(&["tracks", "list"])
            .stderr
            .to_lowercase()
            .contains("connect")
    }

    fn daemon_exited(&self) -> bool {
        match self.daemon.lock().unwrap().as_mut() {
            Some(child) => child.try_wait().map(|s| s.is_some()).unwrap_or(true),
            None => true,
        }
    }

    fn has_daemon(&self) -> bool {
        self.daemon.lock().unwrap().is_some()
    }

    /// Stops the daemon gracefully and waits for it to exit.
    pub fn stop_daemon(&self) {
        if !self.has_daemon() {
            setup_fail("stop_daemon: daemon was not started");
        }
        self.must_sakusen(&["daemon", "stop"]);
        if !self.poll(DAEMON_READY_LIMIT, || self.daemon_exited()) {
            setup_fail("daemon did not exit after stop");
        }
    }

    /// Sends SIGKILL to the daemon alone, leaving its agents running.
    pub fn kill_daemon(&self) {
        {
            let mut guard = self.daemon.lock().unwrap();
            let Some(child) = guard.as_mut() else {
                setup_fail("kill_daemon: daemon was not started");
            };
            if child.try_wait().ok().flatten().is_none()
                && let Err(e) = child.kill()
            {
                setup_fail(&format!("kill daemon: {e}"));
            }
        }
        if !self.poll(DAEMON_READY_LIMIT, || self.daemon_exited()) {
            setup_fail("daemon did not die after SIGKILL");
        }
    }

    /// Stops the daemon gracefully and starts a new one.
    pub fn restart_daemon(&self) {
        self.stop_daemon();
        self.start_daemon();
    }

    fn teardown(&self) {
        let running = self.has_daemon() && !self.daemon_exited();
        if running {
            let _ = self.sakusen(&["daemon", "stop"]);
            if !self.poll(STOP_GRACE, || self.daemon_exited()) {
                if let Some(child) = self.daemon.lock().unwrap().as_mut() {
                    let _ = child.kill();
                }
                if !self.poll(DAEMON_READY_LIMIT, || self.daemon_exited()) {
                    self.cleanup_error("daemon survived SIGKILL".to_string());
                }
            }
        }
        let patterns = [self.root.as_str(), self.tmux_socket.as_str()];
        process::sweep(&patterns);
        self.kill_tmux();
        self.check_shims();
        let survivors = process::matching_processes(&patterns);
        if !survivors.is_empty()
            && !self.poll(STOP_GRACE, || {
                process::matching_processes(&patterns).is_empty()
            })
        {
            self.cleanup_error(format!(
                "processes survived cleanup: {:?}",
                process::matching_processes(&patterns)
            ));
        }
        let failed = !self.soft_failures.lock().unwrap().is_empty()
            || !self.cleanup_failures.lock().unwrap().is_empty()
            || std::thread::panicking();
        if failed {
            self.dump_logs();
        }
        if std::env::var("CONF_KEEP").as_deref() == Ok("1") {
            eprintln!("CONF_KEEP: root kept at {}", self.root);
            return;
        }
        if let Err(e) = std::fs::remove_dir_all(&self.root) {
            self.cleanup_error(format!("remove root: {e}"));
        }
    }

    fn kill_tmux(&self) {
        self.kill_tui_server();
        let _ = self.tmux(&["kill-server"]);
        if !self.poll(STOP_GRACE, || self.tmux(&["list-sessions"]).code != 0) {
            self.cleanup_error("tmux server survived kill-server".to_string());
        }
    }

    fn check_shims(&self) {
        let allowed = self.allowed.lock().unwrap();
        for line in read_lines(&self.shim_log) {
            let name = line.split(' ').next().unwrap_or("");
            if !allowed.contains(name) {
                self.cleanup_error(format!("unexpected call to agent shim: {line}"));
            }
        }
    }
}

impl Drop for H {
    fn drop(&mut self) {
        self.teardown();
        self.raise_recorded_failures();
    }
}
