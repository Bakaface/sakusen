//! Turns nextest JUnit output into the conformance result file. Exits nonzero
//! iff any test failed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::exit;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde_json::Value;

const SETUP_MARKER: &str = "CONFORMANCE-SETUP-FAILURE";
const ASSERTION_MARKER: &str = "CONFORMANCE-ASSERTION-FAILURE";
const PANIC_MARKER: &str = "CONFORMANCE-PANIC";
const SKIP_MARKER: &str = "CONFORMANCE-SKIP";

#[derive(Debug, Default, Clone, PartialEq)]
struct Case {
    id: String,
    failed: bool,
    timed_out: bool,
    output: String,
}

#[derive(Debug, Clone, PartialEq)]
struct TestResult {
    id: String,
    status: String,
    reason: String,
}

#[derive(Debug, Default)]
struct Args {
    junit: String,
    binary: String,
    out: String,
    expected: String,
    partial: bool,
    merge: usize,
    dir: String,
    count_expected: String,
}

fn parse_args() -> Args {
    let mut args = Args::default();
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        let mut value = || iter.next().unwrap_or_else(|| usage(&arg));
        match arg.as_str() {
            "--junit" => args.junit = value(),
            "--binary" => args.binary = value(),
            "--out" => args.out = value(),
            "--expected" => args.expected = value(),
            "--dir" => args.dir = value(),
            "--merge" => args.merge = value().parse().unwrap_or_else(|_| usage(&arg)),
            "--partial" => args.partial = true,
            "--count-expected" => args.count_expected = value(),
            other => usage(other),
        }
    }
    args
}

fn usage(arg: &str) -> ! {
    eprintln!("report: bad argument {arg:?}");
    eprintln!(
        "usage: report --binary B --out O [--junit J --expected L --partial | --merge N --dir D]"
    );
    eprintln!("       report --count-expected L");
    exit(2)
}

fn die(msg: String) -> ! {
    eprintln!("report: {msg}");
    exit(2)
}

fn attr(tag: &BytesStart<'_>, name: &[u8]) -> String {
    tag.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .map(|a| String::from_utf8_lossy(&a.value).into_owned())
        .unwrap_or_default()
}

fn note_failure(case: &mut Case, tag: &BytesStart<'_>) {
    case.failed = true;
    let kind = format!("{} {}", attr(tag, b"type"), attr(tag, b"message")).to_lowercase();
    if kind.contains("timeout") || kind.contains("timed out") {
        case.timed_out = true;
    }
}

fn parse_junit(xml: &str) -> Vec<Case> {
    let mut reader = Reader::from_str(xml);
    let mut cases = Vec::new();
    let mut current: Option<Case> = None;
    let mut capture_depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag)) => match tag.name().as_ref() {
                b"testcase" => {
                    current = Some(Case {
                        id: attr(&tag, b"name"),
                        ..Case::default()
                    });
                }
                b"failure" | b"error" => {
                    if let Some(case) = current.as_mut() {
                        note_failure(case, &tag);
                    }
                    capture_depth += 1;
                }
                b"system-out" | b"system-err" => capture_depth += 1,
                _ => {}
            },
            Ok(Event::Empty(tag)) => match tag.name().as_ref() {
                b"testcase" => cases.push(Case {
                    id: attr(&tag, b"name"),
                    ..Case::default()
                }),
                b"failure" | b"error" => {
                    if let Some(case) = current.as_mut() {
                        note_failure(case, &tag);
                    }
                }
                _ => {}
            },
            Ok(Event::End(tag)) => match tag.name().as_ref() {
                b"testcase" => cases.extend(current.take()),
                b"failure" | b"error" | b"system-out" | b"system-err" => {
                    capture_depth = capture_depth.saturating_sub(1);
                }
                _ => {}
            },
            Ok(Event::Text(text)) if capture_depth > 0 => {
                if let Some(case) = current.as_mut() {
                    case.output.push_str(&String::from_utf8_lossy(&text));
                }
            }
            Ok(Event::CData(text)) if capture_depth > 0 => {
                if let Some(case) = current.as_mut() {
                    case.output.push_str(&String::from_utf8_lossy(&text));
                }
            }
            Ok(Event::Eof) => return cases,
            Err(e) => die(format!("invalid JUnit XML: {e}")),
            _ => {}
        }
    }
}

fn parse_expected(text: &str) -> BTreeSet<String> {
    expected_matches(text).into_iter().collect()
}

/// Every selected test, one entry per suite, so a name two binaries share counts twice.
fn expected_matches(text: &str) -> Vec<String> {
    let doc: Value =
        serde_json::from_str(text).unwrap_or_else(|e| die(format!("nextest list: {e}")));
    let mut names = Vec::new();
    if let Some(suites) = doc["rust-suites"].as_object() {
        for suite in suites.values() {
            let Some(cases) = suite["testcases"].as_object() else {
                continue;
            };
            for (name, case) in cases {
                if case["filter-match"]["status"] == "matches" {
                    names.push(name.clone());
                }
            }
        }
    }
    names
}

