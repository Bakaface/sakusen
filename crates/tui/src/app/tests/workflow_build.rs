use super::workflows::{self, BASE_FLOW, Files, OWN, SMALL, panes, pick, screen, select, selected, status, type_keys};
use super::*;
use crate::workflow_edit;

const LISTED: (&str, &str) = ("project/.sakusen.yml", "agents: {fast: {command: run}, slow: {command: run}}\nworkflows: [flow]\n");
const FLOW: &str = "steps:\n  - name: one\n    prompt: first\n  - name: two\n    prompt: second\n  - name: three\n    prompt: third\n";
const GLOBAL_LIST: (&str, &str) = ("home/.sakusen.yml", "workflows: [flow]\n");

fn open(files: &[(&str, &str)], name: &str, width: usize, height: usize) -> (App, Files) {
    let (mut a, f) = workflows::open(files, name, width, height);
    a.project_path = f.tmp.path().join("project").display().to_string();
    (a, f)
}

/// Presses `pressed`, performing what each key asks before the next.
fn act(a: &mut App, f: &mut Files, pressed: &[&str]) -> Effect {
    pressed.iter().map(|key| workflows::act(a, f, &[key])).last().unwrap_or(Effect::None)
}

fn own() -> (App, Files) {
    open(&[LISTED, (OWN, FLOW)], "flow", 120, 40)
}

/// A project that adopts a global `flow`.
fn adopted() -> (App, Files) {
    open(&[GLOBAL_LIST, (BASE_FLOW, FLOW), ("project/.sakusen.yml", "workflows: [flow]\n")], "flow", 120, 40)
}

/// Types `text` in the editor `effect` opened, which must start empty.
#[track_caller]
fn write(a: &mut App, f: &mut Files, effect: Effect, text: Result<&str, &str>) {
    let Effect::WriteText { what, text: before } = effect else { panic!("no editor: {effect:?}, {:?}", status(a)) };
    assert_eq!(before, "");
    workflow_edit::written(a, &mut f.watch, what, text.map(str::to_owned).map_err(str::to_owned));
}

/// The names in the drawn graph, in order.
fn steps(a: &App) -> Vec<String> {
    a.workflows.iter().find(|w| w.name == "flow").unwrap().steps.iter().map(|s| s.name.clone()).collect()
}

fn undo(a: &mut App, f: &mut Files) {
    act(a, f, &["u"]);
    assert!(status(a).starts_with("undid the edit of "), "{}", status(a));
}

#[test]
fn enter_edits_fields_in_one_write() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["enter"]);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Edit one ") && out.contains("flow.yml (project)"), "{out}");
    assert!(out.contains("claude (default)") && out.contains("30m (default)") && out.contains("E opens the YAML"), "{out}");
    keys(&mut a, &["down"]);
    type_keys(&mut a, "about q");
    // The agent is picked, not typed.
    keys(&mut a, &["down", "x", "enter"]);
    assert!(screen(&mut a).contains("╭─ Agent "), "{}", screen(&mut a));
    keys(&mut a, &["j", "enter", "tab"]);
    type_keys(&mut a, "1h");
    act(&mut a, &mut f, &["ctrl+s"]);
    assert_eq!(f.read(OWN), FLOW.replacen("prompt: first\n", "prompt: first\n    description: \"about q\"\n    agent: fast\n    timeout: 1h\n", 1));
    assert!(status(&a).starts_with("saved \"one\" to ") && status(&a).ends_with("(project) · u undo"), "{}", status(&a));
    assert!(a.workflow_form.is_none());
    undo(&mut a, &mut f);
    assert_eq!(f.read(OWN), FLOW);

    act(&mut a, &mut f, &["enter", "ctrl+s"]);
    assert_eq!(status(&a), "nothing changed");
    act(&mut a, &mut f, &["enter", "x", "esc"]);
    assert!(a.workflow_form.is_none() && f.read(OWN) == FLOW);
}

