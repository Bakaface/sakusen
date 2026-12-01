//! Headless agent spawns: `sh -c <command>` in its own process group, with
//! standard output streamed line by line, both streams saved raw, and the
//! last 50 output lines kept as the result fallback. A tick supervisor
//! owns the idle timer and the deadline on monotonic time, so a machine
//! sleep never counts as idle or elapsed time.

use crate::process::{reap_group, signal_group, stop_group};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime};
use std::process::Stdio;
use std::time::Duration;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Lines of standard output kept for the result fallback.
pub const TAIL_LINES: usize = 50;

/// One headless spawn.
#[derive(Debug, Clone)]
pub struct Spawn {
    pub command: String,
    /// Where the agent starts: the checkout root or its workdir.
    pub cwd: PathBuf,
    /// Variables added on top of the daemon's environment.
    pub env: BTreeMap<String, String>,
    /// Raw capture of both streams, truncated at spawn.
    pub raw_output: PathBuf,
    pub timeout: Duration,
    /// Stops the agent after this long without activity; zero disables it.
    pub idle_timeout: Duration,
    /// Files whose growth counts as activity: the result file and the raw
    /// event stream.
    pub activity_files: Vec<PathBuf>,
    /// The raw event stream and the result file: once the stream holds a
    /// result event and the result file is written, the turn is over.
    pub reported: Option<(PathBuf, PathBuf)>,
    /// The agent's result file: one written during this spawn with
    /// non-blank content turns an idle timeout into
    /// `Outcome::IdleWithResult`.
    pub result_file: Option<PathBuf>,
}

/// How long output may keep draining after the leader exits.
const DRAIN_CAP: Duration = Duration::from_secs(5);

/// How often the supervisor checks its timers.
const TICK: Duration = Duration::from_millis(500);

/// How far wall time may outrun monotonic time, or how long one tick gap
/// may be, before it counts as a machine sleep.
const SLEEP_JUMP: Duration = Duration::from_secs(60);

/// What a spawn reports while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The agent started: its leader and process group.
    Started { pid: u32, pgid: u32 },
    /// A non-blank standard output line, trailing spaces and tabs trimmed.
    Line(String),
    /// A machine sleep was detected; the idle timer restarted.
    ClockJump(Duration),
    /// No activity for the idle timeout; the agent is being stopped.
    Idle(Duration),
}

/// How a spawn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The command exited; `code` is `-1` when a signal ended it.
    Exited { code: i32, tail: Vec<String> },
    /// The timeout expired and the group was stopped.
    TimedOut,
    /// The idle timeout expired and the group was stopped.
    IdleTimedOut,
    /// The idle timeout expired after the agent wrote a non-blank result
    /// file during this spawn; the group was stopped and the turn counts as
    /// a clean exit.
    IdleWithResult,
    /// The run was cancelled and the group was stopped.
    Cancelled,
    /// The agent reported its result but did not exit; it was stopped and
    /// the turn counts as a clean exit.
    Reported,
}

/// One clock sample: wall time runs through a sleep, monotonic time does
/// not (`Reading`).
#[derive(Debug, Clone, Copy)]
pub struct Reading {
    wall: SystemTime,
    mono: Instant,
}

impl Reading {
    pub fn now() -> Reading {
        Reading { wall: SystemTime::now(), mono: Instant::now() }
    }

    /// The monotonic part, which durations are measured on.
    pub fn mono(&self) -> Instant {
        self.mono
    }
}

/// The sleep between two readings, if any.
pub fn clock_jump(prev: Reading, now: Reading) -> Option<Duration> {
    let mono = now.mono.saturating_duration_since(prev.mono);
    let wall = now.wall.duration_since(prev.wall).unwrap_or_default();
    let ahead = wall.saturating_sub(mono);
    if ahead > SLEEP_JUMP {
        Some(ahead)
    } else if mono > SLEEP_JUMP {
        Some(mono)
    } else {
        None
    }
}

/// Why the supervisor stopped the agent.
enum Expired {
    Deadline,
    Idle,
}

/// The idle timer and the deadline, both on monotonic time.
struct Supervisor {
    idle_timeout: Duration,
    /// `None` when the timeout is beyond what an `Instant` holds.
    deadline: Option<Instant>,
    last_activity: Instant,
    prev: Reading,
    seen_activity: u64,
    file_sizes: Vec<u64>,
}

