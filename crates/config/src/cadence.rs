//! Routine cadences: a five-field cron expression, a descriptor such as
//! `@daily`, or `@every <duration>`, with an optional `TZ=`/`CRON_TZ=` prefix.
//! The grammar and error texts are the standard five-field cron parser's.

use domain::duration;
use std::time::Duration;

/// One cron field's accepted values, as a bit per value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub bits: u64,
    /// Written as `*` or `?` with no step above one.
    pub star: bool,
}

/// A parsed cadence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cadence {
    Cron {
        minute: Field,
        hour: Field,
        dom: Field,
        month: Field,
        dow: Field,
        /// The `TZ=` location; `None` means the daemon's local zone.
        tz: Option<String>,
    },
    /// `@every`: at least one second, whole seconds only.
    Every(Duration),
}

impl Cadence {
    /// Whether this is an `@every` interval below one minute.
    pub fn is_sub_minute(&self) -> bool {
        matches!(self, Cadence::Every(d) if *d < Duration::from_secs(60))
    }

    /// The first slot strictly after `after`. Cron fields are read in the `TZ=`
    /// zone, else the process's local zone; `None` when no slot falls within
    /// five years.
    pub fn next_after(&self, after: jiff::Timestamp) -> Option<jiff::Timestamp> {
        match self {
            Cadence::Every(d) => {
                let whole = jiff::Timestamp::from_second(after.as_second()).ok()?;
                let secs = i64::try_from(d.as_secs()).ok()?;
                whole.checked_add(jiff::SignedDuration::from_secs(secs)).ok()
            }
            Cadence::Cron { minute, hour, dom, month, dow, tz } => {
                let zone = match tz {
                    Some(name) => jiff::tz::TimeZone::get(name).ok()?,
                    None => jiff::tz::TimeZone::system(),
                };
                let has = |f: &Field, v: i64| u32::try_from(v).ok().and_then(|v| 1u64.checked_shl(v)).is_some_and(|bit| f.bits & bit != 0);
                let mut date = after.to_zoned(zone.clone()).date();
                for _ in 0..(5 * 366) {
                    let dom_ok = has(dom, i64::from(date.day()));
                    let dow_ok = has(dow, i64::from(date.weekday().to_sunday_zero_offset()));
                    // As cron: either field written as `*` makes both
                    // required, else either one matches.
                    let day_ok = if dom.star || dow.star { dom_ok && dow_ok } else { dom_ok || dow_ok };
                    if has(month, i64::from(date.month())) && day_ok {
                        for h in (0..24i8).filter(|h| has(hour, i64::from(*h))) {
                            for m in (0..60i8).filter(|m| has(minute, i64::from(*m))) {
                                let Ok(at) = date.at(h, m, 0, 0).to_zoned(zone.clone()) else {
                                    continue;
                                };
                                if at.timestamp() > after {
                                    return Some(at.timestamp());
                                }
                            }
                        }
                    }
                    date = date.tomorrow().ok()?;
                }
                None
            }
        }
    }
}

struct Bounds {
    min: u32,
    max: u32,
    names: &'static [(&'static str, u32)],
}

const MINUTES: Bounds = Bounds { min: 0, max: 59, names: &[] };
const HOURS: Bounds = Bounds { min: 0, max: 23, names: &[] };
const DOM: Bounds = Bounds { min: 1, max: 31, names: &[] };
const MONTHS: Bounds = Bounds {
    min: 1,
    max: 12,
    names: &[
        ("jan", 1),
        ("feb", 2),
        ("mar", 3),
        ("apr", 4),
        ("may", 5),
        ("jun", 6),
        ("jul", 7),
        ("aug", 8),
        ("sep", 9),
        ("oct", 10),
        ("nov", 11),
        ("dec", 12),
    ],
};
const DOW: Bounds = Bounds {
    min: 0,
    max: 6,
    names: &[("sun", 0), ("mon", 1), ("tue", 2), ("wed", 3), ("thu", 4), ("fri", 5), ("sat", 6)],
};

