//! Step failure classes, the raw stream's result line and exit-0 error results.
//!
//! Each pattern is a small matcher rather than a regular expression; it
//! finds the same match start, which is all the reason needs.

use jiff::civil::Time;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ToSpan};
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::Duration;

/// Whether a failed step is worth retrying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Transient,
    Quota,
    Timeout,
    Permanent,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Transient => "transient",
            Class::Quota => "quota",
            Class::Timeout => "timeout",
            Class::Permanent => "permanent",
        }
    }

    pub fn parse(s: &str) -> Option<Class> {
        match s {
            "transient" => Some(Class::Transient),
            "quota" => Some(Class::Quota),
            "timeout" => Some(Class::Timeout),
            "permanent" => Some(Class::Permanent),
            _ => None,
        }
    }
}

/// The last `"type":"result"` event of a raw stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawResult {
    pub is_error: bool,
    pub result: String,
}

/// The classification of a failed step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub class: Class,
    pub reason: String,
    /// When a quota failure's limit resets, when the text says so.
    pub reset_at: Option<Timestamp>,
}

/// Everything known about a failed step.
#[derive(Debug, Default)]
pub struct Input<'a> {
    pub exit_code: i32,
    pub log_tail: &'a str,
    pub result_text: &'a str,
    pub raw: Option<&'a RawResult>,
}

/// Ends the error of an idle timeout that repeated the previous idle run's output; such a failure
/// is not retried (unpinned text).
pub const IDLE_REPEATED: &str = " (same output as the previous idle timeout; not retrying)";

const MAX_REASON_BYTES: usize = 200;
/// A result longer than this is real output, never an error message.
const MAX_ERROR_RESULT_BYTES: usize = 1024;
/// A raw stream line longer than this is skipped.
const MAX_RAW_LINE_BYTES: usize = 16 * 1024 * 1024;

/// A matcher returns the byte offset where its first match starts.
type Matcher = fn(&str) -> Option<usize>;

