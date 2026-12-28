use super::tests::{Dirs, FLOW, GLOBAL, GLOBAL_FLOW, LISTED, PROJECT, child, dirs, step};
use super::*;

const ADD: Action = Action::Add { after: true };
const ADD_BEFORE: Action = Action::Add { after: false };
const DOWN: Action = Action::Move { down: true };
const UP: Action = Action::Move { down: false };

fn place_at(d: &Dirs, target: &Target, action: Action) -> Result<Plan<Dest>, EditError> {
    place(&d.env, &d.at("project"), "flow", target, action)
}

#[track_caller]
fn direct(d: &Dirs, target: &Target, action: Action) -> Dest {
    match place_at(d, target, action) {
        Ok(Plan::Direct(dest)) => *dest,
        other => panic!("not direct: {other:?}"),
    }
}

/// The project and global sides of an inherited row.
#[track_caller]
fn choice(d: &Dirs, target: &Target, action: Action) -> (Result<Box<Dest>, String>, Result<Box<Dest>, String>) {
    match place_at(d, target, action) {
        Ok(Plan::Choose { project, global }) => (project, global),
        other => panic!("no choice: {other:?}"),
    }
}

#[track_caller]
fn save(d: &Dirs, change: Result<Change, SaveError>) -> Undo {
    let before = d.files();
    let undo = change.unwrap_or_else(|e| panic!("{e}")).save(&d.env).unwrap_or_else(|e| panic!("{e}"));
    let after = d.files();
    undo.revert().unwrap();
    assert_eq!(d.files(), before);
    for (path, text) in after {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    undo
}

fn change(d: &Dirs, dest: &Dest, action: Action) -> Result<Change, SaveError> {
    match action {
        Action::Fields => panic!("fields need values"),
        Action::Add { .. } => dest.add("new", None, "do it"),
        Action::Remove => dest.remove(&d.env),
        Action::Move { .. } => dest.shift(&d.env),
    }
}

/// Does `action` to step `name` of a project file holding `before`.
#[track_caller]
fn edits(before: &str, name: &str, action: Action, want: &str) {
    let d = dirs(&[LISTED, (FLOW, before)]);
    let dest = direct(&d, &step(name), action);
    save(&d, change(&d, &dest, action));
    assert_eq!(d.read(FLOW), want, "{action:?} {name} in\n{before}");
}

fn set(field: Field, value: &str) -> (Field, Option<String>) {
    (field, Some(value.to_owned()))
}

/// Sets fields of step `b`, which is written `old` between fixed text.
#[track_caller]
fn fields(old: &str, changes: &[(Field, Option<String>)], want: &str) {
    let (head, tail) = ("steps:\n  - {name: a, prompt: x}\n", "  # about c\n  - name: c\n    prompt: z\n");
    let d = dirs(&[LISTED, (FLOW, &format!("{head}{old}{tail}"))]);
    let dest = direct(&d, &step("b"), Action::Fields);
    save(&d, dest.set(&d.env, changes, true));
    assert_eq!(d.read(FLOW), format!("{head}{want}{tail}"), "{changes:?}");
}

#[track_caller]
fn refuses(d: &Dirs, change: Result<Change, SaveError>) -> String {
    let before = d.files();
    let e = change.and_then(|c| c.save(&d.env)).unwrap_err();
    assert_eq!(d.files(), before);
    e.to_string()
}

const STEPS: &str = "# top\nsteps:\n  # about a\n  - name: a\n    prompt: |\n      one\n\n  - name: b # same line\n    prompt: two\n    # in b\n\n  # apart\n\n  # about c\n  - prompt: three\n    name: c\n# end\n";

#[test]
fn a_step_is_added_beside_another() {
    edits(
        STEPS,
        "a",
        ADD,
        &STEPS.replace("      one\n\n", "      one\n\n  - name: new\n    prompt: |-\n      do it\n\n"),
    );
    edits(STEPS, "a", ADD_BEFORE, &STEPS.replace("  # about a\n", "  - name: new\n    prompt: |-\n      do it\n\n  # about a\n"));
    edits(STEPS, "c", ADD, &STEPS.replace("name: c\n", "name: c\n\n  - name: new\n    prompt: |-\n      do it\n"));
    edits(
        "steps: [{name: a, prompt: x}]\n",
        "a",
        ADD,
        "steps: [{name: a, prompt: x}, {name: new, prompt: \"do it\"}]\n",
    );
    edits(
        "steps:\r\n- name: a\r\n  prompt: x",
        "a",
        ADD,
        "steps:\r\n- name: a\r\n  prompt: x\r\n- name: new\r\n  prompt: |-\r\n    do it",
    );
}

#[test]
fn a_new_step_holds_its_agent_and_any_text() {
    let config = "workflows: [flow]\nagents:\n  fast: {command: run}\n";
    let d = dirs(&[(PROJECT, config), (FLOW, "steps:\n  - name: a\n    prompt: x\n")]);
    let dest = direct(&d, &step("a"), ADD);
    assert_eq!(dest.agents(), ["fast"]);
    let undo = save(&d, dest.add("日本", Some("fast"), "one\n\n  # two: 'x'\n"));
    assert_eq!(undo.files().count(), 1);
    assert_eq!(
        d.read(FLOW),
        "steps:\n  - name: a\n    prompt: x\n  - name: \"日本\"\n    agent: fast\n    prompt: |-\n      one\n\n        # two: 'x'\n"
    );
    assert_eq!(dest.add("n", None, " \n"), Err(SaveError::Empty));
}

#[test]
fn a_new_name_is_checked() {
    let d = dirs(&[
        LISTED,
        (FLOW, "steps:\n  - name: g\n    parallel:\n      branches: [{name: p, prompt: x}, {name: q, prompt: x}]\n"),
    ]);
    let dest = direct(&d, &step("g"), ADD);
    for (name, why) in [
        ("", messages::EDIT_NAME_EMPTY.to_owned()),
        ("a/b", messages::step_name_slash("a/b")),
        ("g", messages::edit_name_taken("g")),
        ("q", messages::edit_name_taken("q")),
    ] {
        assert_eq!(dest.check_name(name), Err(why.clone()));
        assert_eq!(refuses(&d, dest.add(name, None, "x")), why);
    }
    assert_eq!(dest.check_name("n"), Ok(()));
}

#[test]
fn a_step_is_removed_with_its_comments() {
    edits(STEPS, "a", Action::Remove, "# top\nsteps:\n\n  - name: b # same line\n    prompt: two\n    # in b\n\n  # apart\n\n  # about c\n  - prompt: three\n    name: c\n# end\n");
    edits(STEPS, "b", Action::Remove, "# top\nsteps:\n  # about a\n  - name: a\n    prompt: |\n      one\n\n\n  # apart\n\n  # about c\n  - prompt: three\n    name: c\n# end\n");
    edits(STEPS, "c", Action::Remove, "# top\nsteps:\n  # about a\n  - name: a\n    prompt: |\n      one\n\n  - name: b # same line\n    prompt: two\n    # in b\n\n  # apart\n\n# end\n");
    edits("steps: [{name: a, prompt: x}, {name: b, prompt: y}]\n", "b", Action::Remove, "steps: [{name: a, prompt: x}]\n");
    edits("steps:\n- name: a\n  prompt: x\n- name: b\n  prompt: y", "b", Action::Remove, "steps:\n- name: a\n  prompt: x");
}

#[test]
fn a_step_moves_with_its_comments() {
    edits(
        STEPS,
        "a",
        DOWN,
        "# top\nsteps:\n  - name: b # same line\n    prompt: two\n    # in b\n\n  # about a\n  - name: a\n    prompt: |\n      one\n\n  # apart\n\n  # about c\n  - prompt: three\n    name: c\n# end\n",
    );
    edits(
        STEPS,
        "c",
        UP,
        "# top\nsteps:\n  # about a\n  - name: a\n    prompt: |\n      one\n\n  # about c\n  - prompt: three\n    name: c\n\n  # apart\n\n  - name: b # same line\n    prompt: two\n    # in b\n# end\n",
    );
    edits(
        "steps: [{name: a, prompt: x}, {name: b, prompt: y}]\n",
        "a",
        DOWN,
        "steps: [{name: b, prompt: y}, {name: a, prompt: x}]\n",
    );
    edits(
        "steps:\r\n- name: a\r\n  prompt: x\r\n- name: b\r\n  prompt: y",
        "b",
        UP,
        "steps:\r\n- name: b\r\n  prompt: y\r\n- name: a\r\n  prompt: x",
    );
}

#[test]
fn kept_trailing_lines_stay_with_their_step() {
    let text = "steps:\n  - name: a\n    prompt: |+\n      one\n\n  - name: b\n    prompt: two\n";
    let d = dirs(&[LISTED, (FLOW, text)]);
    let prompt = |d: &Dirs| d.load().workflow("flow").unwrap().steps.iter().find(|s| s.name == "a").unwrap().prompt.clone();
    let was = prompt(&d);
    save(&d, direct(&d, &step("a"), DOWN).shift(&d.env));
    assert_eq!(prompt(&d), was);
    assert_eq!(d.load().workflow("flow").unwrap().steps[0].name, "b");
}

#[test]
fn the_ends_and_the_only_step_are_refused() {
    let d = dirs(&[LISTED, (FLOW, "steps: [{name: a, prompt: x}, {name: b, prompt: y}]\n")]);
    assert_eq!(place_at(&d, &step("a"), UP), Err(EditError::Refused(Refusal::First)));
    assert_eq!(place_at(&d, &step("b"), DOWN), Err(EditError::Refused(Refusal::Last)));
    let d = dirs(&[LISTED, (FLOW, "steps: [{name: a, prompt: x}]\n")]);
    assert_eq!(place_at(&d, &step("a"), Action::Remove), Err(EditError::Refused(Refusal::OnlyStep)));
    let d = overlaid("overlay: {remove: [one, three]}\n");
    assert_eq!(place_at(&d, &step("two"), Action::Remove), Err(EditError::Refused(Refusal::OnlyStep)));
}

#[test]
fn rows_without_an_action_say_why() {
    let nodes = "steps:\n  - name: f\n    fanout: {workflow: flow2, nodes: [{name: n, input: i}]}\n  - name: g\n    parallel: {branches: [{name: p, prompt: x}, {name: q, prompt: y}]}\n";
    let config = "workflows: [flow, {name: flow2, steps: [{name: a, prompt: x}]}]\n";
    let d = dirs(&[(PROJECT, config), (FLOW, nodes)]);
    let none = |target: &Target, action| match place_at(&d, target, action) {
        Err(EditError::Refused(why)) => why,
        other => panic!("{other:?}"),
    };
    assert_eq!(none(&child("f", "n"), Action::Fields), Refusal::NodeFields);
    for action in [ADD, ADD_BEFORE, Action::Remove, DOWN, UP] {
        assert_eq!(none(&child("f", "n"), action), Refusal::Child);
        assert_eq!(none(&child("g", "p"), action), Refusal::Child);
    }
    assert_eq!(none(&Target::OnComplete, ADD), Refusal::AfterEnd);
    assert_eq!(none(&Target::OnComplete, Action::Remove), Refusal::NotAStep);
    assert_eq!(none(&Target::OnComplete, DOWN), Refusal::NotAStep);
    let dest = direct(&d, &Target::OnComplete, ADD_BEFORE);
    let change = dest.add("last", None, "x").unwrap();
    assert_eq!(change.select(), Some(&step("last")));
    save(&d, Ok(change));
    assert_eq!(d.load().workflow("flow").unwrap().steps[2].name, "last");
    // Whole blocks go and serve as anchors like any other step.
    save(&d, direct(&d, &step("g"), Action::Remove).remove(&d.env));
    let d = dirs(&[]);
    let builtin = place(&d.env, &d.at("project"), "default", &step("implementing"), ADD);
    assert_eq!(builtin, Err(EditError::Refused(Refusal::Builtin)));
}

#[test]
fn inline_workflows_are_edited_in_both_shapes() {
    for (head, pad) in [("workflows:\n  - name: flow\n", "    "), ("workflows:\n  - flow:\n", "      ")] {
        let text = |steps: &[&str]| {
            let steps: String = steps.iter().map(|s| format!("{pad}  - {{name: {s}, prompt: x}}\n")).collect();
            format!("{head}{pad}steps:\n{steps}  - {{name: z, steps: [{{name: a, prompt: x}}]}}\n")
        };
        for (action, want) in [
            (DOWN, text(&["b", "a"])),
            (Action::Remove, text(&["b"])),
            (ADD, text(&["a", "b"]).replace("a, prompt: x}\n", &format!("a, prompt: x}}\n{pad}  - name: new\n{pad}    prompt: |-\n{pad}      do it\n"))),
        ] {
            let d = dirs(&[(PROJECT, &text(&["a", "b"]))]);
            let dest = direct(&d, &step("a"), action);
            save(&d, change(&d, &dest, action));
            assert_eq!(d.read(PROJECT), want, "{action:?}");
        }
    }
}

// --- fields ---

#[test]
fn fields_are_set_typed_and_cleared() {
    let b = "  - name: b\n    prompt: y\n";
    fields(b, &[set(Field::Description, "d: #1"), set(Field::Human, "yes")], &format!("{b}    description: \"d: #1\"\n    human: true\n"));
    fields(b, &[set(Field::Timeout, "1h"), set(Field::Strategy, "last_message")], &format!("{b}    timeout: 1h\n    summarization_strategy: last_message\n"));
    let full = "  - name: b\n    # why\n    timeout: 1h # same\n    human: yes\n    prompt: y\n";
    fields(full, &[(Field::Timeout, None)], "  - name: b\n    # why\n    human: yes\n    prompt: y\n");
    fields(full, &[set(Field::Human, "no")], &full.replace("human: yes", "human: false"));
    fields("  - {name: b, timeout: 1h, prompt: y}\n", &[(Field::Timeout, None)], "  - {name: b, prompt: y}\n");
    fields("  - timeout: 1h\n    name: b\n    prompt: y\n", &[(Field::Timeout, None)], "  - name: b\n    prompt: y\n");
}

#[test]
fn fields_are_edited_in_inline_workflows() {
    for (head, pad) in [("workflows:\n  - name: flow\n", "    "), ("workflows:\n  - flow:\n", "      ")] {
        // The other workflow's own `a` stays.
        let text = |steps: &str| {
            let steps: String = steps.lines().map(|l| format!("{pad}{l}\n")).collect();
            format!("{head}{pad}steps:\n{steps}  - {{name: z, steps: [{{name: a, prompt: x}}, {{name: b, prompt: 'see {{{{steps.a}}}}'}}]}}\n")
        };
        let (a, b) = ("  - name: a\n    prompt: x\n", "  - name: b\n    prompt: 'see {{steps.a}}'\n");
        let timed = format!("  - name: a\n    prompt: x\n    timeout: 1h\n{b}");
        let looped = format!("{a}{b}    loop:\n      goto: a\n      max_iterations: 2\n");
        for (before, name, changes, want) in [
            (format!("{a}{b}"), "a", vec![set(Field::Timeout, "1h")], timed.clone()),
            (timed, "a", vec![(Field::Timeout, None)], format!("{a}{b}")),
            (format!("{a}{b}"), "b", vec![set(Field::LoopGoto, "a"), set(Field::LoopMax, "2")], looped.clone()),
            (looped.clone(), "a", vec![set(Field::Name, "first")], looped.replace("name: a", "name: first").replace("steps.a", "steps.first").replace("goto: a", "goto: first")),
        ] {
            let d = dirs(&[(PROJECT, &text(&before))]);
            save(&d, direct(&d, &step(name), Action::Fields).set(&d.env, &changes, true));
            assert_eq!(d.read(PROJECT), text(&want), "{changes:?}");
        }
    }
}

#[test]
fn field_edits_keep_line_endings_and_an_open_last_line() {
    let start = "steps:\n- name: a\n  prompt: x\n- name: b\n  prompt: see {{steps.a}}\n  timeout: 1h";
    for eol in ["\n", "\r\n"] {
        for end in ["", eol] {
            let text = |s: &str| format!("{}{end}", s.replace('\n', eol));
            for (name, changes, want) in [
                ("a", vec![set(Field::Timeout, "2h")], start.replace("prompt: x\n", "prompt: x\n  timeout: 2h\n")),
                ("b", vec![set(Field::Description, "d")], format!("{start}\n  description: d")),
                ("b", vec![(Field::Timeout, None)], start.replace("\n  timeout: 1h", "")),
                ("b", vec![set(Field::LoopGoto, "a"), set(Field::LoopMax, "2")], format!("{start}\n  loop:\n    goto: a\n    max_iterations: 2")),
                ("a", vec![set(Field::Name, "c")], start.replace("name: a", "name: c").replace("steps.a", "steps.c")),
            ] {
                let d = dirs(&[LISTED, (FLOW, &text(start))]);
                save(&d, direct(&d, &step(name), Action::Fields).set(&d.env, &changes, true));
                assert_eq!(d.read(FLOW), text(&want), "{eol:?} {end:?} {changes:?}");
            }
        }
    }
}

#[test]
fn comments_inside_a_flow_collection_are_never_lost_or_reassigned() {
    let text = "steps: [\n  {name: a, prompt: x}, # keep a\n  {name: b, prompt: y} # about b\n]\n";
    let d = dirs(&[LISTED, (FLOW, text)]);
    for (name, action) in [("a", Action::Remove), ("b", Action::Remove), ("a", DOWN), ("b", UP), ("a", ADD), ("b", ADD_BEFORE), ("b", ADD)] {
        assert_eq!(refuses(&d, change(&d, &direct(&d, &step(name), action), action)), messages::EDIT_UNSAFE);
    }
    let d = dirs(&[LISTED, (FLOW, "steps:\n  - {name: a, prompt: x, # keep\n     timeout: 1h}\n")]);
    let cleared = direct(&d, &step("a"), Action::Fields).set(&d.env, &[(Field::Timeout, None)], true);
    assert_eq!(refuses(&d, cleared), messages::EDIT_UNSAFE);
    edits(text, "a", ADD_BEFORE, &text.replace("{name: a,", "{name: new, prompt: \"do it\"}, {name: a,"));
    // A `#` inside an item, and a comment outside the list, are no obstacle.
    edits(
        "steps: [{name: a, prompt: 'x # 1'}, {name: b, prompt: y}] # c\n",
        "a",
        DOWN,
        "steps: [{name: b, prompt: y}, {name: a, prompt: 'x # 1'}] # c\n",
    );
}

#[cfg(unix)]
#[test]
fn an_edit_that_reaches_another_workflow_is_refused() {
    let d = dirs(&[(PROJECT, "workflows: [flow, twin]\n"), (FLOW, "steps: [{name: a, prompt: x}, {name: b, prompt: y}]\n")]);
    std::os::unix::fs::symlink(d.at(FLOW), d.at("project/.sakusen/workflows/twin.yml")).unwrap();
    let fields = direct(&d, &step("a"), Action::Fields).set(&d.env, &[set(Field::Timeout, "1h")], true);
    assert_eq!(refuses(&d, fields), messages::EDIT_TOO_WIDE);
    for action in [ADD, Action::Remove, DOWN] {
        assert_eq!(refuses(&d, change(&d, &direct(&d, &step("a"), action), action)), messages::EDIT_TOO_WIDE);
    }
}

#[test]
fn an_edit_that_does_not_load_as_asked_is_refused() {
    let d = dirs(&[LISTED, (FLOW, "steps: [{name: a, prompt: x}]\n")]);
    let change = direct(&d, &step("a"), Action::Fields).set(&d.env, &[set(Field::Description, "cut\n")], true);
    assert_eq!(refuses(&d, change), messages::EDIT_TOO_WIDE);
}

#[test]
fn a_loop_is_built_and_taken_apart() {
    let b = "  - name: b\n    prompt: y\n";
    let made = &format!("{b}    loop:\n      goto: a\n      max_iterations: 3\n      exit_condition:\n        step_output_contains: a\n        marker: DONE\n");
    fields(b, &[set(Field::LoopGoto, "a"), set(Field::LoopMax, "3"), set(Field::ExitContains, "a"), set(Field::ExitMarker, "DONE")], made);
    fields(made, &[(Field::ExitContains, None), (Field::ExitMarker, None)], &made.replace("      exit_condition:\n        step_output_contains: a\n        marker: DONE\n", ""));
    fields(made, &[(Field::ExitContains, None), (Field::ExitMarker, None), set(Field::ExitEmpty, "a")], &made.replace("step_output_contains: a\n        marker: DONE", "step_output_empty: a"));
    fields(made, &[(Field::LoopGoto, None), (Field::LoopMax, None), (Field::ExitContains, None), (Field::ExitMarker, None)], b);
    fields(made, &[set(Field::LoopMax, "5 ")], &made.replace("max_iterations: 3", "max_iterations: 5"));
    let short = &format!("{b}    loop:\n      goto: a\n      max_iterations: 3\n");
    let command = &format!("{short}      exit_condition:\n        command: \"test -f done\"\n");
    fields(short, &[set(Field::ExitCommand, "test -f done")], command);
    fields(command, &[(Field::ExitCommand, None)], short);

    let d = dirs(&[LISTED, (FLOW, &format!("steps:\n  - {{name: a, prompt: x}}\n{made}"))]);
    let dest = direct(&d, &step("b"), Action::Fields);
    let one = |field, value: Option<&str>| dest.set(&d.env, &[(field, value.map(str::to_owned))], true);
    assert_eq!(refuses(&d, one(Field::LoopGoto, None)), messages::EDIT_LOOP_GOTO);
    assert_eq!(refuses(&d, one(Field::LoopMax, Some("three"))), messages::EDIT_LOOP_MAX);
    assert_eq!(refuses(&d, one(Field::Name, None)), messages::EDIT_NAME_EMPTY);
    assert!(refuses(&d, one(Field::LoopGoto, Some("nope"))).contains("nope"));
    assert!(refuses(&d, one(Field::Timeout, Some("soon"))).contains("soon"));
}

fn row(dest: &Dest, field: Field) -> Row {
    dest.rows().iter().find(|r| r.field == field).unwrap().clone()
}

#[test]
fn rows_show_what_is_written_and_what_holds_instead() {
    let text = "agent: fast\nsteps:\n  - name: a\n    prompt: x\n    description: |\n      two\n      lines\n    human: on\n  - name: b\n    prompt: y\n    timeout: &t 1h\n    loop: {goto: a, max_iterations: 2, exit_condition: {step_output_contains: a, marker: M}}\n  - name: g\n    timeout: *t\n    parallel:\n      branches:\n        - {name: p, prompt: x}\n        - {name: q, prompt: x, agent: slow}\n";
    let config = "workflows: [flow]\non_complete: merge\nagents:\n  fast: {command: run}\n  slow: {command: run}\n";
    let d = dirs(&[(PROJECT, config), (FLOW, text)]);
    let a = direct(&d, &step("a"), Action::Fields);
    assert_eq!(row(&a, Field::Name).written.as_deref(), Some("a"));
    assert_eq!(row(&a, Field::Human).written.as_deref(), Some("yes"));
    assert_eq!(row(&a, Field::Description).locked, Some(Lock::NotOneLine));
    let agent = row(&a, Field::Agent);
    assert_eq!((agent.written, agent.fallback.as_str(), agent.inherited), (None, "fast", true));
    assert_eq!(agent.choices, ["fast", "slow"]);
    let timeout = row(&a, Field::Timeout);
    assert_eq!((timeout.written, timeout.fallback.as_str(), timeout.inherited), (None, "30m", false));
    let b = direct(&d, &step("b"), Action::Fields);
    assert_eq!(b.rows().len(), 12);
    assert_eq!(row(&b, Field::LoopMax).written.as_deref(), Some("2"));
    assert_eq!(row(&b, Field::ExitMarker).written.as_deref(), Some("M"));
    let g = direct(&d, &step("g"), Action::Fields);
    assert_eq!(g.rows().len(), 4);
    assert_eq!(row(&g, Field::Timeout).locked, Some(Lock::NotOneLine));
    let p = direct(&d, &child("g", "p"), Action::Fields);
    assert_eq!((row(&p, Field::Timeout).fallback, row(&p, Field::Timeout).inherited), ("1h".to_owned(), true));
    assert_eq!(row(&p, Field::Strategy).fallback, "last_message");
    let end = direct(&d, &Target::OnComplete, Action::Fields);
    assert_eq!((end.rows()[0].fallback.as_str(), end.rows()[0].inherited), ("merge", false));
    assert_eq!(end.rows()[0].choices, ["commit", "merge", "none"]);
    save(&d, end.set(&d.env, &[set(Field::OnComplete, "none")], true));
    assert_eq!(d.read(FLOW), format!("{text}on_complete: none\n"));
    save(&d, direct(&d, &child("g", "p"), Action::Fields).set(&d.env, &[set(Field::Agent, "slow")], true));
    assert!(d.read(FLOW).contains("{agent: slow, name: p, prompt: x}"));
}

#[test]
fn each_kind_of_row_has_its_own_fields() {
    use Field::*;
    let text = "steps:\n  - {name: a, prompt: x}\n  - {name: g, parallel: {branches: [{name: p, prompt: x}, {name: q, prompt: x}]}}\n  - {name: f, fanout: {from: a, workflow: kid}}\n";
    let d = dirs(&[(PROJECT, "workflows: [flow, {name: kid, steps: [{name: a, prompt: x}]}]\n"), (FLOW, text)]);
    for (target, want) in [
        (step("a"), &[Name, Description, Agent, Timeout, Human, Strategy, LoopGoto, LoopMax, ExitEmpty, ExitContains, ExitMarker, ExitCommand][..]),
        (child("g", "p"), &[Name, Description, Agent, Timeout, Strategy]),
        (step("g"), &[Name, Description, Agent, Timeout]),
        (step("f"), &[Name, Description]),
        (Target::OnComplete, &[OnComplete]),
    ] {
        let dest = direct(&d, &target, Action::Fields);
        assert_eq!(dest.rows().iter().map(|r| r.field).collect::<Vec<_>>(), want, "{target:?}");
    }
}

// --- overlays ---

const BASE: &str = "on_complete: none\nsteps:\n  - {name: one, prompt: p1}\n  - {name: two, prompt: p2, human: true}\n  - name: three\n    prompt: p3\n    loop:\n      goto: two\n      max_iterations: 4\n      on_max_iterations: fail\n      exit_condition: {step_output_contains: two, marker: OK, stdin_from: two, command: cat, timeout: 5m}\n";

/// A global `flow` of three steps with `overlay` as the project's file.
fn overlaid(overlay: &str) -> Dirs {
    dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE), LISTED, (FLOW, overlay)])
}

