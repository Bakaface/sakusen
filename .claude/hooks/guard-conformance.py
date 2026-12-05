#!/usr/bin/env python3
"""PreToolUse Bash hook: enforces the conformance trigger discipline.

Denies a full or sharded conformance run, stress.sh, and cargo test/bench/run/
nextest aimed at the conformance crate, unless the segment starts with
CONF_FOREGROUND=1, which a Sakusen step ($SAKUSEN_TASK_ID set) cannot use.
Only the command position of each segment is judged, so commands that read
these files (cat, grep, editors, git) pass.

  guard-conformance.py            reads the hook payload on stdin
  guard-conformance.py --self-test
"""

import json
import os
import re
import shlex
import sys

REASON = (
    'Conformance trigger discipline (CLAUDE.md): run only a targeted selection with '
    "tests/conformance/run.sh --run '<regex>' or --binaries <stems> (or --tui-layout). "
    "The full suite is CI's job; --shard, --merge, stress.sh and cargo test/nextest/bench/run "
    "aimed at tests/conformance bypass run.sh's limits. The harness's own unit tests run with "
    "cargo test --manifest-path tests/conformance/Cargo.toml --lib --bins."
)
HUMAN_BYPASS = " A human's explicit full local run carries CONF_FOREGROUND=1."

ASSIGNMENT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
SHELLS = {"bash", "sh", "zsh"}
# Wrapper -> its options that take a value.
WRAPPERS = {
    "env": {"-u", "-C", "-S"},
    "time": set(),
    "nice": {"-n"},
    "nohup": set(),
    "command": set(),
    "exec": {"-a"},
    "taskpolicy": {"-c", "-d", "-g", "-t", "-l", "-p"},
    "timeout": {"-s", "-k", "--signal", "--kill-after"},
    "gtimeout": {"-s", "-k", "--signal", "--kill-after"},
    "stdbuf": {"-i", "-o", "-e"},
}
# Wrappers whose first operand is a duration, not the command.
DURATION_WRAPPERS = {"timeout", "gtimeout"}
CARGO_VALUE_OPTS = {"--manifest-path", "-C", "--config", "-Z", "--color"}
SELECTORS = {"--run", "--binaries", "--tui-layout"}
# cargo test target flags that select only the harness's unit tests, never tests/*.rs.
UNIT_TARGETS = {"--lib", "--bins"}


def split_segments(command):
    """Splits on && || ; | & ( ) and newlines outside quotes."""
    segments, cur, quote, i = [], [], None, 0
    while i < len(command):
        c = command[i]
        if quote:
            cur.append(c)
            if c == "\\" and quote == '"' and i + 1 < len(command):
                cur.append(command[i + 1])
                i += 1
            elif c == quote:
                quote = None
        elif c == "\\" and i + 1 < len(command):
            cur.append(c + command[i + 1])
            i += 1
        elif c in "'\"":
            quote = c
            cur.append(c)
        elif c in ";|&\n()":
            segments.append("".join(cur))
            cur = []
        else:
            cur.append(c)
        i += 1
    segments.append("".join(cur))
    return [s.strip() for s in segments if s.strip()]


def tokenize(segment):
    try:
        return shlex.split(segment)
    except ValueError:
        return segment.split()


def strip_prefix(tokens):
    while tokens:
        head = tokens[0]
        name = os.path.basename(head)
        if ASSIGNMENT.match(head):
            tokens = tokens[1:]
        elif name in WRAPPERS:
            value_opts = WRAPPERS[name]
            tokens = tokens[1:]
            while tokens and (tokens[0].startswith("-") or (name == "env" and ASSIGNMENT.match(tokens[0]))):
                opt = tokens[0]
                tokens = tokens[1:]
                if opt in value_opts and tokens:
                    tokens = tokens[1:]
            if name in DURATION_WRAPPERS and tokens:
                tokens = tokens[1:]
        else:
            break
    return tokens


def in_conformance(path):
    return "/tests/conformance/" in os.path.normpath(path) + "/"


