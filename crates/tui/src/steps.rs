//! A task's steps as the step context picker and viewer show them.

use crate::chrome::{Hint, hint};
use crate::selector::{Kind, Row, Selector};
use crate::style;
use proto::StepInfo;

const PICKER_HINT: &[Hint] =
    &[hint("j/k", "navigate", 1), hint("enter", "view", 0), hint("e", "edit", 1), hint("esc", "cancel", 0)];
const RETRY_HINT: &[Hint] = &[hint("j/k", "navigate", 1), hint("enter", "retry from step", 0), hint("esc", "cancel", 0)];

/// Pending rows cannot be opened.
pub(crate) fn openable(step: &StepInfo) -> bool {
    step.status != "pending"
}

/// Only a completed step with a context can be edited.
pub(crate) fn editable(step: &StepInfo) -> bool {
    step.status == "completed" && !step.context.is_empty()
}

/// The viewer body: the context, or a placeholder for the step's state.
pub(crate) fn body(step: &StepInfo) -> String {
    match step.status.as_str() {
        "completed" if step.context.is_empty() => "(no context captured for this step)".to_owned(),
        "completed" => step.context.clone(),
        "running" => "⟳ Step in progress — context will be captured when it completes.".to_owned(),
        "failed" => "✗ Branch failed — no context was captured. See the task log for the reason.".to_owned(),
        _ => "· Step has not started yet.".to_owned(),
    }
}

fn label(step: &StepInfo) -> String {
    let name = if step.parent.is_empty() { step.name.clone() } else { format!("  └ {}", step.name) };
    match step.status.as_str() {
        "completed" if step.context.is_empty() => format!("✗ {name} (empty)"),
        "completed" => format!("✓ {name}"),
        "running" => format!("⟳ {name} (running)"),
        "failed" => format!("✗ {name} (failed)"),
        _ => format!("· {name} (pending)"),
    }
}

fn description(step: &StepInfo, now: jiff::Timestamp) -> String {
    match step.status.as_str() {
        "completed" if step.context.is_empty() => "no context captured".to_owned(),
        "completed" => {
            let size = byte_size(step.context.len());
            match step.completed_at {
                Some(t) => format!("completed {} · {size}", relative_time(t, now)),
                None => size,
            }
        }
        "running" => "in progress".to_owned(),
        "failed" => "branch failed · no context".to_owned(),
        _ => String::new(),
    }
}

fn row_style(step: &StepInfo) -> ratatui::style::Style {
    match step.status.as_str() {
        "completed" if !step.context.is_empty() => style::normal(),
        "running" => style::state("running"),
        _ => style::dim(),
    }
}

/// The `Step Context` picker, keeping the chord's action.
pub(crate) fn picker(task_id: i64, steps: &[StepInfo], action: &str) -> Selector {
    let now = jiff::Timestamp::now();
    let rows = steps
        .iter()
        .map(|s| Row { label: label(s), description: description(s, now), style: row_style(s), disabled: !openable(s) })
        .collect();
    Selector::new(Kind::StepContext, "Step Context", rows, PICKER_HINT, task_id, action)
}

/// Parallel branch rows are not retry targets.
pub(crate) fn top_level(steps: Vec<StepInfo>) -> Vec<StepInfo> {
    steps.into_iter().filter(|s| s.parent.is_empty()).collect()
}

fn retry_label(step: &StepInfo) -> String {
    match step.status.as_str() {
        "completed" => format!("✓ {}", step.name),
        "running" => format!("⟳ {} (interrupted)", step.name),
        _ => format!("· {} (not yet run)", step.name),
    }
}

fn retry_description(step: &StepInfo, now: jiff::Timestamp) -> String {
    match step.status.as_str() {
        "completed" => match step.completed_at {
            Some(t) => format!("completed {} · earlier steps preserved", relative_time(t, now)),
            None => "completed · earlier steps preserved".to_owned(),
        },
        "running" => "was running when task stopped".to_owned(),
        _ => "skips ahead; earlier steps will not run".to_owned(),
    }
}

/// The row colour by the label's glyph.
fn retry_style(label: &str) -> ratatui::style::Style {
    if label.starts_with('·') || label.starts_with('✗') {
        style::dim()
    } else if label.starts_with('⟳') {
        style::state("running")
    } else {
        style::normal()
    }
}

