//! The log screen: a task's log
//! in a bordered viewport, polled once a second, in follow or normal mode.

use crate::chrome::{self, Hint, hint};
use crate::help::Group;
use crate::style;
use proto::task::TaskInfo;
use ratatui::text::{Line, Span};

/// Footer lines below the viewport.
const FOOTER: usize = 3;
/// The title bar, the blank line and the gap before the viewport.
const HEADER_BASE: usize = 3;

/// Follow-mode hints.
const FOLLOW_HINTS: &[Hint] = &[
    hint("esc", "normal mode", 0),
    hint("q", "back to list", 0),
    hint("ctrl+c", "stop", 1),
    hint("t", "tmux attach", 1),
    hint("e", "open log", 1),
    hint("ctrl+h", "help", 0),
];

/// Normal-mode hints; the stop key works but is not hinted.
const NORMAL_HINTS: &[Hint] = &[
    hint("gg", "top", 3),
    hint("G", "bottom", 3),
    hint("j", "down", 2),
    hint("k", "up", 2),
    hint("ctrl+d", "half down", 4),
    hint("ctrl+u", "half up", 4),
    hint("enter", "follow", 1),
    hint("t", "tmux attach", 1),
    hint("e", "open log", 1),
    hint("esc/q", "back", 0),
    hint("ctrl+h", "help", 0),
];

/// The help overlay's groups.
const HELP_NAVIGATION: &[(&str, &str)] = &[
    ("gg", "top"),
    ("G", "bottom"),
    ("k", "up"),
    ("j", "down"),
    ("ctrl+u", "half up"),
    ("ctrl+d", "half down"),
];
const HELP_ACTIONS: &[(&str, &str)] = &[
    ("enter", "follow"),
    ("esc", "normal mode"),
    ("t", "tmux attach"),
    ("e", "open log"),
    ("ctrl+c", "stop"),
];
const HELP_GENERAL: &[(&str, &str)] = &[("esc/q", "back"), ("ctrl+h", "help")];
pub(crate) const HELP_GROUPS: &[Group] =
    &[("Navigation", HELP_NAVIGATION), ("Actions", HELP_ACTIONS), ("General", HELP_GENERAL)];

/// What a key on the log screen asks the app to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LogAction {
    None,
    /// Back to the task list.
    Back,
    /// Ask to stop the task.
    Stop,
    /// Attach to the task's tmux session.
    Attach,
    /// Open the log file in `$EDITOR`.
    EditLog,
}

pub(crate) struct LogView {
    pub(crate) task: TaskInfo,
    /// Cleaned log lines held since the screen opened.
    lines: Vec<String>,
    /// First line shown in the viewport.
    top: usize,
    pub(crate) follow: bool,
    pending_g: bool,
    /// The first response for this task is outstanding.
    loading: bool,
    pub(crate) show_help: bool,
    /// The offset of the next request: the daemon's last reported total.
    stream_offset: i64,
}

impl LogView {
    pub(crate) fn new(task: TaskInfo) -> LogView {
        LogView {
            task,
            lines: Vec::new(),
            top: 0,
            follow: true,
            pending_g: false,
            loading: true,
            show_help: false,
            stream_offset: 0,
        }
    }

    /// Reopens the screen, for the same task or another.
    /// Another task's lines are dropped; the same task's are kept until the
    /// full reload replaces them. Either way the screen opens in follow
    /// mode and the next request is a full load.
    pub(crate) fn reopen(&mut self, task: TaskInfo) {
        if self.task.id != task.id {
            self.lines.clear();
            self.top = 0;
            self.loading = true;
        }
        self.task = task;
        self.follow = true;
        self.pending_g = false;
        self.show_help = false;
        self.stream_offset = 0;
    }

    /// The next request: the task and the offset to fetch from.
    pub(crate) fn next_request(&self) -> (i64, i64) {
        (self.task.id, self.stream_offset)
    }

    /// A response to `next_request`. A response for another
    /// task is dropped. Offset 0 replaces the held lines unless the count
    /// is unchanged; a positive offset appends.
    pub(crate) fn apply(&mut self, task_id: i64, offset: i64, lines: Vec<String>, total: i64, rows: usize) {
        if task_id != self.task.id {
            return;
        }
        self.loading = false;
        let changed = if offset > 0 {
            let any = !lines.is_empty();
            self.lines.extend(lines.iter().map(|l| clean(l)));
            any
        } else if lines.len() != self.lines.len() {
            self.lines = lines.iter().map(|l| clean(l)).collect();
            true
        } else {
            false
        };
        self.stream_offset = total;
        if changed && self.follow {
            self.top = self.max_top(rows);
        }
        self.top = self.top.min(self.max_top(rows));
    }

    fn max_top(&self, rows: usize) -> usize {
        self.lines.len().saturating_sub(rows)
    }