#[test]
fn a_refused_field_keeps_the_form() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["enter", "down", "down", "down"]);
    type_keys(&mut a, "soon");
    act(&mut a, &mut f, &["enter"]);
    assert!(a.workflow_form.is_some());
    assert!(screen(&mut a).contains("soon") && screen(&mut a).contains("invalid"), "{}", screen(&mut a));
    f.write(OWN, &format!("# theirs\n{FLOW}"));
    keys(&mut a, &["ctrl+u"]);
    type_keys(&mut a, "1h");
    act(&mut a, &mut f, &["enter"]);
    assert!(screen(&mut a).contains("close and reopen the form"), "{}", screen(&mut a));
    assert_eq!(f.read(OWN), format!("# theirs\n{FLOW}"));
}

#[test]
fn a_choice_can_be_cleared_and_human_has_three_states() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["enter", "down", "down", "down", "down", " "]);
    assert!(screen(&mut a).contains("1. unset") && screen(&mut a).contains("no (default)"), "{}", screen(&mut a));
    act(&mut a, &mut f, &["2", "ctrl+s"]);
    assert!(f.read(OWN).contains("prompt: first\n    human: true\n"), "{}", f.read(OWN));
    act(&mut a, &mut f, &["enter", "down", "down", "down", "down", "backspace", "ctrl+s"]);
    assert_eq!(f.read(OWN), FLOW);
}

#[test]
fn a_value_the_form_cannot_hold_is_read_only() {
    let long = "long ".repeat(50);
    let text = format!("steps:\n  - name: one\n    prompt: x\n    description: {}\n", long.trim());
    let (mut a, mut f) = open(&[LISTED, (OWN, &text)], "flow", 120, 40);
    act(&mut a, &mut f, &["enter", "down", "x", "ctrl+u"]);
    for (width, height) in [(120, 40), (60, 20), (40, 12)] {
        (a.width, a.height) = (width, height);
        assert!(screen(&mut a).contains("(edit with E)"), "{}", screen(&mut a));
    }
    act(&mut a, &mut f, &["ctrl+s"]);
    assert_eq!((status(&a), f.read(OWN)), ("nothing changed", text));
}

#[test]
fn spaces_around_a_name_are_not_kept() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["enter", " ", "ctrl+s"]);
    assert_eq!((status(&a), f.read(OWN).as_str()), ("nothing changed", FLOW));
    act(&mut a, &mut f, &["enter", "ctrl+u", " ", "z", " ", "ctrl+s"]);
    assert_eq!(f.read(OWN), FLOW.replace("name: one", "name: z"));
}

#[test]
fn loop_fields_are_edited_and_checked_in_the_form() {
    let (mut a, mut f) = own();
    select(&mut a, "two");
    act(&mut a, &mut f, &["enter"]);
    keys(&mut a, &["tab"; 7]);
    type_keys(&mut a, "many");
    act(&mut a, &mut f, &["enter"]);
    assert!(screen(&mut a).contains("a whole number"), "{}", screen(&mut a));
    keys(&mut a, &["ctrl+u"]);
    type_keys(&mut a, "3 ");
    act(&mut a, &mut f, &["enter"]);
    assert!(screen(&mut a).contains("a loop needs a goto step"), "{}", screen(&mut a));
    keys(&mut a, &["shift+tab"]);
    type_keys(&mut a, "one");
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(f.read(OWN), FLOW.replace("prompt: second\n", "prompt: second\n    loop:\n      goto: one\n      max_iterations: 3\n"));
    undo(&mut a, &mut f);
    assert_eq!(f.read(OWN), FLOW);
}