fn find_ci(text: &str, needle: &str) -> Option<usize> {
    // ASCII lowering keeps byte offsets.
    text.to_ascii_lowercase().find(needle)
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `\b<word>\b` for a word made of word characters.
fn find_word(text: &str, word: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(i) = text.get(from..).and_then(|t| t.find(word)) {
        let at = from.saturating_add(i);
        let end = at.saturating_add(word.len());
        let before = at == 0 || bytes.get(at.wrapping_sub(1)).is_none_or(|b| !is_word(*b));
        let after = bytes.get(end).is_none_or(|b| !is_word(*b));
        if before && after {
            return Some(at);
        }
        from = at.saturating_add(1);
    }
    None
}

/// Pattern whitespace: ASCII space, tab, newline, form feed and carriage
/// return.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

/// `(?m)^\s*<rest>`: the start of the first line whose text after leading
/// whitespace satisfies `rest`.
fn find_line_start(text: &str, rest: impl Fn(&str) -> bool) -> Option<usize> {
    let mut offset = 0;
    for line in text.split('\n') {
        if rest(line.trim_start_matches(is_space)) {
            return Some(offset);
        }
        offset = offset.saturating_add(line.len()).saturating_add(1);
    }
    None
}

fn word_ends_at(s: &str, n: usize) -> bool {
    s.as_bytes().get(n).is_none_or(|b| !is_word(*b))
}

fn api_error(text: &str) -> Option<usize> {
    find_line_start(text, |l| {
        let Some(code) = l.strip_prefix("API Error: ") else { return false };
        let digits = code.as_bytes();
        let three = digits.len() >= 3 && digits.iter().take(3).all(u8::is_ascii_digit);
        three
            && (code.starts_with('5') || code.starts_with("429"))
            && word_ends_at(code, 3)
    })
}

fn overloaded_line(text: &str) -> Option<usize> {
    find_line_start(text, |l| l.starts_with("Overloaded") && word_ends_at(l, "Overloaded".len()))
}

fn api_error_type(text: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text.get(from..).and_then(|t| t.find("\"type\"")) {
        let at = from.saturating_add(i);
        let rest = text.get(at.saturating_add(6)..).unwrap_or_default();
        if let Some(r) = rest.trim_start_matches(is_space).strip_prefix(':')
            && r.trim_start_matches(is_space).starts_with("\"api_error\"")
        {
            return Some(at);
        }
        from = at.saturating_add(1);
    }
    None
}

fn earliest(text: &str, needles: &[&str]) -> Option<usize> {
    needles.iter().filter_map(|n| text.find(n)).min()
}

const QUOTA: [Matcher; 4] = [
    |t| find_ci(t, "usage limit reached"),
    |t| find_ci(t, "5-hour limit reached"),
    |t| {
        let lower = t.to_ascii_lowercase();
        earliest(&lower, &["you've hit your limit", "you\u{2019}ve hit your limit"])
    },
    |t| find_ci(t, "spend limit"),
];

const PERMANENT: [Matcher; 1] = [|t| find_ci(t, "credit balance is too low")];

const TRANSIENT: [Matcher; 13] = [
    api_error,
    |t| t.find("overloaded_error"),
    |t| t.find("rate_limit_error"),
    api_error_type,
    overloaded_line,
    |t| t.find("Too Many Requests"),
    |t| {
        earliest(
            t,
            &["502 Bad Gateway", "503 Service Unavailable", "504 Gateway Timeout", "504 Gateway Time-out"],
        )
    },
    |t| find_word(t, "ECONNRESET"),
    |t| find_word(t, "ETIMEDOUT"),
    |t| find_ci(t, "socket hang up"),
    |t| t.find("fetch failed"),
    |t| find_line_start(t, |l| l.starts_with("Connection error")),
    |t| find_line_start(t, |l| l.starts_with("Request timed out")),
];

/// The first text matching any matcher, and the capped line holding the
/// match.
fn match_any<'t>(texts: &[&'t str], matchers: &[Matcher]) -> Option<(&'t str, String)> {
    for text in texts {
        if text.is_empty() {
            continue;
        }
        for m in matchers {
            let Some(at) = m(text) else { continue };
            let head = text.get(..at).unwrap_or_default();
            let start = head.rfind('\n').map_or(0, |i| i.saturating_add(1));
            let tail = text.get(at..).unwrap_or_default();
            let end = tail.find('\n').map_or(text.len(), |i| at.saturating_add(i));
            return Some((text, cap_reason(text.get(start..end).unwrap_or_default())));
        }
    }
    None
}

fn cap_reason(s: &str) -> String {
    let s = s.trim();
    if s.len() <= MAX_REASON_BYTES {
        return s.to_owned();
    }
    let mut cut = MAX_REASON_BYTES;
    while !s.is_char_boundary(cut) {
        cut = cut.saturating_sub(1);
    }
    s.get(..cut).unwrap_or_default().to_owned()
}

/// The first non-blank line of `text`, trimmed and capped like a reason.
pub fn first_line(text: &str) -> String {
    text.split('\n')
        .find(|l| !l.trim().is_empty())
        .map(cap_reason)
        .unwrap_or_default()
}

/// Classifies a failed step from its result and output.
pub fn classify(input: &Input<'_>, now: Timestamp) -> Failure {
    let mut texts: Vec<&str> = Vec::new();
    if let Some(raw) = input.raw {
        texts.push(&raw.result);
    }
    texts.push(input.result_text);
    texts.push(input.log_tail);
    if let Some((text, reason)) = match_any(&texts, &QUOTA) {
        return Failure { class: Class::Quota, reason, reset_at: parse_reset_at(text, now) };
    }
    if let Some((_, reason)) = match_any(&texts, &PERMANENT) {
        return Failure { class: Class::Permanent, reason, reset_at: None };
    }
    if let Some((_, reason)) = match_any(&texts, &TRANSIENT) {
        return Failure { class: Class::Transient, reason, reset_at: None };
    }
    let reason = texts
        .iter()
        .map(|t| first_line(t))
        .find(|l| !l.is_empty())
        .unwrap_or_else(|| format!("exit {}", input.exit_code));
    Failure { class: Class::Permanent, reason, reset_at: None }
}

