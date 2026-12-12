//! Runs the TUI under test in a pane of a private outer tmux server and observes
//! it through `capture-pane`. Tests see only what a user sees on screen.

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::time::Duration;

use regex::Regex;

use super::process::RunSpec;
use super::{H, MAX_CONSISTENTLY, Output, STOP_GRACE, setup_fail};

pub const TUI_WAIT: Duration = Duration::from_secs(20);
/// Keys written together reach the TUI as one input burst, which it can read as
/// a single multi-character key, so a chord would never fire.
const KEY_GAP: Duration = Duration::from_millis(50);

const CONFIG: &str = "set -g status off\n\
    set -g remain-on-exit on\n\
    set -g remain-on-exit-format 'Pane is dead (status #{pane_dead_status})'\n\
    set -g escape-time 0\n\
    set -g default-terminal \"xterm-256color\"\n\
    set -g history-limit 2000\n";
const CAPTURE_SPLIT: &str = "@@conformance-capture-split@@";
const VIEWER_SESSION: &str = "tui-viewer";

/// How `H::tui_with` starts the TUI. The default is 120x40 in the project
/// directory, outside tmux, waiting for the first draw.
#[derive(Debug, Clone)]
pub struct TuiOpts {
    width: u32,
    height: u32,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
    inside_tmux: bool,
    no_wait: bool,
}

impl Default for TuiOpts {
    fn default() -> Self {
        TuiOpts {
            width: 120,
            height: 40,
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            inside_tmux: false,
            no_wait: false,
        }
    }
}