/// The default row: the task's current step, else a running step, else
/// the last completed one, else the first.
fn retry_cursor(current_step: &str, steps: &[StepInfo]) -> usize {
    let named = (!current_step.is_empty()).then(|| steps.iter().position(|s| s.name == current_step)).flatten();
    named
        .or_else(|| steps.iter().position(|s| s.status == "running"))
        .or_else(|| steps.iter().rposition(|s| s.status == "completed"))
        .unwrap_or(0)
}

/// The `Retry From Step` picker over top-level steps.
pub(crate) fn retry_picker(task_id: i64, current_step: &str, steps: &[StepInfo]) -> Selector {
    let now = jiff::Timestamp::now();
    let rows = steps
        .iter()
        .map(|s| {
            let label = retry_label(s);
            let style = retry_style(&label);
            Row { label, description: retry_description(s, now), style, disabled: false }
        })
        .collect();
    let mut sel = Selector::new(Kind::RetryStep, "Retry From Step", rows, RETRY_HINT, task_id, "retry");
    sel.cursor = retry_cursor(current_step, steps);
    sel
}

fn byte_size(n: usize) -> String {
    const KB: usize = 1024;
    if n < KB {
        format!("{n} B")
    } else if n < KB * KB {
        tenths(n, KB, "KB")
    } else {
        tenths(n, KB * KB, "MB")
    }
}

/// `n / unit` to one decimal, rounding half to even.
fn tenths(n: usize, unit: usize, suffix: &str) -> String {
    let scaled = n.saturating_mul(10);
    let (q, r) = (scaled / unit, scaled % unit);
    let q = if r * 2 > unit || (r * 2 == unit && q % 2 == 1) { q + 1 } else { q };
    format!("{}.{} {suffix}", q / 10, q % 10)
}

fn relative_time(t: jiff::Timestamp, now: jiff::Timestamp) -> String {
    let secs = now.as_second().saturating_sub(t.as_second());
    match secs {
        s if s < 60 => "just now".to_owned(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(name: &str, status: &str, context: &str, parent: &str) -> StepInfo {
        StepInfo {
            name: name.into(),
            status: status.into(),
            parent: parent.into(),
            agent: String::new(),
            context: context.into(),
            completed_at: None,
        }
    }

    #[test]
    fn labels_and_bodies() {
        assert_eq!(label(&step("a", "completed", "x", "")), "✓ a");
        assert_eq!(label(&step("a", "completed", "", "")), "✗ a (empty)");
        assert_eq!(label(&step("b", "failed", "", "g")), "✗   └ b (failed)");
        assert_eq!(label(&step("c", "pending", "", "")), "· c (pending)");
        assert_eq!(body(&step("a", "completed", "", "")), "(no context captured for this step)");
        assert!(editable(&step("a", "completed", "x", "")));
        assert!(!editable(&step("a", "running", "x", "")));
    }

    #[test]
    fn retry_rows_and_cursor() {
        let steps = vec![
            step("a", "completed", "", ""),
            step("b", "failed", "", ""),
            step("c", "pending", "", ""),
        ];
        assert_eq!(retry_label(&steps[0]), "✓ a");
        assert_eq!(retry_label(&steps[1]), "· b (not yet run)");
        assert_eq!(retry_cursor("b", &steps), 1);
        assert_eq!(retry_cursor("", &steps), 0);
        assert_eq!(retry_cursor("gone", &[step("x", "pending", "", ""), step("y", "running", "", "")]), 1);
        let kept = top_level(vec![step("g", "completed", "", ""), step("l", "completed", "", "g")]);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn sizes_and_ages() {
        assert_eq!(byte_size(12), "12 B");
        assert_eq!(byte_size(1536), "1.5 KB");
        assert_eq!(byte_size(3 * 1024 * 1024), "3.0 MB");
        let now = jiff::Timestamp::from_second(100_000).unwrap_or_default();
        let ago = |s: i64| relative_time(jiff::Timestamp::from_second(100_000 - s).unwrap_or_default(), now);
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(120), "2m ago");
        assert_eq!(ago(7200), "2h ago");
        assert_eq!(ago(172_800), "2d ago");
    }
}