#[test]
fn o_adds_a_step_and_selects_it() {
    for (key, want, chosen) in [("o", ["one", "new", "two", "three"], None), ("O", ["new", "one", "two", "three"], Some("fast"))] {
        let (mut a, mut f) = own();
        act(&mut a, &mut f, &[key]);
        assert!(screen(&mut a).contains("╭─ New Step "), "{}", screen(&mut a));
        type_keys(&mut a, "two");
        keys(&mut a, &["enter"]);
        assert!(screen(&mut a).contains("step \"two\" already exists"), "{}", screen(&mut a));
        keys(&mut a, &["ctrl+u"]);
        type_keys(&mut a, "new");
        keys(&mut a, &["enter"]);
        assert!(screen(&mut a).contains("❯ 1. unset"), "{}", screen(&mut a));
        let effect = act(&mut a, &mut f, &[if chosen.is_some() { "2" } else { "enter" }]);
        assert_eq!(f.read(OWN), FLOW, "nothing is written before the prompt");
        write(&mut a, &mut f, effect, Ok("do it\n"));
        assert_eq!(steps(&a), want);
        assert_eq!(f.read(OWN).contains("agent: fast"), chosen.is_some());
        assert_eq!(selected(&mut a), "new");
        assert!(status(&a).starts_with("added \"new\" to "), "{}", status(&a));
        undo(&mut a, &mut f);
        assert_eq!(f.read(OWN), FLOW);
    }
}

#[test]
fn cancelling_an_added_step_anywhere_writes_nothing() {
    for presses in [&["o", "esc"][..], &["o", "n", "enter", "esc"]] {
        let (mut a, mut f) = own();
        assert_eq!(act(&mut a, &mut f, presses), Effect::None);
        assert!(a.selector.is_none() && a.name_dialog.is_none() && a.pending.is_none());
        assert_eq!(f.read(OWN), FLOW);
        keys(&mut a, &["j"]);
        assert_eq!(selected(&mut a), "two");
    }
    for (text, want) in [(Ok(" \n"), "nothing added: the prompt is empty"), (Err("editor exited"), "editor exited")] {
        let (mut a, mut f) = own();
        let effect = act(&mut a, &mut f, &["o", "n", "enter", "enter"]);
        write(&mut a, &mut f, effect, text);
        assert_eq!((status(&a), f.read(OWN).as_str()), (want, FLOW));
        assert!(a.unsaved.is_none());
    }
}

#[test]
fn a_step_that_cannot_be_added_never_reaches_the_editor() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["o", "n", "enter"]);
    f.write(OWN, "steps: [\n");
    assert_eq!(act(&mut a, &mut f, &["enter"]), Effect::None);
    assert!(status(&a).contains("changed on disk"), "{}", status(&a));
}

#[test]
fn an_unsaved_step_is_reopened_or_discarded() {
    let (mut a, mut f) = own();
    let effect = act(&mut a, &mut f, &["o", "n", "enter", "enter"]);
    write(&mut a, &mut f, effect, Ok("see {{prompt.nope}}"));
    assert!(screen(&mut a).contains("Not saved: ") && f.read(OWN) == FLOW);
    f.write(OWN, &format!("# theirs\n{FLOW}"));
    let Effect::WriteText { what, text } = act(&mut a, &mut f, &["e"]) else { panic!("no editor") };
    assert_eq!(text, "see {{prompt.nope}}");
    workflow_edit::written(&mut a, &mut f.watch, what, Ok("fixed".into()));
    assert_eq!(steps(&a), ["one", "n", "two", "three"]);
    assert!(a.unsaved.is_none() && f.read(OWN).starts_with("# theirs\n"));

    let effect = act(&mut a, &mut f, &["o", "m", "enter", "enter"]);
    write(&mut a, &mut f, effect, Ok("{{prompt.nope}}"));
    keys(&mut a, &["n"]);
    assert!(a.unsaved.is_none() && steps(&a).len() == 4);
}

#[test]
fn dd_confirms_and_takes_the_nearest_row() {
    let (mut a, mut f) = own();
    select(&mut a, "two");
    assert_eq!(act(&mut a, &mut f, &["d", "j", "d"]), Effect::None);
    assert!(a.selector.is_none() && selected(&mut a) == "two", "another key cancels d");
    keys(&mut a, &["j"]);
    act(&mut a, &mut f, &["d", "d"]);
    assert!(a.selector.is_some());
    keys(&mut a, &["esc", "g", "g", "j"]);
    act(&mut a, &mut f, &["d", "d"]);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Remove \"two\" ") && out.contains("❯ 1. Remove") && out.contains("2. Cancel"), "{out}");
    act(&mut a, &mut f, &["2"]);
    assert_eq!(f.read(OWN), FLOW);
    act(&mut a, &mut f, &["d", "d", "enter"]);
    assert_eq!(steps(&a), ["one", "three"]);
    assert_eq!(selected(&mut a), "three");
    undo(&mut a, &mut f);
    assert_eq!(f.read(OWN), FLOW);
}