impl TuiOpts {
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Arguments after `sakusen tui`.
    pub fn args(mut self, args: &[&str]) -> Self {
        self.args = args.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn cwd(mut self, dir: impl AsRef<Path>) -> Self {
        self.cwd = Some(dir.as_ref().to_string_lossy().into_owned());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Sets `$TMUX` for the TUI and attaches a client to the sandbox's inner
    /// server, parked on the session `tui-viewer`, so `switch-client` has a
    /// client to move. That session shows up in `h.tmux_sessions()`; read where
    /// the client went with `h.tmux(&["list-clients", "-F", "#{client_session}"])`.
    pub fn inside_tmux(mut self) -> Self {
        self.inside_tmux = true;
        self
    }

    /// Returns without waiting for a first draw, for a TUI that may never draw.
    pub fn no_wait(mut self) -> Self {
        self.no_wait = true;
        self
    }
}

/// One atomic capture of the pane.
#[derive(Debug, Clone)]
pub struct Screen {
    lines: Vec<String>,
    styled: String,
}

impl Screen {
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// One entry per pane row, with trailing spaces trimmed.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Substring match that treats any run of whitespace, including a line
    /// wrap, as one space.
    pub fn contains(&self, needle: &str) -> bool {
        squash(&self.text()).contains(&squash(needle))
    }

    /// The same frame with its SGR colour and style sequences.
    pub fn styled(&self) -> &str {
        &self.styled
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A TUI started by `H::tui`, alive until the sandbox is torn down.
pub struct Tui<'a> {
    h: &'a H,
    target: String,
    width: u32,
    height: u32,
}

impl H {
    /// Starts the TUI at 120x40 in the project and waits for the first draw.
    pub fn tui(&self) -> Tui<'_> {
        self.tui_with(TuiOpts::default())
    }

    pub fn tui_with(&self, opts: TuiOpts) -> Tui<'_> {
        self.write_at(&format!("{}/tui.tmux.conf", self.root), CONFIG);
        let n = self.tuis.fetch_add(1, Ordering::SeqCst) + 1;
        let session = format!("tui{n}");
        let size = (opts.width.to_string(), opts.height.to_string());
        let cwd = opts.cwd.clone().unwrap_or_else(|| self.project_dir.clone());

        let mut command = vec!["/usr/bin/env".to_string()];
        if opts.inside_tmux {
            let value = self.start_tui_viewer(&size);
            command.push(format!("TMUX={value}"));
        } else {
            command.extend(["-u".to_string(), "TMUX".to_string()]);
        }
        command.extend(opts.env.iter().map(|(k, v)| format!("{k}={v}")));
        command.push(self.sakusen.clone());
        command.push("tui".to_string());
        command.extend(opts.args.iter().cloned());

        self.start_tui_session(&session, &size, &cwd, &command);
        let tui = Tui {
            h: self,
            target: format!("={session}:0.0"),
            width: opts.width,
            height: opts.height,
        };
        if !opts.no_wait {
            tui.wait("first draw", |s| !s.text().trim().is_empty());
        }
        tui
    }

    fn start_tui_session(
        &self,
        session: &str,
        (width, height): &(String, String),
        cwd: &str,
        command: &[String],
    ) {
        let mut args = vec![
            "new-session",
            "-d",
            "-s",
            session,
            "-x",
            width,
            "-y",
            height,
            "-c",
            cwd,
            "--",
        ];
        args.extend(command.iter().map(String::as_str));
        let out = self.tui_tmux(&args);
        if out.code != 0 {
            setup_fail(&format!("start TUI pane: {}", out.stderr));
        }
    }

    /// Runs tmux against the outer server holding the TUI panes.
    pub(crate) fn tui_tmux(&self, args: &[&str]) -> Output {
        let mut all = vec![
            "-L".to_string(),
            format!("{}-tui", self.tmux_socket),
            "-f".to_string(),
            format!("{}/tui.tmux.conf", self.root),
        ];
        all.extend(args.iter().map(|s| s.to_string()));
        self.spec_output(RunSpec {
            bin: self.real_tmux.clone(),
            dir: self.project_dir.clone(),
            stdin: None,
            env: self.env_with(&[]),
            args: all,
        })
    }

    /// Returns the `$TMUX` value of the inner server, with a client attached.
    fn start_tui_viewer(&self, size: &(String, String)) -> String {
        let target = format!("={VIEWER_SESSION}");
        if self.tmux(&["has-session", "-t", &target]).code != 0 {
            let out = self.tmux(&[
                "new-session",
                "-d",
                "-s",
                VIEWER_SESSION,
                "-x",
                &size.0,
                "-y",
                &size.1,
            ]);
            if out.code != 0 {
                setup_fail(&format!("start viewer session: {}", out.stderr));
            }
            let attach = [
                format!("{}/tmux", self.bin_dir),
                "attach-session".to_string(),
                "-t".to_string(),
                target.clone(),
            ];
            self.start_tui_session("viewer", size, &self.project_dir, &attach);
            let attached = self.poll(TUI_WAIT, || {
                !self
                    .tmux(&["list-clients", "-F", "#{client_session}"])
                    .stdout
                    .trim()
                    .is_empty()
            });
            if !attached {
                setup_fail("viewer client did not attach to the inner server");
            }
        }
        let out = self.tmux(&[
            "display-message",
            "-p",
            "-t",
            &target,
            "#{socket_path},#{pid},0",
        ]);
        if out.code != 0 {
            setup_fail(&format!("read inner server identity: {}", out.stderr));
        }
        out.stdout.trim().to_string()
    }

    /// Writes an executable script for `TuiOpts::env("EDITOR", path)`. The file
    /// to edit is `$1`.
    pub fn fake_editor(&self, body: &str) -> String {
        let n = self.editors.fetch_add(1, Ordering::SeqCst) + 1;
        let path = format!("{}/fake-editor-{n}", self.root);
        self.link_shared_script(&path, &format!("#!/bin/bash\n{body}"));
        path
    }

    /// Returns what the clipboard shims last received, or `""`.
    pub fn clipboard(&self) -> String {
        std::fs::read_to_string(format!("{}/clipboard", self.root)).unwrap_or_default()
    }

    pub(crate) fn kill_tui_server(&self) {
        if self.tuis.load(Ordering::SeqCst) == 0 {
            return;
        }
        let _ = self.tui_tmux(&["kill-server"]);
        if !self.poll(STOP_GRACE, || self.tui_tmux(&["list-sessions"]).code != 0) {
            self.cleanup_error("TUI tmux server survived kill-server".to_string());
        }
    }
}

impl Tui<'_> {
    /// Sends tmux key names such as `Enter`, `Escape`, `BTab`, `C-h`, `M-b`.
    pub fn keys(&self, keys: &[&str]) {
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                self.h.poll(KEY_GAP, || false);
            }
            self.send(&["send-keys", "-t", &self.target, "--", key]);
        }
    }

    /// Types `text` literally.
    pub fn text(&self, text: &str) {
        self.send(&["send-keys", "-t", &self.target, "-l", "--", text]);
    }

    fn send(&self, args: &[&str]) {
        let out = self.h.tui_tmux(args);
        if out.code != 0 {
            self.fail(format!("{args:?}: {}", out.stderr), self.capture());
        }
    }

    fn capture(&self) -> Option<Screen> {
        let t = self.target.as_str();
        let out = self.h.tui_tmux(&[
            "capture-pane",
            "-p",
            "-t",
            t,
            ";",
            "display-message",
            "-p",
            CAPTURE_SPLIT,
            ";",
            "capture-pane",
            "-e",
            "-p",
            "-t",
            t,
        ]);
        if out.code != 0 {
            return None;
        }
        let (plain, styled) = out.stdout.split_once(&format!("{CAPTURE_SPLIT}\n"))?;
        Some(Screen {
            lines: plain
                .lines()
                .map(|line| line.trim_end_matches(' ').to_string())
                .collect(),
            styled: styled.to_string(),
        })
    }

    fn fail(&self, what: String, last: Option<Screen>) -> ! {
        let screen = last.map_or_else(|| "(no capture)".to_string(), |s| s.text());
        self.h.fatal(format!("tui: {what}\nlast screen:\n{screen}"))
    }

    /// Returns the first settled screen meeting `cond`. A screen is settled
    /// when it matches the previous capture, so a frame tmux caught mid-paint
    /// never satisfies a wait and callers can assert on the whole screen.
    /// Braille spinner cells are ignored when comparing, so an assertion must
    /// not depend on which spinner frame is showing.
    fn wait(&self, what: &str, mut cond: impl FnMut(&Screen) -> bool) -> Screen {
        let mut last: Option<Screen> = None;
        let reached = self.h.poll(TUI_WAIT, || {
            let Some(screen) = self.capture() else {
                return false;
            };
            let settled = last.as_ref().is_some_and(|prev| same_but_spinners(&prev.lines, &screen.lines));
            let met = settled && cond(&screen);
            last = Some(screen);
            met
        });
        match (reached, last) {
            (true, Some(screen)) => screen,
            (_, last) => self.fail(format!("{what}: timed out after {TUI_WAIT:?}"), last),
        }
    }

    pub fn screen(&self) -> Screen {
        match self.capture() {
            Some(screen) => screen,
            None => self.fail("capture-pane failed".to_string(), None),
        }
    }

    /// Waits for `s` to appear, tolerating re-wrapped whitespace.
    pub fn wait_for(&self, s: &str) -> Screen {
        self.wait(&format!("wait_for({s:?})"), |screen| screen.contains(s))
    }

    pub fn wait_for_re(&self, re: &str) -> Screen {
        let pattern = Regex::new(re).unwrap_or_else(|e| setup_fail(&format!("regex {re:?}: {e}")));
        self.wait(&format!("wait_for_re({re:?})"), |screen| {
            pattern.is_match(&screen.text())
        })
    }

    pub fn wait_gone(&self, s: &str) -> Screen {
        self.wait(&format!("wait_gone({s:?})"), |screen| !screen.contains(s))
    }

    pub fn wait_until(&self, what: &str, cond: impl FnMut(&Screen) -> bool) -> Screen {
        self.wait(&format!("wait_until({what})"), cond)
    }

    /// Requires `cond` to hold on every capture for `d`, at most 2 s.
    pub fn consistently(&self, what: &str, d: Duration, mut cond: impl FnMut(&Screen) -> bool) {
        if d > MAX_CONSISTENTLY {
            setup_fail(&format!(
                "consistently({what}): {d:?} exceeds the {MAX_CONSISTENTLY:?} limit"
            ));
        }
        let mut last = None;
        let broke = self.h.poll(d, || {
            let Some(screen) = self.capture() else {
                return true;
            };
            let held = cond(&screen);
            last = Some(screen);
            !held
        });
        if broke {
            self.fail(
                format!("consistently({what}): condition became false"),
                last,
            );
        }
    }

    /// Waits for the TUI process to end and returns the screen it left, ending
    /// with tmux's `Pane is dead (status N)` line.
    pub fn wait_exited(&self) -> Screen {
        self.wait("wait_exited", |_| {
            let out = self
                .h
                .tui_tmux(&["list-panes", "-t", &self.target, "-F", "#{pane_dead}"]);
            out.code == 0 && out.stdout.trim() == "1"
        });
        // The frame the wait saw predates the exit it detected.
        self.screen()
    }

    /// Compares the normalized screen with `goldens/tui/<W>x<H>/<name>.txt`.
    pub fn golden(&self, name: &str) {
        let body = normalize_layout(self.h, &self.screen().text());
        self.h.golden(
            &format!("tui/{}x{}/{name}.txt", self.width, self.height),
            &body,
        );
    }
}