fn names(d: &Dirs) -> Vec<String> {
    d.load().workflow("flow").unwrap().steps.iter().map(|s| s.name.clone()).collect()
}

/// The hash an overlay records for a base step.
fn hash(name: &str) -> String {
    let d = dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE)]);
    overlay::fingerprint(d.load().workflow("flow").unwrap().steps.iter().find(|s| s.name == name).unwrap())
}

#[test]
fn an_inherited_step_is_patched_with_its_fingerprint() {
    let d = overlaid("overlay: {}\n");
    let dest = choice(&d, &step("two"), Action::Fields).0.unwrap();
    assert_eq!(row(&dest, Field::Name).locked, Some(Lock::Inherited));
    let human = row(&dest, Field::Human);
    assert_eq!((human.written, human.fallback.as_str(), human.inherited), (None, "yes", true));
    save(&d, dest.set(&d.env, &[set(Field::Human, "no")], true));
    let patched = format!("overlay:\n  patch:\n    two:\n      based_on: {}\n      human: false\n", quoted(&hash("two")));
    assert_eq!(d.read(FLOW), patched);
    assert!(!d.load().workflow("flow").unwrap().steps[1].human);
    // Clearing the only field prunes the patch.
    let dest = direct(&d, &step("two"), Action::Fields);
    assert_eq!(row(&dest, Field::Human).written.as_deref(), Some("no"));
    save(&d, dest.set(&d.env, &[(Field::Human, None)], true));
    assert_eq!(d.read(FLOW), "overlay: {}\n");
}