const LOOPED: &str = "steps:\n  - {name: one, prompt: x}\n  - name: two\n    prompt: see {{steps.one}}\n    loop: {goto: one, max_iterations: 2}\n  - {name: three, prompt: y}\n";

#[test]
fn dd_lists_what_breaks_and_offers_only_cancel_when_refused() {
    let (mut a, mut f) = open(&[LISTED, (OWN, LOOPED)], "flow", 120, 40);
    act(&mut a, &mut f, &["d", "d"]);
    let out = screen(&mut a);
    assert!(out.contains("- step \"two\" prompt") && out.contains("- step \"two\" loop.goto"), "{out}");
    assert!(out.contains("It cannot be removed: ") && out.contains("❯ 1. Cancel") && !out.contains("2. "), "{out}");
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(f.read(OWN), LOOPED);

    let (mut a, mut f) = open(&[LISTED, (OWN, SMALL)], "flow", 120, 40);
    act(&mut a, &mut f, &["d", "d"]);
    assert_eq!((status(&a), a.selector.is_none()), ("a workflow needs at least one step", true));
}

#[test]
fn a_rename_with_references_asks() {
    let (mut a, mut f) = open(&[LISTED, (OWN, LOOPED)], "flow", 120, 40);
    let rename = |a: &mut App, f: &mut Files| {
        act(a, f, &["enter", "ctrl+u"]);
        type_keys(a, "first");
        act(a, f, &["enter"]);
    };
    rename(&mut a, &mut f);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Rename Step ") && out.contains("❯ 1. Rename and update references"), "{out}");
    assert!(out.contains("- step \"two\" loop.goto") && out.contains("2. Rename only"), "{out}");
    assert_eq!(act(&mut a, &mut f, &["2"]), Effect::None);
    assert!(a.selector.is_some(), "a rename that breaks the loop is disabled");
    keys(&mut a, &["esc"]);
    assert!(a.workflow_form.is_some(), "back to the form");
    act(&mut a, &mut f, &["enter", "enter"]);
    assert_eq!(f.read(OWN), LOOPED.replace("one", "first"));
    assert_eq!(selected(&mut a), "first");
    undo(&mut a, &mut f);
    assert_eq!(f.read(OWN), LOOPED);
}

#[test]
fn a_reference_that_only_warns_can_be_left_behind() {
    let flow = FLOW.replace("prompt: second", "prompt: see {{steps.one}}");
    let (mut a, mut f) = open(&[LISTED, (OWN, &flow)], "flow", 120, 40);
    act(&mut a, &mut f, &["enter", "ctrl+u", "z", "enter"]);
    assert!(screen(&mut a).contains("- step \"two\" prompt"), "{}", screen(&mut a));
    act(&mut a, &mut f, &["2"]);
    assert_eq!(f.read(OWN), flow.replace("name: one", "name: z"));
    assert_eq!(selected(&mut a), "z");
    undo(&mut a, &mut f);

    select(&mut a, "one");
    act(&mut a, &mut f, &["d", "d"]);
    let out = screen(&mut a);
    assert!(out.contains("- step \"two\" prompt") && out.contains("❯ 1. Remove anyway"), "{out}");
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(f.read(OWN), flow.replace("  - name: one\n    prompt: first\n", ""));
    assert_eq!(selected(&mut a), "two");
    undo(&mut a, &mut f);
    assert_eq!(f.read(OWN), flow);
}

