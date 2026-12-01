#![allow(non_snake_case)]
use conformance::prelude::*;

mod workflow_control_support;
use workflow_control_support::*;

const TWO_ITEMS: &str = r#"[{"slug":"alpha","title":"unit alpha","input":"build alpha"},{"slug":"beta","title":"unit beta","input":"build beta"}]"#;

const DIAMOND: &str = r#"  - name: parent
    steps:
      - {name: setup, prompt: "Set up"}
      - name: build
        fanout:
          merge: parent
          nodes:
            - {name: a, workflow: node-a, input: "do a"}
            - {name: b, workflow: node-b, input: "do b"}
            - name: c
              workflow: node-c
              needs: [a, b]
              input: "Join: {{steps.a.context}} | {{steps.b.context}} | {{item.slug}}/{{item.title}}/{{item.index}}/[{{item.input}}]"
      - {name: after, prompt: "After: {{steps.build.context}}"}
  - name: node-a
    on_complete: merge
    steps:
      - {name: a-work, prompt: "a: {{task.input}}", summarization_strategy: last_message}
  - name: node-b
    on_complete: merge
    steps:
      - {name: b-work, prompt: "b: {{task.input}}", summarization_strategy: last_message}
  - name: node-c
    on_complete: merge
    steps:
      - {name: c-work, prompt: "c: {{task.input}}", summarization_strategy: last_message}
"#;

/// Publishes the JSON from outside the worktree, keeping the parent a clean
/// merge target.
fn publish_hook(items: &str) -> String {
    fill(
        r#"f="$(mktemp)"
cat > "$f" <<'JSON'
<>
JSON
cd "$SAKUSEN_PROJECT_PATH"
"$CONF_BIN" publish-items --file "$f" >/dev/null
"#,
        &[items],
    )
}

/// inventory, a `from:` fanout over it, then after.
fn fanout_body(fanout: &str) -> String {
    fill(
        r#"  - name: parent
    steps:
      - {name: inventory, prompt: "Publish"}
      - name: units
        fanout: {from: inventory, workflow: child<>}
      - {name: after, prompt: "After: {{steps.units.context}}"}
  - name: child
    steps:
      - {name: child-work, prompt: "Unit: {{task.input}}"}
"#,
        &[fanout],
    )
}

/// Keeps a parent's headless output capture from dirtying its worktree when
/// children merge into it.
fn ignore_output_log(h: &H) {
    h.write_file(".gitignore", ".sakusen/\n.sakusen-output.log\n");
    h.must_git(&["add", ".gitignore"]);
    h.must_git(&["commit", "-m", "ignore output log"]);
}

/// The task's `fanout_children` as an object keyed by slug.
fn children(h: &H, m: &Mcp, id: i64) -> Value {
    let info = task_info(h, m, id);
    let mut out = serde_json::Map::new();
    for row in info["fanout_children"].as_array().cloned().unwrap_or_default() {
        out.insert(row["slug"].as_str().unwrap_or("").to_string(), row);
    }
    Value::Object(out)
}

fn child_id(h: &H, m: &Mcp, id: i64, slug: &str) -> i64 {
    children(h, m, id)[slug]["task_id"].as_i64().unwrap_or(0)
}

fn wait_child(h: &H, m: &Mcp, id: i64, slug: &str) -> i64 {
    let mut child = 0;
    h.eventually(WAIT, &format!("child {slug} spawned"), || {
        child = child_id(h, m, id, slug);
        child != 0
    });
    child
}

fn publish(m: &Mcp, id: i64, step: &str, items: Value) -> (String, bool) {
    m.must_call("publish_items", json!({"task_id": id, "step_name": step, "items": items}))
}

fn two_consumers(first_allow: bool, second_allow: bool) -> String {
    let flag = |allow: bool| if allow { ", allow_empty: true" } else { "" };
    fill(
        r#"  - name: parent
    steps:
      - {name: inventory, prompt: x}
      - name: first
        fanout: {from: inventory, workflow: child<>}
      - name: second
        fanout: {from: inventory, workflow: child<>}
  - name: child
    steps:
      - {name: child-work, prompt: x}
"#,
        &[flag(first_allow), flag(second_allow)],
    )
}

fn pin_yaml(h: &H, workflow: &str) -> String {
    wfc_yaml(h, "merge", "", workflow)
}

fn nodes_skip_body(require: &str) -> String {
    fill(
        r#"  - name: parent
    steps:
      - name: build
        fanout:
          workflow: node
          require: <>
          nodes:
            - {name: bad, input: "bad"}
            - {name: skipped, input: "s", needs: [bad]}
            - {name: chained, input: "c", needs: [skipped]}
            - {name: fine, input: "f"}
  - name: node
    on_complete: merge
    steps:
      - {name: work, prompt: "{{task.input}}"}
"#,
        &[require],
    )
}

fn depth_level(i: usize) -> String {
    let this = i.to_string();
    let next = (i + 1).to_string();
    fill(
        r#"  - name: l<>
    steps:
      - {name: inv<>, prompt: x}
      - name: fan<>
        fanout: {from: inv<>, workflow: l<>}
"#,
        &[&this, &this, &this, &this, &next],
    )
}