    /// The task's title, or its input when the title is empty.
    fn title_text(&self) -> String {
        let title = if self.task.title.is_empty() { &self.task.input } else { &self.task.title };
        format!("#{} {title}", self.task.id)
    }

    fn title_rows(&self, width: usize) -> Vec<String> {
        crate::wrap::wrap(&format!("  {}", self.title_text()), width)
    }

    /// Viewport rows for a terminal of `width` by `height`.
    pub(crate) fn rows(&self, width: usize, height: usize) -> usize {
        let header = HEADER_BASE + self.title_rows(width.max(1)).len();
        height.saturating_sub(header + FOOTER).max(1)
    }

    /// Keys on the screen, after the confirmation prompt.
    pub(crate) fn key(&mut self, key: &str, rows: usize) -> LogAction {
        if self.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                self.show_help = false;
            }
            return LogAction::None;
        }
        // Handled before navigation: a pending `g` survives these.
        match key {
            "ctrl+h" => {
                self.show_help = true;
                return LogAction::None;
            }
            "q" => return LogAction::Back,
            "ctrl+c" => return LogAction::Stop,
            "t" => return LogAction::Attach,
            "e" => return LogAction::EditLog,
            _ => {}
        }
        if key == "g" {
            if self.pending_g {
                self.pending_g = false;
                self.follow = false;
                self.top = 0;
            } else {
                self.pending_g = true;
            }
            return LogAction::None;
        }
        self.pending_g = false;
        let max = self.max_top(rows);
        let half = (rows / 2).max(1);
        match key {
            "G" => {
                self.follow = false;
                self.top = max;
            }
            "j" | "down" => {
                self.follow = false;
                self.top = (self.top + 1).min(max);
            }
            "k" | "up" => {
                self.follow = false;
                self.top = self.top.saturating_sub(1);
            }
            "ctrl+d" | "pgdown" => {
                self.follow = false;
                self.top = (self.top + half).min(max);
            }
            "ctrl+u" | "pgup" => {
                self.follow = false;
                self.top = self.top.saturating_sub(half);
            }
            "enter" => {
                self.follow = true;
                self.top = max;
            }
            "esc" => {
                if self.follow {
                    self.follow = false;
                } else {
                    return LogAction::Back;
                }
            }
            _ => {}
        }
        LogAction::None
    }

    /// The screen's lines under `header`.
    pub(crate) fn render(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        if width == 0 || height == 0 {
            return vec![header, Line::raw("  Loading...")];
        }
        let mut out = vec![header, Line::raw("")];
        let sub = style::strong();
        out.extend(self.title_rows(width).into_iter().map(|r| Line::styled(r, sub)));
        if self.loading && self.lines.is_empty() {
            out.push(Line::raw("  Loading logs..."));
        } else {
            out.extend(self.viewport(width, height));
        }
        out.push(self.footer(width));
        out
    }

    /// The bordered viewport: lines clipped to the width less four
    /// columns, padded to the viewport height.
    fn viewport(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let rows = self.rows(width, height);
        let inner = width.saturating_sub(4);
        let border = style::faint();
        let top = self.top.min(self.max_top(rows));
        let mut out = vec![Line::styled(format!("╭{}╮", "─".repeat(width.saturating_sub(2))), border)];
        for i in 0..rows {
            let text = self.lines.get(top + i).map(String::as_str).unwrap_or_default();
            let clipped: String = text.chars().take(inner).collect();
            let pad = inner.saturating_sub(clipped.chars().count());
            out.push(Line::from(vec![
                Span::styled("│ ", border),
                Span::raw(format!("{clipped}{}", " ".repeat(pad))),
                Span::styled(" │", border),
            ]));
        }
        out.push(Line::styled(format!("╰{}╯", "─".repeat(width.saturating_sub(2))), border));
        out
    }

    fn footer(&self, width: usize) -> Line<'static> {
        let (mode, mode_style, hints) = if self.follow {
            ("FOLLOW", style::accent(), FOLLOW_HINTS)
        } else {
            ("NORMAL", style::subtle(), NORMAL_HINTS)
        };
        chrome::footer_with(vec![Span::styled(mode, mode_style), Span::raw(" ")], hints, Vec::new(), width)
    }
}