#[test]
fn capital_j_and_k_move_the_step() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["K"]);
    assert_eq!(status(&a), "already first");
    act(&mut a, &mut f, &["J"]);
    assert_eq!((steps(&a), selected(&mut a).as_str()), (vec!["two".into(), "one".into(), "three".into()], "one"));
    undo(&mut a, &mut f);
    assert_eq!(f.read(OWN), FLOW);
    select(&mut a, "three");
    act(&mut a, &mut f, &["J"]);
    assert_eq!(status(&a), "already last");
    act(&mut a, &mut f, &["K"]);
    assert_eq!(steps(&a), ["one", "three", "two"]);

    let (mut a, mut f) = open(&[LISTED, (OWN, LOOPED)], "flow", 120, 40);
    act(&mut a, &mut f, &["J"]);
    assert!(a.status.as_ref().is_some_and(|s| s.error) && f.read(OWN) == LOOPED, "{}", status(&a));
}

#[test]
fn inherited_steps_ask_where_to_save() {
    let (mut a, mut f) = adopted();
    act(&mut a, &mut f, &["J"]);
    let out = screen(&mut a);
    assert!(out.contains("╭─ Save To ") && out.contains("an overlay cannot reorder inherited steps"), "{out}");
    assert!(out.contains("❯ 2. Global, affects every project"), "{out}");
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(steps(&a), ["two", "one", "three"]);
    assert!(status(&a).contains("(global)"));
    undo(&mut a, &mut f);
    assert_eq!(f.read(BASE_FLOW), FLOW);

    // The project side is the default and creates the overlay.
    act(&mut a, &mut f, &["d", "d"]);
    assert!(screen(&mut a).contains("❯ 1. This project only"));
    act(&mut a, &mut f, &["enter", "enter"]);
    assert_eq!(f.read(OWN), "overlay:\n  remove:\n    - one\n");
    undo(&mut a, &mut f);
    assert!(!f.tmp.path().join(OWN).exists());

    act(&mut a, &mut f, &["d", "d", "2"]);
    assert!(screen(&mut a).contains("Overlays in other projects are not checked."), "{}", screen(&mut a));
    keys(&mut a, &["esc"]);
    act(&mut a, &mut f, &["enter", "enter"]);
    assert!(screen(&mut a).contains("an inherited step cannot be renamed"), "{}", screen(&mut a));
    keys(&mut a, &["esc"]);
    act(&mut a, &mut f, &["o", "esc"]);
    assert!(a.selector.is_none() && a.name_dialog.is_none());

    // Nothing here refers to the step, but other projects might.
    act(&mut a, &mut f, &["enter", "2", "ctrl+u", "u", "enter"]);
    let out = screen(&mut a);
    assert!(out.contains("Overlays in other projects are not checked.") && out.contains("1. Rename "), "{out}");
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(steps(&a), ["one", "u", "three"]);
}

#[test]
fn rows_that_are_not_steps_say_so() {
    let flow = "steps:\n  - name: g\n    parallel: {branches: [{name: p, prompt: x}, {name: q, prompt: x}]}\n  - {name: f, fanout: {workflow: kid, nodes: [{name: n, input: i}]}}\n";
    let list = ("project/.sakusen.yml", "workflows: [flow, {name: kid, steps: [{name: s, prompt: x}]}]\n");
    let (mut a, mut f) = open(&[list, (OWN, flow)], "flow", 120, 40);
    for name in ["p", "n"] {
        select(&mut a, name);
        for presses in [&["o"][..], &["O"], &["d", "d"], &["J"], &["K"]] {
            act(&mut a, &mut f, presses);
            assert_eq!(status(&a), "select the whole group, or press E to edit its list", "{name} {presses:?}");
            assert!(a.selector.is_none());
        }
    }
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(status(&a), "a fanout node has no form; press E to edit the YAML");
    select(&mut a, "on_complete");
    act(&mut a, &mut f, &["o"]);
    assert_eq!(status(&a), "nothing runs after on_complete; press O to add a step before it");
    act(&mut a, &mut f, &["d", "d"]);
    assert_eq!(status(&a), "on_complete is not a step");
    act(&mut a, &mut f, &["enter", "enter", "3", "ctrl+s"]);
    assert!(f.read(OWN).ends_with("on_complete: merge\n"), "{}", f.read(OWN));
    let effect = act(&mut a, &mut f, &["O", "z", "enter", "enter"]);
    write(&mut a, &mut f, effect, Ok("last"));
    assert_eq!(steps(&a), ["g", "f", "z"]);
}