def resolve(path, cwd):
    return os.path.normpath(os.path.join(cwd, os.path.expanduser(path)))


def judge_script(script, args, cwd):
    name = os.path.basename(script)
    if name not in ("run.sh", "stress.sh") or not in_conformance(os.path.dirname(resolve(script, cwd))):
        return False
    if name == "stress.sh":
        return True
    for arg in args:
        if arg in ("--shard", "--merge") or arg.startswith(("--shard=", "--merge=")):
            return True
    return not any(arg in SELECTORS for arg in args)


def unit_tests_only(args):
    """True when cargo test args name targets and all are --lib, --bins or --bin X."""
    targets = [t for t in args if t in UNIT_TARGETS or t == "--bin" or t.startswith("--bin=")]
    others = {"--test", "--tests", "--bench", "--benches", "--examples", "--example",
              "--all-targets", "--doc"}
    if any(t in others or t.startswith(("--test=", "--bench=", "--example=")) for t in args):
        return False
    return bool(targets)


def judge_cargo(args, cwd):
    if args and args[0].startswith("+"):
        args = args[1:]
    rest = list(args)
    sub = None
    while rest:
        tok = rest.pop(0)
        if tok in CARGO_VALUE_OPTS:
            rest = rest[1:]
        elif not tok.startswith("-"):
            sub = tok
            break
    if sub == "nextest":
        nested = next((t for t in rest if not t.startswith("-")), None)
        if nested is None or nested == "list":
            return False
    elif sub in ("test", "t"):
        if unit_tests_only(rest):
            return False
    elif sub not in ("bench", "run", "r"):
        return False

    manifest = None
    for i, tok in enumerate(args):
        if tok == "--manifest-path" and i + 1 < len(args):
            manifest = args[i + 1]
        elif tok.startswith("--manifest-path="):
            manifest = tok.split("=", 1)[1]
        elif tok in ("-p", "--package") and i + 1 < len(args) and args[i + 1] == "conformance":
            return True
        elif tok in ("-pconformance", "--package=conformance"):
            return True
    if manifest is not None:
        return in_conformance(os.path.dirname(resolve(manifest, cwd)))
    return in_conformance(cwd)


def human_run(tokens):
    """True when the segment's leading assignments include CONF_FOREGROUND=1."""
    for tok in tokens:
        if tok == "CONF_FOREGROUND=1":
            return True
        if not ASSIGNMENT.match(tok):
            return False
    return False


def denied(command, cwd, in_step):
    """True when some segment of `command` breaks the discipline."""
    for segment in split_segments(command):
        tokens = tokenize(segment)
        if not in_step and human_run(tokens):
            continue
        tokens = strip_prefix(tokens)
        if not tokens:
            continue
        name = os.path.basename(tokens[0])
        if name == "cd":
            target = tokens[1] if len(tokens) > 1 else "~"
            cwd = resolve(target, cwd)
            continue
        if name in SHELLS:
            rest = tokens[1:]
            script, script_args = None, []
            while rest:
                tok = rest.pop(0)
                if tok == "-c":
                    if rest and denied(rest[0], cwd, in_step):
                        return True
                    break
                if tok.startswith("-") and tok != "-":
                    if "n" in tok.lstrip("-") and not tok.startswith("--"):
                        break
                    continue
                script, script_args = tok, rest
                break
            if script and judge_script(script, script_args, cwd):
                return True
            continue
        if name == "cargo":
            if judge_cargo(tokens[1:], cwd):
                return True
            continue
        if judge_script(tokens[0], tokens[1:], cwd):
            return True
    return False


def decide(command, cwd, in_step=False):
    return denied(command, cwd, in_step)


def respond(stdin_text, in_step):
    """The hook's stdout for one payload: deny JSON, or "" to let the command run."""
    try:
        payload = json.loads(stdin_text)
        command = payload["tool_input"]["command"]
        cwd = payload.get("cwd") or os.getcwd()
    except Exception:
        return ""
    if not isinstance(command, str) or not isinstance(cwd, str) or not decide(command, cwd, in_step):
        return ""
    reason = REASON if in_step else REASON + HUMAN_BYPASS
    return json.dumps(
        {
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": reason,
            }
        }
    )