/// Removes terminal control sequences from a log line for display: CSI
/// sequences, BEL-terminated OSC sequences, `ESC (` or `ESC )` designators
/// and carriage returns: the
/// matches of `\x1b\[[0-9;?]*[a-zA-Z]|\x1b\][^\x07]*\x07|\x1b[()][0-9A-B]|\r`.
pub(crate) fn clean(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c == '\r' {
            i += 1;
            continue;
        }
        if c == '\u{1b}'
            && let Some(len) = escape_len(&chars, i)
        {
            i += len;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Length of the control sequence starting at `at`, if one matches.
fn escape_len(chars: &[char], at: usize) -> Option<usize> {
    match chars.get(at + 1)? {
        '[' => {
            let mut j = at + 2;
            while let Some(c) = chars.get(j) {
                if c.is_ascii_digit() || *c == ';' || *c == '?' {
                    j += 1;
                } else if c.is_ascii_alphabetic() {
                    return Some(j + 1 - at);
                } else {
                    return None;
                }
            }
            None
        }
        ']' => {
            let end = chars.get(at + 2..)?.iter().position(|c| *c == '\u{7}')?;
            Some(end + 3)
        }
        '(' | ')' => {
            let c = chars.get(at + 2)?;
            (c.is_ascii_digit() || *c == 'A' || *c == 'B').then_some(3)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(n: usize) -> LogView {
        let mut v = LogView::new(TaskInfo { id: 1, title: "t".into(), ..TaskInfo::default() });
        v.apply(1, 0, (1..=n).map(|i| format!("l{i}")).collect(), i64::try_from(n).unwrap(), 10);
        v
    }

    fn render(v: &LogView, width: usize, height: usize) -> Vec<Line<'static>> {
        v.render(chrome::header("p", &["Logs"], Vec::new(), width), width, height)
    }

    #[test]
    fn fits_the_width_with_aligned_borders() {
        let mut v = view(50);
        v.task.title = "a long title ".repeat(20);
        for (width, height) in [(80, 24), (120, 40)] {
            for follow in [true, false] {
                v.follow = follow;
                let lines = render(&v, width, height);
                assert!(lines.len() < height);
                for line in &lines {
                    assert!(line.width() <= width);
                    if line.spans.first().is_some_and(|s| s.content == "│ ") {
                        assert_eq!(line.width(), width);
                    }
                }
                let footer: String = lines[lines.len() - 1].spans.iter().map(|s| s.content.as_ref()).collect();
                assert!(footer.contains("ctrl+h help"), "{footer}");
            }
        }
    }

    #[test]
    fn mode_badge_tokens() {
        let mut v = view(3);
        let badge = |v: &LogView| v.footer(80).spans.iter().find(|s| s.content == "FOLLOW" || s.content == "NORMAL").map(|s| (s.content.to_string(), s.style));
        assert_eq!(badge(&v), Some(("FOLLOW".into(), style::accent())));
        v.key("esc", 10);
        assert_eq!(badge(&v), Some(("NORMAL".into(), style::subtle())));
        let lines = render(&v, 80, 20);
        assert_eq!(lines[3].style, style::faint(), "viewport border");
    }

    #[test]
    fn cleans_control_sequences() {
        assert_eq!(clean("a\u{1b}[38;5;123mb\u{1b}[0mc"), "abc");
        assert_eq!(clean("osc-\u{1b}]0;title\u{7}-end"), "osc--end");
        assert_eq!(clean("set-\u{1b}(B-end"), "set--end");
        assert_eq!(clean("cr-\rret"), "cr-ret");
        assert_eq!(clean("lone \u{1b}x"), "lone \u{1b}x");
    }

    #[test]
    fn follow_jumps_and_normal_holds() {
        let mut v = view(30);
        assert_eq!(v.top, 20);
        assert_eq!(v.key("esc", 10), LogAction::None);
        assert!(!v.follow);
        v.apply(1, 30, vec!["new".into()], 31, 10);
        assert_eq!(v.top, 20);
        v.key("enter", 10);
        assert_eq!(v.top, 21);
        assert_eq!(v.key("esc", 10), LogAction::None);
        assert_eq!(v.key("esc", 10), LogAction::Back);
    }

    #[test]
    fn pending_g_survives_early_keys() {
        let mut v = view(30);
        v.key("g", 10);
        assert!(v.follow);
        assert_eq!(v.key("t", 10), LogAction::Attach);
        v.key("g", 10);
        assert_eq!((v.top, v.follow), (0, false));
        v.key("g", 10);
        v.key("k", 10);
        v.key("G", 10);
        v.key("g", 10);
        assert_eq!(v.top, 20, "k cleared the pending g");
    }

    #[test]
    fn unchanged_full_reload_and_other_task_ignored() {
        let mut v = view(5);
        v.apply(1, 0, (1..=5).map(|i| format!("x{i}")).collect(), 5, 10);
        assert_eq!(v.lines.first().map(String::as_str), Some("l1"));
        v.apply(2, 0, vec!["other".into()], 1, 10);
        assert_eq!(v.lines.len(), 5);
        v.reopen(TaskInfo { id: 2, ..TaskInfo::default() });
        assert!(v.lines.is_empty() && v.loading);
    }

    #[test]
    fn layout_counts_rows() {
        let v = view(200);
        let lines = render(&v, 200, 40);
        let rows = lines.iter().filter(|l| l.spans.first().is_some_and(|s| s.content == "│ ")).count();
        assert_eq!(rows, 33);
        assert_eq!(lines.len(), 39);
    }
}