#[test]
fn TestWFC_Publish_ValidationAndReplace() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body(", allow_empty: true")));
    hold(&h, "inventory", "inv");
    wfc_create(&h, "parent", &[]);
    wait_started(&h, "inv");

    let rejects: Vec<(&str, Value, &str)> = vec![
        ("empty", json!([]), "publish items failed: publish_items: items list is empty"),
        ("blank_input", json!([{"input": "  "}]), "item 1: input is empty"),
        (
            "bad_slug",
            json!([{"input": "x", "slug": "-bad"}]),
            r#"item 1: invalid slug "-bad" (letters, digits, '.', '_', '-'; must start with a letter or digit; max 64 chars)"#,
        ),
        ("long_slug", json!([{"input": "x", "slug": "a".repeat(65)}]), "invalid slug"),
        (
            "dup_slug",
            json!([{"input": "x", "slug": "a"}, {"input": "y", "slug": "a"}]),
            r#"item 2: duplicate slug "a" (also item 1)"#,
        ),
        (
            "generated_dup",
            json!([{"input": "x", "slug": "item-2"}, {"input": "y"}]),
            r#"item 2: duplicate slug "item-2" (also item 1)"#,
        ),
        ("self_need", json!([{"input": "x", "slug": "a", "needs": ["a"]}]), r#"item "a" needs itself"#),
        ("unknown_need", json!([{"input": "x", "slug": "a", "needs": ["z"]}]), r#"item "a" needs unknown item "z""#),
        (
            "cycle",
            json!([{"input": "x", "slug": "a", "needs": ["b"]}, {"input": "y", "slug": "b", "needs": ["a"]}]),
            "cycle: a -> b -> a",
        ),
    ];
    for (name, items, want) in rejects {
        h.sub(name, || {
            let (text, is_err) = publish(&m, 1, "inventory", items);
            if !is_err || !text.contains(want) {
                errorf!(h, "isErr={is_err} text={text:?}, want {want:?}");
            }
        });
    }

    let one = json!([{"input": "x"}]);
    let (text, is_err) = m.must_call("publish_items", json!({"step_name": "inventory", "items": one}));
    if !is_err || !text.contains("task_id") {
        errorf!(h, "missing task_id: isErr={is_err} text={text:?}");
    }
    let (text, is_err) = m.must_call("publish_items", json!({"task_id": 1, "step_name": "  ", "items": one}));
    if !is_err || !text.contains("step_name") {
        errorf!(h, "blank step_name: isErr={is_err} text={text:?}");
    }
    let (text, is_err) = m.must_call("publish_items", json!({"task_id": 1, "step_name": "after", "items": one}));
    if !is_err
        || !text.contains(r#"step "after" in workflow "parent" is not a fanout source: no fanout step names it in its from field"#)
    {
        errorf!(h, "non-source: isErr={is_err} text={text:?}");
    }
    let (text, is_err) = m.must_call("publish_items", json!({"task_id": 1, "step_name": "units", "items": one}));
    if !is_err || !text.contains("not a fanout source") {
        errorf!(h, "fanout step as source: isErr={is_err} text={text:?}");
    }

    // A repeat call replaces the list, normalizes slugs and de-duplicates needs.
    let (text, is_err) = publish(&m, 1, "inventory", json!([{"input": "old", "slug": "old"}]));
    if is_err {
        fatalf!(h, "publish: {text}");
    }
    let (text, is_err) = publish(
        &m,
        1,
        "inventory",
        json!([{"input": "x"}, {"input": "y", "slug": "b", "needs": ["item-1", "item-1"]}]),
    );
    if is_err {
        fatalf!(h, "publish: {text}");
    }
    let resp: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => fatalf!(h, "decode {text}: {e}"),
    };
    let items = &resp["items"];
    if resp["count"] != 2
        || json_len(items) != 2
        || items[0]["slug"] != "item-1"
        || items[1]["slug"] != "b"
        || json_len(&items[1]["needs"]) != 1
    {
        errorf!(h, "response = {resp:?}");
    }
    let info = task_info(&h, &m, 1);
    let list = &info["published_items"]["inventory"];
    if json_len(list) != 2 {
        errorf!(h, "published list = {list:?}, want the replacement");
    }
    release(&h, "inv");
    h.wait_status(1, "awaiting-children");
}

#[test]
fn TestWFC_Publish_RejectsSourceNotRunning() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - {name: first, prompt: x}
      - {name: inventory, prompt: x}
      - name: units
        fanout: {from: inventory, workflow: child, allow_empty: true}
  - name: child
    steps:
      - {name: child-work, prompt: x}
"#,
        ),
    );
    hold(&h, "first", "first");
    wfc_create(&h, "parent", &[]);
    wait_started(&h, "first");
    let item = json!([{"input": "x"}]);
    let (text, is_err) = publish(&m, 1, "inventory", item.clone());
    if !is_err || !text.contains(r#"step "inventory" is not running (not started)"#) {
        errorf!(h, "not started: isErr={is_err} text={text:?}");
    }
    release(&h, "first");
    h.wait_status(1, "completed");
    let (text, is_err) = publish(&m, 1, "inventory", item.clone());
    if !is_err || !text.contains(r#"step "inventory" is not running (status: completed)"#) {
        errorf!(h, "finished: isErr={is_err} text={text:?}");
    }
    let (text, is_err) = publish(&m, 999, "inventory", item);
    if !is_err || text.is_empty() {
        errorf!(h, "unknown task: isErr={is_err} text={text:?}");
    }
}

#[test]
fn TestWFC_PublishCLI_Input() {
    let h = H::new();
    h.write_config(&simple_workflow_yaml(&h));
    h.start_daemon();
    let task_step = [("SAKUSEN_TASK_ID", "1"), ("SAKUSEN_STEP", "s")];
    let cases = vec![
        ("negative_task", vec![], vec!["--task", "-1", "--step", "s"], "[]", "--task must be a positive integer"),
        ("no_task", vec![], vec!["--step", "s"], "[]", "--task is required (SAKUSEN_TASK_ID not set)"),
        ("bad_env_task", vec![("SAKUSEN_TASK_ID", "abc")], vec!["--step", "s"], "[]", r#"invalid SAKUSEN_TASK_ID="abc""#),
        ("zero_env_task", vec![("SAKUSEN_TASK_ID", "0")], vec!["--step", "s"], "[]", r#"invalid SAKUSEN_TASK_ID="0""#),
        ("no_step", vec![("SAKUSEN_TASK_ID", "1")], vec![], "[]", "--step is required (SAKUSEN_STEP not set)"),
        ("not_array", task_step.to_vec(), vec![], r#"{"a":1}"#, "items must be a JSON array of objects"),
        ("malformed", task_step.to_vec(), vec![], "[{", "invalid items JSON: "),
    ];
    for (name, env, extra, stdin, want) in cases {
        h.sub(name, || {
            let path = root_path(&h, &format!("stdin-{name}"));
            h.write_file(&path, stdin);
            let mut args = vec!["publish-items", "--file", &path];
            args.extend_from_slice(&extra);
            let out = h.sakusen_env(env, &args);
            let output = format!("{}{}", out.stdout, out.stderr);
            if out.code == 0 || !output.contains(want) {
                errorf!(h, "exit {}, output {output:?}, want {want:?}", out.code);
            }
        });
    }
}

#[test]
fn TestWFC_PublishCLI_SuccessFromStdinOutput() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body("")));
    let output = root_path(&h, "publish-out");
    h.hook(
        "inventory",
        &fill(
            r#"cd "$SAKUSEN_PROJECT_PATH"
printf '  %s' '[{"slug":"alpha","input":"build alpha"},{"input":"second"}]' | "$CONF_BIN" publish-items > "<>"
"#,
            &[&output],
        ),
    );
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "awaiting-children");
    let got = read_lines(&h, &output).join("\n");
    let want = r#"published 2 items for step "inventory" of task #1: alpha, item-2"#;
    if got != want {
        errorf!(h, "output = {got:?}, want {want:?}");
    }
}

#[test]
fn TestWFC_Source_CompletingWithoutPublishFails() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body("")));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    want_contains(
        &h,
        "error",
        &task_err(&h, 1),
        &[r#"step "inventory" completed without publishing items for fanout "units""#],
    );
}

#[test]
fn TestWFC_Source_RerunClearsStaleListAndJoinIgnoresOldChildren() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &fanout_body("")));
    let counter = root_path(&h, "pass");
    h.hook(
        "inventory",
        &fill(
            r#"if [ ! -f "<>" ]; then touch "<>"; items='[{"slug":"gone","input":"x"}]'; else items='[{"slug":"kept","input":"y"}]'; fi
f="$(mktemp)"; printf '%s' "$items" > "$f"
cd "$SAKUSEN_PROJECT_PATH"; "$CONF_BIN" publish-items --file "$f" >/dev/null
"#,
            &[&counter, &counter],
        ),
    );
    h.hook("child-work", "exit 1\n");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");

    h.hook("child-work", "exit 0\n");
    h.must_sakusen(&["retry", "1", "--from-step", "inventory"]);
    h.wait_status(1, "completed");
    let info = task_info(&h, &m, 1);
    let list = &info["published_items"]["inventory"];
    if json_len(list) != 1 || list[0]["slug"] != "kept" {
        errorf!(h, "published list = {list:?}, want only the re-published item");
    }
    let aggregate = h.step_context(1, "units");
    want_contains(&h, "aggregate", &aggregate, &["fanout units: 1/1 completed", "- kept #"]);
    if aggregate.contains("gone") {
        errorf!(h, "aggregate counts a child outside the current list:\n{aggregate}");
    }
}