impl Supervisor {
    /// One tick: returns a detected jump and whether a timer expired.
    fn tick(&mut self, now: Reading, activity: u64, sizes: Vec<u64>) -> (Option<Duration>, Option<Expired>) {
        let grew = sizes.iter().zip(&self.file_sizes).any(|(n, o)| n > o);
        self.file_sizes = sizes;
        if activity != self.seen_activity || grew {
            self.seen_activity = activity;
            self.last_activity = now.mono;
        }
        let jump = clock_jump(self.prev, now);
        let gap = now.mono.saturating_duration_since(self.prev.mono);
        self.prev = now;
        if jump.is_some() {
            self.last_activity = now.mono;
        }
        if gap > SLEEP_JUMP {
            self.deadline = self.deadline.and_then(|d| d.checked_add(gap));
        }
        let expired = if self.deadline.is_some_and(|d| now.mono >= d) {
            Some(Expired::Deadline)
        } else if !self.idle_timeout.is_zero()
            && now.mono.saturating_duration_since(self.last_activity) >= self.idle_timeout
        {
            Some(Expired::Idle)
        } else {
            None
        };
        (jump, expired)
    }
}

/// Whether a raw event stream holds a `"type":"result"` event.
async fn has_result_event(path: &std::path::Path) -> bool {
    let Ok(bytes) = tokio::fs::read(path).await else { return false };
    bytes.split(|b| *b == b'\n').any(|line| {
        serde_json::from_slice::<serde_json::Value>(line)
            .ok()
            .is_some_and(|v| v.get("type").and_then(serde_json::Value::as_str) == Some("result"))
    })
}

/// Whether the agent has reported its turn: a result event in the raw
/// stream and a non-empty result file. Checked only when either grew.
struct ReportWatch {
    files: (PathBuf, PathBuf),
    sizes: (u64, u64),
}

impl ReportWatch {
    async fn reported(&mut self) -> bool {
        let size = |p: &PathBuf| {
            let p = p.clone();
            async move { tokio::fs::metadata(&p).await.map(|m| m.len()).unwrap_or(0) }
        };
        let now = (size(&self.files.0).await, size(&self.files.1).await);
        if now == self.sizes {
            return false;
        }
        self.sizes = now;
        now.0 > 0 && now.1 > 0 && has_result_event(&self.files.0).await
    }
}

async fn file_sizes(files: &[PathBuf]) -> Vec<u64> {
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        out.push(tokio::fs::metadata(f).await.map(|m| m.len()).unwrap_or(0));
    }
    out
}

/// A file's modified time and length, or `None` when it cannot be read.
async fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Whether `path` changed since `before` and now holds non-blank text.
async fn wrote_result(path: &Path, before: Option<(SystemTime, u64)>) -> bool {
    let Some(now) = file_stamp(path).await else { return false };
    if Some(now) == before {
        return false;
    }
    tokio::fs::read_to_string(path).await.is_ok_and(|s| !s.trim().is_empty())
}

