//! The routine list and routine runs screens:
//! a read, pause and run-now surface. Routines are authored in
//! `.sakusen.yml`, not here.

use crate::list::local_minute;
use crate::style;
use proto::routine::RoutineInfo;
use proto::task::TaskInfo;
use ratatui::text::Line;

const EMPTY_LIST: &str = "No routines. Add them under the top-level routines: section of .sakusen.yml.";
const LIST_FOOTER: &str = "  ↑/↓: navigate | enter: runs | space: pause/resume | r: run now | esc: back";
const EMPTY_RUNS: &str = "No runs yet for this routine.";
const RUNS_FOOTER: &str = "  ↑/↓: navigate | esc: back";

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

    /// The ` Routines ` screen.
    pub(crate) fn render_list(&self) -> Vec<Line<'static>> {
        let mut lines = vec![Line::styled(" Routines ", style::title()), Line::raw("")];
        if self.loading {
            lines.push(dim_line("  loading…"));
            return lines;
        }
        if self.defs.is_empty() {
            lines.push(dim_line(&format!("  {EMPTY_LIST}")));
            lines.push(Line::raw(""));
            lines.push(dim_line("  esc: back"));
            return lines;
        }
        lines.push(dim_line(&format!(
            "  {:<20} {:<16} {:<16} {:<24} {:<10}",
            "NAME", "CADENCE", "WORKFLOW", "NEXT FIRE", "STATUS"
        )));
        for (i, r) in self.defs.iter().enumerate() {
            let row = format!(
                "{:<20} {:<16} {:<16} {:<24} {:<10}",
                truncate(&r.name, 20),
                truncate(cadence_label(r), 16),
                truncate(&r.workflow, 16),
                truncate(&next_fire_label(r), 24),
                r.status(),
            );
            lines.push(row_line(i == self.cursor, row));
        }
        lines.push(Line::raw(""));
        lines.push(dim_line(LIST_FOOTER));
        lines
    }

    /// The ` Runs: <name> ` screen.
    pub(crate) fn render_runs(&self) -> Vec<Line<'static>> {
        let mut lines =
            vec![Line::styled(format!(" Runs: {} ", self.selected_name), style::title()), Line::raw("")];
        if self.runs_loading {
            lines.push(dim_line("  loading…"));
            return lines;
        }
        if self.runs.is_empty() {
            lines.push(dim_line(&format!("  {EMPTY_RUNS}")));
            lines.push(Line::raw(""));
            lines.push(dim_line("  esc: back"));
            return lines;
        }
        lines.push(dim_line(&format!("  {:<6} {:<18} {:<16} TITLE", "ID", "STATUS", "STEP")));
        for (i, t) in self.runs.iter().enumerate() {
            let step = if t.current_step.is_empty() { "-" } else { t.current_step.as_str() };
            let title = if t.title.is_empty() { truncate(&t.input, 40) } else { t.title.clone() };
            let row = format!(
                "{:<6} {:<18} {:<16} {}",
                format!("#{}", t.id),
                truncate(&t.status, 18),
                truncate(step, 16),
                truncate(&title, 40),
            );
            lines.push(row_line(i == self.runs_cursor, row));
        }
        lines.push(Line::raw(""));
        lines.push(dim_line(RUNS_FOOTER));
        lines
    }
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

/// Cuts `s` to at most `n` characters, ending in `…` when cut.
pub(crate) fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    match n {
        0 => String::new(),
        1 => s.chars().take(1).collect(),
        _ => {
            let mut out: String = s.chars().take(n - 1).collect();
            out.push('…');
            out
        }
    }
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
        let out = text(&v.render_list());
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
        assert!(text(&v.render_list()).contains("loading…"));
        v.set_defs(Vec::new());
        let out = text(&v.render_list());
        assert!(out.contains(EMPTY_LIST));
        assert!(out.lines().any(|l| l == "  esc: back"));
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
        let out = text(&v.render_runs());
        assert!(out.contains(" Runs: r "));
        let row: Vec<&str> =
            out.lines().find(|l| l.starts_with("> ")).unwrap_or_default().split_whitespace().collect();
        assert_eq!(row.get(1..4), Some(&["#7", "completed", "-"][..]));
        assert_eq!(row.get(4).map(|t| t.chars().count()), Some(40));
    }
}
