//! Text helpers of the pre-merge verify command: the output cap, the salient failure lines, the
//! output tail, the `verify.log` block and the failure detail.

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// The output tail written to the task log.
pub(crate) const LOG_TAIL_BYTES: usize = 16 << 10;
/// The output tail carried in the error.
const DETAIL_TAIL_BYTES: usize = 2 << 10;
/// The salient block cap.
const SALIENT_BYTES: usize = 2 << 10;
/// The output kept per run.
const OUTPUT_BYTES: usize = 50 << 20;

const FAIL_CONTEXT_LINES: usize = 5;
const FAIL_PRECEDING_LINES: usize = 3;
const PANIC_CONTEXT_LINES: usize = 4;
const RACE_CONTEXT_LINES: usize = 4;

/// The largest char boundary at or below `i`.
fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The smallest char boundary at or above `i`.
fn ceil_boundary(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Keeps the first 50 MiB of a run's output and notes what was dropped.
pub(crate) fn cap_output(output: String) -> String {
    if output.len() <= OUTPUT_BYTES {
        return output;
    }
    let keep = floor_boundary(&output, OUTPUT_BYTES);
    let dropped = output.len() - keep;
    let mut s = output.get(..keep).unwrap_or_default().to_owned();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    let _ = writeln!(s, "... (output truncated: {dropped} bytes over the {} MB cap)", OUTPUT_BYTES >> 20);
    s
}

/// At most `max` bytes from the end of the trimmed output, starting at a
/// line boundary when one is available.
pub(crate) fn output_tail(output: &str, max: usize) -> String {
    let s = output.trim();
    if s.len() <= max {
        return s.to_owned();
    }
    let start = ceil_boundary(s, s.len() - max);
    let mut tail = s.get(start..).unwrap_or_default();
    if let Some(i) = tail.find('\n')
        && i + 1 < tail.len()
    {
        tail = tail.get(i + 1..).unwrap_or_default();
    }
    format!("... (truncated)\n{tail}")
}

/// The line without a leading `[<task>] ` runner prefix.
fn body(line: &str) -> &str {
    let Some(rest) = line.strip_prefix('[') else { return line };
    let Some(end) = rest.find("] ") else { return line };
    let name = rest.get(..end).unwrap_or_default();
    if name.is_empty() || name.contains(|c: char| c == ']' || c.is_whitespace()) {
        return line;
    }
    rest.get(end + 2..).unwrap_or(line)
}

/// Whether the line holds `_test.go:<digits>:`.
fn is_test_file_line(line: &str) -> bool {
    line.match_indices("_test.go:").any(|(i, m)| {
        let after = line.get(i + m.len()..).unwrap_or_default();
        let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        digits > 0 && after.get(digits..).is_some_and(|r| r.starts_with(':'))
    })
}

fn is_fail(l: &str) -> bool {
    body(l).trim_start_matches([' ', '\t']).starts_with("--- FAIL:")
}

fn is_panic(l: &str) -> bool {
    body(l).trim().starts_with("panic:")
}

fn is_race(l: &str) -> bool {
    l.contains("WARNING: DATA RACE")
}

fn is_pkg_fail(l: &str) -> bool {
    body(l).starts_with("FAIL\t")
}

fn is_marker(l: &str) -> bool {
    is_fail(l) || is_panic(l) || is_race(l) || is_pkg_fail(l)
}

/// Picked lines, each kept once.
#[derive(Default)]
struct Picked<'a> {
    lines: Vec<&'a str>,
    seen: BTreeSet<&'a str>,
}

impl<'a> Picked<'a> {
    fn add(&mut self, line: &'a str) {
        if self.seen.insert(line) {
            self.lines.push(line);
        }
    }
}