/// `usage limit reached|<epoch>`, else `resets <h>[:<mm>]am|pm [(<zone>)]` as the next such
/// wall-clock time after `now`.
fn parse_reset_at(text: &str, now: Timestamp) -> Option<Timestamp> {
    let lower = text.to_ascii_lowercase();
    const EPOCH: &str = "usage limit reached|";
    if let Some(i) = lower.find(EPOCH) {
        let digits: String = lower
            .get(i.saturating_add(EPOCH.len())..)
            .unwrap_or_default()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !digits.is_empty() {
            let epoch: i64 = digits.parse().ok()?;
            return Timestamp::from_second(epoch).ok();
        }
    }
    let (hour, minute, pm, zone) = find_resets(text, &lower)?;
    if !(1..=12).contains(&hour) || minute > 59 {
        return None;
    }
    let hour = (hour % 12).saturating_add(if pm { 12 } else { 0 });
    let tz = match zone {
        Some(name) => TimeZone::get(name.trim()).ok()?,
        None => TimeZone::system(),
    };
    let local = now.to_zoned(tz.clone());
    let at = Time::new(i8::try_from(hour).ok()?, i8::try_from(minute).ok()?, 0, 0).ok()?;
    let today = local.date().to_datetime(at).to_zoned(tz.clone()).ok()?;
    if today.timestamp() > now {
        return Some(today.timestamp());
    }
    let tomorrow = local.date().checked_add(1.day()).ok()?;
    Some(tomorrow.to_datetime(at).to_zoned(tz).ok()?.timestamp())
}

/// The first `\bresets\s+(\d{1,2})(?::(\d{2}))?\s*(am|pm)(?:\s*\(([^)]+)\))?`
/// match: hour, minute, pm, zone.
fn find_resets<'t>(text: &'t str, lower: &str) -> Option<(u32, u32, bool, Option<&'t str>)> {
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(i) = lower.get(from..).and_then(|t| t.find("resets")) {
        let at = from.saturating_add(i);
        from = at.saturating_add(1);
        if at > 0 && bytes.get(at.wrapping_sub(1)).is_some_and(|b| is_word(*b)) {
            continue;
        }
        let after = at.saturating_add(6);
        let rest = lower.get(after..).unwrap_or_default();
        let trimmed = rest.trim_start_matches(is_space);
        if trimmed.len() == rest.len() {
            continue;
        }
        let base = after.saturating_add(rest.len().saturating_sub(trimmed.len()));
        for hour_len in [2usize, 1] {
            if let Some(found) = resets_tail(text, lower, base, hour_len) {
                return Some(found);
            }
        }
    }
    None
}

fn resets_tail<'t>(text: &'t str, lower: &str, base: usize, hour_len: usize) -> Option<(u32, u32, bool, Option<&'t str>)> {
    let hour_text = lower.get(base..base.saturating_add(hour_len))?;
    if !hour_text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hour: u32 = hour_text.parse().ok()?;
    let mut pos = base.saturating_add(hour_len);
    let mut minute = 0;
    if let Some(m) = lower.get(pos..).and_then(|r| r.strip_prefix(':'))
        && let Some(mm) = m.get(..2)
        && mm.bytes().all(|b| b.is_ascii_digit())
    {
        minute = mm.parse().ok()?;
        pos = pos.saturating_add(3);
    }
    let rest = lower.get(pos..)?;
    let trimmed = rest.trim_start_matches(is_space);
    let pm = if trimmed.starts_with("pm") {
        true
    } else if trimmed.starts_with("am") {
        false
    } else {
        return None;
    };
    let pos = pos.saturating_add(rest.len().saturating_sub(trimmed.len())).saturating_add(2);
    let zone = text.get(pos..).and_then(|r| {
        let r = r.trim_start_matches(is_space).strip_prefix('(')?;
        let end = r.find(')')?;
        let name = r.get(..end)?;
        (!name.is_empty()).then_some(name)
    });
    Some((hour, minute, pm, zone))
}