fn classify_case(case: &Case) -> TestResult {
    let (status, reason) = if !case.failed {
        if case.output.contains(SKIP_MARKER) {
            ("skip", skip_reason(&case.output))
        } else {
            ("pass", String::new())
        }
    } else if case.timed_out {
        ("fail", "timeout".to_string())
    } else if case.output.contains(SETUP_MARKER) {
        ("fail", "setup-failure".to_string())
    } else if case.output.contains(PANIC_MARKER) {
        ("fail", "panic".to_string())
    } else if case.output.contains(ASSERTION_MARKER) {
        ("fail", "assertion".to_string())
    } else {
        ("fail", "failed without a conformance marker".to_string())
    };
    TestResult {
        id: case.id.clone(),
        status: status.to_string(),
        reason,
    }
}

fn skip_reason(output: &str) -> String {
    output
        .lines()
        .find_map(|l| {
            l.split_once(&format!("{SKIP_MARKER}: "))
                .map(|(_, r)| r.trim().to_string())
        })
        .unwrap_or_default()
}

fn build(cases: &[Case], expected: &BTreeSet<String>) -> Vec<TestResult> {
    let mut seen = BTreeSet::new();
    let mut tests: Vec<TestResult> = cases
        .iter()
        .map(|case| {
            seen.insert(case.id.clone());
            classify_case(case)
        })
        .collect();

    for id in expected.difference(&seen) {
        tests.push(TestResult {
            id: id.clone(),
            status: "fail".to_string(),
            reason: "did not run".to_string(),
        });
    }
    if tests.is_empty() {
        tests.push(TestResult {
            id: "(package)".to_string(),
            status: "fail".to_string(),
            reason: "no tests ran".to_string(),
        });
    }
    tests.sort_by(|a, b| a.id.cmp(&b.id));
    tests
}

fn tally(tests: &[TestResult]) -> [usize; 3] {
    let mut sum = [0usize; 3];
    for t in tests {
        match t.status.as_str() {
            "pass" => sum[0] += 1,
            "fail" => sum[1] += 1,
            "skip" => sum[2] += 1,
            _ => {}
        }
    }
    sum
}

fn json_string(text: &str) -> String {
    Value::String(text.to_string()).to_string()
}

fn render(binary: &str, partial: bool, tests: &[TestResult]) -> String {
    let [pass, fail, skip] = tally(tests);
    let mut out = String::from("{\n");
    out.push_str(&format!("  \"binary\": {},\n", json_string(binary)));
    out.push_str(&format!("  \"partial\": {partial},\n"));
    out.push_str("  \"tests\": [\n");
    for (i, t) in tests.iter().enumerate() {
        let comma = if i + 1 == tests.len() { "" } else { "," };
        let reason = if t.reason.is_empty() {
            String::new()
        } else {
            format!(",\"reason\":{}", json_string(&t.reason))
        };
        out.push_str(&format!(
            "    {{\"id\":{},\"status\":{}{reason}}}{comma}\n",
            json_string(&t.id),
            json_string(&t.status)
        ));
    }
    out.push_str("  ],\n");
    out.push_str(&format!(
        "  \"summary\": {{\"pass\":{pass},\"fail\":{fail},\"skip\":{skip}}}\n}}\n"
    ));
    out
}

fn finish(args: &Args, partial: bool, tests: &[TestResult]) -> ! {
    let data = render(&args.binary, partial, tests);
    if let Some(parent) = Path::new(&args.out).parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(e) = fs::write(&args.out, data) {
        die(format!("write {}: {e}", args.out));
    }
    for t in tests {
        if t.status == "fail" {
            println!("FAIL {} {}", t.id, t.reason);
        }
    }
    let [pass, fail, skip] = tally(tests);
    println!("pass={pass} fail={fail} skip={skip} partial={partial}");
    exit(if fail > 0 { 1 } else { 0 })
}

fn read_status(entry: &Value) -> TestResult {
    TestResult {
        id: entry["id"].as_str().unwrap_or("").to_string(),
        status: entry["status"].as_str().unwrap_or("").to_string(),
        reason: entry["reason"].as_str().unwrap_or("").to_string(),
    }
}

fn count_expected(path: &str) -> ! {
    let text = fs::read_to_string(path).unwrap_or_else(|e| die(format!("read {path}: {e}")));
    println!("{}", expected_matches(&text).len());
    exit(0)
}

fn merge(args: &Args) -> ! {
    let mut tests: BTreeMap<String, TestResult> = BTreeMap::new();
    let mut binary = String::new();
    for i in 1..=args.merge {
        let path = format!("{}/shard-{i}-of-{}.json", args.dir, args.merge);
        let text = fs::read_to_string(&path).unwrap_or_else(|e| die(format!("read {path}: {e}")));
        let doc: Value =
            serde_json::from_str(&text).unwrap_or_else(|e| die(format!("{path}: {e}")));
        binary = doc["binary"].as_str().unwrap_or("").to_string();
        for entry in doc["tests"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let result = read_status(entry);
            tests.insert(result.id.clone(), result);
        }
    }
    let list: Vec<TestResult> = tests.into_values().collect();
    let merged_args = Args {
        binary,
        ..args_clone(args)
    };
    finish(&merged_args, false, &list)
}

