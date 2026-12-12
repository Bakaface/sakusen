//! Animation state and the event loop's adaptive cadence: frames run every
//! [`FRAME`] while a screen animates, and everything else stays on [`TICK`].

use std::time::Duration;

/// How often the list is reloaded and status messages age.
pub(crate) const TICK: Duration = Duration::from_secs(1);

/// How often an animation advances while one is showing.
pub(crate) const FRAME: Duration = Duration::from_millis(80);

/// Whether frames run, and the frame counter screens draw from.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Anim {
    /// The `animation` option.
    pub(crate) option: bool,
    /// The terminal allows frames.
    pub(crate) supported: bool,
    frame: usize,
}

impl Anim {
    pub(crate) fn new(option: bool, supported: bool) -> Anim {
        Anim { option, supported, frame: 0 }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.option && self.supported
    }

    /// The current frame; `None` while animation is off.
    pub(crate) fn frame(&self) -> Option<usize> {
        self.enabled().then_some(self.frame)
    }

    pub(crate) fn advance(&mut self) {
        self.frame = self.frame.wrapping_add(1);
    }
}

/// Frames need a terminal on stdout and no `NO_COLOR`; an empty `NO_COLOR`
/// counts as unset.
pub(crate) fn supported(stdout_is_tty: bool, no_color: Option<&str>) -> bool {
    stdout_is_tty && !no_color.is_some_and(|v| !v.is_empty())
}

/// How long the loop may wait for input before the next tick, or the next
/// frame while animating.
pub(crate) fn wait(animating: bool, since_tick: Duration, since_frame: Duration) -> Duration {
    let to_tick = TICK.saturating_sub(since_tick);
    if animating { to_tick.min(FRAME.saturating_sub(since_frame)) } else { to_tick }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_waits_for_the_tick_only() {
        let ms = Duration::from_millis;
        assert_eq!(wait(false, ms(0), ms(0)), TICK);
        assert_eq!(wait(false, ms(300), ms(0)), ms(700));
        assert_eq!(wait(false, ms(300), ms(1000)), ms(700));
    }

    #[test]
    fn animating_waits_at_most_a_frame_and_never_past_the_tick() {
        let ms = Duration::from_millis;
        assert_eq!(wait(true, ms(0), ms(0)), FRAME);
        assert_eq!(wait(true, ms(0), ms(30)), ms(50));
        assert_eq!(wait(true, ms(980), ms(0)), ms(20));
        for t in (0..1000).step_by(7) {
            for f in (0..100).step_by(3) {
                let w = wait(true, ms(t), ms(f));
                assert!(w <= FRAME && w <= TICK.saturating_sub(ms(t)));
            }
        }
    }

    #[test]
    fn overdue_waits_saturate_to_zero() {
        let ms = Duration::from_millis;
        assert_eq!(wait(false, ms(1500), ms(0)), Duration::ZERO);
        assert_eq!(wait(true, ms(0), ms(200)), Duration::ZERO);
        assert_eq!(wait(true, ms(2000), ms(0)), Duration::ZERO);
    }

    #[test]
    fn support_needs_a_tty_and_no_no_color() {
        assert!(supported(true, None));
        assert!(!supported(false, None));
        assert!(!supported(true, Some("1")));
        assert!(supported(true, Some("")));
    }

    #[test]
    fn frames_show_only_when_option_and_terminal_allow() {
        assert_eq!(Anim::default().frame(), None);
        assert_eq!(Anim::new(true, false).frame(), None);
        assert_eq!(Anim::new(false, true).frame(), None);
        let mut a = Anim::new(true, true);
        let first = a.frame();
        assert!(first.is_some());
        a.advance();
        assert_ne!(a.frame(), first);
    }
}