/// Runs a headless agent, reporting output lines and supervision events
/// on `events`.
pub async fn run(spawn: Spawn, events: mpsc::Sender<Event>, cancel: CancellationToken) -> Result<Outcome, String> {
    let mut raw = File::create(&spawn.raw_output)
        .await
        .map_err(|e| format!("failed to create output file: {e}"))?;
    // A snapshot, not a start time: coarse filesystem clocks can stamp an
    // early write before the spawn started.
    let result_before = match &spawn.result_file {
        Some(p) => file_stamp(p).await,
        None => None,
    };
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(&spawn.command)
        .current_dir(&spawn.cwd)
        .envs(&spawn.env)
        // Only the exact key is removed.
        .env_remove("CLAUDECODE")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to start agent: {e}"))?;
    let group = child.id().and_then(signal_group);
    if let Some(pid) = child.id() {
        // The agent leads its own group.
        let _sent = events.send(Event::Started { pid, pgid: pid }).await;
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // Closes the pipes once the drain cap after the leader's exit passes.
    let drain_stop = CancellationToken::new();
    let stop_stdout = drain_stop.clone();
    let stop_stderr = drain_stop.clone();
    let (raw_tx, mut raw_rx) = mpsc::channel::<Vec<u8>>(64);
    let stderr_raw = raw_tx.clone();
    // Bumped on every stdout line and stderr write.
    let activity = AtomicU64::new(0);
    let activity = &activity;
    let lines = events.clone();

    let read_stdout = async move {
        let mut tail: VecDeque<String> = VecDeque::with_capacity(TAIL_LINES);
        let Some(stdout) = stdout else { return tail };
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let read = tokio::select! {
                read = reader.read_until(b'\n', &mut buf) => read,
                () = stop_stdout.cancelled() => break,
            };
            match read {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            activity.fetch_add(1, Ordering::Relaxed);
            let _sent = raw_tx.send(buf.clone()).await;
            let text = String::from_utf8_lossy(&buf);
            let line = text.trim_end_matches(['\n', '\r']).to_owned();
            if tail.len() == TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line.clone());
            let trimmed = line.trim_end_matches([' ', '\t']);
            if !trimmed.is_empty() {
                let _sent = lines.send(Event::Line(trimmed.to_owned())).await;
            }
        }
        tail
    };
    let read_stderr = async move {
        let Some(mut stderr) = stderr else { return };
        let mut chunk = vec![0u8; 8192];
        loop {
            let read = tokio::select! {
                read = stderr.read(&mut chunk) => read,
                () = stop_stderr.cancelled() => break,
            };
            match read {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    activity.fetch_add(1, Ordering::Relaxed);
                    let _sent = stderr_raw.send(chunk.get(..n).unwrap_or_default().to_vec()).await;
                }
            }
        }
    };
    let write_raw = async {
        while let Some(bytes) = raw_rx.recv().await {
            if raw.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _flushed = raw.flush().await;
    };

    let finished = {
        let io = async {
            let (tail, (), ()) = tokio::join!(read_stdout, read_stderr, write_raw);
            tail
        };
        let start = Reading::now();
        let mut sup = Supervisor {
            idle_timeout: spawn.idle_timeout,
            deadline: start.mono.checked_add(spawn.timeout),
            last_activity: start.mono,
            prev: start,
            seen_activity: 0,
            file_sizes: file_sizes(&spawn.activity_files).await,
        };
        let mut watch = spawn
            .reported
            .clone()
            .map(|files| ReportWatch { files, sizes: (0, 0) });
        let supervise = async {
            let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticks.tick().await;
                let sizes = file_sizes(&spawn.activity_files).await;
                let (jump, expired) = sup.tick(Reading::now(), activity.load(Ordering::Relaxed), sizes);
                if let Some(d) = jump {
                    let _sent = events.send(Event::ClockJump(d)).await;
                }
                match expired {
                    None => {}
                    Some(Expired::Idle) => {
                        let _sent = events.send(Event::Idle(spawn.idle_timeout)).await;
                        return Outcome::IdleTimedOut;
                    }
                    Some(Expired::Deadline) => return Outcome::TimedOut,
                }
                if let Some(w) = watch.as_mut()
                    && w.reported().await
                {
                    return Outcome::Reported;
                }
            }
        };
        // Exit is recorded once the leader has exited, its group is gone
        // and its output has drained, for at most DRAIN_CAP.
        let exited = async {
            let mut io = std::pin::pin!(io);
            let mut drained = None;
            let status = tokio::select! {
                status = child.wait() => status,
                tail = &mut io => {
                    drained = Some(tail);
                    child.wait().await
                }
            };
            let reap = async {
                if let Some(group) = group {
                    reap_group(group).await;
                }
            };
            let drain = async {
                match drained {
                    Some(tail) => tail,
                    None => match tokio::time::timeout(DRAIN_CAP, &mut io).await {
                        Ok(tail) => tail,
                        Err(_) => {
                            drain_stop.cancel();
                            io.await
                        }
                    },
                }
            };
            let ((), tail) = tokio::join!(reap, drain);
            (tail, status)
        };
        tokio::select! {
            (tail, status) = exited => Ok((tail, status)),
            outcome = supervise => Err(outcome),
            () = cancel.cancelled() => Err(Outcome::Cancelled),
        }
    };
    match finished {
        Ok((tail, status)) => {
            let status = status.map_err(|e| format!("failed to wait for agent: {e}"))?;
            Ok(Outcome::Exited {
                code: status.code().unwrap_or(-1),
                tail: tail.into_iter().collect(),
            })
        }
        Err(outcome) => {
            stop_group(&mut child)
                .await
                .map_err(|e| format!("failed to stop agent: {e}"))?;
            if outcome == Outcome::IdleTimedOut
                && let Some(p) = &spawn.result_file
            {
                // A member left alive could still write the file after the check.
                if let Some(group) = group {
                    reap_group(group).await;
                }
                if wrote_result(p, result_before).await {
                    return Ok(Outcome::IdleWithResult);
                }
            }
            Ok(outcome)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn(dir: &std::path::Path, command: &str, timeout: Duration) -> Spawn {
        Spawn {
            command: command.into(),
            cwd: dir.to_path_buf(),
            env: BTreeMap::from([("X_VAR".to_owned(), "v".to_owned())]),
            raw_output: dir.join("raw.log"),
            timeout,
            idle_timeout: Duration::ZERO,
            activity_files: Vec::new(),
            reported: None,
            result_file: None,
        }
    }

    #[tokio::test]
    async fn streams_lines_and_keeps_tail() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = mpsc::channel(16);
        let out = run(
            spawn(dir.path(), "echo \"a $X_VAR  \"; echo; echo err >&2; echo b; exit 3", Duration::from_secs(10)),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(out, Outcome::Exited { code: 3, tail: vec!["a v  ".into(), "".into(), "b".into()] });
        let mut got = Vec::new();
        while let Some(event) = rx.recv().await {
            let Event::Line(l) = event else { continue };
            got.push(l);
        }
        assert_eq!(got, vec!["a v", "b"]);
        let raw = std::fs::read_to_string(dir.path().join("raw.log")).unwrap();
        assert!(raw.contains("err") && raw.contains("a v"));
    }

    #[tokio::test]
    async fn times_out() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::channel(16);
        let out = run(spawn(dir.path(), "sleep 30", Duration::from_millis(200)), tx, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(out, Outcome::TimedOut);
    }

    #[tokio::test]
    async fn idle_timeout_stops_a_silent_agent_but_not_a_chatty_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut silent = spawn(dir.path(), "sleep 30", Duration::from_secs(30));
        silent.idle_timeout = Duration::from_secs(1);
        let (tx, mut rx) = mpsc::channel(16);
        let out = run(silent, tx, CancellationToken::new()).await.unwrap();
        assert_eq!(out, Outcome::IdleTimedOut);
        assert!(matches!(rx.recv().await, Some(Event::Started { .. })));
        assert_eq!(rx.recv().await, Some(Event::Idle(Duration::from_secs(1))));

        let mut chatty = spawn(dir.path(), "for i in 1 2 3 4; do echo >&2 x; sleep 0.5; done", Duration::from_secs(30));
        chatty.idle_timeout = Duration::from_secs(1);
        let (tx, _rx) = mpsc::channel(16);
        let out = run(chatty, tx, CancellationToken::new()).await.unwrap();
        assert!(matches!(out, Outcome::Exited { code: 0, .. }));
    }

    /// A silent agent with a 1 s idle timeout whose result file is `$R`.
    fn lingering(dir: &Path, command: &str) -> Spawn {
        let mut s = spawn(dir, command, Duration::from_secs(30));
        s.idle_timeout = Duration::from_secs(1);
        let result = dir.join("result.txt");
        s.env.insert("R".into(), result.display().to_string());
        s.result_file = Some(result);
        s
    }

    async fn run_lingering(dir: &Path, command: &str) -> Outcome {
        let (tx, _rx) = mpsc::channel(16);
        run(lingering(dir, command), tx, CancellationToken::new()).await.unwrap()
    }

    #[tokio::test]
    async fn idle_after_writing_a_result_counts_as_a_clean_exit() {
        let dir = tempfile::tempdir().unwrap();
        let out = run_lingering(dir.path(), "printf 'verdict' > \"$R\"; exec sleep 30").await;
        assert_eq!(out, Outcome::IdleWithResult);
    }

    #[tokio::test]
    async fn idle_after_writing_a_blank_result_still_times_out() {
        for command in [": > \"$R\"; exec sleep 30", "printf '  \\n' > \"$R\"; exec sleep 30"] {
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(run_lingering(dir.path(), command).await, Outcome::IdleTimedOut, "{command}");
        }
    }

    #[tokio::test]
    async fn a_result_from_before_the_spawn_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("result.txt"), "old").unwrap();
        assert_eq!(run_lingering(dir.path(), "exec sleep 30").await, Outcome::IdleTimedOut);
    }

    #[tokio::test]
    async fn a_stale_result_rewritten_during_the_spawn_counts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("result.txt"), "old").unwrap();
        let out = run_lingering(dir.path(), "sleep 0.2; printf 'new verdict' > \"$R\"; exec sleep 30").await;
        assert_eq!(out, Outcome::IdleWithResult);
    }

    #[tokio::test]
    async fn a_result_written_during_the_stop_grace_counts() {
        let dir = tempfile::tempdir().unwrap();
        let command = "trap 'printf late > \"$R\"; exit 0' TERM; sleep 30 & wait";
        assert_eq!(run_lingering(dir.path(), command).await, Outcome::IdleWithResult);
    }

    #[tokio::test]
    async fn a_deadline_with_a_result_written_still_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = lingering(dir.path(), "printf 'verdict' > \"$R\"; exec sleep 30");
        s.idle_timeout = Duration::ZERO;
        s.timeout = Duration::from_secs(1);
        let (tx, _rx) = mpsc::channel(16);
        let out = run(s, tx, CancellationToken::new()).await.unwrap();
        assert_eq!(out, Outcome::TimedOut);
    }

    #[test]
    fn clock_jumps() {
        let a = Reading::now();
        let slept = Reading { wall: a.wall + Duration::from_secs(120), mono: a.mono + Duration::from_secs(1) };
        assert_eq!(clock_jump(a, slept), Some(Duration::from_secs(119)));
        let gap = Reading { wall: a.wall + Duration::from_secs(61), mono: a.mono + Duration::from_secs(61) };
        assert_eq!(clock_jump(a, gap), Some(Duration::from_secs(61)));
        let tick = Reading { wall: a.wall + TICK, mono: a.mono + TICK };
        assert_eq!(clock_jump(a, tick), None);
    }
}