/// When to retry after a quota failure: a minute past its reset, clamped to between a minute and a
/// day from now; `quota_wait` from now when the reset is unknown.
pub fn quota_retry_at(quota_wait: Duration, f: &Failure, now: Timestamp) -> Timestamp {
    let add = |t: Timestamp, s: Span| t.checked_add(s).unwrap_or(t);
    let Some(reset) = f.reset_at else {
        return now.checked_add(quota_wait).unwrap_or(now);
    };
    let at = add(reset, 1.minute());
    let earliest = add(now, 1.minute());
    let latest = add(now, 24.hours());
    at.clamp(earliest, latest)
}

/// Parses one raw stream line into its result event.
fn parse_raw_line(line: &[u8]) -> Option<RawResult> {
    #[derive(serde::Deserialize)]
    struct Event {
        #[serde(default, rename = "type")]
        kind: String,
        #[serde(default)]
        is_error: bool,
        #[serde(default)]
        result: String,
    }
    let ev: Event = serde_json::from_slice(line).ok()?;
    (ev.kind == "result").then_some(RawResult { is_error: ev.is_error, result: ev.result })
}

/// The last `"type":"result"` event of a raw JSON-lines stream; `None` when the file is missing,
/// empty or holds none.
pub async fn read_raw_result(path: &Path) -> Option<RawResult> {
    let bytes = tokio::fs::read(path).await.ok()?;
    bytes
        .split(|b| *b == b'\n')
        .rev()
        .filter(|l| l.len() <= MAX_RAW_LINE_BYTES)
        .find_map(|l| parse_raw_line(l.strip_suffix(b"\r").unwrap_or(l)))
}

/// Whether a step that exited 0 returned an error: the raw stream flags it, or the whole short
/// result is an error message.
pub fn exit_zero_error_result(result_text: &str, raw: Option<&RawResult>) -> bool {
    if raw.is_some_and(|r| r.is_error) {
        return true;
    }
    let text = result_text.trim();
    if text.is_empty() || text.len() > MAX_ERROR_RESULT_BYTES {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    let usage = ["usage limit reached", "claude usage limit reached", "claude ai usage limit reached"]
        .iter()
        .any(|p| lower.starts_with(p));
    text.starts_with("API Error")
        || usage
        || lower.starts_with("5-hour limit reached")
        || lower.starts_with("you've hit your limit")
        || lower.starts_with("you\u{2019}ve hit your limit")
        || (text.starts_with("Overloaded") && word_ends_at(text, "Overloaded".len()))
}

/// One JSON-lines transcript entry, as far as the error-turn check reads it.
#[derive(serde::Deserialize)]
struct TranscriptEntry {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default, rename = "isApiErrorMessage")]
    is_api_error: bool,
    #[serde(default)]
    message: TranscriptMessage,
}

#[derive(Default, serde::Deserialize)]
struct TranscriptMessage {
    #[serde(default)]
    content: serde_json::Value,
}

/// An assistant message's text: the plain string content, or the `text`
/// parts of an array joined by newlines.
fn assistant_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter(|p| p.get("type").and_then(serde_json::Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(serde_json::Value::as_str))
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The error a tmux turn ended on, from the last assistant entry of its JSON-lines transcript: one
/// flagged `isApiErrorMessage`, or whose whole short text is an API or usage-limit error. A missing
/// or unreadable transcript, one with no assistant turn, or a real reply that only quotes an error
/// gives `None`.
pub async fn transcript_error_turn(path: &Path, now: Timestamp) -> Option<Failure> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let last = bytes
        .split(|b| *b == b'\n')
        .rev()
        .filter(|l| l.len() <= MAX_RAW_LINE_BYTES)
        .filter_map(|l| serde_json::from_slice::<TranscriptEntry>(l.strip_suffix(b"\r").unwrap_or(l)).ok())
        .find(|e| e.kind == "assistant")?;
    let text = assistant_text(&last.message.content);
    if !last.is_api_error && !exit_zero_error_result(&text, None) {
        return None;
    }
    let f = classify(&Input { result_text: &text, ..Input::default() }, now);
    if matches!(f.class, Class::Transient | Class::Quota) {
        return Some(f);
    }
    if last.is_api_error {
        let line = first_line(&text);
        let reason = if line.is_empty() { "API error message".to_owned() } else { line };
        return Some(Failure { class: Class::Transient, reason, reset_at: None });
    }
    None
}