/// Parses a cadence; the error is the library's text.
pub fn parse(spec: &str) -> Result<Cadence, String> {
    if spec.is_empty() {
        return Err("empty spec string".to_owned());
    }
    let mut spec = spec;
    let mut tz = None;
    if spec.starts_with("TZ=") || spec.starts_with("CRON_TZ=") {
        let (head, rest) = spec.split_once(' ').unwrap_or((spec, ""));
        let name = head.split_once('=').map_or("", |(_, v)| v);
        if let Err(e) = jiff::tz::TimeZone::get(name) {
            return Err(format!("provided bad location {name}: {e}"));
        }
        tz = Some(name.to_owned());
        spec = rest.trim();
    }
    if spec.starts_with('@') {
        return descriptor(spec, tz);
    }
    let fields: Vec<&str> = spec.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(format!(
            "expected exactly 5 fields, found {}: [{}]",
            fields.len(),
            fields.join(" ")
        ));
    }
    let get = |i: usize, b: &Bounds| field(fields.get(i).copied().unwrap_or_default(), b);
    Ok(Cadence::Cron {
        minute: get(0, &MINUTES)?,
        hour: get(1, &HOURS)?,
        dom: get(2, &DOM)?,
        month: get(3, &MONTHS)?,
        dow: get(4, &DOW)?,
        tz,
    })
}

fn descriptor(spec: &str, tz: Option<String>) -> Result<Cadence, String> {
    let fixed = |minute: &str, hour: &str, dom: &str, month: &str, dow: &str| -> Result<Cadence, String> {
        Ok(Cadence::Cron {
            minute: field(minute, &MINUTES)?,
            hour: field(hour, &HOURS)?,
            dom: field(dom, &DOM)?,
            month: field(month, &MONTHS)?,
            dow: field(dow, &DOW)?,
            tz: tz.clone(),
        })
    };
    match spec {
        "@yearly" | "@annually" => fixed("0", "0", "1", "1", "*"),
        "@monthly" => fixed("0", "0", "1", "*", "*"),
        "@weekly" => fixed("0", "0", "*", "*", "0"),
        "@daily" | "@midnight" => fixed("0", "0", "*", "*", "*"),
        "@hourly" => fixed("0", "*", "*", "*", "*"),
        _ => {
            let Some(text) = spec.strip_prefix("@every ") else {
                return Err(format!("unrecognized descriptor: {spec}"));
            };
            let d = duration::parse(text).map_err(|e| format!("failed to parse duration {spec}: {e}"))?;
            // Below one second rounds up to one; sub-second parts drop.
            let secs = d.0.max(0) / 1_000_000_000;
            Ok(Cadence::Every(Duration::from_secs(u64::try_from(secs.max(1)).unwrap_or(1))))
        }
    }
}

fn field(text: &str, b: &Bounds) -> Result<Field, String> {
    let mut out = Field { bits: 0, star: false };
    for expr in text.split(',') {
        let (bits, star) = range(expr, b)?;
        out.bits |= bits;
        out.star |= star;
    }
    Ok(out)
}

fn range(expr: &str, b: &Bounds) -> Result<(u64, bool), String> {
    let parts: Vec<&str> = expr.split('/').collect();
    let first = parts.first().copied().unwrap_or_default();
    let ends: Vec<&str> = first.split('-').collect();
    let single = ends.len() == 1;
    let low = ends.first().copied().unwrap_or_default();
    let (start, mut end, mut star) = if low == "*" || low == "?" {
        (b.min, b.max, true)
    } else {
        let start = int_or_name(low, b)?;
        let end = match ends.as_slice() {
            [_] => start,
            [_, high] => int_or_name(high, b)?,
            _ => return Err(format!("too many hyphens: {expr}")),
        };
        (start, end, false)
    };
    let step = match parts.as_slice() {
        [_] => 1,
        [_, step] => {
            let step = int(step)?;
            if single {
                end = b.max;
            }
            if step > 1 {
                star = false;
            }
            step
        }
        _ => return Err(format!("too many slashes: {expr}")),
    };
    if start < b.min {
        return Err(format!("beginning of range ({start}) below minimum ({}): {expr}", b.min));
    }
    if end > b.max {
        return Err(format!("end of range ({end}) above maximum ({}): {expr}", b.max));
    }
    if start > end {
        return Err(format!("beginning of range ({start}) beyond end of range ({end}): {expr}"));
    }
    if step == 0 {
        return Err(format!("step of range should be a positive number: {expr}"));
    }
    let mut bits = 0u64;
    let mut v = start;
    while v <= end {
        bits |= 1u64 << v;
        v = v.saturating_add(step);
    }
    Ok((bits, star))
}