#[test]
fn TestWFC_Fanout_Validation() {
    let h = H::new();
    let p = "{name: p, prompt: x}";
    let child = "  - name: c\n    steps:\n      - {name: cs, prompt: x}\n";
    let human_child = "  - name: c\n    steps:\n      - {name: cs, prompt: x, human: true}\n";
    let tmux_child = "  - name: c\n    steps:\n      - {name: cs, agent: tm, prompt: x}\n";
    let group = "{name: g, parallel: {branches: [{name: b, prompt: x}]}}";
    let plain = "{name: f, fanout: {from: p, workflow: c}}";
    let fan = |body: &str| one_workflow(&[p, &fill("{name: f, fanout: {<>}}", &[body])]) + child;
    let with_key = |key: &str| {
        one_workflow(&[p, &fill("{name: f, <>, fanout: {from: p, workflow: c}}", &[key])]) + child
    };
    wfc_validate(
        &h,
        &[
            case("valid", fan("from: p, workflow: c, merge: parent, require: any, retries: 1")),
            case("both_sources", fan("from: p, workflow: c, nodes: [{name: n, input: i}]"))
                .want("step \"f\": fanout sets both `from:` (\"p\") and `nodes:`; use one item source"),
            case("no_source", fan("workflow: c"))
                .want("step \"f\": fanout needs `from:` (the earlier step whose items it fans out) or `nodes:` (a declared child graph)"),
            case("no_workflow", fan("from: p"))
                .want("step \"f\": fanout needs `workflow:` (the workflow each child runs)"),
            case("from_unknown", fan("from: x, workflow: c")).want(r#"fanout from references unknown step "x""#),
            case("from_later", one_workflow(&[plain, p]) + child).want(r#"fanout from "p" must name an earlier step"#),
            case("from_group", one_workflow(&[group, "{name: f, fanout: {from: g, workflow: c}}"]) + child)
                .want(r#"fanout from "g" names a parallel group; name an ordinary step"#),
            case("from_branch", one_workflow(&[group, "{name: f, fanout: {from: b, workflow: c}}"]) + child)
                .want(r#"fanout from "b" names a parallel branch; name an ordinary top-level step"#),
            case("from_fanout", one_workflow(&[p, plain, "{name: h, fanout: {from: f, workflow: c}}"]) + child)
                .want(r#"fanout from "f" names another fanout step"#),
            case("bad_require", fan("from: p, workflow: c, require: some"))
                .want(r#"fanout require "some" is invalid (must be "all", "any", or an integer >= 1)"#),
            case("zero_require", fan("from: p, workflow: c, require: 0")).want(r#"fanout require "0" is invalid"#),
            case("bad_retries", fan("from: p, workflow: c, retries: -1")).want("fanout retries must be >= 0 (got -1)"),
            case("bad_merge", fan("from: p, workflow: c, merge: elsewhere"))
                .want(r#"fanout merge "elsewhere" is invalid (must be "parent" or "base")"#),
            case("missing_child", one_workflow(&[p, "{name: f, fanout: {from: p, workflow: nope}}"]))
                .want(r#"workflow "w" step "f": fanout workflow "nope" is not defined"#),
            case("human_child", one_workflow(&[p, plain]) + human_child)
                .want("has human: true (fanout children cannot wait on a human gate)"),
            case("tmux_child", one_workflow(&[p, plain]) + tmux_child).want("resolves to a tmux-mode agent"),
            case("key_prompt", with_key("prompt: x"))
                .want(r#"step "f": fanout step cannot set prompt (a fanout runs no agent)"#),
            case("key_agent", with_key("agent: stub"))
                .want(r#"step "f": fanout step cannot set agent (a fanout runs no agent)"#),
            case("key_loop", with_key("loop: {goto: f, max_iterations: 1}"))
                .want(r#"step "f": fanout step cannot set loop (a fanout runs no agent)"#),
            case("key_human", with_key("human: true"))
                .want(r#"step "f": fanout step cannot set human (a fanout runs no agent)"#),
            case("key_advance", with_key("advance: explicit"))
                .want(r#"step "f": fanout step cannot set advance (a fanout runs no agent)"#),
            case("key_parallel", with_key("parallel: {branches: [{name: b, prompt: x}]}"))
                .want(r#"step "f": fanout step cannot set parallel (a fanout runs no agent)"#),
            case("key_strategy", with_key("summarization_strategy: none"))
                .want(r#"step "f": fanout step cannot set summarization_strategy (a fanout runs no agent)"#),
            case("key_summary_prompt", with_key("summarization_prompt: x"))
                .want(r#"step "f": fanout step cannot set summarization_prompt (a fanout runs no agent)"#),
            case("key_require_context", with_key("require_context: true"))
                .want(r#"step "f": fanout step cannot set require_context (a fanout runs no agent)"#),
        ],
    );
}

#[test]
fn TestWFC_Fanout_MergeIntoParent() {
    let h = H::new();
    ignore_output_log(&h);
    let m = wfc_run(&h, &wfc_yaml(&h, "merge", "", &fanout_body(", merge: parent")));
    let main_commits = h.must_git(&["rev-list", "--count", "main"]);
    let main_commits = main_commits.trim();
    h.hook("inventory", &publish_hook(TWO_ITEMS));
    h.hook("child-work", "echo work > \"${SAKUSEN_WORKTREE}/child-$SAKUSEN_TASK_ID.txt\"\n");
    let record = root_path(&h, "after-record");
    h.hook(
        "after",
        &fill(
            r#"ls "$SAKUSEN_WORKTREE" > "<>.files"
git -C "$SAKUSEN_PROJECT_PATH" rev-list --count main > "<>.count"
echo parent > "$SAKUSEN_WORKTREE/parent-after.txt"
"#,
            &[&record, &record],
        ),
    );
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");

    let parent_branch = task_str(&h, 1, "branch");
    let alpha = child_id(&h, &m, 1, "alpha");
    let beta = child_id(&h, &m, 1, "beta");
    if alpha == 0 || beta == 0 {
        fatalf!(h, "fanout children: {:?}", children(&h, &m, 1));
    }
    for id in [alpha, beta] {
        let got = task_str(&h, id, "target_branch");
        if got != parent_branch {
            errorf!(h, "child #{id} target_branch = {got:?}, want {parent_branch:?}");
        }
        h.wait_status(id, "completed");
    }
    let files = read_lines(&h, &format!("{record}.files")).join("\n");
    let alpha_file = format!("child-{alpha}.txt");
    let beta_file = format!("child-{beta}.txt");
    want_contains(&h, "parent worktree", &files, &[&alpha_file, &beta_file]);
    let joined = read_lines(&h, &format!("{record}.count")).join("");
    let got = joined.trim();
    if got != main_commits {
        errorf!(h, "main had {got} commits when the parent resumed, want {main_commits}");
    }
    want_contains(
        &h,
        "after prompt",
        &h.captured_prompt(1, "after"),
        &["fanout units: 2/2 completed (require all)", "- alpha #", "- beta #"],
    );
    for f in [alpha_file.as_str(), beta_file.as_str(), "parent-after.txt"] {
        let got = h.must_git(&["ls-tree", "--name-only", "main", f]);
        if got.trim() != f {
            errorf!(h, "main lacks {f} after the parent merged");
        }
    }
    h.assert_merged(1);
}

#[test]
fn TestWFC_Fanout_ChildInheritanceTitleAndInput() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - {name: inventory, prompt: x}
      - name: units
        fanout: {from: inventory, workflow: child, input: "{{item.slug}}|{{item.title}}|{{item.index}}|{{item.input}}"}
  - name: child
    steps:
      - {name: child-work, prompt: "Unit: {{task.input}}"}
"#,
        ),
    );
    h.hook(
        "inventory",
        &publish_hook(r#"[{"slug":"alpha","title":"unit alpha","input":"ia"},{"slug":"beta","input":"ib"}]"#),
    );
    h.must_sakusen(&["create", "--title", "t", "--workflow", "parent", "--priority", "high", "task input"]);
    h.wait_status(1, "completed");
    let alpha = child_id(&h, &m, 1, "alpha");
    let beta = child_id(&h, &m, 1, "beta");
    let got = h.captured_prompt(alpha, "child-work");
    if !got.contains("Unit: alpha|unit alpha|1|ia") {
        errorf!(h, "alpha prompt = {got:?}");
    }
    let got = h.captured_prompt(beta, "child-work");
    if !got.contains("Unit: beta||2|ib") {
        errorf!(h, "beta prompt = {got:?}");
    }
    let got = task_str(&h, alpha, "title");
    if got != "unit alpha" {
        errorf!(h, "alpha title = {got:?}");
    }
    let got = task_str(&h, beta, "title");
    if got != "beta" {
        errorf!(h, "beta title = {got:?}, want the slug");
    }
    let got = task_str(&h, alpha, "priority");
    if got != "high" {
        errorf!(h, "child priority = {got:?}, want the parent's");
    }
    let got = task_str(&h, alpha, "project_path");
    let want = task_str(&h, 1, "project_path");
    if got != want {
        errorf!(h, "child project = {got:?}, want {want:?}");
    }
}

#[test]
fn TestWFC_Fanout_NeedsOrderAndBlockedByWiring() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body("")));
    h.hook(
        "inventory",
        &publish_hook(r#"[{"slug":"late","input":"l","needs":["early"]},{"slug":"early","input":"e"}]"#),
    );
    hold(&h, "child-work", "cw");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "awaiting-children");
    let early = wait_child(&h, &m, 1, "early");
    let late = wait_child(&h, &m, 1, "late");
    if early >= late {
        errorf!(h, "spawn order: early #{early}, late #{late}; want dependency first");
    }
    let task = h.task(late);
    let blocked = &task["blocked_by"];
    if json_len(blocked) != 1 || blocked[0].as_i64() != Some(early) {
        errorf!(h, "late blocked_by = {blocked:?}, want [{early}]");
    }
    release(&h, "cw");
    h.wait_status(1, "completed");
}

#[test]
fn TestWFC_Fanout_MissingItemsAtFanout() {
    // A tmux source is not checked when it completes, so the
    // fanout's own missing-items check is the one that fails the task.
    let h = H::new();
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - {name: inventory, agent: tm, prompt: x}
      - name: strict
        fanout: {from: inventory, workflow: child}
  - name: child
    steps:
      - {name: child-work, prompt: x}
"#,
        ),
    );
    h.hook(
        "inventory",
        "touch \"$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-1.json\"\nexec sleep 120\n",
    );
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    want_contains(&h, "error", &task_err(&h, 1), &[r#"fanout "strict": step "inventory" published no items"#]);
}

#[test]
fn TestWFC_Fanout_AllowEmptyAdvances() {
    let h = H::new();
    ignore_output_log(&h);
    let m = wfc_run(&h, &wfc_yaml(&h, "merge", "", &fanout_body(", merge: parent, allow_empty: true")));
    h.hook("after", "echo a > \"$SAKUSEN_WORKTREE/after.txt\"\n");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let kids = children(&h, &m, 1);
    if json_len(&kids) != 0 {
        errorf!(h, "children = {kids:?}, want none");
    }
    want_contains(&h, "after prompt", &h.captured_prompt(1, "after"), &["fanout units: 0 items published (allow_empty)"]);
    want_contains(
        &h,
        "task log",
        &task_log(&h, 1),
        &["=== fanout units: step inventory published no items (allow_empty), nothing to spawn ==="],
    );
    h.assert_merged(1);
}

#[test]
fn TestWFC_Fanout_AllowEmptyWithItemsFansOut() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body(", allow_empty: true")));
    h.hook("inventory", &publish_hook(TWO_ITEMS));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let kids = children(&h, &m, 1);
    if json_len(&kids) != 2 {
        errorf!(h, "children = {kids:?}, want 2");
    }
}

#[test]
fn TestWFC_Fanout_AllowEmptyRejectedWithNodes() {
    let h = H::new();
    wfc_validate(
        &h,
        &[case(
            "nodes",
            one_workflow(&["{name: f, fanout: {workflow: c, allow_empty: true, nodes: [{name: n, input: i}]}}"])
                + "  - name: c\n    steps:\n      - {name: cs, prompt: x}\n",
        )
        .want("step \"f\": fanout allow_empty cannot be set with `nodes:` (declared nodes are never empty)")],
    );
}

#[test]
fn TestWFC_SharedSource_FirstStrictFailsAtSourceNamingIt() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &two_consumers(false, true)));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    want_contains(
        &h,
        "error",
        &task_err(&h, 1),
        &[r#"step "inventory" completed without publishing items for fanout "first""#],
    );
}

#[test]
fn TestWFC_SharedSource_AllAllowEmptyAdvances() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &two_consumers(true, true)));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
}

#[test]
fn TestWFC_SharedSource_LaterStrictConsumerFailsAtSource() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &two_consumers(true, false)));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    want_contains(
        &h,
        "error",
        &task_err(&h, 1),
        &[r#"step "inventory" completed without publishing items for fanout "second""#],
    );
}

#[test]
fn TestWFC_Fanout_MergeBaseDefaultLeavesTargetBase() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body("")));
    h.hook("inventory", &publish_hook(r#"[{"slug":"alpha","input":"x"}]"#));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let child = child_id(&h, &m, 1, "alpha");
    let got = task_str(&h, child, "target_branch");
    if got == task_str(&h, 1, "branch") {
        errorf!(h, "default merge targeted the parent's branch {got:?}");
    }
}

#[test]
fn TestWFC_Fanout_MergeParentNeedsWorktree() {
    let h = H::new();
    wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body(", merge: parent")));
    h.hook("inventory", &publish_hook(TWO_ITEMS));
    wfc_create(&h, "parent", &["--no-worktree"]);
    h.wait_status(1, "failed");
    want_contains(
        &h,
        "error",
        &task_err(&h, 1),
        &["merge: parent: parent task #1 does not run in a worktree, so it has no branch to merge into"],
    );
}