/// A hash that reads as a number is quoted.
fn quoted(hash: &str) -> String {
    match tree::parse(&format!("a: {hash}\n")).unwrap().unwrap().get("a").unwrap().value {
        tree::Value::Str(_) => hash.to_owned(),
        _ => format!("\"{hash}\""),
    }
}

#[test]
fn an_append_only_patch_gains_a_fingerprint_and_an_existing_one_stays() {
    let d = overlaid("overlay:\n  patch:\n    two:\n      prompt_append: more\n");
    save(&d, direct(&d, &step("two"), Action::Fields).set(&d.env, &[set(Field::Timeout, "1h")], true));
    let want = format!("overlay:\n  patch:\n    two:\n      prompt_append: more\n      based_on: {}\n      timeout: 1h\n", quoted(&hash("two")));
    assert_eq!(d.read(FLOW), want);
    let d = overlaid("overlay:\n  patch:\n    two: {based_on: old, timeout: 2h}\n    one: {prompt: x}\n");
    save(&d, direct(&d, &step("two"), Action::Fields).set(&d.env, &[set(Field::Description, "d")], true));
    assert!(d.read(FLOW).contains("two: {description: d, based_on: old, timeout: 2h}"));
    save(&d, direct(&d, &step("two"), Action::Fields).set(&d.env, &[(Field::Description, None), (Field::Timeout, None)], true));
    assert_eq!(d.read(FLOW), "overlay:\n  patch:\n    one: {prompt: x}\n");
}