/// Equal lines once braille spinner frames and block sparkline levels are
/// ignored, so an animated spinner or a sparkline changing level does not
/// keep a screen from settling. A sparkline gaining a cell still differs.
fn same_but_spinners(a: &[String], b: &[String]) -> bool {
    let mask = |c: char| {
        if ('\u{2800}'..='\u{28FF}').contains(&c) {
            '\u{2800}'
        } else if ('\u{2581}'..='\u{2588}').contains(&c) {
            '\u{2581}'
        } else {
            c
        }
    };
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.chars().map(mask).eq(y.chars().map(mask)))
}

/// Masks per-run text. A masked value can change a line's padding, so lines
/// holding one get their runs of spaces collapsed. Dates without a year are
/// masked too: they render in the local timezone. A spinner frame becomes `●`,
/// the static running glyph, which is one cell wide like the frame, so it
/// keeps the line's padding. An Activity sparkline is removed as a masked
/// value, so a row with samples and one without normalize alike.
fn normalize_layout(h: &H, text: &str) -> String {
    static PATTERNS: OnceLock<(Regex, Regex, Regex, Regex)> = OnceLock::new();
    let (spinner, clock, short_date, spaces) = PATTERNS.get_or_init(|| {
        (
            Regex::new("[\u{2800}-\u{28FF}]").expect("valid spinner regex"),
            Regex::new(r"\b\d{2}:\d{2}:\d{2}\b").expect("valid clock regex"),
            Regex::new(r"\b\d{2}-\d{2} \d{2}:\d{2}\b").expect("valid short date regex"),
            Regex::new(" {2,}").expect("valid spaces regex"),
        )
    });
    let mut out = String::new();
    for line in text.lines() {
        let line = spinner.replace_all(line, "●");
        let masked = h.normalize(&strip_sparklines(&line));
        let masked = clock.replace_all(&masked, "<CLOCK>");
        let masked = short_date.replace_all(&masked, "<DATE>");
        let body = if masked == line {
            masked.into_owned()
        } else {
            spaces.replace_all(&masked, "  ").into_owned()
        };
        out.push_str(&body);
        out.push('\n');
    }
    out
}

/// `line` without its Activity sparklines: runs of block glyphs right-aligned
/// in an 8-cell column after a separating space, so a run of `n` glyphs has at
/// least `9 - n` spaces before it. A text cursor `█` after other text stays.
fn strip_sparklines(line: &str) -> String {
    static SPARK: OnceLock<Regex> = OnceLock::new();
    let spark = SPARK.get_or_init(|| Regex::new("[\u{2581}-\u{2588}]{1,8}").expect("valid sparkline regex"));
    let mut out = String::new();
    let mut last = 0;
    for m in spark.find_iter(line) {
        let before = line.get(..m.start()).unwrap_or_default();
        let spaces = before.len() - before.trim_end_matches(' ').len();
        let glyphs = m.as_str().chars().count();
        let after = line.get(m.end()..).unwrap_or_default();
        if spaces + glyphs >= 9 && after.chars().next().is_none_or(|c| c == ' ') {
            out.push_str(line.get(last..m.start()).unwrap_or_default());
            last = m.end();
        }
    }
    out.push_str(line.get(last..).unwrap_or_default());
    out
}