#[test]
fn TestWFC_Fanout_RequireThresholds() {
    subtests(
        &[
            ("all_fails", "all", "failed", "1/2 children completed (require all); failed: beta #"),
            ("any_passes", "any", "completed", ""),
            ("count_passes", "1", "completed", ""),
            ("count_too_high", "5", "failed", r#"fanout "units": require 5 exceeds the 2 published item(s)"#),
        ],
        |&(_name, require, status, want)| {
            let h = H::new();
            wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &fanout_body(&format!(", require: {require}"))));
            h.hook("inventory", &publish_hook(TWO_ITEMS));
            h.hook("child-work", "case \"$SAKUSEN_TASK_ID\" in 3) exit 1;; esac\n");
            wfc_create(&h, "parent", &[]);
            h.wait_status(1, status);
            if !want.is_empty() {
                want_contains(&h, "error", &task_err(&h, 1), &[want]);
            }
        },
    );
}

#[test]
fn TestWFC_Fanout_ParentWaitsForAllChildrenAndLogs() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body("")));
    h.hook("inventory", &publish_hook(TWO_ITEMS));
    h.hook(
        "child-work",
        &fill("if [ \"$SAKUSEN_TASK_ID\" = 3 ]; then\n<>\nfi\n", &[&hold_script(&h, "beta")]),
    );
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "awaiting-children");
    let alpha = wait_child(&h, &m, 1, "alpha");
    h.wait_status(alpha, "completed");
    h.consistently(Duration::from_millis(700), "parent stays parked while a child runs", || {
        task_str(&h, 1, "status") == "awaiting-children"
    });
    release(&h, "beta");
    h.wait_status(1, "completed");
    want_contains(
        &h,
        "task log",
        &task_log(&h, 1),
        &[
            "=== fanout units: waiting on 2 of 2 child task(s) ===",
            "=== fanout units: 2/2 children completed (require all) ===",
        ],
    );
}

