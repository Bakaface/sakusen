//! The log screen: a task's log
//! in a bordered viewport, polled once a second, in follow or normal mode,
//! with styled markers, a wrap toggle and `/` search.

use crate::chrome::{self, Hint, hint};
use crate::help::Group;
use crate::keys::{delete_word_backward, printable};
use crate::style;
use proto::task::TaskInfo;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// Footer lines below the viewport.
const FOOTER: usize = 3;
/// The title bar, the blank line and the gap before the viewport.
const HEADER_BASE: usize = 3;
/// The viewport's border and padding columns.
const SIDES: usize = 4;

/// Follow-mode hints.
const FOLLOW_HINTS: &[Hint] = &[
    hint("esc", "normal mode", 0),
    hint("q", "back to list", 0),
    hint("ctrl+c", "stop", 1),
    hint("t", "tmux attach", 1),
    hint("e", "open log", 1),
    hint("/", "search", 2),
    hint("w", "wrap", 2),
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
    hint("/", "search", 2),
    hint("w", "wrap", 2),
    hint("esc/q", "back", 0),
    hint("ctrl+h", "help", 0),
];

/// Normal-mode hints while search matches exist.
const MATCH_HINTS: &[Hint] = &[hint("n", "next match", 2), hint("N", "prev match", 2)];

/// The help overlay's groups.
const HELP_NAVIGATION: &[(&str, &str)] = &[
    ("gg", "top"),
    ("G", "bottom"),
    ("k", "up"),
    ("j", "down"),
    ("ctrl+u", "half up"),
    ("ctrl+d", "half down"),
    ("/", "search"),
    ("n", "next match"),
    ("N", "prev match"),
];
const HELP_ACTIONS: &[(&str, &str)] = &[
    ("enter", "follow"),
    ("esc", "normal mode"),
    ("t", "tmux attach"),
    ("e", "open log"),
    ("ctrl+c", "stop"),
    ("w", "toggle wrap"),
];
const HELP_GENERAL: &[(&str, &str)] = &[("esc/q", "back"), ("ctrl+h", "help")];
pub(crate) const HELP_GROUPS: &[Group] =
    &[("Navigation", HELP_NAVIGATION), ("Actions", HELP_ACTIONS), ("General", HELP_GENERAL)];

/// Line starts, after the timestamp, drawn as errors.
const ERROR_PREFIXES: &[&str] = &["Error", "ERROR", "error:", "error[", "Failed", "FAIL", "--- FAIL", "fatal:"];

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

/// The viewport's size: its rows and the columns inside its border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Viewport {
    pub(crate) rows: usize,
    pub(crate) inner: usize,
}

