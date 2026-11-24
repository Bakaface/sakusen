//! Duration text such as `1h30m`, `1.5s` or `300ms`: parsing and formatting for
//! the form every duration key in the held YAML uses.

use crate::text::quote;
use std::time::Duration;

const NS: u128 = 1;
const US: u128 = 1_000;
const MS: u128 = 1_000_000;
const S: u128 = 1_000_000_000;
const M: u128 = 60 * S;
const H: u128 = 60 * M;

/// A signed duration in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DurationNs(pub i64);

impl DurationNs {
    /// The duration when positive; zero and negative durations give `None`.
    pub fn positive(self) -> Option<Duration> {
        u64::try_from(self.0)
            .ok()
            .filter(|n| *n > 0)
            .map(Duration::from_nanos)
    }
}

fn unit(name: &str) -> Option<u128> {
    Some(match name {
        "ns" => NS,
        "us" | "µs" | "μs" => US,
        "ms" => MS,
        "s" => S,
        "m" => M,
        "h" => H,
        _ => return None,
    })
}

/// Parses duration text: an optional sign, then one or more decimal numbers
/// each with a unit (`ns`, `us`/`µs`, `ms`, `s`, `m`, `h`), or a bare `0`.
/// Errors read `time: invalid duration "x"`.
pub fn parse(text: &str) -> Result<DurationNs, String> {
    let invalid = || format!("time: invalid duration {}", quote(text));
    let mut rest = text;
    let mut negative = false;
    if let Some(r) = rest.strip_prefix('-') {
        negative = true;
        rest = r;
    } else if let Some(r) = rest.strip_prefix('+') {
        rest = r;
    }
    if rest == "0" {
        return Ok(DurationNs(0));
    }
    if rest.is_empty() {
        return Err(invalid());
    }
    let mut total: u128 = 0;
    while !rest.is_empty() {
        let int_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (int_part, after) = rest.split_at(int_len);
        let (frac_part, after) = match after.strip_prefix('.') {
            Some(a) => {
                let n = a.bytes().take_while(u8::is_ascii_digit).count();
                a.split_at(n)
            }
            None => ("", after),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return Err(invalid());
        }
        let unit_len = after
            .char_indices()
            .find(|(_, c)| *c == '.' || c.is_ascii_digit())
            .map_or(after.len(), |(i, _)| i);
        let (unit_name, after) = after.split_at(unit_len);
        if unit_name.is_empty() {
            return Err(format!("time: missing unit in duration {}", quote(text)));
        }
        let Some(scale) = unit(unit_name) else {
            return Err(format!(
                "time: unknown unit {} in duration {}",
                quote(unit_name),
                quote(text)
            ));
        };
        let whole: u128 = if int_part.is_empty() {
            0
        } else {
            int_part.parse().map_err(|_| invalid())?
        };
        let mut value = whole.checked_mul(scale).ok_or_else(invalid)?;
        let mut place = scale;
        for d in frac_part.bytes() {
            place /= 10;
            if place == 0 {
                break;
            }
            value += u128::from(d - b'0') * place;
        }
        total = total.checked_add(value).ok_or_else(invalid)?;
        if total > i64::MAX as u128 + u128::from(negative) {
            return Err(invalid());
        }
        rest = after;
    }
    let signed = i128::try_from(total).map_err(|_| invalid())?;
    let signed = if negative { -signed } else { signed };
    i64::try_from(signed).map(DurationNs).map_err(|_| invalid())
}

/// The text form: `1h30m0s`, `100ms`, `0s`.
pub fn format(d: Duration) -> String {
    let n = d.as_nanos();
    if n == 0 {
        return "0s".to_owned();
    }
    if n < S {
        let (scale, suffix) = if n < US {
            (NS, "ns")
        } else if n < MS {
            (US, "µs")
        } else {
            (MS, "ms")
        };
        return format!("{}{suffix}", fraction(n, scale));
    }
    let hours = n / H;
    let minutes = (n % H) / M;
    let seconds = fraction(n % M, S);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, m) => format!("{m}m{seconds}s"),
        (h, m) => format!("{h}h{m}m{seconds}s"),
    }
}

/// `n / scale` with the remainder as trailing-zero-free decimals.
fn fraction(n: u128, scale: u128) -> String {
    let whole = n / scale;
    let mut rem = n % scale;
    if rem == 0 {
        return whole.to_string();
    }
    let mut digits = String::new();
    let mut place = scale / 10;
    while rem > 0 && place > 0 {
        let d = rem / place;
        digits.push(char::from(b'0' + u8::try_from(d).unwrap_or(0)));
        rem %= place;
        place /= 10;
    }
    format!("{whole}.{digits}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unit_strings() {
        assert_eq!(parse("100ms"), Ok(DurationNs(100_000_000)));
        assert_eq!(parse("1h30m"), Ok(DurationNs(5_400_000_000_000)));
        assert_eq!(parse("1.5s"), Ok(DurationNs(1_500_000_000)));
        assert_eq!(parse("-2s"), Ok(DurationNs(-2_000_000_000)));
        assert_eq!(parse("0"), Ok(DurationNs(0)));
        assert_eq!(parse(""), Err("time: invalid duration \"\"".into()));
        assert_eq!(parse("5"), Err("time: missing unit in duration \"5\"".into()));
        assert_eq!(parse("5x"), Err("time: unknown unit \"x\" in duration \"5x\"".into()));
        assert_eq!(parse("abc"), Err("time: invalid duration \"abc\"".into()));
    }

    #[test]
    fn formats_unit_strings() {
        assert_eq!(format(Duration::from_secs(1800)), "30m0s");
        assert_eq!(format(Duration::from_millis(100)), "100ms");
        assert_eq!(format(Duration::from_millis(1500)), "1.5s");
        assert_eq!(format(Duration::from_secs(5400)), "1h30m0s");
        assert_eq!(format(Duration::ZERO), "0s");
        assert_eq!(format(Duration::from_secs(2)), "2s");
    }
}
