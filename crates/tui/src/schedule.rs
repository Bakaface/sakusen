//! The composer's schedule values: presets and typed text resolved to an
//! instant, given the current time and the local zone.

use jiff::civil::Time;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, Unit};

/// The schedule picker's presets after `now`: label and the text they
/// resolve as.
pub(crate) const PRESETS: &[(&str, &str)] = &[("in 1 hour", "+1h"), ("in 4 hours", "+4h"), ("tomorrow 09:00", "tomorrow 09:00")];

/// `text` as an instant: RFC3339, `+<n>m`/`+<n>h`/`+<n>d` from `now`,
/// `HH:MM` at its next occurrence in `tz`, or `tomorrow HH:MM`. Whole
/// seconds; `None` when unparseable.
pub(crate) fn parse(text: &str, now: Timestamp, tz: &TimeZone) -> Option<Timestamp> {
    let text = text.trim();
    if let Ok(ts) = text.parse::<Timestamp>() {
        return ts.round(Unit::Second).ok();
    }
    if let Some(rest) = text.strip_prefix('+') {
        let unit = rest.chars().next_back()?;
        let n: i64 = rest.strip_suffix(unit)?.parse().ok().filter(|n| *n >= 0)?;
        let secs = match unit {
            'm' => n.checked_mul(60)?,
            'h' => n.checked_mul(3600)?,
            'd' => n.checked_mul(86_400)?,
            _ => return None,
        };
        return now.checked_add(SignedDuration::from_secs(secs)).ok()?.round(Unit::Second).ok();
    }
    let (tomorrow, clock) = match text.strip_prefix("tomorrow ") {
        Some(rest) => (true, rest.trim()),
        None => (false, text),
    };
    let time = clock_time(clock)?;
    let today = now.to_zoned(tz.clone()).date();
    let at = |date: jiff::civil::Date| date.to_datetime(time).to_zoned(tz.clone()).ok().map(|z| z.timestamp());
    if tomorrow {
        return at(today.tomorrow().ok()?);
    }
    let first = at(today)?;
    if first > now { Some(first) } else { at(today.tomorrow().ok()?) }
}

/// `HH:MM` on a 24-hour clock.
fn clock_time(text: &str) -> Option<Time> {
    let (h, m) = text.split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    Time::new(h.parse().ok()?, m.parse().ok()?, 0, 0).ok()
}

/// `ts` in `tz` as `tue 09:00` within the coming week, else
/// `2099-01-01 00:00`.
pub(crate) fn label(ts: Timestamp, now: Timestamp, tz: &TimeZone) -> String {
    let zoned = ts.to_zoned(tz.clone());
    let near = ts.duration_since(now).abs() < SignedDuration::from_hours(24 * 6);
    let format = if near { "%a %H:%M" } else { "%Y-%m-%d %H:%M" };
    zoned.strftime(format).to_string().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz() -> TimeZone {
        TimeZone::fixed(jiff::tz::offset(2))
    }

    /// Monday 2026-11-30 10:30 at +02:00.
    fn now() -> Timestamp {
        "2026-11-30T08:30:00Z".parse().expect("valid")
    }

    fn at(text: &str) -> Option<String> {
        parse(text, now(), &tz()).map(|t| t.to_string())
    }

    #[test]
    fn rfc3339_with_offset() {
        assert_eq!(at("2026-12-01T09:00:00+02:00").as_deref(), Some("2026-12-01T07:00:00Z"));
        assert_eq!(at("2026-12-01T07:00:00.6Z").as_deref(), Some("2026-12-01T07:00:01Z"));
    }

    #[test]
    fn relative_offsets() {
        assert_eq!(at("+30m").as_deref(), Some("2026-11-30T09:00:00Z"));
        assert_eq!(at("+2h").as_deref(), Some("2026-11-30T10:30:00Z"));
        assert_eq!(at("+1d").as_deref(), Some("2026-12-01T08:30:00Z"));
        assert_eq!(at("+2x"), None);
        assert_eq!(at("+-1h"), None);
        assert_eq!(at("+1é"), None, "a multi-byte unit is not a char boundary");
    }

    #[test]
    fn clock_times_take_the_next_occurrence() {
        assert_eq!(at("11:00").as_deref(), Some("2026-11-30T09:00:00Z"), "later today");
        assert_eq!(at("09:15").as_deref(), Some("2026-12-01T07:15:00Z"), "already past: tomorrow");
        assert_eq!(at("10:30").as_deref(), Some("2026-12-01T08:30:00Z"), "now itself is past");
        assert_eq!(at("tomorrow 09:00").as_deref(), Some("2026-12-01T07:00:00Z"));
        assert_eq!(at("24:00"), None);
    }

    #[test]
    fn presets_resolve() {
        for (_, text) in PRESETS {
            assert!(at(text).is_some(), "{text}");
        }
    }

    #[test]
    fn invalid_and_past() {
        for bad in ["", "soon", "tomorrow", "9", "1:2", "2026-13-01"] {
            assert_eq!(at(bad), None, "{bad}");
        }
        let past = parse("2020-01-01T00:00:00Z", now(), &tz());
        assert!(past.is_some_and(|t| t < now()), "a past instant parses; the caller rejects it");
    }

    #[test]
    fn labels_are_local() {
        let t = parse("+2h", now(), &tz()).expect("valid");
        assert_eq!(label(t, now(), &tz()), "mon 12:30");
        let far = parse("2099-01-01T00:00:00Z", now(), &tz()).expect("valid");
        assert_eq!(label(far, now(), &tz()), "2099-01-01 02:00");
    }
}