#[test]
fn the_first_loop_change_of_a_patch_copies_the_whole_loop() {
    let d = overlaid("overlay: {}\n");
    let dest = choice(&d, &step("three"), Action::Fields).0.unwrap();
    assert_eq!(row(&dest, Field::LoopMax).fallback, "4");
    save(&d, dest.set(&d.env, &[set(Field::LoopMax, "9")], true));
    let three = d.load().workflow("flow").unwrap().steps[2].clone();
    let mut want = dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE)]).load().workflow("flow").unwrap().steps[2].clone();
    want.loop_spec.as_mut().unwrap().max_iterations = 9;
    assert_eq!(three, want);
    let dest = direct(&d, &step("three"), Action::Fields);
    assert_eq!(row(&dest, Field::ExitMarker).written.as_deref(), Some("OK"));
}

#[test]
fn clearing_a_patchs_loop_brings_the_inherited_one_back() {
    let d = overlaid("overlay: {}\n");
    let was = d.load().workflow("flow").unwrap().steps[2].clone();
    d.write(FLOW, "overlay:\n  patch:\n    three:\n      timeout: 1h\n      loop: {goto: one, max_iterations: 2}\n");
    let clear = [(Field::LoopGoto, None), (Field::LoopMax, None), (Field::Timeout, None)];
    save(&d, direct(&d, &step("three"), Action::Fields).set(&d.env, &clear, true));
    assert_eq!(d.load().workflow("flow").unwrap().steps[2], was);
    assert_eq!(d.read(FLOW), "overlay: {}\n");
}