fn int_or_name(text: &str, b: &Bounds) -> Result<u32, String> {
    let lower = text.to_ascii_lowercase();
    if let Some((_, v)) = b.names.iter().find(|(n, _)| *n == lower) {
        return Ok(*v);
    }
    int(text)
}

/// A base-10 integer field, rejecting negative numbers.
fn int(text: &str) -> Result<u32, String> {
    let n: i64 = text.parse().map_err(|e: std::num::ParseIntError| {
        let cause = match e.kind() {
            std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow => "value out of range",
            _ => "invalid syntax",
        };
        format!("failed to parse int from {text}: parsing {}: {cause}", domain::text::quote(text))
    })?;
    if n < 0 {
        return Err(format!("negative number ({n}) not allowed: {text}"));
    }
    // Anything above 63 is out of every field's range anyway.
    Ok(u32::try_from(n).unwrap_or(u32::MAX).min(64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_tested_forms() {
        for spec in ["0 3 * * *", "*/15 * * * *", "0 3 * * 1", "@every 5m", "@daily", "@hourly", "@weekly", "0 9 * JAN-MAR mon-fri"] {
            assert!(parse(spec).is_ok(), "{spec}");
        }
        assert_eq!(parse("@every 30s"), Ok(Cadence::Every(Duration::from_secs(30))));
        assert!(parse("@every 30s").is_ok_and(|c| c.is_sub_minute()));
        assert_eq!(parse("@every 10ms"), Ok(Cadence::Every(Duration::from_secs(1))));
    }

    #[test]
    fn rejects_with_library_text() {
        assert_eq!(parse("garbage"), Err("expected exactly 5 fields, found 1: [garbage]".to_owned()));
        assert_eq!(parse("@nope"), Err("unrecognized descriptor: @nope".to_owned()));
        assert_eq!(parse("60 * * * *"), Err("end of range (60) above maximum (59): 60".to_owned()));
        assert_eq!(parse("* * 0 * *"), Err("beginning of range (0) below minimum (1): 0".to_owned()));
        assert_eq!(parse("5-1 * * * *"), Err("beginning of range (5) beyond end of range (1): 5-1".to_owned()));
        assert_eq!(parse("*/0 * * * *"), Err("step of range should be a positive number: */0".to_owned()));
        assert_eq!(
            parse("x * * * *"),
            Err("failed to parse int from x: parsing \"x\": invalid syntax".to_owned())
        );
        assert_eq!(parse(""), Err("empty spec string".to_owned()));
        assert!(parse("@every x").is_err_and(|e| e.starts_with("failed to parse duration @every x: ")));
    }

    #[test]
    fn next_slot_is_strictly_after() {
        let t: jiff::Timestamp = "2026-01-01T10:00:30.5Z".parse().unwrap();
        let every = parse("@every 1h").unwrap();
        assert_eq!(every.next_after(t), Some("2026-01-01T11:00:30Z".parse().unwrap()));
        let cron = parse("TZ=UTC 0 3 * * *").unwrap();
        assert_eq!(cron.next_after(t), Some("2026-01-02T03:00:00Z".parse().unwrap()));
        let exact: jiff::Timestamp = "2026-01-02T03:00:00Z".parse().unwrap();
        assert_eq!(cron.next_after(exact), Some("2026-01-03T03:00:00Z".parse().unwrap()));
        let never = parse("TZ=UTC 0 0 31 2 *").unwrap();
        assert_eq!(never.next_after(t), None);
    }

    #[test]
    fn steps_and_lists() {
        let Ok(Cadence::Cron { minute, hour, .. }) = parse("0,30 */6 * * *") else {
            panic!("parse failed");
        };
        assert_eq!(minute.bits, 1 | (1 << 30));
        assert_eq!(hour.bits, 1 | (1 << 6) | (1 << 12) | (1 << 18));
        assert!(!hour.star);
    }
}