const NEW: &str = "project/.sakusen/workflows/fresh.yml";

#[test]
fn a_creates_a_blank_workflow() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["a"]);
    let out = screen(&mut a);
    assert!(out.contains("❯ 1. Blank") && out.contains("2. Copy of \"flow\"") && out.contains("every global workflow"), "{out}");
    act(&mut a, &mut f, &["enter"]);
    assert!(screen(&mut a).contains("there is no global .sakusen.yml"), "{}", screen(&mut a));
    act(&mut a, &mut f, &["enter"]);
    type_keys(&mut a, "flow");
    act(&mut a, &mut f, &["enter"]);
    assert!(screen(&mut a).contains("workflow \"flow\" already exists"), "{}", screen(&mut a));
    keys(&mut a, &["ctrl+u"]);
    type_keys(&mut a, "fresh");
    act(&mut a, &mut f, &["enter"]);
    assert!(screen(&mut a).contains("the first step of \"fresh\""), "{}", screen(&mut a));
    type_keys(&mut a, "go");
    let effect = act(&mut a, &mut f, &["enter", "enter"]);
    assert!(!f.tmp.path().join(NEW).exists());
    write(&mut a, &mut f, effect, Ok("do it\n"));
    assert_eq!(f.read(NEW), "steps:\n  - name: go\n    prompt: |-\n      do it\n");
    assert!(status(&a).starts_with("created \"fresh\" in ") && status(&a).contains("fresh.yml and "), "{}", status(&a));
    assert!(screen(&mut a).contains("Workflows › fresh") && selected(&mut a) == "go");
    assert!(a.workflows.iter().any(|w| w.name == "fresh"), "the composer lists it");
    undo(&mut a, &mut f);
    assert!(!f.tmp.path().join(NEW).exists() && f.read(LISTED.0) == LISTED.1);
    assert!(screen(&mut a).contains("Workflows › flow") && selected(&mut a) == "one");
}

#[test]
fn a_copies_and_overlays() {
    let (mut a, mut f) = adopted();
    act(&mut a, &mut f, &["a", "2", "1"]);
    type_keys(&mut a, "fresh");
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(f.read(NEW), FLOW);
    assert!(panes(&mut a).1.contains("first"));

    act(&mut a, &mut f, &["w"]);
    pick(&mut a, "flow");
    act(&mut a, &mut f, &["a", "3"]);
    assert!(screen(&mut a).contains("╭─ Overlay Workflow ") && screen(&mut a).contains("❯ flow"), "{}", screen(&mut a));
    act(&mut a, &mut f, &["enter"]);
    assert_eq!(f.read(OWN), "overlay: {}\n");
    assert!(screen(&mut a).contains("project overlay on global"));
}

#[test]
fn notices_are_confirmed_before_anything_is_written() {
    let (mut a, mut f) = open(&[("project/.sakusen.yml", "")], "default", 120, 40);
    act(&mut a, &mut f, &["a", "1", "1"]);
    type_keys(&mut a, "fresh");
    act(&mut a, &mut f, &["enter"]);
    type_keys(&mut a, "go");
    act(&mut a, &mut f, &["enter", "enter"]);
    let out = screen(&mut a);
    assert!(out.contains("replaces the built-in default workflow") && out.contains("❯ 1. Continue"), "{out}");
    assert_eq!(act(&mut a, &mut f, &["2"]), Effect::None);
    assert!(!f.tmp.path().join(NEW).exists());

    act(&mut a, &mut f, &["a", "2", "1"]);
    type_keys(&mut a, "fresh");
    act(&mut a, &mut f, &["enter", "enter"]);
    assert_eq!(f.read("project/.sakusen.yml"), "workflows:\n  - fresh\n");
    undo(&mut a, &mut f);
    assert!(screen(&mut a).contains("built-in"), "{}", screen(&mut a));
}