#[test]
fn a_patched_step_moves_only_globally() {
    let d = overlaid("overlay: {patch: {two: {timeout: 1h}}}\n");
    let (project, global) = choice(&d, &step("two"), UP);
    assert_eq!(project, Err(messages::EDIT_REORDER.to_owned()));
    save(&d, global.unwrap().shift(&d.env));
    assert_eq!(names(&d), ["two", "one", "three"]);
}

#[test]
fn the_global_side_writes_the_global_file() {
    let d = overlaid("overlay: {}\n");
    save(&d, choice(&d, &step("one"), Action::Fields).1.unwrap().set(&d.env, &[set(Field::Timeout, "1h")], true));
    assert_eq!(d.read(GLOBAL_FLOW), BASE.replace("{name: one, prompt: p1}", "{timeout: 1h, name: one, prompt: p1}"));
    save(&d, choice(&d, &step("one"), ADD).1.unwrap().add("new", None, "x"));
    assert_eq!(names(&d), ["one", "new", "two", "three"]);
    let (project, global) = choice(&d, &step("one"), DOWN);
    assert_eq!(project, Err(messages::EDIT_REORDER.to_owned()));
    save(&d, global.unwrap().shift(&d.env));
    assert_eq!(names(&d), ["new", "one", "two", "three"]);
    save(&d, choice(&d, &step("one"), Action::Remove).1.unwrap().remove(&d.env));
    assert_eq!(names(&d), ["new", "two", "three"]);
    assert_eq!(d.read(FLOW), "overlay: {}\n");
}

#[test]
fn a_global_change_the_projects_overlay_masks_is_saved() {
    let d = overlaid("on_complete: merge\noverlay: {patch: {one: {timeout: 2h}}}\n");
    // The overlay owns both, so the global side is reached from another project.
    let other = d.at("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join(".sakusen.yml"), "workflows: [flow]\n").unwrap();
    let Ok(Plan::Choose { global, .. }) = place(&d.env, &other, "flow", &Target::OnComplete, Action::Fields) else { panic!() };
    save(&d, global.unwrap().set(&d.env, &[set(Field::OnComplete, "commit")], true));
    assert!(d.read(GLOBAL_FLOW).starts_with("on_complete: commit\n"));
    assert_eq!(d.load().workflow("flow").unwrap().on_complete, "merge");
}

#[test]
fn on_complete_goes_where_it_is_set() {
    let d = overlaid("overlay: {}\n");
    let project = choice(&d, &Target::OnComplete, Action::Fields).0.unwrap();
    assert_eq!((project.rows()[0].fallback.as_str(), project.rows()[0].inherited), ("none", true));
    save(&d, project.set(&d.env, &[set(Field::OnComplete, "merge")], true));
    assert_eq!(d.read(FLOW), "overlay: {}\non_complete: merge\n");
    save(&d, direct(&d, &Target::OnComplete, Action::Fields).set(&d.env, &[(Field::OnComplete, None)], true));
    assert_eq!(d.read(FLOW), "overlay: {}\n");
}

#[test]
fn an_adopted_workflow_gets_an_overlay_file() {
    let d = dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE), LISTED]);
    let two = choice(&d, &step("two"), Action::Remove).0.unwrap().remove(&d.env);
    // `three` loops back to `two`.
    assert_eq!(two.as_ref().unwrap().references().len(), 3);
    refuses(&d, two);
    let undo = save(&d, choice(&d, &step("one"), Action::Remove).0.unwrap().remove(&d.env));
    assert_eq!(undo.files().collect::<Vec<_>>(), [d.at(FLOW)]);
    assert_eq!(d.read(FLOW), "overlay:\n  remove:\n    - one\n");
}

