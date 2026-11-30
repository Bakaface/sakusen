//! The `retry:` block of every tier and the policy it resolves to.

use crate::file::Scalar;
use domain::duration;
use domain::text::quote;
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::time::Duration;

/// The block's keys, in the order its unknown-key error lists them.
const KEYS: [&str; 5] = ["max_attempts", "backoff_min", "backoff_max", "quota_wait", "max_resumes"];

/// One tier's `retry:` block. Unset fields inherit the next tier out.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Retry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub backoff_min: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub backoff_max: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quota_wait: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_resumes: Option<i64>,
}

/// Decodes strictly: the block rejects unknown keys even where its parent
/// tolerates them.
impl<'de> Deserialize<'de> for Retry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(RetryVisitor)
    }
}

/// The error for a scalar decoded into a type it does not fit:
/// `cannot unmarshal <tag> `<value>` into <type>`.
pub(crate) fn mismatch<E: de::Error>(tag: &str, value: &dyn std::fmt::Display, into: &str) -> E {
    E::custom(format!("cannot unmarshal {tag} `{value}` into {into}"))
}

/// An integer field: a quoted or non-integer scalar is a type error, where
/// serde would otherwise coerce or word it differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrictInt(pub i64);

impl<'de> Deserialize<'de> for StrictInt {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictIntVisitor)
    }
}

struct StrictIntVisitor;

