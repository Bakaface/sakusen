//! Following the terminal's light or dark background: asking for it, turning
//! its change reports on and off, and switching the palette on an answer.

use crate::input::{Event, Input};
use crate::style::{self, Depth};
use std::io::Write;
use std::time::Duration;

/// Turns on colour-scheme reports (private mode 2031), then asks for the
/// background (OSC 11) and, to end the wait where that is not supported,
/// the device attributes (DA1).
const WATCH: &[u8] = b"\x1b[?2031h\x1b]11;?\x1b\\\x1b[c";
/// Turns colour-scheme reports off.
const UNWATCH: &[u8] = b"\x1b[?2031l";
/// How long to wait for the terminal's background; a later answer still
/// applies.
pub(crate) const TIMEOUT: Duration = Duration::from_millis(200);

/// Whether the palette follows the terminal: it is not forced, there are
/// colours to switch, and replies can be asked for and read (`watching`).
pub(crate) fn follows_terminal(mode: config::ThemeMode, depth: Depth, terminal: bool, watching: bool) -> bool {
    mode == config::ThemeMode::Auto && depth != Depth::Mono && terminal && watching
}

/// Writes a control sequence at once.
fn send(out: &mut dyn Write, sequence: &[u8]) -> std::io::Result<()> {
    out.write_all(sequence)?;
    out.flush()
}

/// Asks for the terminal's background and for reports of its changes.
/// Without an answer in `timeout` the palette stays.
pub(crate) fn watch(out: &mut dyn Write, input: &mut Input, timeout: Duration) -> std::io::Result<()> {
    send(out, WATCH)?;
    if let Some(background) = input.query(timeout)? {
        style::set_background(background);
    }
    Ok(())
}

/// Stops the reports, so none reaches the terminal's next owner. A failure
/// is ignored: the terminal must be restored all the same.
pub(crate) fn unwatch(out: &mut dyn Write) {
    let _sent = send(out, UNWATCH);
}

/// Stops the reports when the TUI panics, or the terminal would type them
/// into the shell. Install it before ratatui's own hook, which restores the
/// terminal and then calls this one.
pub(crate) fn unwatch_on_panic() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        unwatch(&mut std::io::stdout());
        previous(info);
    }));
}

/// Switches the palette to a background the terminal reported.
pub(crate) fn apply(event: &Event) {
    if let Event::Background(b) | Event::Scheme(b) = event {
        style::set_background(*b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::tests::wired;
    use crate::style::Background;
    use config::ThemeMode;

    const LONG: Duration = Duration::from_secs(20);

    /// Whether the style functions draw the light palette.
    fn light() -> bool {
        let now = style::accent();
        style::set_background(Background::Light);
        let light = now == style::accent();
        if !light {
            style::set_background(Background::Dark);
        }
        light
    }

    #[test]
    fn follows_only_an_unforced_colour_terminal_it_can_read() {
        assert!(follows_terminal(ThemeMode::Auto, Depth::TrueColor, true, true));
        assert!(follows_terminal(ThemeMode::Auto, Depth::Indexed, true, true));
        for (mode, depth, terminal, watching) in [
            (ThemeMode::Dark, Depth::TrueColor, true, true),
            (ThemeMode::Light, Depth::TrueColor, true, true),
            (ThemeMode::Auto, Depth::Mono, true, true),
            (ThemeMode::Auto, Depth::TrueColor, false, true),
            (ThemeMode::Auto, Depth::TrueColor, true, false),
        ] {
            assert!(!follows_terminal(mode, depth, terminal, watching), "{mode:?} {depth:?} {terminal} {watching}");
        }
    }

    #[test]
    fn watch_asks_and_applies_the_answer() {
        let (mut input, mut term) = wired();
        let mut sent = Vec::new();
        term.write_all(b"\x1b]11;rgb:ffff/ffff/f8f8\x1b\\\x1b[?1;2c").unwrap();
        watch(&mut sent, &mut input, LONG).unwrap();
        assert_eq!(sent, b"\x1b[?2031h\x1b]11;?\x1b\\\x1b[c", "DA1 goes last: it ends the wait");
        assert!(light());

        term.write_all(b"\x1b[?1;2c").unwrap();
        watch(&mut sent, &mut input, LONG).unwrap();
        assert!(light(), "no answer keeps the palette");
    }

    #[test]
    fn later_replies_switch_the_palette() {
        for (event, want) in [
            (Event::Scheme(Background::Light), true),
            (Event::Attributes, true),
            (Event::Scheme(Background::Dark), false),
            (Event::Background(Background::Light), true),
            (Event::Background(Background::Dark), false),
        ] {
            apply(&event);
            assert_eq!(light(), want, "{event:?}");
        }
    }

    #[test]
    fn unwatch_stops_the_reports_and_outlives_a_failed_write() {
        let mut sent = Vec::new();
        unwatch(&mut sent);
        assert_eq!(sent, b"\x1b[?2031l");
        let mut full: &mut [u8] = &mut [];
        assert!(send(&mut full, UNWATCH).is_err());
        unwatch(&mut full);
    }
}