#[test]
fn effects_nobody_confirmed_are_not_written() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["a", "1", "1", "n", "enter", "s", "enter"]);
    let effect = act(&mut a, &mut f, &["enter"]);
    f.write("project/.sakusen.yml", "agents: {}\n");
    write(&mut a, &mut f, effect, Ok("x"));
    assert!(screen(&mut a).contains("has other effects"), "{}", screen(&mut a));
    let Effect::WriteText { what, text } = act(&mut a, &mut f, &["e"]) else { panic!("no editor") };
    workflow_edit::written(&mut a, &mut f.watch, what, Ok(text));
    assert!(f.read("project/.sakusen.yml").contains("- \"n\"\n"), "{}", screen(&mut a));
}

#[test]
fn cancelling_a_creation_anywhere_writes_nothing() {
    for presses in [&["a", "esc"][..], &["a", "1", "esc"], &["a", "1", "1", "esc"], &["a", "1", "1", "n", "enter", "esc"], &["a", "1", "1", "n", "enter", "s", "enter", "esc"]] {
        let (mut a, mut f) = own();
        assert_eq!(act(&mut a, &mut f, &[]), Effect::None);
        for key in presses {
            act(&mut a, &mut f, &[key]);
        }
        assert!(a.selector.is_none() && a.name_dialog.is_none() && a.pending.is_none(), "{presses:?}");
        assert!(matches!(a.screen, Screen::Workflow));
        assert_eq!(f.read(LISTED.0), LISTED.1);
        assert_eq!(std::fs::read_dir(f.tmp.path().join("project/.sakusen/workflows")).unwrap().count(), 1);
    }
}

#[test]
fn cancelling_a_copy_an_overlay_or_the_editor_writes_nothing() {
    for presses in [&["a", "3", "esc"][..], &["a", "2", "esc"], &["a", "2", "1", "esc"]] {
        let (mut a, mut f) = adopted();
        let before = f.read("project/.sakusen.yml");
        assert_eq!(act(&mut a, &mut f, presses), Effect::None);
        assert!(a.selector.is_none() && a.name_dialog.is_none() && a.pending.is_none(), "{presses:?}");
        assert_eq!(f.read("project/.sakusen.yml"), before);
        assert!(!f.tmp.path().join("project/.sakusen").exists());
    }
    for (text, want) in [(Ok("\n"), "nothing added: the prompt is empty"), (Err("editor exited"), "editor exited")] {
        let (mut a, mut f) = own();
        let effect = act(&mut a, &mut f, &["a", "1", "1", "n", "enter", "s", "enter", "enter"]);
        write(&mut a, &mut f, effect, text);
        assert_eq!((status(&a), f.read(LISTED.0).as_str()), (want, LISTED.1));
        assert!(a.unsaved.is_none() && !f.tmp.path().join("project/.sakusen/workflows/n.yml").exists());
    }
}

#[test]
fn small_screens_say_what_they_leave_out() {
    let (mut a, mut f) = open(&[LISTED, (OWN, LOOPED)], "flow", 120, 40);
    act(&mut a, &mut f, &["d", "d"]);
    for (width, height) in [(40, 12), (24, 10)] {
        (a.width, a.height) = (width, height);
        let out = screen(&mut a);
        assert!(out.contains("… ") && out.contains(" more lines"), "{out}");
    }
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["a", "1"]);
    for (width, height) in [(40, 12), (24, 10)] {
        (a.width, a.height) = (width, height);
        let out = screen(&mut a);
        assert!(out.contains("there is no"), "{out}");
    }
}

#[test]
fn leaving_the_screen_drops_the_forms() {
    let (mut a, mut f) = own();
    act(&mut a, &mut f, &["enter"]);
    assert!(a.workflow_form.is_some());
    a.screen = Screen::List;
    a.end_workflow_flow();
    let (mut b, mut g) = own();
    act(&mut b, &mut g, &["o"]);
    assert!(b.name_dialog.is_some());
    b.screen = Screen::List;
    b.end_workflow_flow();
    assert!(a.workflow_form.is_none() && b.name_dialog.is_none());
}