/// The lines that identify what failed, each once, in output order, capped
/// at 2 KiB; empty when there are none.
pub(crate) fn salient_lines(output: &str) -> String {
    let lines: Vec<&str> = output.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut picked = Picked::default();
    for (i, &l) in lines.iter().enumerate() {
        if is_fail(l) {
            // In -v output the assertion precedes the FAIL line.
            let mut start = i;
            while start > 0 && i - start < FAIL_PRECEDING_LINES {
                let Some(&prev) = lines.get(start - 1) else { break };
                if !is_test_file_line(prev) || is_marker(prev) {
                    break;
                }
                start -= 1;
            }
            for &p in lines.get(start..i).unwrap_or_default() {
                picked.add(p);
            }
            picked.add(l);
            for &n in lines.iter().skip(i + 1).take(FAIL_CONTEXT_LINES) {
                let b = body(n);
                if b.is_empty() || !(b.starts_with(' ') || b.starts_with('\t')) || is_marker(n) {
                    break;
                }
                picked.add(n);
            }
        } else if is_panic(l) || is_race(l) {
            picked.add(l);
            let limit = if is_panic(l) { PANIC_CONTEXT_LINES } else { RACE_CONTEXT_LINES };
            let mut taken = 0;
            for &n in lines.iter().skip(i + 1) {
                if taken >= limit {
                    break;
                }
                if body(n).trim().is_empty() {
                    continue;
                }
                if is_marker(n) {
                    break;
                }
                picked.add(n);
                taken += 1;
            }
        } else if is_pkg_fail(l) {
            picked.add(l);
        }
    }
    let picked = picked.lines;
    let mut b = String::new();
    for (i, l) in picked.iter().enumerate() {
        if b.len() + l.len() + 1 > SALIENT_BYTES {
            let _ = write!(b, "... ({} more salient lines)", picked.len() - i);
            break;
        }
        b.push_str(l);
        b.push('\n');
    }
    b.trim_end_matches('\n').to_owned()
}

/// ` after <n> attempts` for a command that ran more than once.
pub(crate) fn attempts_suffix(attempts: u32) -> String {
    if attempts > 1 { format!(" after {attempts} attempts") } else { String::new() }
}

/// One run's block of `verify.log`.
pub(crate) fn log_block(
    attempt: u32,
    total: u32,
    time: &str,
    tip: &str,
    command: &str,
    output: &str,
    outcome: &str,
) -> String {
    let mut b = format!("=== verify attempt {attempt}/{total} {time} tip {tip} : {command} ===\n");
    b.push_str(output);
    if !output.is_empty() && !output.ends_with('\n') {
        b.push('\n');
    }
    let _ = writeln!(b, "=== verify attempt {attempt}/{total}: {outcome} ===");
    b
}

/// The failure reason after `verify command failed: `.
pub(crate) fn failure_detail(command: &str, reason: &str, attempts: u32, output: &str, log_path: &str) -> String {
    let mut detail = format!("`{command}` {reason}{}", attempts_suffix(attempts));
    if !log_path.is_empty() {
        let _ = write!(detail, "\nFull output: {log_path}");
    }
    let salient = salient_lines(output);
    if !salient.is_empty() {
        let _ = write!(detail, "\nFailures:\n{salient}");
    }
    let tail = output_tail(output, DETAIL_TAIL_BYTES);
    if !tail.is_empty() {
        let _ = write!(detail, "\nOutput tail:\n{tail}");
    }
    detail
}