#[test]
fn inserts_land_right_beside_the_selected_step() {
    let start = "overlay:\n  insert:\n    - before: two\n      step: {name: b1, prompt: x}\n    - after: one\n      step: {name: a1, prompt: x}\n";
    let base = overlaid(start);
    assert_eq!(names(&base), ["one", "a1", "b1", "two", "three"]);
    for (at, action, want) in [
        ("one", ADD, ["one", "new", "a1", "b1", "two", "three"]),
        ("one", ADD_BEFORE, ["new", "one", "a1", "b1", "two", "three"]),
        ("two", ADD_BEFORE, ["one", "a1", "b1", "new", "two", "three"]),
        ("two", ADD, ["one", "a1", "b1", "two", "new", "three"]),
        ("a1", ADD, ["one", "a1", "new", "b1", "two", "three"]),
        ("b1", ADD_BEFORE, ["one", "a1", "new", "b1", "two", "three"]),
    ] {
        let d = overlaid(start);
        let dest = match place_at(&d, &step(at), action).unwrap() {
            Plan::Direct(dest) => dest,
            Plan::Choose { project, .. } => project.unwrap(),
        };
        save(&d, dest.add("new", None, "x"));
        assert_eq!(names(&d), want, "{action:?} {at}");
        assert_eq!(d.read(GLOBAL_FLOW), BASE);
    }
    let d = overlaid("overlay: {patch: {two: {timeout: 1h}}}\n");
    save(&d, direct(&d, &step("two"), ADD).add("new", None, "x"));
    assert_eq!(names(&d), ["one", "two", "new", "three"]);
}

#[test]
fn an_insert_moves_one_position_at_a_time() {
    let start = "overlay:\n  insert:\n    # first\n    - after: one\n      step: {name: x, prompt: p}\n    - after: one\n      step: {name: y, prompt: p}\n    - before: three\n      step: {name: z, prompt: p}\n";
    let d = overlaid(start);
    let mut seen = vec![names(&d)];
    loop {
        let moved = match place_at(&d, &step("x"), DOWN) {
            Ok(Plan::Direct(dest)) => dest.shift(&d.env),
            Err(e) => {
                assert_eq!(e, EditError::Refused(Refusal::Last));
                break;
            }
            other => panic!("{other:?}"),
        };
        save(&d, moved);
        seen.push(names(&d));
        assert!(d.read(FLOW).contains("    # first\n    - "));
    }
    let want = ["one x y two z three", "one y x two z three", "one y two x z three", "one y two z x three", "one y two z three x"];
    assert_eq!(seen.iter().map(|n| n.join(" ")).collect::<Vec<_>>(), want);
    while let Ok(Plan::Direct(dest)) = place_at(&d, &step("x"), UP) {
        save(&d, dest.shift(&d.env));
        seen.push(names(&d));
    }
    assert_eq!(names(&d).join(" "), "x one y two z three");
    assert_eq!(seen.len(), want.len() + 5);
}

#[test]
fn removing_in_an_overlay_leaves_no_empty_blocks() {
    let d = overlaid("overlay:\n  insert:\n    - after: three\n      step: {name: x, prompt: p}\n");
    save(&d, direct(&d, &step("x"), Action::Remove).remove(&d.env));
    assert_eq!(d.read(FLOW), "overlay: {}\n");
    let d = overlaid("overlay:\n  patch:\n    one: {timeout: 1h}\n");
    save(&d, direct(&d, &step("one"), Action::Remove).remove(&d.env));
    assert_eq!(d.read(FLOW), "overlay:\n  remove:\n    - one\n");
    save(&d, choice(&d, &step("three"), Action::Remove).0.unwrap().remove(&d.env));
    assert_eq!(d.read(FLOW), "overlay:\n  remove:\n    - one\n    - three\n");
    // An insert's anchor cannot go.
    let d = overlaid("overlay:\n  insert:\n    - after: one\n      step: {name: x, prompt: p}\n");
    let project = choice(&d, &step("one"), Action::Remove).0.unwrap().remove(&d.env);
    assert_eq!(project.as_ref().unwrap().references()[0].place, "insert \"x\" after");
    assert!(refuses(&d, project).contains("anchored"));
}

#[test]
fn bare_references_take_changes_only_globally() {
    let d = dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, BASE), LISTED, (FLOW, "steps:\n  - one\n  - {name: mine, prompt: x}\n")]);
    let (project, global) = choice(&d, &step("one"), Action::Fields);
    assert_eq!(project, Err(messages::EDIT_BARE_REFERENCE.to_owned()));
    let renamed = global.unwrap().set(&d.env, &[set(Field::Name, "uno")], true).unwrap();
    let place = &renamed.references()[0];
    assert_eq!(place.file.as_deref(), Some(d.at(FLOW).as_path()));
    assert!(refuses(&d, Ok(renamed)).contains("one"));
    for (action, want) in [(ADD_BEFORE, ["new", "one", "mine"]), (ADD, ["one", "new", "mine"])] {
        let before = d.read(FLOW);
        save(&d, direct(&d, &step("one"), action).add("new", None, "x"));
        assert_eq!(names(&d), want);
        d.write(FLOW, &before);
    }
    save(&d, direct(&d, &step("one"), DOWN).shift(&d.env));
    assert_eq!(d.read(FLOW), "steps:\n  - {name: mine, prompt: x}\n  - one\n");
    save(&d, direct(&d, &step("one"), Action::Remove).remove(&d.env));
    assert_eq!(d.read(FLOW), "steps:\n  - {name: mine, prompt: x}\n");
}

