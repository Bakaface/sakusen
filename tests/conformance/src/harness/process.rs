//! Process spawning, bounded waits and the sweep of sandbox processes.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::KILL_BIN;

/// Result of a command run through the harness. `code` is -1 when the process
/// could not start or was killed by the command timeout.
#[derive(Debug, Clone)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

pub(crate) struct RunSpec<'a> {
    pub bin: String,
    pub dir: String,
    pub stdin: Option<&'a str>,
    pub env: Vec<(String, String)>,
    pub args: Vec<String>,
}

/// Bound on waiting for output after exit, because a background child holding
/// the pipe open must not hang the test.
const OUTPUT_WAIT: Duration = Duration::from_secs(2);
const WAIT_POLL: Duration = Duration::from_millis(5);

fn read_in_background<R: Read + Send + 'static>(mut source: R) -> Arc<Mutex<(Vec<u8>, bool)>> {
    let shared = Arc::new(Mutex::new((Vec::new(), false)));
    let sink = shared.clone();
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match source.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => sink.lock().unwrap().0.extend_from_slice(&chunk[..n]),
            }
        }
        sink.lock().unwrap().1 = true;
    });
    shared
}

fn collect(buffer: &Arc<Mutex<(Vec<u8>, bool)>>, deadline: Instant) -> String {
    loop {
        {
            let guard = buffer.lock().unwrap();
            if guard.1 || Instant::now() > deadline {
                return String::from_utf8_lossy(&guard.0).into_owned();
            }
        }
        thread::sleep(WAIT_POLL);
    }
}

pub(crate) fn detach(cmd: &mut Command) {
    cmd.process_group(0);
}

pub(crate) fn run(spec: RunSpec<'_>, timeout: Duration) -> Output {
    let mut cmd = Command::new(&spec.bin);
    cmd.args(&spec.args)
        .current_dir(&spec.dir)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    detach(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Output {
                stdout: String::new(),
                stderr: format!("harness: {e}"),
                code: -1,
            };
        }
    };
    if let (Some(text), Some(mut pipe)) = (spec.stdin, child.stdin.take()) {
        let text = text.to_string();
        thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let stdout = read_in_background(child.stdout.take().expect("stdout piped"));
    let stderr = read_in_background(child.stderr.take().expect("stderr piped"));

    let deadline = Instant::now() + timeout;
    let code = wait_with_deadline(&mut child, deadline);
    let output_deadline = Instant::now() + OUTPUT_WAIT;
    let mut out = Output {
        stdout: collect(&stdout, output_deadline),
        stderr: collect(&stderr, output_deadline),
        code: code.unwrap_or(-1),
    };
    if code.is_none() {
        out.stderr
            .push_str(&format!("\nharness: command timed out after {timeout:?}"));
    }
    out
}

fn wait_with_deadline(child: &mut Child, deadline: Instant) -> Option<i32> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.code().unwrap_or(-1)),
            Ok(None) => {}
            Err(_) => return Some(-1),
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(WAIT_POLL);
    }
}

/// Returns `pid command` lines of the processes whose command line mentions
/// any pattern, excluding this process.
pub(crate) fn matching_processes(patterns: &[&str]) -> Vec<(u32, String)> {
    let Ok(out) = Command::new("/bin/ps")
        .args(["-axww", "-o", "pid=,command="])
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let own = std::process::id();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| patterns.iter().any(|p| line.contains(p)))
        .filter_map(|line| {
            let line = line.trim_start();
            let (pid, command) = line.split_once(char::is_whitespace)?;
            let pid: u32 = pid.parse().ok()?;
            (pid != own).then(|| (pid, command.trim_start().to_string()))
        })
        .collect()
}

/// SIGKILLs everything mentioning a pattern. A second pass catches children
/// spawned while the first was killing.
pub fn sweep(patterns: &[&str]) {
    for _ in 0..2 {
        let pids: Vec<String> = matching_processes(patterns)
            .into_iter()
            .map(|(pid, _)| pid.to_string())
            .collect();
        if !pids.is_empty() {
            let _ = Command::new(KILL_BIN)
                .arg("-9")
                .args(&pids)
                .env_clear()
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        thread::sleep(Duration::from_millis(50));
    }
}