fn args_clone(args: &Args) -> Args {
    Args {
        junit: args.junit.clone(),
        binary: args.binary.clone(),
        out: args.out.clone(),
        expected: args.expected.clone(),
        partial: args.partial,
        merge: args.merge,
        dir: args.dir.clone(),
        count_expected: args.count_expected.clone(),
    }
}

fn main() {
    let args = parse_args();
    if !args.count_expected.is_empty() {
        count_expected(&args.count_expected);
    }
    if args.merge > 0 {
        merge(&args);
    }
    let cases = fs::read_to_string(&args.junit)
        .map(|xml| parse_junit(&xml))
        .unwrap_or_default();
    let expected = fs::read_to_string(&args.expected)
        .map(|text| parse_expected(&text))
        .unwrap_or_default();
    let tests = build(&cases, &expected);
    finish(&args, args.partial, &tests)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(id: &str, failed: bool, timed_out: bool, output: &str) -> Case {
        Case {
            id: id.to_string(),
            failed,
            timed_out,
            output: output.to_string(),
        }
    }

    fn only(cases: &[Case]) -> Vec<TestResult> {
        build(cases, &BTreeSet::new())
    }

    #[test]
    fn assertion_failure_is_a_failure() {
        let results = only(&[case("TestX", true, false, ASSERTION_MARKER)]);
        assert_eq!(results[0].status, "fail");
        assert_eq!(results[0].reason, "assertion");
    }

    #[test]
    fn setup_panic_and_timeout_take_precedence_over_assertion() {
        for (timed_out, output, reason) in [
            (
                false,
                format!("{ASSERTION_MARKER} {SETUP_MARKER}"),
                "setup-failure",
            ),
            (false, format!("{ASSERTION_MARKER} {PANIC_MARKER}"), "panic"),
            (true, ASSERTION_MARKER.to_string(), "timeout"),
        ] {
            let results = only(&[case("TestX", true, timed_out, &output)]);
            assert_eq!(results[0].status, "fail", "{output}");
            assert_eq!(results[0].reason, reason, "{output}");
        }
    }

    #[test]
    fn unmarked_failure_is_a_failure() {
        let results = only(&[case("TestY", true, false, "exit 101")]);
        assert_eq!(results[0].status, "fail");
    }

    #[test]
    fn expected_test_that_did_not_run_fails() {
        let expected = BTreeSet::from(["TestZ".to_string()]);
        let results = build(&[case("TestY", false, false, "")], &expected);
        assert!(
            results
                .iter()
                .any(|t| t.id == "TestZ" && t.reason == "did not run")
        );
    }

    #[test]
    fn skip_marker_on_pass_reports_skip_with_reason() {
        let output = format!("noise\n{SKIP_MARKER}: linux only\n");
        let results = only(&[case("TestY", false, false, &output)]);
        assert_eq!(results[0].status, "skip");
        assert_eq!(results[0].reason, "linux only");
    }

    #[test]
    fn empty_run_fails() {
        let results = only(&[]);
        assert_eq!(results[0].id, "(package)");
        assert_eq!(results[0].status, "fail");
    }

    #[test]
    fn parses_junit_output_and_timeout() {
        let xml = r#"<testsuites><testsuite name="x">
            <testcase name="TestOk"><system-out>out</system-out></testcase>
            <testcase name="TestBad"><failure type="test failure">boom</failure>
              <system-err><![CDATA[CONFORMANCE-ASSERTION-FAILURE: x]]></system-err></testcase>
            <testcase name="TestHung"><failure type="test timeout"/></testcase>
        </testsuite></testsuites>"#;
        let cases = parse_junit(xml);
        assert_eq!(cases.len(), 3);
        assert!(!cases[0].failed);
        assert!(cases[1].failed && !cases[1].timed_out);
        assert!(cases[1].output.contains(ASSERTION_MARKER));
        assert!(cases[2].timed_out);
    }

    #[test]
    fn parses_expected_filter_matches() {
        let json = r#"{"rust-suites":{"s":{"testcases":{
            "TestA":{"filter-match":{"status":"matches"}},
            "TestB":{"filter-match":{"status":"mismatch"}}}}}}"#;
        assert_eq!(parse_expected(json), BTreeSet::from(["TestA".to_string()]));
    }

    #[test]
    fn expected_matches_counts_each_suite() {
        let json = r#"{"rust-suites":{
            "a":{"testcases":{
                "tests::shared":{"filter-match":{"status":"matches"}},
                "TestA":{"filter-match":{"status":"matches"}},
                "TestSkip":{"filter-match":{"status":"mismatch"}}}},
            "b":{"testcases":{
                "tests::shared":{"filter-match":{"status":"matches"}}}}}}"#;
        assert_eq!(expected_matches(json).len(), 3);
    }
}