#[test]
fn branches_follow_the_block_that_holds_them() {
    let group = "steps:\n  - name: g\n    parallel: {branches: [{name: p, prompt: x}, {name: q, prompt: y}]}\n  - {name: z, prompt: x}\n";
    let d = dirs(&[(GLOBAL, "workflows: [flow]\n"), (GLOBAL_FLOW, group), LISTED]);
    let (project, global) = choice(&d, &child("g", "p"), Action::Fields);
    assert_eq!(project, Err(messages::EDIT_WHOLE_BLOCK.to_owned()));
    assert!(global.is_ok());
    // The group's own fields, its removal and its use as an anchor are fine.
    save(&d, choice(&d, &step("g"), Action::Fields).0.unwrap().set(&d.env, &[set(Field::Timeout, "1h")], true));
    d.write(FLOW, "overlay:\n  patch:\n    g:\n      parallel: {branches: [{name: p, prompt: x}, {name: r, prompt: y}]}\n");
    save(&d, direct(&d, &child("g", "p"), Action::Fields).set(&d.env, &[set(Field::Name, "s"), set(Field::Timeout, "1h")], true));
    assert!(d.read(FLOW).contains("{timeout: 1h, name: s, prompt: x}"));
}

// --- references ---

const REFS: &str = "steps:\n  - name: a\n    prompt: x\n  - name: b\n    prompt: |\n      {{steps.a}} and {{steps.a.output}}, {{steps.ab}} a\n    loop:\n      goto: a\n      max_iterations: 2\n      exit_condition: {step_output_empty: a, stdin_from: a, command: 'cat'}\n  - name: f\n    fanout:\n      from: a\n      workflow: kid\n  - {name: ab, prompt: x}\nnotifications: {notify_if: {step_output_contains: a, marker: m}}\n";

fn refs() -> Dirs {
    let config = "workflows: [flow, {name: kid, steps: [{name: a, prompt: x}]}]\nroutines:\n  - {name: r, workflow: flow, cadence: '@daily', input: i, worktree: false, notifications: {notify_if: {step_output_contains: b, marker: m}}}\n";
    dirs(&[(PROJECT, config), (FLOW, &REFS.replace("{{steps.ab}}", "ab"))])
}

#[test]
fn a_rename_updates_every_reference_in_the_definition() {
    let d = refs();
    let dest = direct(&d, &step("a"), Action::Fields);
    let change = dest.set(&d.env, &[set(Field::Name, "first")], true).unwrap();
    assert_eq!(change.references(), []);
    assert_eq!(change.select(), Some(&step("first")));
    save(&d, Ok(change));
    let want = REFS
        .replace("{{steps.ab}}", "ab")
        .replace("name: a\n", "name: first\n")
        .replace("steps.a", "steps.first")
        .replace("goto: a", "goto: first")
        .replace("empty: a", "empty: first")
        .replace("from: a", "from: first")
        .replace("contains: a", "contains: first");
    assert_eq!(d.read(FLOW), want);
}

#[test]
fn a_rename_alone_lists_what_it_breaks() {
    let d = refs();
    let change = direct(&d, &step("a"), Action::Fields).set(&d.env, &[set(Field::Name, "first")], false).unwrap();
    let places: Vec<&str> = change.references().iter().map(|r| r.place.as_str()).collect();
    assert_eq!(places.len(), 6, "{places:?}");
    assert!(places.contains(&"step \"b\" prompt") && places.contains(&"step \"b\" loop.goto"), "{places:?}");
    refuses(&d, Ok(change));
    // Nothing in the workflow uses `ab`, so its name alone can change.
    save(&d, direct(&d, &step("ab"), Action::Fields).set(&d.env, &[set(Field::Name, "last")], false));
    assert_eq!(names(&d), ["a", "b", "f", "last"]);
}

#[test]
fn references_elsewhere_are_listed_and_block_a_broken_rename() {
    let d = refs();
    d.write("project/.sakusen/prompts/inc.md", "see {{steps.b}}");
    d.write(FLOW, "steps:\n  - {name: b, prompt: x}\n  - {name: c, prompt: '{{prompt.inc}}'}\n");
    let change = direct(&d, &step("b"), Action::Fields).set(&d.env, &[set(Field::Name, "n")], true).unwrap();
    let got: Vec<_> = change.references().iter().map(|r| (r.place.clone(), r.file.clone().unwrap())).collect();
    let want = [
        (messages::edit_include_place("inc"), d.at("project/.sakusen/prompts/inc.md")),
        (messages::edit_routine_place("r"), d.at(PROJECT)),
    ];
    assert_eq!(got, want);
    refuses(&d, Ok(change));
}

#[test]
fn an_overlays_references_to_a_renamed_global_step_are_listed() {
    let d = overlaid("overlay:\n  patch:\n    three: {timeout: 1h}\n  insert:\n    - {after: one, step: {name: x, prompt: 'see {{steps.one}}'}}\n");
    let change = choice(&d, &step("one"), Action::Fields).1.unwrap().set(&d.env, &[set(Field::Name, "uno")], true).unwrap();
    let places: Vec<String> = change.references().iter().map(|r| r.place.clone()).collect();
    assert_eq!(places, ["insert \"x\" after", "insert \"x\" step.prompt"]);
    refuses(&d, Ok(change));
    let d = overlaid("overlay:\n  insert:\n    - {before: two, step: {name: x, prompt: p}}\n");
    let change = choice(&d, &step("two"), Action::Fields).1.unwrap().set(&d.env, &[set(Field::Name, "due")], true).unwrap();
    assert_eq!(change.references().iter().map(|r| r.place.as_str()).collect::<Vec<_>>(), ["insert \"x\" before"]);
    refuses(&d, Ok(change));
}

/// A step the overlay patches or removes is never renamed through it, so these
/// two are read from the definition.
#[test]
fn overlay_patches_and_removals_count_as_references() {
    let body = tree::parse("overlay:\n  patch: {a: {timeout: 1h}, b: {timeout: 1h}}\n  remove: [c, a2]\n").unwrap().unwrap();
    let found = |name: &str| refs::scan(&body, &[name.to_owned()]).into_iter().map(|f| (f.form, f.path)).collect::<Vec<_>>();
    assert_eq!(found("a"), [(refs::Form::Patch, vec![key("overlay"), key("patch"), key("a")])]);
    assert_eq!(found("c"), [(refs::Form::Name, vec![key("overlay"), key("remove"), Seg::At(0)])]);
}

#[test]
fn notify_if_counts_when_it_names_the_step_as_nonempty() {
    let notify = |name: &str| format!("notifications: {{notify_if: {{step_output_nonempty: {name}}}}}");
    let config = format!("workflows: [flow]\nroutines:\n  - {{name: r, workflow: flow, cadence: '@daily', input: i, worktree: false, {}}}\n", notify("b"));
    let text = |name: &str| format!("steps:\n  - {{name: {name}, prompt: x}}\n  - {{name: b, prompt: y}}\n{}\n", notify(name));
    let d = dirs(&[(PROJECT, &config), (FLOW, &text("a"))]);
    save(&d, direct(&d, &step("a"), Action::Fields).set(&d.env, &[set(Field::Name, "first")], true));
    assert_eq!(d.read(FLOW), text("first"));
    let change = direct(&d, &step("b"), Action::Fields).set(&d.env, &[set(Field::Name, "c")], true).unwrap();
    assert_eq!(change.references().iter().map(|r| r.place.clone()).collect::<Vec<_>>(), [messages::edit_routine_place("r")]);
}