REPO = "/repo"
CONF = "/repo/tests/conformance"
CASES = [
    ("deny", "tests/conformance/run.sh", REPO),
    ("deny", "tests/conformance/run.sh --shard 1/8", REPO),
    ("deny", "tests/conformance/run.sh --run x --shard 1/8", REPO),
    ("deny", "tests/conformance/run.sh --run x --shard=1/8", REPO),
    ("deny", "tests/conformance/run.sh --merge 8", REPO),
    ("deny", "SAKUSEN_CONFORMANCE_BIN=/x tests/conformance/run.sh", REPO),
    ("deny", "bash tests/conformance/run.sh", REPO),
    ("deny", "./run.sh", CONF),
    ("deny", "cd tests/conformance && ./run.sh", REPO),
    ("deny", "/repo/tests/conformance/run.sh", "/elsewhere"),
    ("deny", "taskpolicy -b tests/conformance/run.sh", REPO),
    ("deny", "tests/conformance/stress.sh", REPO),
    ("deny", "nohup tests/conformance/stress.sh &", REPO),
    ("deny", "cargo test --manifest-path tests/conformance/Cargo.toml", REPO),
    ("deny", "cargo test --manifest-path=tests/conformance/Cargo.toml --test harness", REPO),
    ("deny", "cargo nextest run --manifest-path tests/conformance/Cargo.toml", REPO),
    ("deny", "cargo test -p conformance", REPO),
    ("deny", "cargo test -pconformance", REPO),
    ("deny", "cargo +nightly test --package conformance", REPO),
    ("deny", "cargo bench --package=conformance", REPO),
    ("deny", "cargo test", CONF),
    ("deny", "cargo build -p sakusen && cargo test -p conformance", REPO),
    ("deny", "sh -c 'tests/conformance/run.sh'", REPO),
    ("deny", "bash -c 'cd tests/conformance; cargo nextest run'", REPO),
    ("allow", "tests/conformance/run.sh --run '^TestHarness_EnvironmentIsScrubbed$'", REPO),
    ("allow", "tests/conformance/run.sh --binaries harness,mcp", REPO),
    ("allow", "tests/conformance/run.sh --tui-layout", REPO),
    ("allow", "./run.sh --run '^TestHarness_' ", CONF),
    ("allow", "CONF_FOREGROUND=1 tests/conformance/run.sh --shard 1/6", REPO),
    ("allow", "CONF_FOREGROUND=1 tests/conformance/stress.sh", REPO),
    ("allow", "cat tests/conformance/run.sh", REPO),
    ("allow", "grep -n -- --shard tests/conformance/run.sh", REPO),
    ("allow", "sed -n 1,40p tests/conformance/stress.sh", REPO),
    ("allow", "vim tests/conformance/run.sh", REPO),
    ("allow", "git diff tests/conformance/run.sh", REPO),
    ("allow", "rg 'cargo test -p conformance' tests/conformance", REPO),
    ("allow", "echo 'tests/conformance/run.sh; stress.sh'", REPO),
    ("allow", "bash -n tests/conformance/run.sh", REPO),
    ("allow", "cargo test -p sakusen", REPO),
    ("allow", "cargo test --workspace", REPO),
    ("allow", "cargo build --manifest-path tests/conformance/Cargo.toml", REPO),
    ("allow", "cargo nextest list --manifest-path tests/conformance/Cargo.toml", REPO),
    ("allow", "cargo clippy --workspace --all-targets", REPO),
    ("allow", "cd crates/sakusen && cargo test", REPO),
    ("deny", "cargo run -p conformance", REPO),
    ("deny", "cargo nextest run -p conformance", REPO),
    ("deny", "tests/conformance/run.sh --merge=8", REPO),
    ("deny", "env FOO=1 tests/conformance/run.sh", REPO),
    ("deny", "exec tests/conformance/run.sh", REPO),
    ("deny", "zsh tests/conformance/stress.sh", REPO),
    ("deny", "timeout 900 tests/conformance/run.sh", REPO),
    ("deny", "timeout -k 5 900 tests/conformance/stress.sh", REPO),
    ("deny", "gtimeout 900 cargo test -p conformance", REPO),
    ("deny", "stdbuf -oL tests/conformance/run.sh --shard 1/8", REPO),
    ("deny", "echo CONF_FOREGROUND=1 && cargo test -p conformance", REPO),
    ("deny", "CONF_FOREGROUND=1 true && cargo test -p conformance", REPO),
    ("deny", "cargo test --manifest-path tests/conformance/Cargo.toml --lib --tests", REPO),
    ("deny", "cargo test --manifest-path tests/conformance/Cargo.toml --bins --all-targets", REPO),
    ("allow", "timeout 900 tests/conformance/run.sh --run '^TestHarness_'", REPO),
    ("allow", "cargo nextest list -p conformance", REPO),
    ("allow", "cargo test --manifest-path tests/conformance/Cargo.toml --lib --bins", REPO),
    ("allow", "cargo test --manifest-path tests/conformance/Cargo.toml --bin report", REPO),
    ("allow", "cargo test -p conformance --bin=report", REPO),
]
# Inside a Sakusen step CONF_FOREGROUND=1 grants nothing.
STEP_CASES = [
    ("deny", "CONF_FOREGROUND=1 tests/conformance/run.sh --shard 1/6", REPO),
    ("deny", "CONF_FOREGROUND=1 cargo nextest run --manifest-path tests/conformance/Cargo.toml", REPO),
    ("allow", "tests/conformance/run.sh --run '^TestHarness_'", REPO),
    ("allow", "cargo test --manifest-path tests/conformance/Cargo.toml --bin report", REPO),
]


