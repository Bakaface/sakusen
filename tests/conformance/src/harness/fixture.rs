//! Drives `conformance-crash-fixture`, a stand-in for a test process, so tests
//! can prove what happens when one panics or is killed.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use super::{H, process, setup_fail, sibling_binary};

const FIXTURE_ROOT_PREFIX: &str = "CONFORMANCE-FIXTURE-ROOT=";
const FIXTURE_TIMEOUT: Duration = Duration::from_secs(90);

/// A running crash fixture. `root` is empty for the modes that fail before
/// printing it.
pub struct CrashFixture {
    pub root: String,
    pub stdout_prefix: String,
    child: Child,
    stdout: Option<BufReader<ChildStdout>>,
    stderr: Option<std::thread::JoinHandle<String>>,
}

impl H {
    /// Starts the fixture in `mode`. Modes that create a sandbox block until it
    /// prints its root.
    pub fn crash_fixture(&self, mode: &str) -> CrashFixture {
        let mut child = Command::new(sibling_binary("conformance-crash-fixture"))
            .arg(mode)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| setup_fail(&format!("start crash fixture: {e}")));
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout piped"));
        let mut stderr_pipe = child.stderr.take().expect("stderr piped");
        let stderr = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr_pipe.read_to_string(&mut text);
            text
        });

        let mut root = String::new();
        let mut seen = String::new();
        loop {
            let mut line = String::new();
            let read = stdout.read_line(&mut line).unwrap_or(0);
            seen.push_str(&line);
            if read == 0 {
                break;
            }
            if let Some(value) = line.trim().strip_prefix(FIXTURE_ROOT_PREFIX) {
                root = value.to_string();
                break;
            }
        }
        CrashFixture {
            root,
            stdout_prefix: seen,
            child,
            stdout: Some(stdout),
            stderr: Some(stderr),
        }
    }

    /// Returns the command lines of processes mentioning `needle`.
    pub fn processes_mentioning(&self, needle: &str) -> Vec<String> {
        process::matching_processes(&[needle])
            .into_iter()
            .map(|(_, command)| command)
            .collect()
    }
}

impl CrashFixture {
    /// SIGKILLs the fixture, so its Drop never runs.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }

    /// Waits for the fixture to exit. Returns exit code, stdout and stderr.
    pub fn wait(&mut self) -> (i32, String, String) {
        let deadline = Instant::now() + FIXTURE_TIMEOUT;
        let code = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status.code().unwrap_or(-1),
                Ok(None) if Instant::now() > deadline => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break -1;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break -1,
            }
        };
        let mut stdout = self.stdout_prefix.clone();
        if let Some(mut reader) = self.stdout.take() {
            let _ = reader.read_to_string(&mut stdout);
        }
        let stderr = self
            .stderr
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        (code, stdout, stderr)
    }
}

impl Drop for CrashFixture {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