impl Visitor<'_> for StrictIntVisitor {
    type Value = StrictInt;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an integer")
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<StrictInt, E> {
        Ok(StrictInt(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<StrictInt, E> {
        i64::try_from(v).map(StrictInt).map_err(|_| mismatch(INT_TAG, &v, "int"))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<StrictInt, E> {
        Err(mismatch("!!str", &v, "int"))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<StrictInt, E> {
        Err(mismatch("!!bool", &v, "int"))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<StrictInt, E> {
        Err(mismatch("!!float", &v, "int"))
    }
}

/// A boolean field: the YAML 1.1 words `y`, `yes`, `on` and their negatives are
/// accepted, any other scalar is a type error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrictBool(pub bool);

impl<'de> Deserialize<'de> for StrictBool {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictBoolVisitor)
    }
}

struct StrictBoolVisitor;

impl Visitor<'_> for StrictBoolVisitor {
    type Value = StrictBool;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a boolean")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<StrictBool, E> {
        Ok(StrictBool(v))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<StrictBool, E> {
        match v {
            "y" | "Y" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Ok(StrictBool(true)),
            "n" | "N" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => Ok(StrictBool(false)),
            _ => Err(mismatch("!!str", &v, "bool")),
        }
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<StrictBool, E> {
        Err(mismatch(INT_TAG, &v, "bool"))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<StrictBool, E> {
        Err(mismatch(INT_TAG, &v, "bool"))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<StrictBool, E> {
        Err(mismatch("!!float", &v, "bool"))
    }
}

const INT_TAG: &str = "!!int";
const RETRY_TYPE: &str = "config.RetryConfig";

struct RetryVisitor;

impl<'de> Visitor<'de> for RetryVisitor {
    type Value = Retry;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a retry mapping")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Retry, E> {
        Ok(Retry::default())
    }

    fn visit_none<E: de::Error>(self) -> Result<Retry, E> {
        Ok(Retry::default())
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Retry, E> {
        Err(mismatch(INT_TAG, &v, RETRY_TYPE))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Retry, E> {
        Err(mismatch(INT_TAG, &v, RETRY_TYPE))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Retry, E> {
        Err(mismatch("!!float", &v, RETRY_TYPE))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Retry, E> {
        Err(mismatch("!!bool", &v, RETRY_TYPE))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Retry, E> {
        Err(mismatch("!!str", &v, RETRY_TYPE))
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, _seq: A) -> Result<Retry, A::Error> {
        Err(de::Error::custom(format!("cannot unmarshal !!seq into {RETRY_TYPE}")))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Retry, A::Error> {
        let mut r = Retry::default();
        while let Some(key) = map.next_key::<String>()? {
            let text = |s: Option<Scalar>| s.map(|s| s.0).unwrap_or_default();
            let int = |n: Option<StrictInt>| n.map(|n| n.0);
            match key.as_str() {
                "max_attempts" => r.max_attempts = int(map.next_value()?),
                "max_resumes" => r.max_resumes = int(map.next_value()?),
                "backoff_min" => r.backoff_min = text(map.next_value()?),
                "backoff_max" => r.backoff_max = text(map.next_value()?),
                "quota_wait" => r.quota_wait = text(map.next_value()?),
                other => {
                    return Err(de::Error::custom(format!(
                        "retry: unknown field {} (valid: {})",
                        quote(other),
                        KEYS.join(", ")
                    )));
                }
            }
        }
        Ok(r)
    }
}

/// A resolved retry policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Runs after the first that a failed step gets; zero never retries.
    pub max_attempts: i64,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// Wait after a quota failure with no parsed reset; zero retries it
    /// like any other failure.
    pub quota_wait: Duration,
    pub max_resumes: i64,
}

impl Default for RetryPolicy {
    fn default() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 2,
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(15 * 60),
            quota_wait: Duration::from_secs(30 * 60),
            max_resumes: 3,
        }
    }
}

impl RetryPolicy {
    /// The policy with `r`'s set fields applied, each checked on its own.
    pub(crate) fn overlay(mut self, r: Option<&Retry>) -> Result<RetryPolicy, String> {
        let Some(r) = r else { return Ok(self) };
        for (key, value, target) in [
            ("max_attempts", r.max_attempts, &mut self.max_attempts),
            ("max_resumes", r.max_resumes, &mut self.max_resumes),
        ] {
            if let Some(n) = value {
                if n < 0 {
                    return Err(format!("invalid retry.{key} {n}: must not be negative"));
                }
                *target = n;
            }
        }
        for (key, value, target) in [
            ("backoff_min", &r.backoff_min, &mut self.backoff_min),
            ("backoff_max", &r.backoff_max, &mut self.backoff_max),
            ("quota_wait", &r.quota_wait, &mut self.quota_wait),
        ] {
            if value.is_empty() {
                continue;
            }
            let d = duration::parse(value)
                .map_err(|e| format!("invalid retry.{key} {}: {e}", quote(value)))?;
            if d.0 < 0 {
                return Err(format!("invalid retry.{key} {}: must not be negative", quote(value)));
            }
            *target = d.positive().unwrap_or(Duration::ZERO);
        }
        Ok(self)
    }

    /// The cross-field rule of a resolved policy.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.backoff_max < self.backoff_min {
            return Err(format!(
                "invalid retry: backoff_max ({}) is less than backoff_min ({})",
                duration::format(self.backoff_max),
                duration::format(self.backoff_min)
            ));
        }
        Ok(())
    }

    /// Overlays `r` and checks the result, as one config-file tier applies.
    pub(crate) fn apply(self, r: Option<&Retry>) -> Result<RetryPolicy, String> {
        let p = self.overlay(r)?;
        p.validate()?;
        Ok(p)
    }

    /// The backoff before retry number `attempt` (1-based): `backoff_min`
    /// doubled per attempt, capped at `backoff_max`, with ±20% jitter from
    /// `rnd` in `[0, 1)` that never exceeds `backoff_max`.
    pub fn next_delay(&self, attempt: u32, rnd: f64) -> Duration {
        let mut base = self.backoff_min;
        let mut i = 1;
        while i < attempt.max(1) && !base.is_zero() && base < self.backoff_max {
            base = base.saturating_mul(2);
            i += 1;
        }
        base = base.min(self.backoff_max);
        base.mul_f64(0.8 + 0.4 * rnd.clamp(0.0, 1.0)).min(self.backoff_max)
    }
}

/// Parses an `idle_timeout` value; zero disables the watchdog.
pub(crate) fn parse_idle_timeout(value: &str) -> Result<Duration, String> {
    let d = duration::parse(value).map_err(|e| format!("invalid idle_timeout {}: {e}", quote(value)))?;
    if d.0 < 0 {
        return Err(format!("invalid idle_timeout {}: must not be negative", quote(value)));
    }
    Ok(d.positive().unwrap_or(Duration::ZERO))
}

/// Each field of `r` checked alone against the defaults, in overlay
/// order; `prefix` starts each message.
pub(crate) fn field_issues(r: Option<&Retry>, prefix: &str) -> Vec<String> {
    let Some(r) = r else { return Vec::new() };
    let only = [
        Retry { max_attempts: r.max_attempts, ..Retry::default() },
        Retry { max_resumes: r.max_resumes, ..Retry::default() },
        Retry { backoff_min: r.backoff_min.clone(), ..Retry::default() },
        Retry { backoff_max: r.backoff_max.clone(), ..Retry::default() },
        Retry { quota_wait: r.quota_wait.clone(), ..Retry::default() },
    ];
    only.iter()
        .filter_map(|one| RetryPolicy::default().overlay(Some(one)).err())
        .map(|e| format!("{prefix}{e}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let p = RetryPolicy {
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(5),
            ..RetryPolicy::default()
        };
        assert_eq!(p.next_delay(1, 0.5), Duration::from_secs(1));
        assert_eq!(p.next_delay(2, 0.5), Duration::from_secs(2));
        assert_eq!(p.next_delay(4, 0.5), Duration::from_secs(5));
        assert_eq!(p.next_delay(4, 0.99), Duration::from_secs(5));
    }

    #[test]
    fn decode_is_strict_and_typed() {
        let decode = |y: &str| crate::yaml::decode_first::<Retry>(y).map(Option::unwrap);
        assert_eq!(decode("max_attempts: 2\nbackoff_min: 0").unwrap().max_attempts, Some(2));
        assert!(decode("max_attempts: \"3\"").unwrap_err().to_string().contains("cannot unmarshal !!str `3` into int"));
        assert!(decode("5").unwrap_err().to_string().contains("cannot unmarshal"));
        assert!(decode("bogus: 1").unwrap_err().to_string().contains(r#"retry: unknown field "bogus""#));
        assert!(decode("max_timeouts: 1").unwrap_err().to_string().contains(
            r#"retry: unknown field "max_timeouts" (valid: max_attempts, backoff_min, backoff_max, quota_wait, max_resumes)"#
        ));
    }

    #[test]
    fn max_attempts_counts_retries() {
        assert_eq!(RetryPolicy::default().max_attempts, 2);
        let r = Retry { max_attempts: Some(0), ..Retry::default() };
        assert_eq!(RetryPolicy::default().overlay(Some(&r)).unwrap().max_attempts, 0);
        let r = Retry { max_attempts: Some(-3), ..Retry::default() };
        assert_eq!(
            RetryPolicy::default().overlay(Some(&r)).unwrap_err(),
            "invalid retry.max_attempts -3: must not be negative"
        );
    }

    #[test]
    fn overlay_errors() {
        let r = Retry { backoff_min: "2x".into(), ..Retry::default() };
        assert_eq!(
            RetryPolicy::default().overlay(Some(&r)).unwrap_err(),
            r#"invalid retry.backoff_min "2x": time: unknown unit "x" in duration "2x""#
        );
        let r = Retry { backoff_min: "20m".into(), ..Retry::default() };
        assert_eq!(
            RetryPolicy::default().apply(Some(&r)).unwrap_err(),
            "invalid retry: backoff_max (15m0s) is less than backoff_min (20m0s)"
        );
    }
}