def payload(command, cwd=REPO):
    return json.dumps({"tool_input": {"command": command}, "cwd": cwd})


# (stdin, in_step, expected stdout check)
RESPOND_CASES = [
    (payload("tests/conformance/run.sh"), False, "deny+bypass"),
    (payload("tests/conformance/run.sh"), True, "deny"),
    (payload("tests/conformance/run.sh --run x"), False, ""),
    ("not json", False, ""),
    ("{}", False, ""),
    ('{"tool_input":{"command":5}}', False, ""),
]


def check_response(out, expected):
    if expected == "":
        return out == ""
    try:
        decision = json.loads(out)["hookSpecificOutput"]
    except Exception:
        return False
    has_bypass = HUMAN_BYPASS in decision.get("permissionDecisionReason", "")
    return (
        decision.get("hookEventName") == "PreToolUse"
        and decision.get("permissionDecision") == "deny"
        and has_bypass == (expected == "deny+bypass")
    )


def self_test():
    failures = 0
    for in_step, cases in ((False, CASES), (True, STEP_CASES)):
        for expected, command, cwd in cases:
            got = "deny" if decide(command, cwd, in_step) else "allow"
            if got != expected:
                failures += 1
                print(f"MISMATCH: expected {expected}, got {got}: {command!r} (cwd {cwd}, step {in_step})")
    for stdin_text, in_step, expected in RESPOND_CASES:
        out = respond(stdin_text, in_step)
        if not check_response(out, expected):
            failures += 1
            print(f"MISMATCH: respond({stdin_text!r}, step {in_step}) gave {out!r}, expected {expected or 'no output'}")
    total = len(CASES) + len(STEP_CASES) + len(RESPOND_CASES)
    print(f"guard-conformance self-test: {total - failures}/{total} passed")
    return 1 if failures else 0


def main():
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    try:
        stdin_text = sys.stdin.read()
    except Exception:
        sys.exit(0)
    sys.stdout.write(respond(stdin_text, bool(os.environ.get("SAKUSEN_TASK_ID"))))
    sys.exit(0)


if __name__ == "__main__":
    main()
