//! Colours and text styles. Adaptive colours use
//! their dark-terminal value.

use ratatui::style::{Color, Modifier, Style};

/// The application title, 作戦.
pub(crate) const APP_TITLE: &str = "作戦";

const fn rgb(hex: u32) -> Color {
    Color::Rgb(((hex >> 16) & 0xFF) as u8, ((hex >> 8) & 0xFF) as u8, (hex & 0xFF) as u8)
}

pub(crate) const LIGHT: Color = rgb(0xE8E8E8);
pub(crate) const HIGHLIGHT: Color = rgb(0x5F8AB3);
pub(crate) const SUBTLE: Color = rgb(0x3A3A3A);
pub(crate) const DIM: Color = rgb(0x6B6B6B);
const AMBER: Color = rgb(0xD4A843);
const BLUE: Color = rgb(0x5F8AB3);
const PURPLE: Color = rgb(0xB07AAD);
const ORANGE: Color = rgb(0xC97054);
const GREEN: Color = rgb(0x5BA87A);
const RED: Color = rgb(0xD94F4F);
const MATCH_BG: Color = rgb(0x3A3A3A);

/// The title bar: bold light text on the highlight colour.
pub(crate) fn title() -> Style {
    Style::new().fg(LIGHT).bg(HIGHLIGHT).add_modifier(Modifier::BOLD)
}

/// The selected row: the title bar's colours.
pub(crate) fn selected() -> Style {
    title()
}

/// A search-matched row.
pub(crate) fn search_match() -> Style {
    Style::new().fg(LIGHT).bg(MATCH_BG)
}

pub(crate) fn normal() -> Style {
    Style::new().fg(LIGHT)
}

pub(crate) fn dim() -> Style {
    Style::new().fg(DIM)
}

/// The column header text; its bottom border is drawn in [`SUBTLE`].
pub(crate) fn header() -> Style {
    Style::new().fg(HIGHLIGHT).add_modifier(Modifier::BOLD)
}

pub(crate) fn heading() -> Style {
    Style::new().fg(HIGHLIGHT).add_modifier(Modifier::BOLD)
}

/// Colour of a status; an unknown status uses the normal text.
pub(crate) fn state(status: &str) -> Style {
    let s = Style::new();
    match status {
        "pending" => s.fg(DIM),
        "init" => s.fg(AMBER).add_modifier(Modifier::ITALIC),
        "running" => s.fg(AMBER),
        "awaiting-approval" => s.fg(AMBER).add_modifier(Modifier::BOLD),
        "awaiting-children" | "finalizing" | "summarizing" | "summarizing_step" => s.fg(BLUE),
        "tmux" => s.fg(PURPLE).add_modifier(Modifier::BOLD),
        "merge-blocked" | "resolving-conflicts" => s.fg(ORANGE).add_modifier(Modifier::BOLD),
        "completed" => s.fg(GREEN),
        "failed" => s.fg(RED),
        "merge-failed" => s.fg(RED).add_modifier(Modifier::BOLD),
        _ => normal(),
    }
}

/// Colour of a priority.
pub(crate) fn priority(priority: &str) -> Style {
    let s = Style::new();
    match priority {
        "low" => s.fg(DIM),
        "medium" => s.fg(BLUE),
        "high" => s.fg(AMBER),
        "urgent" => s.fg(RED).add_modifier(Modifier::BOLD),
        _ => normal(),
    }
}

/// The one-letter priority badge.
pub(crate) fn priority_badge(priority: &str) -> &'static str {
    match priority {
        "urgent" => "U",
        "high" => "H",
        "low" => "L",
        _ => "M",
    }
}
