//! The routine list and routine runs screens:
//! a read, pause and run-now surface. Routines are authored in
//! `.sakusen.yml`, not here.

use crate::chrome::{self, Hint, hint, str_width};
use crate::list::local_minute;
use crate::style;
use proto::routine::RoutineInfo;
use proto::task::TaskInfo;
use ratatui::text::Line;

const EMPTY_LIST: &str = "No routines. Add them under the top-level routines: section of .sakusen.yml.";
const LIST_FOOTER: &[Hint] = &[
    hint("↑/↓", "navigate", 1),
    hint("enter", "runs", 0),
    hint("space", "pause/resume", 1),
    hint("r", "run now", 1),
    hint("esc", "back", 0),
];
const EMPTY_RUNS: &str = "No runs yet for this routine.";
const RUNS_FOOTER: &[Hint] = &[hint("↑/↓", "navigate", 1), hint("esc", "back", 0)];
const BACK: &[Hint] = &[hint("esc", "back", 0)];

/// The state of both routine screens, kept between openings.
#[derive(Default)]
pub(crate) struct RoutineView {
    pub(crate) defs: Vec<RoutineInfo>,
    pub(crate) cursor: usize,
    pub(crate) loading: bool,
    /// The routine whose runs are shown.
    pub(crate) selected_name: String,
    pub(crate) runs: Vec<TaskInfo>,
    pub(crate) runs_cursor: usize,
    pub(crate) runs_loading: bool,
}

impl RoutineView {
    pub(crate) fn selected(&self) -> Option<&RoutineInfo> {
        self.defs.get(self.cursor)
    }

    /// A loaded list; the cursor stays in range.
    pub(crate) fn set_defs(&mut self, defs: Vec<RoutineInfo>) {
        self.loading = false;
        self.defs = defs;
        self.cursor = self.cursor.min(self.defs.len().saturating_sub(1));
    }

    pub(crate) fn set_runs(&mut self, runs: Vec<TaskInfo>) {
        self.runs_loading = false;
        self.runs = runs;
        self.runs_cursor = self.runs_cursor.min(self.runs.len().saturating_sub(1));
    }

    /// `up`/`k` and `down`/`j` on the list, stopping at the ends; true when
    /// the key moved or could have moved the cursor.
    pub(crate) fn move_list(&mut self, key: &str) -> bool {
        move_cursor(&mut self.cursor, self.defs.len(), key)
    }

    pub(crate) fn move_runs(&mut self, key: &str) -> bool {
        move_cursor(&mut self.runs_cursor, self.runs.len(), key)
    }

    /// The routine list under `header`, never taller than `height`: rows
    /// that do not fit scroll with the cursor.
    pub(crate) fn render_list(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut lines = vec![header, Line::raw("")];
        if self.loading {
            lines.push(dim_line("  loading…"));
        } else if self.defs.is_empty() {
            lines.push(dim_line(&format!("  {EMPTY_LIST}")));
            lines.push(Line::raw(""));
            lines.push(chrome::footer(BACK, width));
        } else {
            lines.push(dim_line(&format!(
                "  {:<20} {:<16} {:<16} {:<24} {:<10}",
                "NAME", "CADENCE", "WORKFLOW", "NEXT FIRE", "STATUS"
            )));
            let rows = self.defs.iter().enumerate().map(|(i, r)| {
                let row = [
                    pad(&r.name, 20),
                    pad(cadence_label(r), 16),
                    pad(&r.workflow, 16),
                    pad(&next_fire_label(r), 24),
                    pad(r.status(), 10),
                ]
                .join(" ");
                row_line(i == self.cursor, row)
            });
            lines.extend(window(rows, self.cursor, lines.len(), height));
            lines.push(Line::raw(""));
            lines.push(chrome::footer(LIST_FOOTER, width));
        }
        lines.into_iter().map(|l| chrome::clip(l, width)).collect()
    }