/// A uniform value in `[0, 1)` for the backoff jitter.
pub fn jitter() -> f64 {
    let bits = RandomState::new().hash_one(Timestamp::now()) >> 11;
    // 53 random bits over 2^53; both fit an f64 mantissa exactly.
    bits as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(text: &str) -> Class {
        classify(&Input { exit_code: 1, log_tail: text, ..Input::default() }, Timestamp::now()).class
    }

    #[test]
    fn classes() {
        for (text, want) in [
            ("API Error: 500 Internal server error", Class::Transient),
            ("API Error: 429 rate limited", Class::Transient),
            ("API Error: 400 invalid request", Class::Permanent),
            (r#"{"type": "api_error", "message": "x"}"#, Class::Transient),
            ("  Overloaded", Class::Transient),
            ("504 Gateway Time-out", Class::Transient),
            ("Error: read ECONNRESET", Class::Transient),
            ("Error: Socket hang up", Class::Transient),
            ("Connection error.", Class::Transient),
            ("You\u{2019}ve hit your limit", Class::Quota),
            ("usage limit reached\nCredit balance is too low", Class::Quota),
            ("Credit balance is too low\nAPI Error: 529 overloaded_error", Class::Permanent),
            ("We discussed the rate limit and the 429 handling", Class::Permanent),
        ] {
            assert_eq!(class(text), want, "{text}");
        }
    }

    #[test]
    fn reason_is_the_matched_line() {
        let f = classify(
            &Input { exit_code: 3, log_tail: "a\n  x overloaded_error y \nb", ..Input::default() },
            Timestamp::now(),
        );
        assert_eq!(f.reason, "x overloaded_error y");
        let f = classify(&Input { exit_code: 3, ..Input::default() }, Timestamp::now());
        assert_eq!(f.reason, "exit 3");
    }

    #[test]
    fn resets() {
        let now: Timestamp = "2026-11-12T10:00:00Z".parse().unwrap();
        let f = classify(&Input { log_tail: "usage limit reached|1800000000", ..Input::default() }, now);
        assert_eq!(f.reset_at, Timestamp::from_second(1_800_000_000).ok());
        let f = classify(&Input { log_tail: "limit reached, resets 3:30pm (UTC). usage limit reached", ..Input::default() }, now);
        assert_eq!(f.reset_at, "2026-11-12T15:30:00Z".parse().ok());
        let f = classify(&Input { log_tail: "usage limit reached; resets 9am (UTC)", ..Input::default() }, now);
        assert_eq!(f.reset_at, "2026-11-13T09:00:00Z".parse().ok());
        let f = classify(&Input { log_tail: "usage limit reached; resets 9am (Nowhere/Zone)", ..Input::default() }, now);
        assert_eq!(f.reset_at, None);
    }

    #[test]
    fn exit_zero_errors() {
        assert!(exit_zero_error_result("Claude AI usage limit reached", None));
        assert!(exit_zero_error_result("Overloaded", None));
        assert!(!exit_zero_error_result("The fix handles API Error: 529", None));
        assert!(!exit_zero_error_result(&format!("API Error: 529 {}", "x".repeat(1100)), None));
        let raw = RawResult { is_error: true, result: "x".into() };
        assert!(exit_zero_error_result("fine", Some(&raw)));
    }

    #[test]
    fn assistant_text_forms() {
        assert_eq!(assistant_text(&serde_json::json!("plain")), "plain");
        let parts = serde_json::json!([{"type": "text", "text": "a"}, {"type": "tool_use"}, {"type": "text", "text": "b"}]);
        assert_eq!(assistant_text(&parts), "a\nb");
        assert_eq!(assistant_text(&serde_json::json!(3)), "");
    }
}