#[test]
fn TestWFC_Fanout_AggregateShapes() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            NO_RETRY,
            r#"  - name: parent
    steps:
      - {name: inventory, prompt: x}
      - name: units
        fanout: {from: inventory, workflow: child, require: any}
  - name: child
    steps:
      - {name: child-work, prompt: x, summarization_strategy: last_message}
"#,
        ),
    );
    h.hook(
        "inventory",
        &publish_hook(
            r#"[{"slug":"good","input":"g"},{"slug":"blank","input":"b","needs":["good"]},{"slug":"long","input":"l","needs":["blank"]},{"slug":"bad","input":"f","needs":["long"]}]"#,
        ),
    );
    let resp = root_path(&h, "resp");
    h.hook(
        "child-work",
        &fill(
            r#"case "$SAKUSEN_TASK_ID" in
2) printf '\n\nfirst   summary   line\nsecond line\n' ;;
3) printf '' ;;
4) printf '%0300d\n' 0 ;;
5) echo 'oops'; exit 1 ;;
esac > "<>"
cp "<>" "$CONF_RESPONSES_DIR/step-child-work.txt"
"#,
            &[&resp, &resp],
        ),
    );
    h.respond("child-work", "seed");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let aggregate = h.step_context(1, "units");
    let bad = child_id(&h, &m, 1, "bad");
    want_contains(
        &h,
        "aggregate",
        &aggregate,
        &["fanout units: 3/4 completed (require any)", &format!("- bad #{bad} failed — (failed: ")],
    );
    for line in aggregate.split('\n') {
        let chars = line.chars().count();
        if chars > 205 {
            errorf!(h, "item line is {chars} characters long: {line:?}");
        }
    }
    if !aggregate.contains('…') {
        errorf!(h, "long summary not cut with an ellipsis:\n{aggregate}");
    }
}

#[test]
fn TestWFC_Fanout_SummaryUsesFirstNonEmptyLine() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - {name: inventory, prompt: x}
      - name: units
        fanout: {from: inventory, workflow: child}
  - name: child
    steps:
      - {name: child-work, prompt: x, summarization_strategy: last_message}
"#,
        ),
    );
    h.hook("inventory", &publish_hook(r#"[{"slug":"a","input":"x"}]"#));
    h.respond("child-work", "\n\n  first   summary   line\nsecond line\n");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let child = child_id(&h, &m, 1, "a");
    let aggregate = h.step_context(1, "units");
    want_contains(&h, "aggregate", &aggregate, &[&format!("- a #{child} completed — first summary line")]);
    if aggregate.contains("second line") {
        errorf!(h, "aggregate has more than the first line:\n{aggregate}");
    }
}

#[test]
fn TestWFC_Fanout_SummaryAtLimitNotCut() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - {name: inventory, prompt: x}
      - name: units
        fanout: {from: inventory, workflow: child}
  - name: child
    steps:
      - {name: child-work, prompt: x, summarization_strategy: last_message}
"#,
        ),
    );
    let summary = "x".repeat(120);
    h.hook("inventory", &publish_hook(r#"[{"slug":"a","input":"x"}]"#));
    h.respond("child-work", &summary);
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let child = child_id(&h, &m, 1, "a");
    let aggregate = h.step_context(1, "units");
    want_contains(&h, "aggregate", &aggregate, &[&format!("- a #{child} completed — {summary}")]);
    if aggregate.contains('…') {
        errorf!(h, "a 120-character summary was cut:\n{aggregate}");
    }
}

#[test]
fn TestWFC_Fanout_NoContextChildRendersPlaceholder() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - {name: inventory, prompt: x}
      - name: units
        fanout: {from: inventory, workflow: child}
  - name: child
    steps:
      - {name: child-work, prompt: x, summarization_strategy: none}
"#,
        ),
    );
    h.hook("inventory", &publish_hook(r#"[{"slug":"a","input":"x"}]"#));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let child = child_id(&h, &m, 1, "a");
    want_contains(&h, "aggregate", &h.step_context(1, "units"), &[&format!("- a #{child} completed — (no context)")]);
}

#[test]
fn TestWFC_Fanout_ChildRetriesOnResume() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &fanout_body(", retries: 1")));
    h.hook("inventory", &publish_hook(r#"[{"slug":"a","input":"x"}]"#));
    h.hook(
        "child-work",
        &fill(
            r#"m="<>"
if [ ! -f "$m" ]; then touch "$m"; exit 1; fi
"#,
            &[&root_path(&h, "failed-once")],
        ),
    );
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let kids = children(&h, &m, 1);
    if kids["a"]["attempts"] != 1 {
        errorf!(h, "attempts = {:?}, want 1", kids["a"]["attempts"]);
    }
    let n = step_calls(&h, "child-work").len();
    if n != 2 {
        errorf!(h, "child ran {n} times, want 2");
    }
    want_contains(&h, "task log", &task_log(&h, 1), &["=== fanout units: retrying 1 child task(s) ==="]);
}

#[test]
fn TestWFC_Fanout_NoRetriesFailsParent() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &fanout_body("")));
    h.hook("inventory", &publish_hook(r#"[{"slug":"a","input":"x"}]"#));
    h.hook("child-work", "exit 1\n");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    let kids = children(&h, &m, 1);
    if kids["a"]["attempts"] != 0 {
        errorf!(h, "attempts = {:?}, want 0", kids["a"]["attempts"]);
    }
    let n = step_calls(&h, "child-work").len();
    if n != 1 {
        errorf!(h, "child ran {n} times, want 1");
    }
}

#[test]
fn TestWFC_Fanout_ParentRetryResetsFailedChildReusingCompleted() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &fanout_body("")));
    h.hook("inventory", &publish_hook(TWO_ITEMS));
    h.hook(
        "child-work",
        &fill(
            r#"m="<>"
if [ "$SAKUSEN_TASK_ID" = 3 ] && [ ! -f "$m" ]; then touch "$m"; exit 1; fi
"#,
            &[&root_path(&h, "failed-once")],
        ),
    );
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    let before = children(&h, &m, 1);
    h.must_sakusen(&["retry", "1", "--from-step", "units"]);
    h.wait_status(1, "completed");
    let after = children(&h, &m, 1);
    if json_len(&after) != 2
        || after["alpha"]["task_id"] != before["alpha"]["task_id"]
        || after["beta"]["task_id"] != before["beta"]["task_id"]
    {
        errorf!(h, "children changed across the parent retry: {before:?} -> {after:?}");
    }
    let n = step_calls(&h, "child-work").len();
    if n != 3 {
        errorf!(h, "child steps ran {n} times, want 3 (only the failed one re-runs)");
    }
    if after["beta"]["attempts"] != 0 {
        errorf!(h, "fresh entry did not zero attempts: {:?}", after["beta"]);
    }
}