#[test]
fn a_rename_counts_the_references_the_same_save_leaves() {
    let text = "steps:\n  - {name: a, prompt: x}\n  - name: b\n    prompt: y\n    loop:\n      goto: a\n      max_iterations: 2\n      exit_condition:\n        step_output_empty: b\n";
    let d = dirs(&[LISTED, (FLOW, text)]);
    let changes = [set(Field::Name, "c"), set(Field::ExitEmpty, "c")];
    let change = direct(&d, &step("b"), Action::Fields).set(&d.env, &changes, false).unwrap();
    assert_eq!(change.references(), []);
    save(&d, Ok(change));
    assert_eq!(d.read(FLOW), text.replace("name: b", "name: c").replace("empty: b", "empty: c"));

    let d = dirs(&[LISTED, (FLOW, "steps:\n  - name: b\n    prompt: y\n")]);
    let changes = [set(Field::Name, "c"), set(Field::LoopGoto, "b"), set(Field::LoopMax, "2")];
    let dest = direct(&d, &step("b"), Action::Fields);
    let alone = dest.set(&d.env, &changes, false).unwrap();
    assert_eq!(alone.references().iter().map(|r| r.place.as_str()).collect::<Vec<_>>(), ["step \"b\" loop.goto"]);
    refuses(&d, Ok(alone));
    save(&d, dest.set(&d.env, &changes, true));
    assert_eq!(d.read(FLOW), "steps:\n  - name: c\n    prompt: y\n    loop:\n      goto: c\n      max_iterations: 2\n");
}

#[test]
fn an_inserted_steps_rename_reaches_the_overlay() {
    let d = overlaid("overlay:\n  insert:\n    - {after: one, step: {name: x, prompt: p}}\n    - {after: two, step: {name: y, prompt: 'see {{steps.x}}'}}\n");
    save(&d, direct(&d, &step("x"), Action::Fields).set(&d.env, &[set(Field::Name, "z")], true));
    assert_eq!(d.read(FLOW), "overlay:\n  insert:\n    - {after: one, step: {name: z, prompt: p}}\n    - {after: two, step: {name: y, prompt: 'see {{steps.z}}'}}\n");
    let odd = direct(&d, &step("z"), Action::Fields).set(&d.env, &[set(Field::Name, "日 本")], true);
    assert_eq!(refuses(&d, odd), messages::edit_name_not_referable("日 本"));
    // The names of the base, removed or not, are taken.
    let taken = direct(&d, &step("z"), Action::Fields).set(&d.env, &[set(Field::Name, "one")], true);
    assert_eq!(refuses(&d, taken), messages::edit_name_taken("one"));
}

#[test]
fn a_removed_groups_branches_count_as_broken() {
    let d = dirs(&[LISTED, (FLOW, "steps:\n  - name: g\n    parallel: {branches: [{name: p, prompt: '{{steps.z}}'}, {name: q, prompt: y}]}\n  - {name: c, prompt: 'use {{steps.p}}'}\n  - {name: z, prompt: x}\n")]);
    let change = direct(&d, &step("g"), Action::Remove).remove(&d.env).unwrap();
    assert_eq!(change.references().iter().map(|r| r.place.as_str()).collect::<Vec<_>>(), ["step \"c\" prompt"]);
    let nodes = "steps:\n  - {name: f, fanout: {workflow: kid, nodes: [{name: n, input: i}]}}\n  - {name: c, prompt: 'use {{steps.n}}'}\n";
    let d = dirs(&[(PROJECT, "workflows: [flow, {name: kid, steps: [{name: a, prompt: x}]}]\n"), (FLOW, nodes)]);
    let change = direct(&d, &step("f"), Action::Remove).remove(&d.env).unwrap();
    assert_eq!(change.references().iter().map(|r| r.place.as_str()).collect::<Vec<_>>(), ["step \"c\" prompt"]);
}

#[test]
fn moves_that_break_order_are_refused() {
    let looped = "steps:\n  - {name: a, prompt: x}\n  - {name: b, prompt: x, loop: {goto: a, max_iterations: 2}}\n";
    let d = dirs(&[LISTED, (FLOW, looped)]);
    refuses(&d, direct(&d, &step("b"), UP).shift(&d.env));
    let fanout = "steps:\n  - {name: a, prompt: x}\n  - {name: f, fanout: {from: a, workflow: kid}}\n";
    let d = dirs(&[(PROJECT, "workflows: [flow, {name: kid, steps: [{name: a, prompt: x}]}]\n"), (FLOW, fanout)]);
    refuses(&d, direct(&d, &step("f"), UP).shift(&d.env));
    refuses(&d, direct(&d, &step("a"), Action::Remove).remove(&d.env));
}

#[test]
fn removing_a_fanout_lets_its_global_child_go() {
    let config = "workflows: [flow]\n";
    let d = dirs(&[
        (GLOBAL, "workflows: [{name: kid, steps: [{name: a, prompt: x}]}]\n"),
        (PROJECT, config),
        (FLOW, "steps:\n  - {name: a, prompt: x}\n  - {name: f, fanout: {from: a, workflow: kid}}\n"),
    ]);
    assert!(d.load().workflow("kid").is_some());
    save(&d, direct(&d, &step("f"), Action::Remove).remove(&d.env));
    assert_eq!(names(&d), ["a"]);
}

#[test]
fn a_file_changed_underneath_is_kept_and_a_stale_edit_is_placed_again() {
    let d = dirs(&[LISTED, (FLOW, STEPS)]);
    let dest = direct(&d, &step("a"), ADD);
    let change = dest.add("new", None, "x").unwrap();
    change.check(&d.env).unwrap();
    d.write(FLOW, &STEPS.replace("two", "2 two"));
    assert_eq!(change.check(&d.env), Err(SaveError::Changed));
    assert_eq!(change.save(&d.env), Err(SaveError::Changed));
    let again = dest.replan(&d.env).unwrap();
    save(&d, again.add("new", None, "x"));
    assert!(d.read(FLOW).contains("2 two") && d.read(FLOW).contains("name: new"));
    d.write(PROJECT, "workflows: [{name: flow, steps: [{name: a, prompt: x}]}]\n");
    std::fs::remove_file(d.at(FLOW)).unwrap();
    assert_eq!(dest.replan(&d.env), Err(EditError::Unsafe(messages::EDIT_PLACE_MOVED.to_owned())));
}

#[test]
fn shared_yaml_is_refused() {
    let text = "steps:\n  - &s {name: a, prompt: x}\n  - {name: b, prompt: y, <<: {timeout: 1h}}\n";
    let d = dirs(&[LISTED, (FLOW, text)]);
    let b = direct(&d, &step("b"), Action::Fields);
    assert_eq!(row(&b, Field::Timeout).locked, Some(Lock::NotOneLine));
}