    /// A routine's runs under `header`, never taller than `height`.
    pub(crate) fn render_runs(&self, header: Line<'static>, width: usize, height: usize) -> Vec<Line<'static>> {
        let mut lines = vec![header, Line::raw("")];
        if self.runs_loading {
            lines.push(dim_line("  loading…"));
        } else if self.runs.is_empty() {
            lines.push(dim_line(&format!("  {EMPTY_RUNS}")));
            lines.push(Line::raw(""));
            lines.push(chrome::footer(BACK, width));
        } else {
            lines.push(dim_line(&format!("  {:<6} {:<18} {:<16} TITLE", "ID", "STATUS", "STEP")));
            let rows = self.runs.iter().enumerate().map(|(i, t)| {
                let step = if t.current_step.is_empty() { "-" } else { t.current_step.as_str() };
                let title = if t.title.is_empty() { truncate(&t.input, 40) } else { t.title.clone() };
                let row = format!(
                    "{} {} {} {}",
                    pad(&format!("#{}", t.id), 6),
                    pad(&t.status, 18),
                    pad(step, 16),
                    truncate(&title, 40),
                );
                row_line(i == self.runs_cursor, row)
            });
            lines.extend(window(rows, self.runs_cursor, lines.len(), height));
            lines.push(Line::raw(""));
            lines.push(chrome::footer(RUNS_FOOTER, width));
        }
        lines.into_iter().map(|l| chrome::clip(l, width)).collect()
    }
}

/// The rows that fit a `height`-line screen with `above` lines over them
/// and a blank line and the footer under them, keeping `cursor` in view.
/// Height 0 keeps every row.
fn window(
    rows: impl Iterator<Item = Line<'static>>,
    cursor: usize,
    above: usize,
    height: usize,
) -> impl Iterator<Item = Line<'static>> {
    let room = if height == 0 { usize::MAX } else { height.saturating_sub(above + 2).max(1) };
    rows.skip((cursor + 1).saturating_sub(room)).take(room)
}

fn move_cursor(cursor: &mut usize, len: usize, key: &str) -> bool {
    match key {
        "up" | "k" => {
            *cursor = cursor.saturating_sub(1);
            true
        }
        "down" | "j" => {
            if *cursor + 1 < len {
                *cursor += 1;
            }
            true
        }
        _ => false,
    }
}

fn dim_line(text: &str) -> Line<'static> {
    Line::styled(text.to_owned(), style::dim())
}

fn row_line(selected: bool, row: String) -> Line<'static> {
    if selected {
        Line::styled(format!("> {row}"), style::selected())
    } else {
        Line::raw(format!("  {row}"))
    }
}

/// The cadence, or `-` without one.
fn cadence_label(r: &RoutineInfo) -> &str {
    if r.cadence.is_empty() { "-" } else { &r.cadence }
}

/// `after <routine>`, `-` for an on-demand routine, else the next fire in
/// local time.
fn next_fire_label(r: &RoutineInfo) -> String {
    if !r.after.is_empty() {
        return format!("after {}", r.after);
    }
    match r.next_fire_at {
        Some(t) if !r.cadence.is_empty() => local_minute(t),
        _ => "-".to_owned(),
    }
}

/// Cuts `s` to at most `n` display columns, ending in `…` when cut.
pub(crate) fn truncate(s: &str, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    crate::list::line_text(&chrome::fit(Line::raw(s.to_owned()), n))
}