#[test]
fn TestWFC_Fanout_CascadeResetsDependentAtNoCost() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &fanout_body(", retries: 1")));
    h.hook(
        "inventory",
        &publish_hook(r#"[{"slug":"blocker","input":"x"},{"slug":"dep","input":"y","needs":["blocker"]}]"#),
    );
    h.hook(
        "child-work",
        &fill(
            r#"m="<>"
if [ "$SAKUSEN_TASK_ID" = 2 ] && [ ! -f "$m" ]; then touch "$m"; exit 1; fi
"#,
            &[&root_path(&h, "failed-once")],
        ),
    );
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let kids = children(&h, &m, 1);
    if kids["blocker"]["attempts"] != 1 || kids["dep"]["attempts"] != 0 {
        errorf!(
            h,
            "attempts: blocker={:?} dep={:?}, want 1 and 0",
            kids["blocker"]["attempts"],
            kids["dep"]["attempts"]
        );
    }
}

#[test]
fn TestWFC_Fanout_DepthCapFailsAtThree() {
    let h = H::new();
    let bottom = "  - name: l4\n    steps:\n      - {name: leaf, prompt: x}\n";
    let workflows = (0..=3).map(depth_level).collect::<String>() + bottom;
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &workflows));
    for i in 0..=3 {
        h.hook(&format!("inv{i}"), &publish_hook(r#"[{"slug":"only","input":"x"}]"#));
    }
    wfc_create(&h, "l0", &[]);
    h.wait_status(1, "failed");
    let mut id = 1;
    for depth in 0..3 {
        id = child_id(&h, &m, id, "only");
        if id == 0 {
            fatalf!(h, "no child at depth {}", depth + 1);
        }
    }
    h.wait_status(id, "failed");
    want_contains(
        &h,
        "error",
        &task_err(&h, id),
        &[r#"fanout "fan3": task is at fanout depth 3; nested fanouts are capped at depth 3 (MaxFanoutDepth)"#],
    );
    if !step_calls(&h, "leaf").is_empty() {
        errorf!(h, "a task below the cap ran");
    }
}

#[test]
fn TestWFC_Visibility_FanoutOriginAndListing() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - {name: inventory, prompt: x}
      - name: units
        fanout: {from: inventory, workflow: child, retries: 2, allow_empty: true}
      - name: nodes-fan
        fanout:
          workflow: child
          merge: base
          require: any
          nodes:
            - {name: n1, input: i, retries: 1}
            - {name: n2, input: i, needs: [n1]}
  - name: child
    on_complete: merge
    steps:
      - {name: child-work, prompt: x}
"#,
        ),
    );
    h.hook("inventory", &publish_hook(r#"[{"slug":"a","title":"item a","input":"x","needs":[]}]"#));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");

    let info = task_info(&h, &m, 1);
    let published = &info["published_items"];
    let list = &published["inventory"];
    if json_len(list) != 1 || list[0]["slug"] != "a" {
        errorf!(h, "published_items = {published:?}");
    }
    let kids = children(&h, &m, 1);
    let child = &kids["a"];
    for key in ["step", "task_id", "status", "attempts", "slug"] {
        if child.get(key).is_none() {
            errorf!(h, "fanout_children entry lacks {key:?}: {child:?}");
        }
    }
    let child_task = child["task_id"].as_i64().unwrap_or(0);
    let child_info = task_info(&h, &m, child_task);
    let origin = &child_info["fanout_parent"];
    if origin["task_id"] != 1 || origin["step"] != "units" || origin["item"] != "a" {
        errorf!(h, "fanout_parent = {origin:?}");
    }
    let listed = h.sakusen_json(&["tasks"]);
    let listed_task = |id: i64| {
        listed.as_array().and_then(|a| a.iter().find(|t| t["id"] == id)).cloned().unwrap_or(Value::Null)
    };
    let listed_origin = &listed_task(child_task)["fanout_parent"];
    if *listed_origin != json!({"task_id": 1, "step": "units", "item": "a"}) {
        errorf!(h, "tasks --json fanout_parent = {listed_origin}");
    }
    let parent = listed_task(1);
    if parent.is_null() || parent.get("fanout_parent").is_some() {
        errorf!(h, "tasks --json: a task with no fanout parent lists one: {parent}");
    }

    let workflows = list_workflows(&h, &m);
    let steps = workflows
        .iter()
        .find(|w| w["name"] == "parent")
        .map(|w| w["steps"].clone())
        .unwrap_or(Value::Null);
    if json_len(&steps) != 3 {
        fatalf!(h, "parent steps = {steps:?}");
    }
    let f = &steps[1];
    let agent = f["agent"].as_str().unwrap_or("");
    if !agent.is_empty() {
        errorf!(h, "fanout agent = {agent:?}");
    }
    let fan = &f["fanout"];
    if fan["from"] != "inventory"
        || fan["workflow"] != "child"
        || fan["merge"] != "base"
        || fan["require"] != "all"
        || fan["retries"] != 2
        || fan["allow_empty"] != true
    {
        errorf!(h, "from fanout summary = {fan:?}");
    }
    let nodes = &steps[2]["fanout"]["nodes"];
    if json_len(nodes) != 2 {
        fatalf!(h, "nodes = {nodes:?}");
    }
    let n2 = &nodes[1];
    if n2["workflow"] != "child" || n2["needs"] != json!(["n1"]) {
        errorf!(h, "node summary = {n2:?}");
    }
}

#[test]
fn TestWFC_Visibility_DeletingParentKeepsChildren() {
    let h = H::new();
    let m = wfc_run(&h, &wfc_yaml(&h, "none", "", &fanout_body("")));
    h.hook("inventory", &publish_hook(r#"[{"slug":"a","input":"x"}]"#));
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "completed");
    let child = child_id(&h, &m, 1, "a");
    h.must_sakusen(&["delete", "1", "-y"]);
    let info = task_info(&h, &m, child);
    let origin = &info["fanout_parent"];
    if !origin.is_null() {
        errorf!(h, "child still links a deleted parent: {origin:?}");
    }
    let (text, is_err) = m.must_call("get_task", json!({"task_id": 1}));
    if !is_err {
        errorf!(h, "deleted parent still readable: {text}");
    }
}

#[test]
fn TestWFC_Nodes_Validation() {
    let h = H::new();
    let child = "  - name: c\n    on_complete: merge\n    steps:\n      - {name: cs, prompt: x}\n";
    let mergeless = "  - name: c\n    on_complete: none\n    steps:\n      - {name: cs, prompt: x}\n";
    let human_child = "  - name: c\n    on_complete: merge\n    steps:\n      - {name: cs, prompt: x, human: true}\n";
    let nodes = |extra: &str, list: &str| {
        one_workflow(&[&fill("{name: f, fanout: {workflow: c, <> nodes: [<>]}}", &[extra, list])]) + child
    };
    wfc_validate(
        &h,
        &[
            case("valid", nodes("require: 2,", r#"{name: a, input: x}, {name: b, input: "{{steps.a.context}}", needs: [a]}"#)),
            case("step_input", nodes("input: t,", "{name: a, input: x}"))
                .want("step \"f\": fanout input \"t\" cannot be set with `nodes:` (set input on each node)"),
            case("missing_name", nodes("", "{input: x}")).want("fanout node 0 is missing a name"),
            case("bad_name", nodes("", r#"{name: "-x", input: x}"#)).want(r#"fanout node name "-x" is invalid"#),
            case("dup_node", nodes("", "{name: a, input: x}, {name: a, input: y}")).want(r#"duplicate fanout node "a""#),
            case(
                "collision",
                one_workflow(&["{name: a, prompt: x}", "{name: f, fanout: {workflow: c, nodes: [{name: a, input: x}]}}"]) + child,
            )
            .want(r#"step "f": fanout node "a" duplicates another step name (steps, parallel branches and fanout nodes share one namespace)"#),
            case("blank_input", nodes("", r#"{name: a, input: " "}"#)).want("fanout node \"a\" needs `input:`"),
            case("bad_retries", nodes("", "{name: a, input: x, retries: -2}"))
                .want(r#"fanout node "a" retries must be >= 0 (got -2)"#),
            case("unknown_need", nodes("", "{name: a, input: x, needs: [z]}"))
                .want(r#"fanout node "a" needs unknown node "z" (needs may only name nodes of this fanout)"#),
            case("cycle", nodes("", "{name: a, input: x, needs: [b]}, {name: b, input: y, needs: [a]}"))
                .want("is on a needs cycle: "),
            case("require_above", nodes("require: 3,", "{name: a, input: x}"))
                .want("fanout require 3 exceeds the node count (1)"),
            case("bad_input_ref", nodes("", r#"{name: a, input: "{{steps.b.context}}"}, {name: b, input: y}"#))
                .want(r#"fanout node "a" input references {{steps.b.context}}, which is neither a transitive need of the node nor an earlier step"#),
            case("no_workflow", one_workflow(&["{name: f, fanout: {nodes: [{name: a, input: x}]}}"]) + child)
                .want(r#"fanout node "a" has no workflow: set it on the node or the fanout step"#),
            case("unknown_workflow", one_workflow(&["{name: f, fanout: {nodes: [{name: a, input: x, workflow: nope}]}}"]) + child)
                .want(r#"fanout node "a" workflow "nope" is not defined"#),
            case("human_workflow", one_workflow(&["{name: f, fanout: {nodes: [{name: a, input: x, workflow: c}]}}"]) + human_child)
                .want("has human: true"),
            case(
                "needed_no_merge",
                one_workflow(&["{name: f, fanout: {workflow: c, nodes: [{name: a, input: x}, {name: b, input: y, needs: [a]}]}}"]) + mergeless,
            )
            .want(r#"fanout node "a" is needed by another node, so its workflow "c" must have on_complete: merge (got "none")"#),
        ],
    );
}

#[test]
fn TestWFC_Nodes_Diamond() {
    let h = H::new();
    ignore_output_log(&h);
    h.respond("a-work", "A-CONTEXT-MARKER");
    h.respond("b-work", "B-CONTEXT-MARKER");
    let m = wfc_run(&h, &wfc_yaml(&h, "merge", "", DIAMOND));
    for n in ["a", "b"] {
        h.hook(&format!("{n}-work"), &format!("echo node > \"$SAKUSEN_WORKTREE/node-{n}.txt\"\n"));
    }
    let record = root_path(&h, "c-record");
    h.hook(
        "c-work",
        &fill(
            r#"ls "$SAKUSEN_WORKTREE" > "<>.files"
git -C "$SAKUSEN_WORKTREE" log --format=%s > "<>.log"
echo node > "$SAKUSEN_WORKTREE/node-c.txt"
"#,
            &[&record, &record],
        ),
    );
    h.hook("after", "echo parent > \"$SAKUSEN_WORKTREE/parent-after.txt\"\n");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "awaiting-children");
    let a = wait_child(&h, &m, 1, "a");
    let b = wait_child(&h, &m, 1, "b");
    h.wait_status(a, "completed");
    h.wait_status(b, "completed");
    h.wait_status(1, "completed");
    let c = child_id(&h, &m, 1, "c");
    if c == 0 {
        fatalf!(h, "node c never spawned: {:?}", children(&h, &m, 1));
    }
    let calls = h.stub_calls("step");
    let order = |step: &str| calls.iter().rposition(|call| call.step == step).unwrap_or(0);
    if order("c-work") < order("a-work") || order("c-work") < order("b-work") {
        errorf!(
            h,
            "c ran before a or b: c={} a={} b={}",
            order("c-work"),
            order("a-work"),
            order("b-work")
        );
    }
    want_contains(
        &h,
        "c prompt",
        &h.captured_prompt(c, "c-work"),
        &["A-CONTEXT-MARKER", "B-CONTEXT-MARKER", "c/c/3/[]"],
    );
    want_contains(
        &h,
        "c start files",
        &read_lines(&h, &format!("{record}.files")).join("\n"),
        &["node-a.txt", "node-b.txt"],
    );
    want_contains(
        &h,
        "c start log",
        &read_lines(&h, &format!("{record}.log")).join("\n"),
        &["feat: a", "feat: b"],
    );
    let context = h.step_context(1, "a");
    let got = context.trim();
    if got != "A-CONTEXT-MARKER" {
        errorf!(h, "{{{{steps.a.context}}}} on the parent = {got:?}");
    }
    want_contains(
        &h,
        "after prompt",
        &h.captured_prompt(1, "after"),
        &[
            &format!("- a #{a} completed"),
            &format!("- b #{b} completed"),
            &format!("- c #{c} completed"),
        ],
    );
    for f in ["node-a.txt", "node-b.txt", "node-c.txt", "parent-after.txt"] {
        let got = h.must_git(&["ls-tree", "--name-only", "main", f]);
        if got.trim() != f {
            errorf!(h, "main lacks {f}");
        }
    }
    h.assert_merged(1);
    want_contains(
        &h,
        "task log",
        &task_log(&h, 1),
        &["=== fanout build: 3/3 nodes completed (require all) ==="],
    );
}

#[test]
fn TestWFC_Nodes_WakeSpawnsReadyNodeWhileOthersRun() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            "",
            r#"  - name: parent
    steps:
      - name: build
        fanout:
          workflow: node
          nodes:
            - {name: quick, input: "quick"}
            - {name: slow, input: "slow"}
            - {name: next, input: "next", needs: [quick]}
            - {name: waiter, input: "waiter", needs: [slow]}
  - name: node
    on_complete: merge
    steps:
      - {name: work, prompt: "{{task.input}}"}
"#,
        ),
    );
    h.hook(
        "work",
        &fill(
            "if grep -q slow \"$SAKUSEN_PROMPT_FILE\"; then\n<>\nfi\n",
            &[&hold_script(&h, "slow")],
        ),
    );
    wfc_create(&h, "parent", &[]);
    let next = wait_child(&h, &m, 1, "next");
    if child_id(&h, &m, 1, "waiter") != 0 {
        errorf!(h, "waiter spawned while its need is running");
    }
    h.wait_status(next, "completed");
    want_contains(&h, "task log", &task_log(&h, 1), &["=== fanout build: waiting on "]);
    release(&h, "slow");
    h.wait_status(1, "completed");
}

#[test]
fn TestWFC_Nodes_SkipAndRequire() {
    subtests(&["all_fails", "any_passes"], |&name| {
        let h = H::new();
        let fail_bad = "if grep -q bad \"$SAKUSEN_PROMPT_FILE\"; then exit 1; fi\n";
        if name == "all_fails" {
            let m = wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &nodes_skip_body("all")));
            h.hook("work", fail_bad);
            wfc_create(&h, "parent", &[]);
            h.wait_status(1, "failed");
            let msg = task_err(&h, 1);
            let bad = child_id(&h, &m, 1, "bad");
            want_contains(
                &h,
                "error",
                &msg,
                &[
                    r#"fanout "build": 1/4 nodes completed (require all); failed: "#,
                    &format!("bad #{bad}"),
                    "skipped (skipped)",
                    "chained (skipped)",
                ],
            );
            if child_id(&h, &m, 1, "skipped") != 0 || child_id(&h, &m, 1, "chained") != 0 {
                errorf!(h, "skipped nodes spawned: {:?}", children(&h, &m, 1));
            }
        } else {
            wfc_run(&h, &wfc_yaml(&h, "none", NO_RETRY, &nodes_skip_body("any")));
            h.hook("work", fail_bad);
            wfc_create(&h, "parent", &[]);
            h.wait_status(1, "completed");
            want_contains(
                &h,
                "aggregate",
                &h.step_context(1, "build"),
                &[
                    "fanout build: 1/4 completed (require any)",
                    "- skipped (skipped: need bad failed)",
                    "- chained (skipped: need skipped failed)",
                ],
            );
        }
    });
}

#[test]
fn TestWFC_Nodes_PerNodeRetriesOverrideFanout() {
    let h = H::new();
    let m = wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            NO_RETRY,
            r#"  - name: parent
    steps:
      - name: build
        fanout:
          workflow: node
          retries: 1
          require: any
          nodes:
            - {name: inherits, input: "inherits"}
            - {name: forbidden, input: "forbidden", retries: 0}
  - name: node
    on_complete: merge
    steps:
      - {name: work, prompt: "{{task.input}}"}
"#,
        ),
    );
    h.hook("work", "exit 1\n");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    let kids = children(&h, &m, 1);
    if kids["inherits"]["attempts"] != 1 || kids["forbidden"]["attempts"] != 0 {
        errorf!(
            h,
            "attempts = inherits:{:?} forbidden:{:?}, want 1 and 0",
            kids["inherits"]["attempts"],
            kids["forbidden"]["attempts"]
        );
    }
}

#[test]
fn TestWFC_Nodes_FailedNodeHasNoContextRecord() {
    let h = H::new();
    h.respond("work", "NODE-CONTEXT");
    wfc_run(
        &h,
        &wfc_yaml(
            &h,
            "none",
            NO_RETRY,
            r#"  - name: parent
    steps:
      - name: build
        fanout:
          workflow: node
          nodes:
            - {name: first, input: "first"}
  - name: node
    on_complete: merge
    steps:
      - {name: work, prompt: "{{task.input}}"}
"#,
        ),
    );
    h.hook("work", "exit 1\n");
    wfc_create(&h, "parent", &[]);
    h.wait_status(1, "failed");
    let out = h.sakusen(&["step-context", "1", "--step", "first"]);
    if out.stdout.contains("NODE-CONTEXT") {
        errorf!(h, "failed node has a stored context: {:?}", out.stdout);
    }
}

#[test]
fn TestWFC_Pins_FullPinRunsWithoutInput() {
    let h = H::new();
    h.hook("implementing", "echo w > w.txt\n");
    wfc_run(
        &h,
        &pin_yaml(
            &h,
            r#"  - name: pinned
    input: "Pinned task input"
    worktree: true
    branch: "sakusen/pinned-{{task_id}}"
    target: main
    steps:
      - {name: implementing, prompt: "Implement"}
"#,
        ),
    );
    h.must_sakusen(&["create", "--title", "pinned run", "--workflow", "pinned"]);
    let got = task_str(&h, 1, "input");
    if got != "Pinned task input" {
        errorf!(h, "input = {got:?}");
    }
    let got = task_str(&h, 1, "branch_name");
    if got != "sakusen/pinned-{{task_id}}" {
        errorf!(h, "branch_name = {got:?}");
    }
    h.wait_status(1, "completed");
    h.assert_merged(1);
    let n = h.stub_calls("step").len();
    if n != 1 {
        errorf!(h, "stub step calls = {n}, want 1");
    }
}

#[test]
fn TestWFC_Pins_PartialPinKeepsDefaults() {
    let h = H::new();
    h.hook("implementing", "echo w > w.txt\n");
    wfc_run(
        &h,
        &pin_yaml(
            &h,
            r#"  - name: partial
    input: "Partially pinned input"
    target: main
    steps:
      - {name: implementing, prompt: "Implement"}
"#,
        ),
    );
    h.must_sakusen(&["create", "--title", "partial run", "--workflow", "partial"]);
    let got = task_str(&h, 1, "input");
    if got != "Partially pinned input" {
        errorf!(h, "input = {got:?}");
    }
    let got = task_str(&h, 1, "target_branch");
    if got != "main" {
        errorf!(h, "target_branch = {got:?}");
    }
    let task = h.task(1);
    if !task["worktree"].as_bool().unwrap_or(false) {
        errorf!(h, "unpinned worktree should default to true: {:?}", task["worktree"]);
    }
    h.wait_status(1, "completed");
    h.assert_merged(1);
}

#[test]
fn TestWFC_Pins_WorktreeFalseRunsInPlace() {
    let h = H::new();
    wfc_run(
        &h,
        &pin_yaml(
            &h,
            r#"  - name: inplace
    input: "In-place task input"
    worktree: false
    steps:
      - {name: implementing, prompt: "Implement"}
"#,
        ),
    );
    let commits = h.must_git(&["rev-list", "--count", "main"]);
    h.must_sakusen(&["create", "--title", "in-place run", "--workflow", "inplace"]);
    if h.task(1)["worktree"].as_bool().unwrap_or(false) {
        errorf!(h, "pinned worktree: got true, want false");
    }
    let got = task_str(&h, 1, "branch");
    if !got.is_empty() {
        errorf!(h, "non-worktree task branch = {got:?}");
    }
    h.wait_status(1, "completed");
    let calls = h.stub_calls("step");
    if calls.len() != 1 || calls[0].cwd.contains("/worktrees/") {
        errorf!(h, "step calls = {calls:?}, want one outside a worktree");
    }
    let got = h.must_git(&["rev-list", "--count", "main"]);
    if got.trim() != commits.trim() {
        errorf!(h, "main has {} commits, want {} (no merge for a non-worktree task)", got.trim(), commits.trim());
    }
}