/// The local time as RFC 3339 to the second: `Z` for a zero offset.
pub(crate) fn rfc3339_now() -> String {
    let now = jiff::Zoned::now();
    if now.offset().seconds() == 0 {
        now.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
    } else {
        now.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_order(got: &str, want: &[&str]) {
        let mut pos = 0;
        for w in want {
            let i = got.get(pos..).and_then(|rest| rest.find(w)).unwrap_or_else(|| panic!("missing {w:?} in order in:\n{got}"));
            pos += i + w.len();
        }
    }

    #[test]
    fn tail() {
        assert_eq!(output_tail("  short\n", 100), "short");
        assert_eq!(output_tail("aaaa\nbbbb\ncccc", 7), "... (truncated)\ncccc");
    }

    #[test]
    fn salient_cases() {
        let spam = "2026/10/29 12:00:00 daemon: reloading project context\n".repeat(400);
        let got = salient_lines(&format!(
            "{spam}--- FAIL: TestReal (0.01s)\n    x_test.go:12: want 1 got 2\n{spam}FAIL\nFAIL\tgithub.com/x/pkg\t1.2s\n"
        ));
        in_order(&got, &["--- FAIL: TestReal (0.01s)", "    x_test.go:12: want 1 got 2", "FAIL\tgithub.com/x/pkg\t1.2s"]);
        assert!(!got.contains("reloading"));

        let got = salient_lines(
            "noise\npanic: runtime error: index out of range [3] with length 3\n\ngoroutine 7 [running]:\npkg.f(...)\n\t/x/f.go:10\npkg.g()\n\t/x/g.go:20\nbeyond-context\n",
        );
        in_order(&got, &["panic: runtime error", "goroutine 7 [running]:", "pkg.f(...)", "\t/x/f.go:10", "pkg.g()"]);
        assert!(!got.contains("noise") && !got.contains("beyond-context"));

        let got = salient_lines("noise\n==================\nWARNING: DATA RACE\nWrite at 0x00c by goroutine 8:\n  pkg.h()\n      /x/h.go:3 +0x44\n\nPrevious read at 0x00c by goroutine 7:\n  later\n");
        in_order(&got, &["WARNING: DATA RACE", "Write at", "  pkg.h()", "Previous read"]);
        assert!(!got.contains("later"));

        let got = salient_lines("=== RUN   TestW\n    w_test.go:1: first\n    w_test.go:2: second\n    w_test.go:3: third\n    w_test.go:4: fourth\n--- FAIL: TestW (0.00s)\n");
        in_order(&got, &["second", "third", "fourth", "--- FAIL: TestW"]);
        assert!(!got.contains("first"));

        let got = salient_lines("    w_test.go:1: early\nlog spam\n--- FAIL: TestX (0.00s)\n");
        assert_eq!(got, "--- FAIL: TestX (0.00s)");

        let got = salient_lines("--- FAIL: TestY (0.00s)\n    y_test.go:1: line1\n    y_test.go:2: line2\n    y_test.go:3: line3\n    y_test.go:4: line4\n    y_test.go:5: line5\n    y_test.go:6: line6\n");
        assert!(got.contains("line5") && !got.contains("line6"));

        let got = salient_lines("[lint] $ echo lint-ok\n[test] --- FAIL: TestReal (0.01s)\n[test]     a_test.go:5: boom\n[lint] lint-ok\n[test] panic: oops\n[test] goroutine 1 [running]:\n[test] FAIL\tsalcheck\t0.3s\n");
        in_order(&got, &["[test] --- FAIL: TestReal (0.01s)", "[test]     a_test.go:5: boom", "[test] panic: oops", "goroutine 1", "[test] FAIL\tsalcheck\t0.3s"]);
        assert!(!got.contains("lint-ok"));

        assert_eq!(salient_lines("FAIL\tpkg\t1s\nFAIL\tpkg\t1s\n"), "FAIL\tpkg\t1s");
        assert_eq!(salient_lines("ok\nFAIL\n"), "");
        assert_eq!(salient_lines(&spam), "");
    }

    #[test]
    fn salient_cap() {
        let many: String = (0..200).map(|i| format!("--- FAIL: TestNumber{i:03} (0.00s)\n")).collect();
        let got = salient_lines(&many);
        assert!(got.ends_with("more salient lines)"));
        let note_at = got.rfind('\n').unwrap() + 1;
        assert!(note_at <= SALIENT_BYTES);
    }

    #[test]
    fn detail_bounded() {
        let mut out = String::new();
        for i in 0..200 {
            out.push_str(&format!("--- FAIL: TestNumber{i:03} (0.00s)\n    n_test.go:{i}: some assertion text\n"));
        }
        out.push_str(&"tail filler line padding padding padding\n".repeat(1000));
        let d = failure_detail("mise run check", "exited with code 1", 3, &out, "/x/verify.log");
        assert!(d.len() <= SALIENT_BYTES + DETAIL_TAIL_BYTES + 512);
        assert!(d.starts_with("`mise run check` exited with code 1 after 3 attempts\nFull output: /x/verify.log\nFailures:\n"));
        assert!(d.contains("more salient lines") && d.contains("Output tail:"));
    }

    #[test]
    fn output_cap() {
        assert_eq!(cap_output("abc".into()), "abc");
        let big = "x".repeat(OUTPUT_BYTES + 10);
        let got = cap_output(big);
        assert!(got.ends_with("\n... (output truncated: 10 bytes over the 50 MB cap)\n"));
    }

    #[test]
    fn block() {
        assert_eq!(
            log_block(1, 2, "T", "abc", "make", "out", "passed"),
            "=== verify attempt 1/2 T tip abc : make ===\nout\n=== verify attempt 1/2: passed ===\n"
        );
    }
}