#[test]
fn help_and_footer_list_the_building_keys() {
    let (mut a, _f) = open(&[LISTED, (OWN, FLOW)], "flow", 200, 60);
    let footer = screen(&mut a).lines().last().unwrap().to_owned();
    for want in ["enter fields", "o/O add step", "dd remove", "J/K move", "a new workflow"] {
        assert!(footer.contains(want), "{want}: {footer}");
    }
    keys(&mut a, &["ctrl+h"]);
    let out = screen(&mut a);
    for want in ["enter edit the step's fields", "o add a step after", "O add a step before", "dd remove the step", "J move the step down", "K move the step up", "a new workflow"] {
        assert!(out.contains(want), "{want}: {out}");
    }
}

#[test]
fn building_dialogs_keep_every_line_at_the_screen_width() {
    let flow = "steps:\n  - {name: 日本語のステップ🚀, description: 長い🚀説明長い🚀説明長い🚀説明長い🚀説明長い🚀説明長い🚀説明長い🚀説明, prompt: x}\n  - name: 後🚀\n    prompt: \"{{prompt.a}}\"\n    loop: {goto: 日本語のステップ🚀, max_iterations: 2, exit_condition: {step_output_empty: 日本語のステップ🚀}}\n";
    let files = [
        ("home/.sakusen.yml", "agents: {fast: {command: x}}\nworkflows: [flow, {name: g2, steps: [{name: a, prompt: x}]}]\n"),
        (BASE_FLOW, flow),
        ("home/.sakusen/workflows/hidden.yml", SMALL),
        ("home/.sakusen/prompts/a.md", "a\n"),
        ("project/.sakusen.yml", "on_complete: none\n"),
    ];
    let (mut a, mut f) = open(&files, "flow", 120, 40);
    let check = |a: &mut App, what: &str, shows: &str| {
        for (w, h) in [(160, 50), (100, 24), (80, 24), (40, 12), (24, 10)] {
            (a.width, a.height) = (w, h);
            let lines = a.render();
            assert!(lines.len() <= h, "{what} {w}x{h}: {} lines", lines.len());
            // A picker over the form leaves the form's edges without corners.
            if a.workflow_form.is_none() || a.selector.is_none() {
                crate::chrome::assert_borders_align(&lines, &format!("{what} {w}x{h}"));
            }
            for l in &lines {
                assert_eq!(l.width(), w, "{what} {w}x{h}: {:?}", text(std::slice::from_ref(l)));
            }
            assert!(text(&lines).contains(shows), "{what} {w}x{h}: {}", text(&lines));
        }
        (a.width, a.height) = (120, 40);
    };
    act(&mut a, &mut f, &["enter"]);
    check(&mut a, "save to", "2. Global");
    act(&mut a, &mut f, &["2"]);
    let rows = ["name", "descri", "agent", "timeout", "human", "summar", "loop go", "loop ma", "exit: s", "exit: s", "exit: m", "exit: c"];
    for row in rows {
        check(&mut a, row, &format!("❯ {row}"));
        keys(&mut a, &["down"]);
    }
    keys(&mut a, &["up"; 9]);
    keys(&mut a, &["enter"]);
    check(&mut a, "agent picker", "❯ 1. unset");
    keys(&mut a, &["esc", "up", "up", "ctrl+u"]);
    type_keys(&mut a, "新🚀");
    act(&mut a, &mut f, &["enter"]);
    check(&mut a, "references", "Rename");
    keys(&mut a, &["esc"]);
    a.workflow_form.as_mut().unwrap().fail("間違い🚀 in a long error that has to wrap ".repeat(6));
    check(&mut a, "form error", "間違い");
    act(&mut a, &mut f, &["esc", "d", "d", "2"]);
    check(&mut a, "remove", "1. Cancel");
    act(&mut a, &mut f, &["esc", "o", "2", "名", "/"]);
    act(&mut a, &mut f, &["enter"]);
    check(&mut a, "name", "❯ 名/");
    act(&mut a, &mut f, &["esc", "a"]);
    check(&mut a, "kinds", "❯ 1. Blank");
    act(&mut a, &mut f, &["2", "1", "n", "enter"]);
    check(&mut a, "notices", "❯ 1. Continue");
    act(&mut a, &mut f, &["esc", "a"]);
    act(&mut a, &mut f, &["3"]);
    check(&mut a, "overlays", "❯ ");
}