/// `s` cut by [`truncate`], then padded to exactly `n` display columns.
pub(crate) fn pad(s: &str, n: usize) -> String {
    let cut = truncate(s, n);
    let fill = n.saturating_sub(str_width(&cut));
    format!("{cut}{}", " ".repeat(fill))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn list(v: &RoutineView) -> String {
        text(&v.render_list(Line::raw("  作戦  p › Routines"), 120, 0))
    }

    fn runs(v: &RoutineView) -> String {
        text(&v.render_runs(Line::raw(format!("  作戦  p › Runs: {}", v.selected_name)), 120, 0))
    }

    fn routine(name: &str, cadence: &str, after: &str) -> RoutineInfo {
        RoutineInfo {
            name: name.into(),
            workflow: "w".into(),
            cadence: cadence.into(),
            after: after.into(),
            ..RoutineInfo::default()
        }
    }

    #[test]
    fn list_rows_and_cursor() {
        let mut v = RoutineView::default();
        v.set_defs(vec![
            routine("follow", "", "nightly"),
            routine("manual", "", ""),
            routine("a-routine-name-beyond-twenty", "", ""),
        ]);
        let out = list(&v);
        assert!(out.contains("> follow"));
        assert!(out.contains("after nightly"));
        assert!(out.contains("a-routine-name-beyo…"));
        let manual: Vec<&str> =
            out.lines().find(|l| l.contains("manual")).unwrap_or_default().split_whitespace().collect();
        assert_eq!(manual, ["manual", "-", "w", "-", "on-demand"]);
        v.move_list("k");
        assert_eq!(v.cursor, 0);
        v.move_list("j");
        v.move_list("down");
        v.move_list("j");
        assert_eq!(v.cursor, 2);
    }

    #[test]
    fn empty_and_loading() {
        let mut v = RoutineView { loading: true, ..RoutineView::default() };
        assert!(list(&v).contains("loading…"));
        v.set_defs(Vec::new());
        let out = list(&v);
        assert!(out.contains(EMPTY_LIST));
        assert!(out.lines().any(|l| l == "  esc back"));
    }

    #[test]
    fn runs_rows() {
        let mut v = RoutineView { selected_name: "r".into(), ..RoutineView::default() };
        v.set_runs(vec![TaskInfo {
            id: 7,
            status: "completed".into(),
            input: "x".repeat(50),
            ..TaskInfo::default()
        }]);
        let out = runs(&v);
        assert!(out.contains("Runs: r"));
        let row: Vec<&str> =
            out.lines().find(|l| l.starts_with("> ")).unwrap_or_default().split_whitespace().collect();
        assert_eq!(row.get(1..4), Some(&["#7", "completed", "-"][..]));
        assert_eq!(row.get(4).map(|t| t.chars().count()), Some(40));
    }

    #[test]
    fn wide_names_keep_columns_aligned() {
        let mut v = RoutineView::default();
        v.set_defs(vec![
            routine("日本語のルーチン名前です", "@daily", ""),
            routine("🚀 deploy", "@daily", ""),
            routine("plain", "@daily", ""),
        ]);
        for width in [80, 120] {
            let lines = v.render_list(Line::raw("h"), width, 24);
            let cols: Vec<usize> = ["日本", "🚀", "plain"]
                .iter()
                .map(|name| {
                    let line = lines.iter().find(|l| text(std::slice::from_ref(*l)).contains(name)).unwrap();
                    let t = text(std::slice::from_ref(line));
                    str_width(t.get(..t.find("@daily").unwrap()).unwrap_or_default())
                })
                .collect();
            assert!(cols.iter().all(|c| *c == cols[0]), "{width}: {cols:?}");
            assert!(lines.iter().all(|l| l.width() <= width));
        }
        assert_eq!(truncate("日本語", 4), "日…");
        assert_eq!(str_width(&pad("日本語", 4)), 4);
    }

    #[test]
    fn overflowing_rows_scroll_with_the_cursor_and_keep_the_footer() {
        let mut v = RoutineView::default();
        v.set_defs((0..40).map(|i| routine(&format!("r-{i}"), "", "")).collect());
        for _ in 0..30 {
            v.move_list("j");
        }
        let out = text(&v.render_list(Line::raw("h"), 80, 24));
        assert_eq!(out.lines().count(), 24, "{out}");
        assert!(out.lines().any(|l| l.starts_with("> r-30 ")), "{out}");
        assert!(out.lines().last().is_some_and(|l| l.contains("esc back")), "{out}");
        let v = RoutineView { defs: Vec::new(), ..RoutineView::default() };
        assert!(v.render_list(Line::raw("h"), 40, 24).iter().all(|l| l.width() <= 40));
    }
}