pub(crate) struct LogView {
    pub(crate) task: TaskInfo,
    /// Cleaned log lines held since the screen opened.
    lines: Vec<String>,
    /// First visual row shown in the viewport.
    top: usize,
    pub(crate) follow: bool,
    pending_g: bool,
    /// The first response for this task is outstanding.
    loading: bool,
    pub(crate) show_help: bool,
    /// The offset of the next request: the daemon's last reported total.
    stream_offset: i64,
    /// Long lines wrap instead of being clipped.
    wrap: bool,
    /// The search prompt's input while it is open.
    prompt: Option<String>,
    /// The last executed search; empty when none.
    query: String,
    /// Lines matching `query`.
    matches: Vec<usize>,
    /// Index into `matches` of the current match.
    current: usize,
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
            wrap: false,
            prompt: None,
            query: String::new(),
            matches: Vec::new(),
            current: 0,
        }
    }

    /// Reopens the screen, for the same task or another.
    /// Another task's lines are dropped; the same task's are kept until the
    /// full reload replaces them. Either way the screen opens in follow
    /// mode and the next request is a full load. Wrap stays as it was.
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
        self.prompt = None;
        self.clear_search();
    }

    /// The next request: the task and the offset to fetch from.
    pub(crate) fn next_request(&self) -> (i64, i64) {
        (self.task.id, self.stream_offset)
    }

    /// A response to `next_request`. A response for another
    /// task is dropped. Offset 0 replaces the held lines unless the count
    /// is unchanged; a positive offset appends.
    pub(crate) fn apply(&mut self, task_id: i64, offset: i64, lines: Vec<String>, total: i64, view: Viewport) {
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
        if changed && !self.query.is_empty() {
            self.find_matches();
        }
        if changed && self.follow {
            self.top = self.max_top(view);
        }
        self.top = self.top.min(self.max_top(view));
    }

    /// The source line and the text of each visual row at `inner` columns.
    fn visual_rows(&self, inner: usize) -> Vec<(usize, String)> {
        let mut out = Vec::with_capacity(self.lines.len());
        for (i, line) in self.lines.iter().enumerate() {
            if self.wrap {
                out.extend(crate::wrap::wrap(line, inner).into_iter().map(|r| (i, r)));
            } else {
                out.push((i, line.clone()));
            }
        }
        out
    }

    fn row_count(&self, inner: usize) -> usize {
        if self.wrap { self.visual_rows(inner).len() } else { self.lines.len() }
    }

    fn max_top(&self, view: Viewport) -> usize {
        self.row_count(view.inner).saturating_sub(view.rows)
    }

    /// The first visual row of source line `line`.
    fn row_of_line(&self, line: usize, inner: usize) -> usize {
        if !self.wrap {
            return line;
        }
        self.visual_rows(inner).iter().position(|(l, _)| *l >= line).unwrap_or(0)
    }

    /// The source line of visual row `row`.
    fn line_of_row(&self, row: usize, inner: usize) -> usize {
        if !self.wrap {
            return row;
        }
        self.visual_rows(inner).get(row).map_or(0, |(l, _)| *l)
    }

    /// The task's title, or its input when the title is empty.
    fn title_text(&self) -> String {
        let title = if self.task.title.is_empty() { &self.task.input } else { &self.task.title };
        format!("#{} {title}", self.task.id)
    }

    fn title_rows(&self, width: usize) -> Vec<String> {
        crate::wrap::wrap(&format!("  {}", self.title_text()), width)
    }

    /// The viewport for a terminal of `width` by `height`.
    pub(crate) fn viewport_size(&self, width: usize, height: usize) -> Viewport {
        let header = HEADER_BASE + self.title_rows(width.max(1)).len();
        Viewport { rows: height.saturating_sub(header + FOOTER).max(1), inner: width.saturating_sub(SIDES).max(1) }
    }

    // --- search ---

    fn find_matches(&mut self) {
        let query = self.query.to_lowercase();
        let current = self.matches.get(self.current).copied();
        self.matches =
            self.lines.iter().enumerate().filter(|(_, l)| l.to_lowercase().contains(&query)).map(|(i, _)| i).collect();
        self.current = current
            .and_then(|line| self.matches.iter().position(|&m| m == line))
            .unwrap_or(self.current.min(self.matches.len().saturating_sub(1)));
    }

    fn clear_search(&mut self) {
        self.query.clear();
        self.matches.clear();
        self.current = 0;
    }

    /// Runs `query` and jumps to the first match at or after the top line,
    /// wrapping round. An empty query keeps the matches there are.
    fn execute(&mut self, query: String, view: Viewport) {
        if query.is_empty() {
            return;
        }
        self.query = query;
        self.matches.clear();
        self.find_matches();
        self.follow = false;
        let from = self.line_of_row(self.top, view.inner);
        self.current = self.matches.iter().position(|&m| m >= from).unwrap_or(0);
        self.show_current(view);
    }

    fn show_current(&mut self, view: Viewport) {
        if let Some(&line) = self.matches.get(self.current) {
            self.top = self.row_of_line(line, view.inner).min(self.max_top(view));
        }
    }

    fn step_match(&mut self, forward: bool, view: Viewport) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        self.current = if forward { (self.current + 1) % n } else { (self.current + n - 1) % n };
        self.follow = false;
        self.show_current(view);
    }

    /// Keys while the search prompt is open.
    fn prompt_key(&mut self, key: &str, view: Viewport) {
        let Some(input) = self.prompt.as_mut() else { return };
        match key {
            "esc" => self.prompt = None,
            "enter" => {
                let query = std::mem::take(input);
                self.prompt = None;
                self.execute(query, view);
            }
            "backspace" | "ctrl+w" => {
                if key == "ctrl+w" {
                    *input = delete_word_backward(input);
                } else {
                    input.pop();
                }
                if input.is_empty() {
                    self.prompt = None;
                }
            }
            _ => {
                if let Some(c) = printable(key) {
                    input.push(c);
                }
            }
        }
    }

    /// Keys on the screen, after the confirmation prompt.
    pub(crate) fn key(&mut self, key: &str, view: Viewport) -> LogAction {
        if self.show_help {
            if matches!(key, "ctrl+h" | "esc" | "q") {
                self.show_help = false;
            }
            return LogAction::None;
        }
        if self.prompt.is_some() {
            self.prompt_key(key, view);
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
        let max = self.max_top(view);
        let half = (view.rows / 2).max(1);
        let top = self.top.min(max);
        match key {
            "G" => {
                self.follow = false;
                self.top = max;
            }
            "j" | "down" => {
                self.follow = false;
                self.top = (top + 1).min(max);
            }
            "k" | "up" => {
                self.follow = false;
                self.top = top.saturating_sub(1);
            }
            "ctrl+d" | "pgdown" => {
                self.follow = false;
                self.top = (top + half).min(max);
            }
            "ctrl+u" | "pgup" => {
                self.follow = false;
                self.top = top.saturating_sub(half);
            }
            "enter" => {
                self.follow = true;
                self.top = max;
            }
            "w" => {
                let line = self.line_of_row(top, view.inner);
                self.wrap = !self.wrap;
                let max = self.max_top(view);
                self.top = if self.follow { max } else { self.row_of_line(line, view.inner).min(max) };
            }
            "/" => self.prompt = Some(String::new()),
            "n" => self.step_match(true, view),
            "N" => self.step_match(false, view),
            "esc" => {
                if !self.matches.is_empty() {
                    self.clear_search();
                } else if self.follow {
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

    /// The bordered viewport: visual rows clipped to the width less four
    /// columns, padded to the viewport height.
    fn viewport(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let view = self.viewport_size(width, height);
        let border = style::faint();
        let visual = self.visual_rows(view.inner);
        let max = visual.len().saturating_sub(view.rows);
        let top = if self.follow { max } else { self.top.min(max) };
        let current = self.matches.get(self.current).copied();
        let mut out = vec![Line::styled(format!("╭{}╮", "─".repeat(width.saturating_sub(2))), border)];
        for i in 0..view.rows {
            let spans = match visual.get(top + i) {
                Some((line, text)) => {
                    let first = i + top == 0 || visual.get(top + i - 1).is_none_or(|(l, _)| l != line);
                    let source = self.lines.get(*line).map(String::as_str).unwrap_or_default();
                    let mut spans = style_row(source, text, first);
                    let patch = if current == Some(*line) {
                        Some(style::selected())
                    } else if self.matches.binary_search(line).is_ok() {
                        Some(style::search_match())
                    } else {
                        None
                    };
                    if let Some(p) = patch {
                        for span in &mut spans {
                            span.style = span.style.patch(p);
                        }
                    }
                    spans
                }
                None => Vec::new(),
            };
            let row = chrome::clip(Line::from(spans), view.inner);
            let pad = view.inner.saturating_sub(row.width());
            let mut line = vec![Span::styled("│ ", border)];
            line.extend(row.spans);
            line.push(Span::raw(" ".repeat(pad)));
            line.push(Span::styled(" │", border));
            out.push(Line::from(line));
        }
        out.push(Line::styled(format!("╰{}╯", "─".repeat(width.saturating_sub(2))), border));
        out
    }

    fn footer(&self, width: usize) -> Line<'static> {
        let count = (!self.matches.is_empty()).then(|| format!(" [{}/{}]", self.current + 1, self.matches.len()));
        if let Some(input) = &self.prompt {
            let mut spans = vec![Span::raw("  "), Span::styled(format!("/{input}█"), style::fg())];
            if let Some(c) = count {
                spans.push(Span::styled(c, style::subtle()));
            }
            return chrome::clip(Line::from(spans), width);
        }
        let (mode, mode_style) =
            if self.follow { ("FOLLOW", style::accent()) } else { ("NORMAL", style::subtle()) };
        let mut lead = vec![Span::styled(mode, mode_style), Span::raw(" ")];
        if self.wrap {
            lead.extend([Span::styled("wrap", style::subtle()), Span::raw(" ")]);
        }
        if let Some(c) = count {
            lead.extend([
                Span::styled(format!("/{}", self.query), style::fg()),
                Span::styled(c, style::subtle()),
                Span::raw(" "),
            ]);
        }
        let hints: Vec<Hint> = if self.follow {
            FOLLOW_HINTS.to_vec()
        } else {
            let mut hints = NORMAL_HINTS.to_vec();
            if !self.matches.is_empty() {
                let back = hints.iter().position(|h| h.key == "esc/q").unwrap_or(hints.len());
                hints.splice(back..back, MATCH_HINTS.iter().copied());
            }
            hints
        };
        chrome::footer_with(lead, &hints, Vec::new(), width)
    }
}

/// How the text after a log line's timestamp is drawn: step markers in
/// `strong`, errors and failed exits in `danger`, the rest in `fg`.
fn body_style(body: &str) -> Style {
    if let Some(marker) = body.strip_prefix("=== ") {
        return if failed_exit(marker) { style::danger() } else { style::strong() };
    }
    if ERROR_PREFIXES.iter().any(|p| body.starts_with(p)) {
        return style::danger();
    }
    style::fg()
}

/// `(exit=N)` with a non-zero N.
fn failed_exit(text: &str) -> bool {
    let Some(at) = text.find("(exit=") else { return false };
    let code: String = text.get(at + 6..).unwrap_or_default().chars().take_while(|c| *c != ')').collect();
    code.trim().parse::<i64>().is_ok_and(|n| n != 0)
}

/// The length of a leading `[HH:MM:SS]` stamp, if `line` has one.
fn stamp_len(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let ok = b.first() == Some(&b'[')
        && digit(1)
        && digit(2)
        && b.get(3) == Some(&b':')
        && digit(4)
        && digit(5)
        && b.get(6) == Some(&b':')
        && digit(7)
        && digit(8)
        && b.get(9) == Some(&b']');
    ok.then_some(10)
}

/// The spans of visual row `text` of log line `source`; only the first row
/// of a line carries its stamp.
fn style_row(source: &str, text: &str, first: bool) -> Vec<Span<'static>> {
    let stamp = stamp_len(source);
    let body = stamp.map_or(source, |n| source.get(n..).unwrap_or_default());
    let body_style = body_style(body.strip_prefix(' ').unwrap_or(body));
    match stamp {
        Some(n) if first && text.len() >= n && text.starts_with(source.get(..n).unwrap_or_default()) => {
            let (head, rest) = text.split_at(n);
            vec![Span::styled(head.to_owned(), style::subtle()), Span::styled(rest.to_owned(), body_style)]
        }
        _ => vec![Span::styled(text.to_owned(), body_style)],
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

    const VIEW: Viewport = Viewport { rows: 10, inner: 76 };

    fn view(n: usize) -> LogView {
        with_lines((1..=n).map(|i| format!("l{i}")).collect())
    }

    fn with_lines(lines: Vec<String>) -> LogView {
        let mut v = LogView::new(TaskInfo { id: 1, title: "t".into(), ..TaskInfo::default() });
        let n = i64::try_from(lines.len()).unwrap();
        v.apply(1, 0, lines, n, VIEW);
        v
    }

    fn keys(v: &mut LogView, keys: &[&str], view: Viewport) -> LogAction {
        let mut last = LogAction::None;
        for k in keys {
            last = v.key(k, view);
        }
        last
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    /// The text inside each bordered row.
    fn body(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .filter(|l| l.spans.first().is_some_and(|s| s.content == "│ "))
            .map(|l| text(l).trim_start_matches("│ ").trim_end_matches(" │").trim_end().to_owned())
            .collect()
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
        v.key("esc", VIEW);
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
        assert_eq!(v.key("esc", VIEW), LogAction::None);
        assert!(!v.follow);
        v.apply(1, 30, vec!["new".into()], 31, VIEW);
        assert_eq!(v.top, 20);
        v.key("enter", VIEW);
        assert_eq!(v.top, 21);
        assert_eq!(v.key("esc", VIEW), LogAction::None);
        assert_eq!(v.key("esc", VIEW), LogAction::Back);
    }

    #[test]
    fn pending_g_survives_early_keys() {
        let mut v = view(30);
        v.key("g", VIEW);
        assert!(v.follow);
        assert_eq!(v.key("t", VIEW), LogAction::Attach);
        v.key("g", VIEW);
        assert_eq!((v.top, v.follow), (0, false));
        v.key("g", VIEW);
        v.key("k", VIEW);
        v.key("G", VIEW);
        v.key("g", VIEW);
        assert_eq!(v.top, 20, "k cleared the pending g");
    }

    #[test]
    fn unchanged_full_reload_and_other_task_ignored() {
        let mut v = view(5);
        v.apply(1, 0, (1..=5).map(|i| format!("x{i}")).collect(), 5, VIEW);
        assert_eq!(v.lines.first().map(String::as_str), Some("l1"));
        v.apply(2, 0, vec!["other".into()], 1, VIEW);
        assert_eq!(v.lines.len(), 5);
        v.reopen(TaskInfo { id: 2, ..TaskInfo::default() });
        assert!(v.lines.is_empty() && v.loading);
    }

    fn span_style(line: &Line, content: &str) -> Option<Style> {
        line.spans.iter().find(|s| s.content.contains(content)).map(|s| s.style)
    }

    #[test]
    fn styles_stamps_markers_and_errors() {
        let v = with_lines(vec![
            "[12:00:01] === Step: plan (task #3) ===".into(),
            "=== Step plan finished (exit=0) ===".into(),
            "[12:00:02] === Step plan finished (exit=1) ===".into(),
            "[12:00:03] Error: boom".into(),
            "--- FAIL: TestX".into(),
            "[12:00:04] plain text".into(),
            "Warning: not styled".into(),
        ]);
        let lines = render(&v, 80, 24);
        let row = |needle: &str| lines.iter().find(|l| text(l).contains(needle)).unwrap().clone();
        let marker = row("Step: plan");
        assert_eq!(span_style(&marker, "[12:00:01]"), Some(style::subtle()));
        assert_eq!(span_style(&marker, "=== Step: plan"), Some(style::strong()));
        assert_eq!(span_style(&row("(exit=0)"), "exit=0"), Some(style::strong()), "an unstamped marker");
        assert_eq!(span_style(&row("(exit=1)"), "exit=1"), Some(style::danger()));
        assert_eq!(span_style(&row("boom"), "Error: boom"), Some(style::danger()));
        assert_eq!(span_style(&row("TestX"), "--- FAIL"), Some(style::danger()));
        assert_eq!(span_style(&row("plain text"), "plain text"), Some(style::fg()));
        assert_eq!(span_style(&row("Warning"), "Warning"), Some(style::fg()));
    }

    #[test]
    fn wrap_toggle_counts_rows_and_keeps_the_top_line() {
        let long = "x".repeat(400);
        let mut v = with_lines(vec![long.clone(), "after".into()]);
        let rows = |v: &LogView| body(&render(v, 80, 24)).iter().filter(|r| r.starts_with('x')).count();
        assert_eq!(rows(&v), 1);
        assert!(text(&v.footer(200)).contains("/ search · w wrap · ctrl+h help"));
        let view = v.viewport_size(80, 24);
        v.key("w", view);
        assert_eq!(rows(&v), 400_usize.div_ceil(view.inner));
        assert!(text(&v.footer(80)).starts_with("  FOLLOW wrap "), "{}", text(&v.footer(80)));
        v.key("w", view);
        assert_eq!(rows(&v), 1);

        let mut v = with_lines((0..60).map(|i| format!("line-{i:02} {}", "y".repeat(150))).collect());
        let view = v.viewport_size(120, 40);
        keys(&mut v, &["g", "g"], view);
        for _ in 0..20 {
            v.key("j", view);
        }
        assert!(body(&render(&v, 120, 40))[0].starts_with("line-20"));
        v.key("w", view);
        assert!(body(&render(&v, 120, 40))[0].starts_with("line-20"), "wrap keeps the top line");
        v.key("j", view);
        v.key("w", view);
        assert!(body(&render(&v, 120, 40))[0].starts_with("line-20"), "the segment's line stays on top");
        v.key("w", view);
        v.key("enter", view);
        let shown = body(&render(&v, 120, 40));
        assert!(shown.last().is_some_and(|r| r.ends_with('y')), "follow shows the bottom with wrap on");
        v.apply(1, 60, vec!["tail-line".into()], 61, view);
        assert_eq!(body(&render(&v, 120, 40)).last().map(String::as_str), Some("tail-line"));
    }

    #[test]
    fn search_jumps_cycles_and_clears() {
        let mut v = with_lines((0..40).map(|i| format!("row {i} {}", if i % 10 == 5 { "Needle" } else { "hay" })).collect());
        let view = v.viewport_size(80, 24);
        keys(&mut v, &["g", "g"], view);
        assert_eq!(keys(&mut v, &["/", "n", "e", "e", "d", "l", "e"], view), LogAction::None);
        assert!(text(&v.footer(80)).starts_with("  /needle█"), "{}", text(&v.footer(80)));
        keys(&mut v, &["q", "t", "e"], view);
        assert!(v.prompt.as_deref() == Some("needleqte"), "the prompt takes q, t and e");
        keys(&mut v, &["backspace", "backspace", "backspace"], view);
        keys(&mut v, &["enter"], view);
        assert!(!v.follow);
        assert_eq!(body(&render(&v, 80, 24))[0], "row 5 Needle");
        assert!(text(&v.footer(80)).starts_with("  NORMAL /needle [1/4] "), "{}", text(&v.footer(80)));
        assert!(text(&v.footer(200)).contains("n next match · N prev match · esc/q back"));
        let shown = render(&v, 80, 24);
        let top = shown.iter().find(|l| text(l).contains("row 5 ")).unwrap();
        assert!(top.spans.iter().any(|s| s.style == style::fg().patch(style::selected())));
        keys(&mut v, &["n"], view);
        assert!(text(&v.footer(80)).contains("[2/4]"));
        keys(&mut v, &["N", "N"], view);
        assert!(text(&v.footer(80)).contains("[4/4]"), "N wraps round");
        keys(&mut v, &["n"], view);
        assert!(text(&v.footer(80)).contains("[1/4]"), "n wraps round");
        let lines = render(&v, 80, 24);
        let other = lines.iter().find(|l| text(l).contains("row 15 ")).unwrap();
        assert!(other.spans.iter().any(|s| s.style == style::fg().patch(style::search_match())));

        keys(&mut v, &["/", "esc"], view);
        assert!(text(&v.footer(80)).contains("[1/4]"), "esc in the prompt keeps the matches");
        keys(&mut v, &["/", "enter"], view);
        assert!(text(&v.footer(80)).contains("[1/4]"), "an empty query keeps the matches");
        v.apply(1, 40, vec!["late needle".into()], 41, view);
        assert!(text(&v.footer(80)).contains("[1/5]"), "appended lines are searched");

        assert_eq!(v.key("esc", view), LogAction::None);
        assert!(!text(&v.footer(80)).contains("needle"));
        assert_eq!(v.key("esc", view), LogAction::Back);

        let mut v = with_lines(vec!["a".into(), "b".into()]);
        keys(&mut v, &["esc", "g", "g", "/", "z", "enter"], view);
        assert!(!text(&v.footer(80)).contains("/z"), "no match, no indicator");
        assert_eq!(body(&render(&v, 80, 24))[0], "a", "no match, no jump");
        assert_eq!(v.key("n", view), LogAction::None);
        keys(&mut v, &["/", "a", "b", "ctrl+w"], view);
        assert!(v.prompt.is_none(), "ctrl+w to empty closes the prompt");
    }

    #[test]
    fn search_from_the_bottom_wraps_round() {
        let mut v = with_lines((0..60).map(|i| if i == 5 { "the needle".to_owned() } else { format!("hay {i}") }).collect());
        let view = v.viewport_size(80, 24);
        keys(&mut v, &["/", "n", "e", "e", "d", "l", "e", "enter"], view);
        assert_eq!(body(&render(&v, 80, 24))[0], "the needle");
        assert!(text(&v.footer(80)).starts_with("  NORMAL /needle [1/1] "));
    }

    #[test]
    fn reopen_keeps_wrap_and_drops_the_search() {
        let mut v = with_lines(vec!["needle one".into(), "needle two".into()]);
        keys(&mut v, &["w", "/", "n", "e", "e", "d", "l", "e", "enter", "/", "x"], VIEW);
        assert!(v.wrap && !v.matches.is_empty() && v.prompt.is_some());
        for id in [1, 2] {
            v.reopen(TaskInfo { id, ..TaskInfo::default() });
            assert!(v.wrap, "wrap survives reopening task {id}");
            assert!(v.prompt.is_none() && v.query.is_empty() && v.matches.is_empty(), "{id}");
            assert!(!text(&v.footer(80)).contains('['), "{}", text(&v.footer(80)));
        }
    }

    #[test]
    fn help_swallows_search_keys() {
        let mut v = view(30);
        keys(&mut v, &["ctrl+h", "/", "w", "n"], VIEW);
        assert!(v.prompt.is_none() && !v.wrap);
    }

    #[test]
    fn wide_characters_keep_the_border() {
        let wide = vec![
            "[12:00:00] 日本語のログ行がとても長く続きます、".repeat(6),
            "🚀 deploy 🚀 ".repeat(20),
            "混在 mixed 🚀 text 日本".into(),
            "x".repeat(300),
        ];
        let mut v = with_lines(wide);
        for wrap in [false, true] {
            if v.wrap != wrap {
                v.key("w", VIEW);
            }
            for (width, height) in [(80, 24), (120, 40)] {
                for follow in [true, false] {
                    v.follow = follow;
                    let lines = render(&v, width, height);
                    for line in &lines {
                        assert!(line.width() <= width, "{width} wrap={wrap}: {:?}", text(line));
                        if line.spans.first().is_some_and(|s| s.content == "│ ") {
                            assert_eq!(line.width(), width, "{width} wrap={wrap}: {:?}", text(line));
                            assert!(text(line).ends_with(" │"));
                        }
                    }
                    chrome::assert_borders_align(&lines, &format!("logs {width} wrap={wrap}"));
                }
            }
        }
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
