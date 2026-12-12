use super::*;
use crate::radar::RadarView;
use crate::style;
use ratatui::style::Style;

/// Every non-blank character drawn in `style`.
fn chars_in(lines: &[Line], style: Style) -> String {
    lines.iter().flat_map(|l| &l.spans).filter(|s| s.style == style).flat_map(|s| s.content.chars()).filter(|c| *c != ' ').collect()
}

fn running(id: i64) -> TaskInfo {
    TaskInfo { status: "running".into(), current_step: format!("step{id}"), ..task(id, "w") }
}

fn open(a: &mut App) {
    keys(a, &[":", "r", "a", "d", "a", "r", "enter"]);
}

#[test]
fn radar_opens_and_closes_without_quitting() {
    for back in ["esc", "q"] {
        let mut a = app(vec![running(1)]);
        open(&mut a);
        assert!(matches!(a.screen, Screen::Radar));
        let t = text(&a.render());
        assert!(t.contains("· radar") && t.contains("CONTACTS") && t.contains("1 running"), "{t}");
        keys(&mut a, &[back]);
        assert!(matches!(a.screen, Screen::List), "{back}");
        assert!(!a.quitting);
        assert!(a.radar.is_none());
    }
}

#[test]
fn enter_opens_the_selected_contact_and_esc_returns_to_the_radar() {
    let mut a = app(vec![running(1), running(2), task(3, "w")]);
    open(&mut a);
    let first = a.render();
    keys(&mut a, &["j"]);
    assert_ne!(a.render(), first, "the highlight moves");
    keys(&mut a, &["enter"]);
    assert!(matches!(a.screen, Screen::TaskInfo));
    assert_eq!(a.task_info.as_ref().map(|v| v.task.id), Some(2));
    keys(&mut a, &["esc"]);
    assert!(matches!(a.screen, Screen::Radar));
    keys(&mut a, &["k", "enter"]);
    assert_eq!(a.task_info.as_ref().map(|v| v.task.id), Some(1));
    keys(&mut a, &["q", "q"]);
    assert!(matches!(a.screen, Screen::List));
    assert!(!a.quitting);
}

#[test]
fn task_info_from_the_list_returns_to_the_list() {
    let mut a = app(vec![running(1)]);
    open(&mut a);
    keys(&mut a, &["enter", "l", "q"]);
    assert!(matches!(a.screen, Screen::List));
    assert!(a.radar.is_none());
    a.radar = Some(RadarView::default());
    keys(&mut a, &["enter"]);
    assert!(matches!(a.screen, Screen::TaskInfo));
    assert!(a.radar.is_none(), "the list's enter drops a stale radar");
    keys(&mut a, &["esc"]);
    assert!(matches!(a.screen, Screen::List));
}

#[test]
fn leaving_through_the_viewer_ends_the_radar() {
    let dynamic = TaskInfo { workflow: "dynamic:1".into(), ..running(1) };
    let mut a = app(vec![dynamic]);
    a.list.show_activity = false;
    open(&mut a);
    keys(&mut a, &["enter", "o", "w"]);
    a.workflow_loaded("dynamic:1", Ok("steps: []\n".to_owned()));
    assert!(matches!(a.screen, Screen::Viewer(_)));
    assert!(a.radar.is_none());
    keys(&mut a, &["esc"]);
    assert!(matches!(a.screen, Screen::List));
    assert!(!a.wants_activity(), "no activity fetch once the radar is gone");
}

#[test]
fn reloads_and_ticks_drive_echoes() {
    let mut a = app(vec![running(1), running(2)]);
    open(&mut a);
    a.tasks_loaded(vec![TaskInfo { status: "completed".into(), ..running(1) }, running(2)]);
    let lines = a.render();
    assert!(chars_in(&lines, style::success()).contains("◆1"), "{}", text(&lines));
    a.task_updated(TaskInfo { status: "failed".into(), ..running(2) });
    assert!(chars_in(&a.render(), style::danger()).contains("✕2"));
    for _ in 0..crate::radar::COMPLETED_TICKS {
        a.tick();
    }
    let lines = a.render();
    assert!(!chars_in(&lines, style::success()).contains("◆1"));
    assert!(chars_in(&lines, style::danger()).contains("✕2"));
    for _ in crate::radar::COMPLETED_TICKS..crate::radar::FAILED_TICKS {
        a.tick();
    }
    assert!(!chars_in(&a.render(), style::danger()).contains("✕2"));
}

#[test]
fn selection_is_highlighted_on_blip_and_panel() {
    let mut a = app(vec![running(3), running(5)]);
    open(&mut a);
    keys(&mut a, &["j"]);
    let sel = chars_in(&a.render(), style::selected());
    assert!(sel.contains("◆5") && sel.contains("step5"), "{sel}");
    assert!(!sel.contains('3'), "{sel}");
}

#[test]
fn radar_animates_only_with_animation_on() {
    let mut a = app(Vec::new());
    a.anim = Anim::new(true, true);
    open(&mut a);
    assert!(a.animating(), "an empty radar still sweeps");
    a.anim = Anim::new(false, true);
    assert!(!a.animating());
}

#[test]
fn radar_wants_activity_without_the_column() {
    let mut a = app(vec![running(1)]);
    a.list.show_activity = false;
    assert!(!a.wants_activity());
    open(&mut a);
    assert!(a.wants_activity());
}

#[test]
fn radar_takes_no_arguments() {
    let mut a = app(Vec::new());
    keys(&mut a, &[":", "r", "a", "d", "a", "r", " ", "x", "enter"]);
    assert!(matches!(a.screen, Screen::List));
    assert_eq!(a.status.as_ref().map(|s| s.text.as_str()), Some("unknown command: radar x"));
}
